// VoxType.
//
// The window, the tray and the recording indicator. Nothing here decides anything about recognition, the
// server or the settings: those all belong to the backend, and this process exists to show them and to carry what
// the user presses back.
#include <QApplication>
#include <QFile>
#include <QFont>
#include <QIcon>
#include <QMetaObject>
#include <QTimer>

#include "backend.h"
#include "bootlog.h"
#include "icons.h"
#include "mainwindow.h"
#include "theme.h"

namespace {

bool wantsMinimized(const QStringList &arguments) {
    for (const QString &a : arguments) {
        if (a.compare(QLatin1String("--minimized"), Qt::CaseInsensitive) == 0) {
            return true;
        }
    }
    return false;
}

} // namespace

void bootTrace(const QString &step) {
    const QString path = qEnvironmentVariable("TINYASR_DESKTOP_DEBUG");
    if (path.isEmpty()) {
        return;
    }
    QFile file(path);
    if (file.open(QIODevice::Append | QIODevice::Text)) {
        file.write(step.toUtf8());
        file.write("\n");
    }
}

/// A GUI application has no console, so with TINYASR_DESKTOP_DEBUG set, Qt's own warnings go to a file
/// where they can be read. Stylesheet problems in particular are otherwise silent.
static QString g_logPath;

static void qtLog(QtMsgType, const QMessageLogContext &, const QString &message) {
    QFile file(g_logPath);
    if (file.open(QIODevice::Append | QIODevice::Text)) {
        file.write(message.toUtf8());
        file.write("\n");
    }
}

/// A GUI application has no console, so with TINYASR_DESKTOP_DEBUG set, Qt's own warnings go to a file
/// where they can be read. Stylesheet problems in particular are otherwise silent.
static void installQtLog() {
    const QString path = qEnvironmentVariable("TINYASR_DESKTOP_DEBUG");
    if (path.isEmpty()) {
        return;
    }
    g_logPath = path;
    qInstallMessageHandler(qtLog);
}

int main(int argc, char *argv[]) {
    bootTrace(QStringLiteral("main entered"));
    installQtLog();
    QApplication app(argc, argv);
    bootTrace(QStringLiteral("QApplication built"));
    QApplication::setApplicationName(QStringLiteral("VoxType"));
    QApplication::setApplicationVersion(QStringLiteral("1.0.0"));
    // Kept as TinyASR: the recognition engine, the models and the API all still answer to that name, and
    // the desktop application is a front end for them rather than a replacement.
    QApplication::setOrganizationName(QStringLiteral("TinyASR"));
    // Closing the last window is not the end of the program: the tray and the HTTP server outlive it.
    QApplication::setQuitOnLastWindowClosed(false);

    const bool minimized = wantsMinimized(app.arguments());

    BackendClient backend;
    bootTrace(QStringLiteral("BackendClient built"));
    MainWindow window(&backend);
    bootTrace(QStringLiteral("MainWindow built"));

    const bool adopted = backend.start(minimized);
    bootTrace(QStringLiteral("start returned ") + (adopted ? "adopted" : "started") + QStringLiteral(", error=") + backend.lastError());
    if (adopted) {
        // Another window owns the backend. It has been asked to come to the front; this one steps aside.
        return 0;
    }
    if (!minimized) {
        window.show();
    }
    bootTrace(QStringLiteral("entering the event loop"));
    const int code = app.exec();
    bootTrace(QStringLiteral("event loop returned ") + QString::number(code));
    return code;
}