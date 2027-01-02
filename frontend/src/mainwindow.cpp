#include "mainwindow.h"

#include "bootlog.h"
#include "icons.h"
#include "text.h"
#include "uipages.h"

#include <QApplication>
#include <QCloseEvent>
#include <QDateTime>
#include <QFrame>
#include <QHBoxLayout>
#include <QLabel>
#include <QMenu>
#include <QMessageBox>
#include <QStackedWidget>
#include <QStatusBar>
#include <QTime>
#include <QTimer>
#include <QToolButton>
#include <QVBoxLayout>
#include <QElapsedTimer>
#include <QFile>
#include <QGuiApplication>
#include <QKeySequence>
#include <windows.h>

#include <psapi.h>

#include <QEvent>
#include <QKeyEvent>
#include <functional>

namespace {

/// A shortcut field reads the keys the user presses instead of the letters they type.
///
/// It forwards the press and decides nothing: the virtual-key code and the Qt modifier flags go to the
/// backend, which names the chord and stores it. Naming it there is what makes a captured shortcut and a
/// typed one the same string, rather than two spellings that happen to agree today.
class ShortcutCapture : public QObject {
public:
    using Handler = std::function<void(int, bool, bool, bool, bool)>;
    ShortcutCapture(const Handler &handler, QObject *parent) : QObject(parent), m_handler(handler) {}

protected:
    bool eventFilter(QObject *watched, QEvent *event) override {
        if (event->type() != QEvent::KeyPress) {
            return QObject::eventFilter(watched, event);
        }
        auto *key = static_cast<QKeyEvent *>(event);
        if (key->key() == Qt::Key_Escape) {
            // Escape leaves the field as it was instead of becoming a shortcut in its own right.
            if (auto *field = qobject_cast<QLineEdit *>(watched)) {
                field->clearFocus();
            }
            return true;
        }
        const int vk = key->nativeVirtualKey();
        if (vk > 0) {
            const Qt::KeyboardModifiers held = key->modifiers();
            // Qt's own symbols and never its numbers: the modifier flags are 0x02000000 and above in
            // Qt 6.8.3, and a first version of this read them as 0x02, so Ctrl and Alt were dropped from
            // every captured chord without a single error saying so.
            m_handler(vk, held.testFlag(Qt::ControlModifier), held.testFlag(Qt::AltModifier),
                      held.testFlag(Qt::ShiftModifier), held.testFlag(Qt::MetaModifier));
        }
        // Swallowed either way: these keys are the shortcut, not text for the field.
        return true;
    }

private:
    Handler m_handler;
};

/// The health endpoint answers with a document; a row of that document is not something to read. Take the
/// parts that say whether it is well, and leave the rest where it can be had from the endpoint itself.
QString describeHealth(const QString &raw) {
    if (raw.trimmed().isEmpty()) {
        return QStringLiteral("not checked");
    }
    const QJsonDocument doc = QJsonDocument::fromJson(raw.toUtf8());
    if (!doc.isObject()) {
        return raw.left(120);
    }
    const QJsonObject o = doc.object();
    QStringList parts;
    parts << o.value(QStringLiteral("status")).toString();
    if (o.contains(QStringLiteral("version"))) {
        parts << QStringLiteral("v%1").arg(o.value(QStringLiteral("version")).toString());
    }
    if (o.contains(QStringLiteral("uptime_secs"))) {
        const qint64 up = o.value(QStringLiteral("uptime_secs")).toInteger();
        parts << (up < 60 ? QStringLiteral("up %1s").arg(up)
                          : (up < 3600 ? QStringLiteral("up %1m").arg(up / 60) : QStringLiteral("up %1h %2m").arg(up / 3600).arg((up % 3600) / 60)));
    }
    if (o.contains(QStringLiteral("models")) && o.value(QStringLiteral("models")).isArray()) {
        parts << QStringLiteral("%1 model(s)").arg(o.value(QStringLiteral("models")).toArray().size());
    }
    parts.removeAll(QString());
    return parts.join(QStringLiteral(" - "));
}

} // namespace

namespace {

constexpr int kNavWidth = 156;

qint64 frontendMemoryBytes() {
    HANDLE process = GetCurrentProcess();
    PROCESS_MEMORY_COUNTERS counters {};
    counters.cb = sizeof(counters);
    if (!GetProcessMemoryInfo(process, &counters, sizeof(counters))) {
        return -1;
    }
    return qint64(counters.WorkingSetSize);
}

double frontendCpuPercent() {
    // Measured the same way the backend measures itself, so the two columns mean the same thing. The very
    // first reading is zero because there is no earlier sample to divide by; that is reported as zero.
    static ULONGLONG lastTotal = 0;
    static ULONGLONG lastUsed = 0;
    FILETIME idle {}, kernel {}, user {}, exitTime {};
    if (!GetProcessTimes(GetCurrentProcess(), &idle, &kernel, &user, &exitTime)) {
        return 0.0;
    }
    auto toU64 = [](const FILETIME &t) { return (ULONGLONG(t.dwHighDateTime) << 32) | t.dwLowDateTime; };
    const ULONGLONG used = toU64(kernel) + toU64(user);
    const ULONGLONG total = used + toU64(idle);
    const double pct = (lastTotal > 0 && total > lastTotal) ? double(used - lastUsed) * 100.0 / double(total - lastTotal) : 0.0;
    lastTotal = total;
    lastUsed = used;
    return pct;
}

QString bytes(qint64 value) {
    if (value < 0) {
        return QStringLiteral("-");
    }
    if (value < 1024 * 1024) {
        return QStringLiteral("%1 KB").arg(value / 1024);
    }
    return QStringLiteral("%1 MB").arg(double(value) / (1024.0 * 1024.0), 0, 'f', 1);
}

QString percent(double value) {
    return value <= 0.0 ? QStringLiteral("0.0 %") : QStringLiteral("%1 %").arg(value, 0, 'f', 1);
}

QString humanDuration(qint64 ms) {
    const int total = int(ms / 1000);
    return QStringLiteral("%1:%2").arg(total / 60).arg(total % 60, 2, 10, QLatin1Char('0'));
}

} // namespace

