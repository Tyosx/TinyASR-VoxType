// The one link between the interface and everything the application does.
//
// The backend is a separate process. This class starts it, keeps a connection to it, and turns the frames
// it sends into Qt signals. It holds no application state of its own: every number the window shows came
// from a frame, so nothing here can disagree with the backend about what is true.
#pragma once

#include <QByteArray>
#include <QElapsedTimer>
#include <QHash>
#include <QJsonArray>
#include <QJsonObject>
#include <QJsonValue>
#include <QObject>
#include <QString>
#include <QTimer>

#include <functional>

class QTcpSocket;

class BackendClient : public QObject {
    Q_OBJECT

public:
    explicit BackendClient(QObject *parent = nullptr);
    ~BackendClient() override;

    /// True when another window already owns the backend and this one should close instead of starting
    /// a second copy. `minimized` asks a freshly started backend to come up hidden in the tray.
    bool start(bool minimized);

    bool isConnected() const { return m_connected; }
    QString lastError() const { return m_error; }

    // Fire and forget. The backend still answers, and the answer arrives as an event.
    void post(const QJsonObject &command);

    // Send a command and have its reply handed to `callback`. A disconnect fails every command still
    // waiting, so a callback always runs exactly once.
    void call(const QString &action, const QJsonObject &params, std::function<void(bool, const QJsonValue &, QString)> callback);

signals:
    void connected();
    /// Carries the reason. A lost connection also schedules a restart, so this is not always fatal.
    void disconnected(const QString &reason);
    void event(const QJsonObject &payload);

private slots:
    void onSocketConnected();
    void onSocketDisconnected();
    void onReadyRead();
    void pumpHandshake();

private:
    void writeFrame(const QJsonObject &object);
    void readFrames();
    bool launch(bool minimized);
    bool probeRunningInstance(quint16 *port, QString *token);

    QTcpSocket *m_socket = nullptr;
    QByteArray m_buffer;
    bool m_connected = false;
    bool m_launching = false;
    bool m_minimized = false;
    bool m_adopt = false;
    int m_launchAttempts = 0;
    QString m_error;
    QString m_handshakePath;
    QString m_token;
    quint16 m_backendPort = 0;
    quint16 m_backendPid = 0;
    void *m_processHandle = nullptr; // HANDLE
    QTimer *m_handshakeTimer = nullptr;
    QElapsedTimer m_handshakeElapsed;
    QTimer *m_retryTimer = nullptr;
    QHash<quint64, std::function<void(bool, const QJsonValue &, QString)>> m_pending;
    quint64 m_nextId = 1;
};