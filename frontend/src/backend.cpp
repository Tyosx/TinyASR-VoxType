#include "backend.h"

#include <QCoreApplication>
#include <QDateTime>
#include <QDir>
#include <QFile>
#include <QHostAddress>
#include <QTcpSocket>
#include <QJsonDocument>
#include <QStandardPaths>
#include <QTcpSocket>

#include <windows.h>

#include <random>
#include <utility>

namespace {

/// Set TINYASR_DESKTOP_DEBUG to a file name and every step of the connection is written there. Useful
/// because the interface has no console of its own. With the variable unset - the normal case - nothing
/// is written anywhere: the interface has no business opening a file on somebody's disk unasked.
void trace(const QString &message) {
    const QString path = qEnvironmentVariable("TINYASR_DESKTOP_DEBUG");
    if (path.isEmpty()) {
        return;
    }
    QFile file(path);
    if (file.open(QIODevice::Append | QIODevice::Text)) {
        file.write(QDateTime::currentDateTime().toString(Qt::ISODate).toUtf8());
        file.write(QByteArray("  "));
        file.write(message.toUtf8());
        file.write("\n");
    }
}

constexpr const wchar_t *kBackendExe = L"tinyasr-backend.exe";
constexpr quint32 kMaxFrame = 32u * 1024u * 1024u;
constexpr int kHandshakeTimeoutMs = 20000;

QString appDataDir() {
    QString base = qEnvironmentVariable("LOCALAPPDATA");
    if (base.isEmpty()) {
        base = QStandardPaths::writableLocation(QStandardPaths::AppDataLocation);
    }
    return base + QStringLiteral("/TinyASRDesktop");
}

QString randomToken() {
    static std::random_device device;
    std::mt19937_64 engine(static_cast<uint64_t>(device()) ^ static_cast<uint64_t>(GetCurrentProcessId()));
    std::uniform_int_distribution<int> dist(0, 15);
    static const char hex[] = "0123456789abcdef";
    QString out;
    out.reserve(32);
    for (int i = 0; i < 32; ++i) {
        out.append(QLatin1Char(hex[dist(engine)]));
    }
    return out;
}

QJsonObject readJsonFile(const QString &path) {
    QFile file(path);
    if (!file.open(QIODevice::ReadOnly)) {
        return {};
    }
    const QJsonDocument doc = QJsonDocument::fromJson(file.readAll());
    return doc.isObject() ? doc.object() : QJsonObject {};
}

QByteArray encodeFrame(const QJsonObject &object) {
    const QByteArray body = QJsonDocument(object).toJson(QJsonDocument::Compact);
    QByteArray frame;
    frame.reserve(body.size() + 4);
    const quint32 len = static_cast<quint32>(body.size());
    frame.append(reinterpret_cast<const char *>(&len), 4);
    frame.append(body);
    return frame;
}

/// Decode the first frame of `raw`. Returns false when it is short, oversized, or not JSON.
bool decodeFirstFrame(const QByteArray &raw, QJsonObject *out) {
    if (raw.size() < 4) {
        return false;
    }
    quint32 len = 0;
    memcpy(&len, raw.constData(), 4);
    if (len == 0 || len > kMaxFrame || raw.size() < qint64(len) + 4) {
        return false;
    }
    const QJsonDocument doc = QJsonDocument::fromJson(QByteArray(raw.constData() + 4, int(len)));
    if (!doc.isObject()) {
        return false;
    }
    *out = doc.object();
    return true;
}

} // namespace

BackendClient::BackendClient(QObject *parent) : QObject(parent) {
    m_socket = new QTcpSocket(this);
    connect(m_socket, &QTcpSocket::connected, this, &BackendClient::onSocketConnected);
    connect(m_socket, &QTcpSocket::disconnected, this, &BackendClient::onSocketDisconnected);
    connect(m_socket, &QTcpSocket::readyRead, this, &BackendClient::onReadyRead);

    m_handshakeTimer = new QTimer(this);
    m_handshakeTimer->setInterval(25);
    connect(m_handshakeTimer, &QTimer::timeout, this, &BackendClient::pumpHandshake);

    m_retryTimer = new QTimer(this);
    m_retryTimer->setSingleShot(true);
    m_retryTimer->setInterval(800);
    connect(m_retryTimer, &QTimer::timeout, this, [this] {
        if (!m_connected && !m_launching) {
            launch(m_minimized);
        }
    });
}

BackendClient::~BackendClient() {
    if (m_processHandle) {
        // Closing our handle does not kill the child; the explicit shutdown command is what stops it.
        CloseHandle(static_cast<HANDLE>(m_processHandle));
        m_processHandle = nullptr;
    }
}