MainWindow::MainWindow(BackendClient *backend, QWidget *parent) : QMainWindow(parent), m_backend(backend) {
    // Compact, and never larger than the screen it lands on: at 200% scaling a 1080p display has 960x540
    // to work with, and a window sized for a bigger one would open half off the screen.
    setMinimumSize(620, 420);
    if (auto *screen = QGuiApplication::primaryScreen()) {
        // The settings pages are three columns wide, and a window sized tightly makes them scroll sideways
        // on a scaled display. Open as wide as the screen allows, and only ever fall back to the minimum.
        const QRect available = screen->availableGeometry();
        resize(qBound(620, available.width() - 40, 1400), qBound(420, available.height() - 40, 900));
        bootTrace(QStringLiteral("screen %1x%2 at %3, asked %4x%5, minimum hint %6x%7")
                  .arg(available.width())
                  .arg(available.height()).arg(screen->devicePixelRatio())
                  .arg(size().width()).arg(size().height())
                  .arg(minimumSizeHint().width()).arg(minimumSizeHint().height()));
    } else {
        resize(940, 640);
        bootTrace(QStringLiteral("no screen reported; opened 940x640"));
    }
    setWindowTitle(tr("VoxType"));

    buildShell();
    buildTray();
    connectControls();

    m_indicator = new Indicator(nullptr);
    m_indicator->hideNow();
    // Applied here rather than only on a change: the saved theme starts out equal to the default, and
    // without this the stylesheet would never be installed until the user picked the other one.
    applyTheme(m_kind);

    m_durationTimer = new QTimer(this);
    m_durationTimer->setInterval(250);
    connect(m_durationTimer, &QTimer::timeout, this, [this] {
        if (m_recording) {
            m_ui.dictationTimer->setText(humanDuration(QDateTime::currentMSecsSinceEpoch() - m_startedMs));
        }
    });

    m_memoryTimer = new QTimer(this);
    m_memoryTimer->setInterval(1000);
    connect(m_memoryTimer, &QTimer::timeout, this, &MainWindow::sampleFrontend);
    m_memoryTimer->start();

    connect(m_backend, &BackendClient::connected, this, &MainWindow::onBackendConnected);
    connect(m_backend, &BackendClient::disconnected, this, &MainWindow::onBackendDisconnected);
    connect(m_backend, &BackendClient::event, this, &MainWindow::onBackendEvent);
}

// --------------------------------------------------------------------- shell

void MainWindow::buildShell() {
    auto *central = new QWidget(this);
    auto *layout = new QHBoxLayout(central);
    layout->setContentsMargins(0, 0, 0, 0);
    layout->setSpacing(0);

    auto *rail = new QFrame(central);
    rail->setObjectName(QStringLiteral("NavRail"));
    rail->setFixedWidth(kNavWidth);
    auto *railLayout = new QVBoxLayout(rail);
    railLayout->setContentsMargins(12, 16, 12, 12);
    railLayout->setSpacing(4);

    auto *name = new QLabel(tr("VoxType"), rail);
    name->setObjectName(QStringLiteral("AppName"));
    // The recognition engine, the models and the API all still answer to TinyASR, and the application is
    // a front end for them, so the credit stays on screen rather than only in the licence file.
    auto *sub = new QLabel(tr("powered by TinyASR"), rail);
    sub->setObjectName(QStringLiteral("SubTitle"));
    railLayout->addWidget(name);
    railLayout->addWidget(sub);
    railLayout->addSpacing(14);

    struct Entry {
        const char *label;
        const char *icon;
    };
    static const Entry entries[] = { { QT_TR_NOOP("Dictation"), "dictation" },
                                     { QT_TR_NOOP("API Server"), "server" },
                                     { QT_TR_NOOP("Performance"), "performance" },
                                     { QT_TR_NOOP("Settings"), "settings" } };
    m_stack = new QStackedWidget(central);
    for (const Entry &entry : entries) {
        auto *b = new QToolButton(rail);
        b->setText(tr(entry.label));
        b->setProperty("iconName", QLatin1String(entry.icon));
        b->setIcon(icons::nav(QLatin1String(entry.icon), m_kind));
        b->setIconSize(QSize(18, 18));
        b->setToolButtonStyle(Qt::ToolButtonTextOnly);
        b->setCheckable(true);
        // Alt+1 .. Alt+4 reach every section without the mouse, which is also how the sections are
        // exercised without a pointer.
        // Alt+1 .. Alt+4 reach every section without the mouse, which is also how the sections are
        // exercised without a pointer.
        b->setShortcut(QKeySequence(int(Qt::ALT) | int(Qt::Key_1) + m_nav.size()));
        b->setCursor(Qt::PointingHandCursor);
        b->setSizePolicy(QSizePolicy::Expanding, QSizePolicy::Fixed);
        connect(b, &QToolButton::clicked, this, [this, b] { navigate(m_nav.indexOf(b)); });
        m_nav.append(b);
        railLayout->addWidget(b);
    }
    railLayout->addStretch(1);
    auto *version = new QLabel(QString(), rail);
    version->setObjectName(QStringLiteral("SubTitle"));
    railLayout->addWidget(version);

    auto *content = new QWidget(central);
    auto *contentLayout = new QVBoxLayout(content);
    contentLayout->setContentsMargins(0, 0, 0, 0);
    contentLayout->setSpacing(0);

    auto *header = new QFrame(content);
    header->setObjectName(QStringLiteral("TitleBar"));
    auto *headerLayout = new QHBoxLayout(header);
    headerLayout->setContentsMargins(20, 14, 20, 6);
    headerLayout->setSpacing(10);
    m_statusPill = new QLabel(header);
    m_statusPill->setObjectName(QStringLiteral("PillIdle"));
    auto *hintLabel = new QLabel(header);
    hintLabel->setObjectName(QStringLiteral("SubTitle"));
    hintLabel->setText(tr("Ctrl+Alt+Space anywhere to dictate"));
    headerLayout->addWidget(m_statusPill);
    headerLayout->addStretch(1);
    headerLayout->addWidget(hintLabel);
    contentLayout->addWidget(header);
    contentLayout->addWidget(m_stack, 1);

    m_stack->addWidget(pages::scrollable(pages::dictation(m_ui, nullptr)));
    m_stack->addWidget(pages::scrollable(pages::server(m_ui, nullptr)));
    m_stack->addWidget(pages::scrollable(pages::performance(m_ui, nullptr)));
    m_stack->addWidget(pages::scrollable(pages::settings(m_ui, nullptr)));

    layout->addWidget(rail);
    layout->addWidget(content, 1);
    setCentralWidget(central);
    statusBar()->hide();
    navigate(0);

    m_versionLabel = version;
}

