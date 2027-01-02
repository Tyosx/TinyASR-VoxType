// The window, the tray, and the wiring between them and the backend.
//
// This class is deliberately thin: it builds the controls, forwards what the user presses, and paints what
// the backend reports. It keeps a copy of the current state only long enough to draw it, and never uses
// that copy to decide anything.
#pragma once

#include <QCloseEvent>
#include <QJsonArray>
#include <QJsonObject>
#include <QJsonDocument>
#include <QJsonArray>
#include <QJsonValue>
#include <QMainWindow>
#include <QSystemTrayIcon>
#include <QVector>

#include "backend.h"
#include "indicator.h"
#include "theme.h"
#include "ui.h"

class QLabel;
class QStackedWidget;
class QTimer;
class QToolButton;

class MainWindow : public QMainWindow {
    Q_OBJECT

public:
    MainWindow(BackendClient *backend, QWidget *parent = nullptr);

    /// Raised by the tray, by a second launch, or when another window asked the running one to come front.
    void raiseAndFocus();

protected:
    void closeEvent(QCloseEvent *event) override;

private slots:
    void onBackendConnected();
    void onBackendDisconnected(const QString &reason);
    void onBackendEvent(const QJsonObject &payload);

private:
    void buildShell();
    void buildTray();
    void connectControls();
    void navigate(int index);

    void setSetting(const QString &path, const QJsonValue &value);
    void pushSettings(const QJsonObject &settings);
    void copyText(const QString &text, const QString &what);

    void applyFullState(const QJsonObject &state);
    void applyServerStatus(const QJsonObject &status);
    void applyNetworkInfo(const QJsonObject &info);
    void applyMetrics(const QJsonObject &metrics);
    void applyTheme(theme::Kind kind);

    void refreshRecordingUi();
    void refreshIcons();
    void refreshNetwork();
    void refreshModels();
    void sampleFrontend();
    void fillMicrophones(const QJsonArray &list);
    void recordHistory(const QString &text);
    void showFatal(const QString &message);

    BackendClient *m_backend;
    Ui m_ui;
    Indicator *m_indicator = nullptr;
    QSystemTrayIcon *m_tray = nullptr;
    QStackedWidget *m_stack = nullptr;
    QVector<QToolButton *> m_nav;
    QLabel *m_statusPill = nullptr;
    QLabel *m_versionLabel = nullptr;
    QAction *m_trayDictation = nullptr;
    QAction *m_trayServerStart = nullptr;
    QAction *m_trayServerStop = nullptr;
    QAction *m_trayServerRestart = nullptr;
    QTimer *m_durationTimer = nullptr;
    QTimer *m_memoryTimer = nullptr;

    theme::Kind m_kind = theme::Kind::Dark;
    bool m_recording = false;
    bool m_processing = false;
    bool m_errorState = false;
    bool m_serverRunning = false;
    bool m_applyingSettings = false;
    bool m_everConnected = false;
    bool m_quitting = false;
    qint64 m_startedMs = 0;
    QString m_version;
};