bool BackendClient::start(bool minimized) {
    trace(QStringLiteral("start, minimized=") + (minimized ? QLatin1String("yes") : QLatin1String("no")));
    m_minimized = minimized;
    quint16 port = 0;
    QString token;
    trace("no running instance found; launching");
    if (probeRunningInstance(&port, &token)) {
        trace("adopted the running instance on port " + QString::number(port));
        m_backendPort = port;
        m_token = token;
        m_adopt = true;
        m_backendPid = 0;
        m_socket->abort();
        m_socket->connectToHost(QHostAddress::LocalHost, port);
        return true;
    }
    return !launch(minimized);
}

/// Look for the backend another window already started and check that the address really answers.
bool BackendClient::probeRunningInstance(quint16 *port, QString *token) {
    const QJsonObject instance = readJsonFile(appDataDir() + QStringLiteral("/instance.json"));
    const double p = instance.value(QStringLiteral("port")).toDouble();
    const QString t = instance.value(QStringLiteral("token")).toString();
    if (p <= 0 || p > 65535 || t.isEmpty()) {
        return false;
    }

    QTcpSocket probe;
    probe.connectToHost(QHostAddress::LocalHost, static_cast<quint16>(p));
    if (!probe.waitForConnected(700)) {
        return false;
    }
    QJsonObject hello;
    hello.insert(QStringLiteral("token"), t);
    if (probe.write(encodeFrame(hello)) <= 0 || !probe.waitForBytesWritten(700)) {
        return false;
    }
    if (!probe.waitForReadyRead(1500)) {
        return false;
    }
    QJsonObject reply;
    if (!decodeFirstFrame(probe.readAll(), &reply) || reply.value(QStringLiteral("type")).toString() != QLatin1String("hello")) {
        return false;
    }
    // Anything that answers with our own protocol on that address is the backend, stale file or not.
    *port = static_cast<quint16>(p);
    *token = t;
    return true;
}

bool BackendClient::launch(bool minimized) {
    const QString dir = appDataDir();
    QDir().mkpath(dir);
    m_handshakePath = dir + QStringLiteral("/handshake.json");
    QFile::remove(m_handshakePath);

    m_token = randomToken();
    QFile file(m_handshakePath);
    if (!file.open(QIODevice::WriteOnly | QIODevice::Truncate)) {
        m_error = tr("cannot write the handshake file: %1").arg(file.errorString());
        return false;
    }
    QJsonObject request;
    request.insert(QStringLiteral("token"), m_token);
    request.insert(QStringLiteral("pid"), static_cast<qint64>(QCoreApplication::applicationPid()));
    file.write(QJsonDocument(request).toJson(QJsonDocument::Compact));
    file.close();

    const QString exe = QCoreApplication::applicationDirPath() + QLatin1Char('/') + QString::fromWCharArray(kBackendExe);
    trace("handshake written to " + m_handshakePath);
    if (!QFile::exists(exe)) {
        m_error = tr("%1 is missing from the application folder.").arg(QString::fromWCharArray(kBackendExe));
        trace("launch failed: " + m_error);
        return false;
    }

    const QString arguments = QStringLiteral("\"%1\" --handshake \"%2\"%3")
                                  .arg(exe, QDir::toNativeSeparators(m_handshakePath),
                                       minimized ? QStringLiteral(" --minimized") : QString());
    const std::wstring command = arguments.toStdWString();

    STARTUPINFOW si {};
    si.cb = sizeof(si);
    PROCESS_INFORMATION pi {};
    // Created directly instead of through QProcess so the child can be told not to allocate a console:
    // a console window would flash on every start. Breakaway is attempted first because a job object
    // that outlives the interface would otherwise take the backend down with it.
    const DWORD flags = CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB;
    if (!CreateProcessW(nullptr, const_cast<LPWSTR>(command.c_str()), nullptr, nullptr, FALSE, flags, nullptr, nullptr, &si, &pi) &&
        !CreateProcessW(nullptr, const_cast<LPWSTR>(command.c_str()), nullptr, nullptr, FALSE, CREATE_NO_WINDOW, nullptr, nullptr, &si, &pi)) {
        m_error = tr("cannot start %1 (error %2)").arg(QString::fromWCharArray(kBackendExe)).arg(GetLastError());
        trace("CreateProcess failed: " + m_error);
        return false;
    }
    CloseHandle(pi.hThread);
    m_processHandle = pi.hProcess;
    m_launching = true;
    m_handshakeElapsed.restart();
    m_handshakeTimer->start();
    return true;
}