void MainWindow::buildTray() {
    m_tray = new QSystemTrayIcon(this);
    m_tray->setIcon(icons::tray(icons::State::Ready, m_kind));
    m_tray->setToolTip(tr("VoxType"));

    auto *menu = new QMenu(this);
    auto *open = menu->addAction(tr("Open VoxType"));
    connect(open, &QAction::triggered, this, &MainWindow::raiseAndFocus);
    menu->addSeparator();

    m_trayDictation = menu->addAction(tr("Start dictation"));
    connect(m_trayDictation, &QAction::triggered, this, [this] { m_backend->post({ { "action", "dictation.toggle" } }); });
    m_trayServerStart = menu->addAction(tr("Start API server"));
    connect(m_trayServerStart, &QAction::triggered, this, [this] { m_backend->post({ { "action", "server.start" } }); });
    m_trayServerStop = menu->addAction(tr("Stop API server"));
    connect(m_trayServerStop, &QAction::triggered, this, [this] { m_backend->post({ { "action", "server.stop" } }); });
    m_trayServerRestart = menu->addAction(tr("Restart API server"));
    connect(m_trayServerRestart, &QAction::triggered, this, [this] { m_backend->post({ { "action", "server.restart" } }); });
    menu->addSeparator();

    auto *copyLocal = menu->addAction(tr("Copy local API URL"));
    connect(copyLocal, &QAction::triggered, this, [this] { copyText(m_ui.localUrl->text(), tr("the local API address")); });
    auto *copyLan = menu->addAction(tr("Copy LAN API URL"));
    connect(copyLan, &QAction::triggered, this, [this] { copyText(m_ui.lanUrl->text(), tr("the LAN API address")); });
    menu->addSeparator();

    auto *settings = menu->addAction(tr("Settings"));
    connect(settings, &QAction::triggered, this, [this] {
        raiseAndFocus();
        navigate(3);
    });
    auto *quit = menu->addAction(tr("Exit"));
    connect(quit, &QAction::triggered, this, [this] {
        m_quitting = true;
        close();
    });

    m_tray->setContextMenu(menu);
    connect(m_tray, &QSystemTrayIcon::activated, this, [this](QSystemTrayIcon::ActivationReason reason) {
        if (reason == QSystemTrayIcon::Trigger || reason == QSystemTrayIcon::DoubleClick) {
            raiseAndFocus();
        }
    });
    m_tray->show();
}

void MainWindow::navigate(int index) {
    if (index < 0 || index >= m_nav.size()) {
        return;
    }
    for (int i = 0; i < m_nav.size(); ++i) {
        m_nav[i]->setChecked(i == index);
    }
    m_stack->setCurrentIndex(index);
    if (index == 1) {
        refreshNetwork();
    } else if (index == 2) {
        refreshModels();
    }
}

// ------------------------------------------------------------------ controls

void MainWindow::connectControls() {
    auto &ui = m_ui;

    connect(ui.recordButton, &QPushButton::clicked, this, [this, &ui] { m_backend->post({ { "action", "dictation.toggle" } }); });
    connect(ui.copyButton, &QPushButton::clicked, this, [this, &ui] { copyText(ui.committed->toPlainText(), tr("the transcription")); });
    connect(ui.clearButton, &QPushButton::clicked, this, [this, &ui] {
        ui.committed->clear();
        ui.provisional->hide();
    });

    auto pushCombo = [this, &ui](QComboBox *box, const QString &path) {
        connect(box, &QComboBox::currentIndexChanged, this, [this, box, path] {
            if (m_applyingSettings) {
                return;
            }
            const QJsonValue value = box->currentData().toString();
            setSetting(path, value);
        });
    };
    pushCombo(ui.microphone, QStringLiteral("dictation.microphone"));
    pushCombo(ui.language, QStringLiteral("dictation.language"));
    pushCombo(ui.mode, QStringLiteral("dictation.mode"));
    pushCombo(ui.insertMode, QStringLiteral("dictation.insert_mode"));
    pushCombo(ui.host, QStringLiteral("server.host"));
    pushCombo(ui.settingsMicrophone, QStringLiteral("dictation.microphone"));
    pushCombo(ui.settingsLanguage, QStringLiteral("dictation.language"));
    pushCombo(ui.settingsMode, QStringLiteral("dictation.mode"));
    pushCombo(ui.settingsInsertMode, QStringLiteral("dictation.insert_mode"));
    pushCombo(ui.themeChoice, QStringLiteral("app.theme"));
    pushCombo(ui.overlayPosition, QStringLiteral("app.overlay_position"));

    auto pushCheck = [this, &ui](QCheckBox *box, const QString &path) {
        connect(box, &QCheckBox::toggled, this, [this, box, path] {
            if (m_applyingSettings) {
                return;
            }
            setSetting(path, box->isChecked());
        });
    };
    pushCheck(ui.punctuation, QStringLiteral("dictation.auto_punctuation"));
    pushCheck(ui.historyEnabled, QStringLiteral("dictation.history"));
    pushCheck(ui.settingsPunctuation, QStringLiteral("dictation.auto_punctuation"));
    pushCheck(ui.settingsHistory, QStringLiteral("dictation.history"));
    pushCheck(ui.lanAccess, QStringLiteral("server.lan"));
    pushCheck(ui.startWithWindows, QStringLiteral("app.start_with_windows"));
    pushCheck(ui.serverAutostart, QStringLiteral("server.autostart"));
    pushCheck(ui.minimizeToTray, QStringLiteral("app.minimize_to_tray"));

    auto pushSpin = [this, &ui](QSpinBox *box, const QString &path, double factor = 1.0) {
        connect(box, QOverload<int>::of(&QSpinBox::valueChanged), this, [this, box, path, factor] {
            if (m_applyingSettings) {
                return;
            }
            setSetting(path, QJsonValue(double(box->value()) * factor));
        });
    };
    pushSpin(ui.port, QStringLiteral("server.port"));
    pushSpin(ui.partialInterval, QStringLiteral("dictation.partial_interval_ms"));
    pushSpin(ui.vadThreshold, QStringLiteral("dictation.vad.threshold"), 0.01);
    pushSpin(ui.vadSilence, QStringLiteral("dictation.vad.silence_ms"));
    pushSpin(ui.vadMinSpeech, QStringLiteral("dictation.vad.min_speech_ms"));
    pushSpin(ui.vadMaxSeconds, QStringLiteral("dictation.vad.max_seconds"));
    pushSpin(ui.threads, QStringLiteral("server.threads"));
    pushSpin(ui.beam, QStringLiteral("server.beam"));
    pushSpin(ui.maxConcurrency, QStringLiteral("server.max_concurrency"));
    pushSpin(ui.maxRequestBytes, QStringLiteral("server.max_request_bytes"), 1024.0 * 1024.0);
    pushSpin(ui.overlayMargin, QStringLiteral("app.overlay_margin"));

    auto pushLine = [this, &ui](QLineEdit *box, const QString &path) {
        connect(box, &QLineEdit::editingFinished, this, [this, box, path] {
            if (m_applyingSettings) {
                return;
            }
            setSetting(path, QJsonValue(box->text()));
        });
    };
    pushLine(ui.hotkey, QStringLiteral("dictation.hotkey"));
    pushLine(ui.settingsHotkey, QStringLiteral("dictation.hotkey"));
    // Both shortcut fields also capture the keys pressed in them. The ordinary line wiring stays, so text
    // that arrives any other way - pasted, or pushed back from the backend - still commits the same way.
    auto capture = new ShortcutCapture([this](int vk, bool ctrl, bool alt, bool shift, bool win) {
        m_backend->call(QStringLiteral("dictation.capture_hotkey"),
                        QJsonObject { { QStringLiteral("vk"), vk },
                                      { QStringLiteral("ctrl"), ctrl },
                                      { QStringLiteral("alt"), alt },
                                      { QStringLiteral("shift"), shift },
                                      { QStringLiteral("win"), win } },
                        [this](bool ok, const QJsonValue &data, const QString &error) {
                            if (!ok) {
                                statusBar()->showMessage(error, 6000);
                                return;
                            }
                            const QString chord = data.toObject().value(QStringLiteral("hotkey")).toString();
                            m_ui.hotkey->setText(chord);
                            m_ui.settingsHotkey->setText(chord);
                            statusBar()->showMessage(tr("Shortcut set to %1").arg(chord), 4000);
                        });
    }, this);
    ui.hotkey->installEventFilter(capture);
    ui.settingsHotkey->installEventFilter(capture);
    pushLine(ui.apiKey, QStringLiteral("server.api_key"));
    pushLine(ui.modelsDir, QStringLiteral("server.models_dir"));
    pushLine(ui.cacheDir, QStringLiteral("server.cache_dir"));
    pushLine(ui.autoLanguages, QStringLiteral("server.auto_languages"));

    connect(ui.serverStart, &QPushButton::clicked, this, [this, &ui] { m_backend->post({ { "action", "server.start" } }); });
    connect(ui.serverStop, &QPushButton::clicked, this, [this, &ui] { m_backend->post({ { "action", "server.stop" } }); });
    connect(ui.serverRestart, &QPushButton::clicked, this, [this, &ui] { m_backend->post({ { "action", "server.restart" } }); });
    connect(ui.healthCheck, &QPushButton::clicked, this, [this, &ui] {
        m_backend->call(QStringLiteral("server.status"), {}, [this, &ui](bool ok, const QJsonValue &data, const QString &error) {
            if (ok) {
                applyServerStatus(data.toObject());
            } else {
                m_ui.serverHealth->setText(error);
            }
        });
    });
    connect(ui.copyLocal, &QPushButton::clicked, this, [this, &ui] { copyText(ui.localUrl->text(), tr("the local API address")); });
    connect(ui.copyLan, &QPushButton::clicked, this, [this, &ui] { copyText(ui.lanUrl->text(), tr("the LAN API address")); });
    connect(ui.copyEndpoint, &QPushButton::clicked, this, [this, &ui] { copyText(ui.endpoint->text(), tr("the transcription endpoint")); });
    connect(ui.resetSettings, &QPushButton::clicked, this, [this, &ui] { m_backend->call(QStringLiteral("settings"), {}, [this, &ui](bool ok, const QJsonValue &data, const QString &) {
        if (ok) {
            pushSettings(data.toObject());
        }
    }); });
}

// -------------------------------------------------------------------- events

void MainWindow::onBackendConnected() {
    m_everConnected = true;
    m_errorState = false;
    refreshIcons();
    m_backend->call(QStringLiteral("state"), {}, [this](bool ok, const QJsonValue &data, const QString &) {
        if (ok) {
            applyFullState(data.toObject());
        }
    });
    m_backend->call(QStringLiteral("settings"), {}, [this](bool ok, const QJsonValue &data, const QString &) {
        if (ok) {
            pushSettings(data.toObject());
        }
    });
    m_backend->call(QStringLiteral("mics.list"), {}, [this](bool ok, const QJsonValue &data, const QString &) {
        if (ok) {
            fillMicrophones(data.toArray());
        }
    });
    m_backend->call(QStringLiteral("network.info"), {}, [this](bool ok, const QJsonValue &data, const QString &) {
        if (ok) {
            applyNetworkInfo(data.toObject());
        }
    });
}