void BackendClient::pumpHandshake() {
    const QJsonObject state = readJsonFile(m_handshakePath);
    const double port = state.value(QStringLiteral("port")).toDouble();
    if (port <= 0) {
        if (m_handshakeElapsed.elapsed() > kHandshakeTimeoutMs) {
            m_handshakeTimer->stop();
            m_launching = false;
            m_error = tr("the backend did not answer within %1 s").arg(kHandshakeTimeoutMs / 1000);
            emit disconnected(m_error);
            m_retryTimer->start();
        }
        return;
    }
    m_handshakeTimer->stop();
    m_launching = false;
    m_launchAttempts = 0;
    m_backendPort = static_cast<quint16>(port);
    trace("backend published port " + QString::number(port));
    m_socket->abort();
    m_socket->connectToHost(QHostAddress::LocalHost, m_backendPort);
}

void BackendClient::onSocketConnected() {
    m_connected = true;
    m_launchAttempts = 0;
    m_error.clear();
    m_buffer.clear();
    QJsonObject hello;
    hello.insert(QStringLiteral("token"), m_token);
    writeFrame(hello);
    const bool adopted = m_adopt;
    m_adopt = false;
    trace("connected");
    emit connected();
    if (adopted) {
        // We adopted a backend another window owns: ask that window to raise itself and let go.
        post(QJsonObject { { QStringLiteral("action"), QStringLiteral("activate") } });
    }
}

void BackendClient::onSocketDisconnected() {
    trace("disconnected");
    if (!m_connected) {
        return;
    }
    m_connected = false;
    m_buffer.clear();
    const QString reason = tr("the connection to the backend was lost");
    if (m_processHandle) {
        DWORD code = 0;
        if (GetExitCodeProcess(static_cast<HANDLE>(m_processHandle), &code) && code != STILL_ACTIVE) {
            CloseHandle(static_cast<HANDLE>(m_processHandle));
            m_processHandle = nullptr;
        }
    }
    emit disconnected(reason);
    m_retryTimer->start();
}

void BackendClient::onReadyRead() {
    m_buffer.append(m_socket->readAll());
    readFrames();
}

void BackendClient::readFrames() {
    while (m_buffer.size() >= 4) {
        quint32 len = 0;
        memcpy(&len, m_buffer.constData(), 4);
        if (len == 0) {
            m_buffer.remove(0, 4);
            continue;
        }
        if (len > kMaxFrame) {
            m_error = tr("the backend sent a frame larger than the protocol allows");
            m_connected = false;
            m_socket->abort();
            emit disconnected(m_error);
            return;
        }
        if (qint64(m_buffer.size()) < qint64(len) + 4) {
            return;
        }
        const QByteArray body(m_buffer.constData() + 4, int(len));
        m_buffer.remove(0, 4 + qint64(len));
        const QJsonObject object = QJsonDocument::fromJson(body).object();
        const QString type = object.value(QStringLiteral("type")).toString();

        if (type == QLatin1String("hello")) {
            m_backendPid = static_cast<quint16>(object.value(QStringLiteral("pid")).toInt());
            continue;
        }
        if (type == QLatin1String("rejected")) {
            m_error = tr("the backend refused the connection: %1").arg(object.value(QStringLiteral("reason")).toString());
            m_connected = false;
            m_socket->abort();
            emit disconnected(m_error);
            return;
        }
        if (type == QLatin1String("reply")) {
            const quint64 id = static_cast<quint64>(object.value(QStringLiteral("id")).toDouble());
            auto it = m_pending.find(id);
            if (it != m_pending.end()) {
                auto callback = std::move(*it);
                m_pending.erase(it);
                callback(object.value(QStringLiteral("ok")).toBool(), object.value(QStringLiteral("data")),
                         object.value(QStringLiteral("error")).toString());
                continue;
            }
        }
        emit event(object);
    }
}

void BackendClient::writeFrame(const QJsonObject &object) {
    const QByteArray frame = encodeFrame(object);
    m_socket->write(frame);
    m_socket->flush();
}

void BackendClient::post(const QJsonObject &command) {
    if (m_connected) {
        writeFrame(command);
    }
}

void BackendClient::call(const QString &action, const QJsonObject &params, std::function<void(bool, const QJsonValue &, QString)> callback) {
    QJsonObject command = params;
    command.insert(QStringLiteral("action"), action);
    const quint64 id = m_nextId++;
    command.insert(QStringLiteral("id"), static_cast<qint64>(id));
    if (!callback) {
        command.insert(QStringLiteral("id"), QJsonValue::Null);
        if (m_connected) {
            writeFrame(command);
        }
        return;
    }
    if (!m_connected) {
        callback(false, {}, m_error.isEmpty() ? tr("the backend is not connected") : m_error);
        return;
    }
    m_pending.insert(id, std::move(callback));
    writeFrame(command);
}