void MainWindow::onBackendDisconnected(const QString &reason) {
    m_errorState = true;
    refreshIcons();
    statusBar()->showMessage(reason, 8000);
    if (m_tray) {
        m_tray->showMessage(tr("VoxType"), reason, QSystemTrayIcon::Warning, 6000);
    }
    // A backend that never arrived leaves a window with nothing behind it, which is worth saying out
    // loud. A backend that died mid-session is already being restarted on its own.
    if (!m_everConnected) {
        showFatal(reason);
    }
}

void MainWindow::onBackendEvent(const QJsonObject &payload) {
    const QString type = payload.value(QStringLiteral("type")).toString();
    if (type == QLatin1String("state")) {
        if (payload.contains(QStringLiteral("server"))) {
            applyFullState(payload);
        } else {
            const QString phase = payload.value(QStringLiteral("dictation")).toString();
            m_recording = phase == QLatin1String("recording");
            if (!m_recording) {
                m_processing = false;
            }
            // The indicator follows the backend's own phase. Nothing on this side can infer it: "processing"
            // is the gap between the stop command and the final transcript, which only the backend sees.
            if (payload.contains(QStringLiteral("dictation"))) {
                if (phase == QLatin1String("recording")) {
                    m_indicator->showRecording();
                } else if (phase == QLatin1String("processing")) {
                    m_indicator->setProcessing();
                } else {
                    m_indicator->hideNow();
                }
            }
            if (payload.contains(QStringLiteral("language"))) {
                m_ui.dictationLanguage->setText(payload.value(QStringLiteral("language")).toString());
            }
            refreshRecordingUi();
        }
        return;
    }
    if (type == QLatin1String("level")) {
        const float rms = float(payload.value(QStringLiteral("rms")).toDouble());
        const float peak = float(payload.value(QStringLiteral("peak")).toDouble());
        m_ui.waveform->push(rms, peak);
        m_indicator->setLevel(rms, peak);
        return;
    }
    if (type == QLatin1String("partial")) {
        const QString view = payload.value(QStringLiteral("text")).toString();
        // Shown only while recording and only while the window or the caption is on screen: a provisional
        // line is a guess, and a guess nobody is looking at is not worth repainting for.
        m_ui.provisional->setText(view.isEmpty() ? QString() : tr("Live: %1").arg(view));
        m_ui.provisional->setVisible(!view.isEmpty());
        text::show(Qt::LayoutDirectionAuto, m_ui.provisional, view);
        return;
    }
    if (type == QLatin1String("committed")) {
        // In live mode the words are already being typed into the user's document by the time this
        // arrives; the window only records that something was recognised.
        payload.value(QStringLiteral("text")).toString();
        m_ui.provisional->hide();
        return;
    }
    if (type == QLatin1String("language")) {
        const QString code = payload.value(QStringLiteral("language")).toString();
        const bool sure = payload.value(QStringLiteral("sure")).toBool();
        m_ui.dictationLanguage->setText(sure ? code : QStringLiteral("%1 ?").arg(code));
        return;
    }
    if (type == QLatin1String("final")) {
        const QString view = payload.value(QStringLiteral("text")).toString();
        const qint64 wall = payload.value(QStringLiteral("wall_ms")).toInteger();
        const double audioSeconds = payload.value(QStringLiteral("audio_secs")).toDouble();
        m_recording = false;
        m_processing = false;
        m_ui.provisional->hide();
        m_ui.waveform->setActive(false);
        m_durationTimer->stop();
        m_ui.dictationTimer->setText(QStringLiteral("0:00"));
        if (!view.isEmpty()) {
            m_ui.committed->append(view);
            recordHistory(view);
        }
        if (audioSeconds > 0.0 && wall > 0) {
            const double rtf = double(wall) / 1000.0 / audioSeconds;
            m_ui.latency->setText(QStringLiteral("%1 ms").arg(wall));
            m_ui.realTimeFactor->setText(QStringLiteral("%2x faster than the audio").arg(1.0 / qMax(0.0001, rtf), 0, 'f', 1));
        }
        const QString note = payload.value(QStringLiteral("reason")).toString();
        m_ui.lastRun->setText(note.isEmpty() ? QString() : tr("Last run: %1").arg(note));
        refreshRecordingUi();
        refreshIcons();
        return;
    }
    if (type == QLatin1String("metrics")) {
        applyMetrics(payload);
        return;
    }
    if (type == QLatin1String("reply")) {
        // Commands we posted without waiting get their answers here; only failures are worth showing.
        if (!payload.value(QStringLiteral("ok")).toBool(true)) {
            statusBar()->showMessage(payload.value(QStringLiteral("error")).toString(), 6000);
        }
        return;
    }
    if (type == QLatin1String("error")) {
        const QString message = payload.value(QStringLiteral("message")).toString();
        m_errorState = true;
        refreshIcons();
        statusBar()->showMessage(message, 8000);
        // Reported through the tray and the status bar rather than the indicator: the indicator is for
        // "the microphone is open", and a floating error box over someone's document is not that.
        if (m_tray) {
            m_tray->showMessage(tr("VoxType"), message, QSystemTrayIcon::Warning, 6000);
        }
        return;
    }
    if (type == QLatin1String("activate")) {
        raiseAndFocus();
    }
}

// -------------------------------------------------------------- state drawing

void MainWindow::applyFullState(const QJsonObject &state) {
    if (state.contains(QStringLiteral("version"))) {
        m_version = state.value(QStringLiteral("version")).toString();
        if (m_versionLabel) {
            m_versionLabel->setText(m_version);
        }
    }
    m_recording = state.value(QStringLiteral("dictation")).toString() == QLatin1String("recording");
    if (state.contains(QStringLiteral("server"))) {
        applyServerStatus(state.value(QStringLiteral("server")).toObject());
    }
    if (state.contains(QStringLiteral("settings"))) {
        pushSettings(state.value(QStringLiteral("settings")).toObject());
    }
    refreshRecordingUi();
    refreshIcons();
}

void MainWindow::applyServerStatus(const QJsonObject &status) {
    const QString name = status.value(QStringLiteral("state")).toString();
    m_serverRunning = name == QLatin1String("running");
    m_ui.serverState->setText(name.toUpper());
    m_ui.serverState->setObjectName(m_serverRunning ? QStringLiteral("PillBusy") : QStringLiteral("PillIdle"));
    m_ui.serverState->style()->unpolish(m_ui.serverState);
    m_ui.serverState->style()->polish(m_ui.serverState);
    m_ui.serverStart->setEnabled(!m_serverRunning);
    m_ui.serverStop->setEnabled(m_serverRunning);
    m_ui.serverRestart->setEnabled(m_serverRunning);
    m_ui.localUrl->setText(status.value(QStringLiteral("local_url")).toString());
    m_ui.lanUrl->setText(status.value(QStringLiteral("lan_url")).toString());
    m_ui.lanUrl->setVisible(status.value(QStringLiteral("lan")).toBool());
    m_ui.copyLan->setVisible(status.value(QStringLiteral("lan")).toBool());
    m_ui.endpoint->setText(status.value(QStringLiteral("endpoint")).toString());
    m_ui.serverHealth->setText(describeHealth(status.value(QStringLiteral("health")).toString()));
    m_ui.serverActive->setText(QString::number(status.value(QStringLiteral("active_requests")).toInt()));
    m_ui.serverRequests->setText(QString::number(status.value(QStringLiteral("requests")).toInt()));

    const QJsonArray errors = status.value(QStringLiteral("errors")).toArray();
    m_ui.serverErrors->clear();
    for (const QJsonValue &e : errors) {
        m_ui.serverErrors->addItem(e.toString());
    }
    refreshIcons();
}

void MainWindow::applyNetworkInfo(const QJsonObject &info) {
    QStringList profiles;
    const QJsonArray list = info.value(QStringLiteral("profiles")).toArray();
    for (const QJsonValue &p : list) {
        const QJsonObject o = p.toObject();
        profiles << QStringLiteral("%1: %2").arg(o.value(QStringLiteral("name")).toString(),
                                                 o.value(QStringLiteral("enabled")).toBool() ? tr("on") : tr("off"));
    }
    const QJsonObject rule = info.value(QStringLiteral("rule")).toObject();
    const QString ruleText = rule.value(QStringLiteral("state")).toString();
    m_ui.firewallState->setText(tr("Bind %1:%2   LAN %3\nFirewall - %4\nFirewall rule - %5")
                                    .arg(info.value(QStringLiteral("bind")).toString())
                                    .arg(QString::number(info.value(QStringLiteral("port")).toInt()))
                                    .arg(info.value(QStringLiteral("lan_url")).toString().isEmpty() ? tr("not reachable")
                                                                                                    : info.value(QStringLiteral("lan_url")).toString())
                                    .arg(profiles.join(QStringLiteral(", ")),
                                         ruleText.isEmpty() ? tr("not inspected") : ruleText));

    QStringList notes;
    if (!info.value(QStringLiteral("authenticated")).toBool()) {
        notes << tr("No API key is set, so anything that can reach the port can use it.");
    }
    if (!info.value(QStringLiteral("encrypted")).toBool()) {
        notes << tr("The server speaks plain HTTP; audio and text are not encrypted on the network.");
    }
    if (info.value(QStringLiteral("bind")).toString() == QLatin1String("0.0.0.0")) {
        notes << tr("The server is bound to every interface, so the LAN can reach it.");
    }
    m_ui.securityNotes->setText(notes.isEmpty() ? tr("No security warnings.") : notes.join(QStringLiteral("\n")));
}

void MainWindow::applyMetrics(const QJsonObject &metrics) {
    if (isMinimized() || !isVisible()) {
        // Nothing to draw: the numbers are still collected, they are simply not painted.
        return;
    }
    const qint64 backendRam = metrics.value(QStringLiteral("backend_ram")).toInteger();
    const qint64 serverRam = metrics.value(QStringLiteral("server_ram")).toInteger();
    m_ui.backendMemory->setText(bytes(backendRam));
    m_ui.serverMemory->setText(serverRam > 0 ? bytes(serverRam) : tr("not running"));
    m_ui.combinedMemory->setText(bytes(metrics.value(QStringLiteral("combined_ram")).toInteger()));
    m_ui.backendCpu->setText(percent(metrics.value(QStringLiteral("backend_cpu")).toDouble()));
    m_ui.serverCpu->setText(serverRam > 0 ? percent(metrics.value(QStringLiteral("server_cpu")).toDouble()) : tr("-"));
    m_ui.threadCount->setText(QString::number(metrics.value(QStringLiteral("threads")).toInt()));

    const QJsonArray models = metrics.value(QStringLiteral("models")).toArray();
    if (!models.isEmpty()) {
        QStringList names;
        for (const QJsonValue &m : models) {
            names << m.toObject().value(QStringLiteral("id")).toString();
        }
        m_ui.modelList->setText(names.join(QStringLiteral(", ")));
    }
}

void MainWindow::refreshModels() {
    m_backend->call(QStringLiteral("models.info"), {}, [this](bool ok, const QJsonValue &data, const QString &error) {
        if (!ok) {
            m_ui.modelStatus->setText(error);
            return;
        }
        QStringList lines;
        for (const QJsonValue &m : data.toArray()) {
            const QJsonObject o = m.toObject();
            lines << QStringLiteral("%1  -  %2").arg(o.value(QStringLiteral("id")).toString(), o.value(QStringLiteral("description")).toString());
        }
        m_ui.modelList->setText(lines.isEmpty() ? tr("No recognizers configured") : lines.join(QStringLiteral("\n")));
        m_ui.modelStatus->setText(tr("Recognizers load the first time a recording asks for one, so starting the application stays fast."));
    });
}

void MainWindow::refreshNetwork() {
    m_backend->call(QStringLiteral("network.info"), {}, [this](bool ok, const QJsonValue &data, const QString &) {
        if (ok) {
            applyNetworkInfo(data.toObject());
        }
    });
}

void MainWindow::sampleFrontend() {
    m_ui.frontendMemory->setText(bytes(frontendMemoryBytes()));
    m_ui.frontendCpu->setText(percent(frontendCpuPercent()));
}

// ------------------------------------------------------------------- settings

void MainWindow::setSetting(const QString &path, const QJsonValue &value) {
    // The action is the dispatcher's name, not the setting's path: sending the path made the backend answer
    // "unknown action" for every control in the interface, so nothing changed and the line edit kept the
    // value the user typed while the saved settings kept the old one.
    m_backend->call(QStringLiteral("settings.set"),
                    QJsonObject { { QStringLiteral("path"), path }, { QStringLiteral("value"), value } },
                    [this, path](bool ok, const QJsonValue &data, const QString &error) {
                        if (ok && data.toObject().contains(QStringLiteral("settings"))) {
                            pushSettings(data.toObject().value(QStringLiteral("settings")).toObject());
                        } else if (!ok) {
                            statusBar()->showMessage(error, 6000);
                        }
                    });
}

void MainWindow::pushSettings(const QJsonObject &settings) {
    m_applyingSettings = true;
    auto &ui = m_ui;
    const QJsonObject d = settings.value(QStringLiteral("dictation")).toObject();
    const QJsonObject s = settings.value(QStringLiteral("server")).toObject();
    const QJsonObject a = settings.value(QStringLiteral("app")).toObject();
    const QJsonObject v = d.value(QStringLiteral("vad")).toObject();

    auto setCombo = [](QComboBox *box, const QString &value) {
        const int index = box->findData(value);
        if (index >= 0) {
            box->setCurrentIndex(index);
        } else if (!value.isEmpty()) {
            box->setItemData(box->count(), value);
            box->setCurrentIndex(box->count() - 1);
        }
    };
    auto setText = [](QLineEdit *box, const QString &value) {
        if (box->text() != value) {
            box->setText(value);
        }
    };
    auto setCheck = [](QCheckBox *box, bool value) {
        if (box->isChecked() != value) {
            box->setChecked(value);
        }
    };
    auto setSpin = [](QSpinBox *box, double value) {
        const int target = int(value);
        if (box->value() != target) {
            box->setValue(target);
        }
    };

    setCombo(ui.language, d.value(QStringLiteral("language")).toString());
    setCombo(ui.settingsLanguage, d.value(QStringLiteral("language")).toString());
    setCombo(ui.mode, d.value(QStringLiteral("mode")).toString());
    setCombo(ui.settingsMode, d.value(QStringLiteral("mode")).toString());
    setCombo(ui.insertMode, d.value(QStringLiteral("insert_mode")).toString());
    setCombo(ui.settingsInsertMode, d.value(QStringLiteral("insert_mode")).toString());
    setCombo(ui.host, s.value(QStringLiteral("host")).toString());
    setCombo(ui.themeChoice, a.value(QStringLiteral("theme")).toString());
    setCombo(ui.overlayPosition, a.value(QStringLiteral("overlay_position")).toString());
    setText(ui.hotkey, d.value(QStringLiteral("hotkey")).toString());
    setText(ui.settingsHotkey, d.value(QStringLiteral("hotkey")).toString());
    setText(ui.apiKey, s.value(QStringLiteral("api_key")).toString());
    setText(ui.modelsDir, s.value(QStringLiteral("models_dir")).toString());
    setText(ui.cacheDir, s.value(QStringLiteral("cache_dir")).toString());
    setText(ui.autoLanguages, s.value(QStringLiteral("auto_languages")).toString());
    setCheck(ui.punctuation, d.value(QStringLiteral("auto_punctuation")).toBool());
    setCheck(ui.settingsPunctuation, d.value(QStringLiteral("auto_punctuation")).toBool());
    setCheck(ui.historyEnabled, d.value(QStringLiteral("history")).toBool());
    setCheck(ui.settingsHistory, d.value(QStringLiteral("history")).toBool());
    setCheck(ui.lanAccess, s.value(QStringLiteral("lan")).toBool());
    setCheck(ui.startWithWindows, a.value(QStringLiteral("start_with_windows")).toBool());
    setCheck(ui.serverAutostart, s.value(QStringLiteral("autostart")).toBool());
    setCheck(ui.minimizeToTray, a.value(QStringLiteral("minimize_to_tray")).toBool());
    setSpin(ui.port, s.value(QStringLiteral("port")).toDouble());
    setSpin(ui.partialInterval, d.value(QStringLiteral("partial_interval_ms")).toDouble());
    setSpin(ui.vadThreshold, v.value(QStringLiteral("threshold")).toDouble() * 100.0);
    setSpin(ui.vadSilence, v.value(QStringLiteral("silence_ms")).toDouble());
    setSpin(ui.vadMinSpeech, v.value(QStringLiteral("min_speech_ms")).toDouble());
    setSpin(ui.vadMaxSeconds, v.value(QStringLiteral("max_seconds")).toDouble());
    setSpin(ui.threads, s.value(QStringLiteral("threads")).toDouble());
    setSpin(ui.beam, s.value(QStringLiteral("beam")).toDouble());
    setSpin(ui.maxConcurrency, s.value(QStringLiteral("max_concurrency")).toDouble());
    setSpin(ui.maxRequestBytes, s.value(QStringLiteral("max_request_bytes")).toDouble() / (1024.0 * 1024.0));
    setSpin(ui.overlayMargin, a.value(QStringLiteral("overlay_margin")).toDouble());

    const QString themeName = a.value(QStringLiteral("theme")).toString();
    const theme::Kind kind = theme::kindFromString(themeName);
    if (kind != m_kind) {
        applyTheme(kind);
    }
    m_indicator->setPlacement(a.value(QStringLiteral("overlay_position")).toString(), int(a.value(QStringLiteral("overlay_margin")).toDouble()));
    ui.history->setVisible(d.value(QStringLiteral("history")).toBool());

    m_applyingSettings = false;
}

void MainWindow::applyTheme(theme::Kind kind) {
    m_kind = kind;
    const QString sheet = theme::styleSheet(kind);
    if (const QString path = qEnvironmentVariable("TINYASR_DESKTOP_DEBUG"); !path.isEmpty()) {
        QFile file(path);
        if (file.open(QIODevice::Append | QIODevice::Text)) {
            const QRect available = qApp->primaryScreen() ? qApp->primaryScreen()->availableGeometry() : QRect();
            file.write(QStringLiteral("theme applied, %1 bytes, dpr %2, available %3x%4 at %5,%6, window %7x%8, scale %9\n")
                           .arg(sheet.size())
                           .arg(qApp->primaryScreen() ? qApp->primaryScreen()->devicePixelRatio() : 0.0)
                           .arg(available.width()).arg(available.height()).arg(available.x()).arg(available.y())
                           .arg(width()).arg(height()).arg(devicePixelRatioF())
                           .toUtf8());
            file.write(sheet.toUtf8());
        }
    }
    qApp->setStyleSheet(sheet);
    m_ui.waveform->setPaletteKind(kind);
    m_indicator->setPaletteKind(kind);
    for (QToolButton *b : m_nav) {
        b->setIcon(icons::nav(b->property("iconName").toString(), kind));
    }
    refreshIcons();
}

// ----------------------------------------------------------------------- tray

void MainWindow::refreshIcons() {
    if (!m_tray) {
        return;
    }
    icons::State state = icons::State::Ready;
    QString tooltip = tr("VoxType - ready");
    if (m_errorState) {
        state = icons::State::Error;
        tooltip = tr("VoxType - needs attention");
    } else if (m_recording) {
        state = icons::State::Recording;
        tooltip = tr("VoxType - recording");
    } else if (m_processing) {
        state = icons::State::Processing;
        tooltip = tr("VoxType - processing");
    } else if (m_serverRunning) {
        state = icons::State::Server;
        tooltip = tr("VoxType - API server running");
    }
    m_tray->setIcon(icons::tray(state, m_kind));
    m_tray->setToolTip(tooltip);
    setWindowIcon(icons::app(m_kind));
}

void MainWindow::refreshRecordingUi() {
    m_ui.recordButton->setText(m_recording ? tr("Stop dictation") : tr("Start dictation"));
    m_ui.recordButton->setObjectName(m_recording ? QStringLiteral("Danger") : QStringLiteral("Primary"));
    m_ui.recordButton->style()->unpolish(m_ui.recordButton);
    m_ui.recordButton->style()->polish(m_ui.recordButton);

    m_ui.waveform->setActive(m_recording);
    m_trayDictation->setText(m_recording ? tr("Stop dictation") : tr("Start dictation"));
    m_trayServerStart->setVisible(!m_serverRunning);
    m_trayServerStop->setVisible(m_serverRunning);

    if (m_recording && !m_durationTimer->isActive()) {
        m_startedMs = QDateTime::currentMSecsSinceEpoch();
        m_durationTimer->start();
    } else if (!m_recording && m_durationTimer->isActive()) {
        m_durationTimer->stop();
    }

    if (m_statusPill) {
        const QString text = m_recording ? tr("Recording") : (m_serverRunning ? tr("Server running") : tr("Ready"));
        m_statusPill->setText(text);
        m_statusPill->setObjectName(m_recording ? QStringLiteral("PillRecording") : (m_serverRunning ? QStringLiteral("PillBusy") : QStringLiteral("PillIdle")));
        m_statusPill->style()->unpolish(m_statusPill);
        m_statusPill->style()->polish(m_statusPill);
    }
    if (m_recording && m_indicator->state() != Indicator::State::Recording) {
        m_indicator->showRecording();
    }
}

void MainWindow::recordHistory(const QString &text) {
    if (!m_ui.history->isVisible()) {
        return;
    }
    m_ui.history->insertItem(0, QStringLiteral("%1  %2").arg(QTime::currentTime().toString(QStringLiteral("HH:mm")), text.left(160)));
    while (m_ui.history->count() > 50) {
        delete m_ui.history->takeItem(m_ui.history->count() - 1);
    }
}

void MainWindow::fillMicrophones(const QJsonArray &list) {
    // Two combos show the same choice, so both are refilled together and never from a stale list.
    QComboBox *targets[] = { m_ui.microphone, m_ui.settingsMicrophone };
    for (QComboBox *box : targets) {
        const QString previous = box->currentData().toString();
        box->blockSignals(true);
        box->clear();
        box->addItem(tr("System default"), QString());
        for (const QJsonValue &item : list) {
            const QJsonObject o = item.toObject();
            box->addItem(o.value(QStringLiteral("name")).toString(), QString::number(o.value(QStringLiteral("index")).toInt()));
        }
        const int index = box->findData(previous);
        box->setCurrentIndex(index >= 0 ? index : 0);
        box->blockSignals(false);
    }
}

void MainWindow::copyText(const QString &text, const QString &what) {
    if (text.isEmpty()) {
        statusBar()->showMessage(tr("%1 is empty").arg(what), 4000);
        return;
    }
    // The backend owns the clipboard so it can restore what was there; asking Qt would race it.
    m_backend->call(QStringLiteral("text.copy"), QJsonObject { { QStringLiteral("text"), text } }, [this, what](bool ok, const QJsonValue &, const QString &error) {
        statusBar()->showMessage(ok ? tr("%1 copied").arg(what) : error, 4000);
    });
}

void MainWindow::showFatal(const QString &message) {
    QMessageBox box(this);
    box.setIcon(QMessageBox::Critical);
    box.setWindowTitle(tr("VoxType"));
    box.setText(tr("The backend could not be started."));
    box.setInformativeText(message);
    box.exec();
}

// ------------------------------------------------------------------- window

void MainWindow::raiseAndFocus() {
    if (isMinimized() || !isVisible()) {
        showNormal();
    }
    setWindowState(windowState() & ~Qt::WindowMinimized);
    setVisible(true);
    raise();
    activateWindow();
    m_errorState = false;
    refreshIcons();
}

void MainWindow::closeEvent(QCloseEvent *event) {
    const bool keep = m_ui.minimizeToTray && m_ui.minimizeToTray->isChecked() && !m_quitting;
    if (keep) {
        event->ignore();
        hide();
        m_indicator->hideNow();
        return;
    }
    event->accept();
    m_indicator->hideNow();
    m_backend->post({ { QStringLiteral("action"), QStringLiteral("shutdown") } });
    if (m_tray) {
        m_tray->hide();
    }
    qApp->quit();
}