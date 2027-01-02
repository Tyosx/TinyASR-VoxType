#include "uipages.h"

#include "text.h"

#include <QFrame>
#include <QScrollArea>
#include <QGridLayout>
#include <QGroupBox>
#include <QHBoxLayout>
#include <QLabel>
#include <QListWidget>
#include <QPushButton>
#include <QSpinBox>
#include <QVBoxLayout>

namespace pages {
namespace {

/// A bordered panel. Everything on a page lives inside one of these, which is what makes the window read
/// as a set of sections rather than a field full of controls.
QFrame *card(QWidget *parent = nullptr) {
    auto *frame = new QFrame(parent);
    frame->setObjectName(QStringLiteral("Card"));
    frame->setFrameShape(QFrame::NoFrame);
    return frame;
}

QLabel *heading(const QString &view, QWidget *parent = nullptr) {
    auto *label = new QLabel(view, parent);
    label->setObjectName(QStringLiteral("CardTitle"));
    return label;
}

QLabel *hint(const QString &view, QWidget *parent = nullptr) {
    auto *label = new QLabel(view, parent);
    label->setObjectName(QStringLiteral("CardHint"));
    label->setWordWrap(true);
    return label;
}

QLabel *caption(const QString &view, QWidget *parent = nullptr) {
    auto *label = new QLabel(view, parent);
    label->setObjectName(QStringLiteral("Label"));
    return label;
}

QLabel *value(const QString &view = QString(), QWidget *parent = nullptr) {
    auto *label = new QLabel(view, parent);
    label->setObjectName(QStringLiteral("Value"));
    label->setTextInteractionFlags(Qt::TextSelectableByMouse);
    return label;
}

QLabel *metric(const QString &view, QWidget *parent = nullptr) {
    auto *label = new QLabel(view, parent);
    label->setObjectName(QStringLiteral("Value"));
    label->setMinimumWidth(96);
    return label;
}

QPushButton *button(const QString &view, QWidget *parent = nullptr, const char *style = nullptr) {
    auto *b = new QPushButton(view, parent);
    if (style) {
        b->setObjectName(QLatin1String(style));
    }
    b->setCursor(Qt::PointingHandCursor);
    return b;
}

QComboBox *combo(QWidget *parent = nullptr) {
    auto *c = new QComboBox(parent);
    c->setSizePolicy(QSizePolicy::Expanding, QSizePolicy::Fixed);
    // A microphone can be named for twenty words. Sizing to that would make the whole page wider than a
    // window on a phone-sized screen, so the box keeps a modest minimum and the text is elided instead.
    c->setSizeAdjustPolicy(QComboBox::AdjustToMinimumContentsLengthWithIcon);
    c->setMinimumContentsLength(10);
    c->setSizePolicy(QSizePolicy::Ignored, QSizePolicy::Fixed);
    return c;
}

QLineEdit *line(QWidget *parent = nullptr) {
    auto *c = new QLineEdit(parent);
    c->setSizePolicy(QSizePolicy::Ignored, QSizePolicy::Fixed);
    return c;
}

QSpinBox *spin(int min, int max, int step, const QString &suffix, QWidget *parent = nullptr) {
    auto *s = new QSpinBox(parent);
    s->setRange(min, max);
    s->setSingleStep(step);
    if (!suffix.isEmpty()) {
        s->setSuffix(suffix);
    }
    s->setButtonSymbols(QAbstractSpinBox::NoButtons);
    return s;
}

/// A labelled control on one line of a grid. `row` is advanced past the line that was written.
void addRow(QGridLayout *grid, int &row, const QString &label, QWidget *control, const QString &note = QString()) {
    grid->addWidget(caption(label), row, 0);
    grid->addWidget(control, row, 1);
    if (!note.isEmpty()) {
        auto *n = hint(note);
        n->setMaximumWidth(220);
        grid->addWidget(n, row, 2);
    }
    ++row;
}

} // namespace

QWidget *scrollable(QWidget *page) {
    auto *area = new QScrollArea(page->parentWidget());
    area->setWidgetResizable(true);
    area->setFrameShape(QFrame::NoFrame);
    // Both ways: a page taller than the window scrolls vertically, and one that cannot fit across scrolls
    // across rather than losing its right-hand column.
    area->setHorizontalScrollBarPolicy(Qt::ScrollBarAsNeeded);
    area->setWidget(page);
    return area;
}

QWidget *dictation(Ui &ui, QWidget *parent) {
    auto *page = new QWidget(parent);
    auto *outer = new QVBoxLayout(page);
    outer->setContentsMargins(20, 18, 20, 18);
    outer->setSpacing(14);

    // --- the recording control
    auto *control = card(page);
    auto *controlLayout = new QVBoxLayout(control);
    controlLayout->setContentsMargins(16, 14, 16, 14);
    controlLayout->setSpacing(10);

    auto *top = new QHBoxLayout;
    top->setSpacing(12);
    ui.recordButton = button(QObject::tr("Start dictation"), control, "Primary");
    ui.recordButton->setMinimumHeight(38);
    ui.recordButton->setMinimumWidth(150);
    ui.dictationState = new QLabel(QObject::tr("Idle"), control);
    ui.dictationState->setObjectName(QStringLiteral("PillIdle"));
    ui.dictationTimer = new QLabel(QStringLiteral("0:00"), control);
    ui.dictationTimer->setObjectName(QStringLiteral("Value"));
    ui.dictationLanguage = new QLabel(QString(), control);
    ui.dictationLanguage->setObjectName(QStringLiteral("CardHint"));
    top->addWidget(ui.recordButton);
    top->addWidget(ui.dictationState);
    top->addStretch(1);
    top->addWidget(ui.dictationLanguage);
    top->addWidget(ui.dictationTimer);
    controlLayout->addLayout(top);

    ui.waveform = new Waveform(control);
    ui.waveform->setFixedHeight(64);
    controlLayout->addWidget(ui.waveform);

    // --- what came out
    auto *text = card(page);
    auto *textLayout = new QVBoxLayout(text);
    textLayout->setContentsMargins(16, 14, 16, 14);
    textLayout->setSpacing(8);
    auto *textHead = new QHBoxLayout;
    textHead->addWidget(heading(QObject::tr("Transcription"), text));
    textHead->addStretch(1);
    ui.copyButton = button(QObject::tr("Copy"), text, "Ghost");
    ui.clearButton = button(QObject::tr("Clear"), text, "Ghost");
    textHead->addWidget(ui.copyButton);
    textHead->addWidget(ui.clearButton);
    textLayout->addLayout(textHead);

    ui.committed = new QTextEdit(text);
    ui.committed->setReadOnly(true);
    ui.committed->setPlaceholderText(QObject::tr("Finished text appears here."));
    ui.committed->setMinimumHeight(96);
    ui.committed->setMaximumHeight(190);
    textLayout->addWidget(ui.committed);

    ui.provisional = new QLabel(text);
    ui.provisional->setObjectName(QStringLiteral("CardHint"));
    ui.provisional->setWordWrap(true);
    ui.provisional->setTextInteractionFlags(Qt::TextSelectableByMouse);
    ui.provisional->hide();
    textLayout->addWidget(ui.provisional);

    ui.lastRun = hint(QString(), text);
    textLayout->addWidget(ui.lastRun);

    ui.history = new QListWidget(text);
    ui.history->setMaximumHeight(150);
    ui.history->hide();
    textLayout->addWidget(ui.history);

    // --- how it records
    auto *options = card(page);
    auto *grid = new QGridLayout(options);
    grid->setContentsMargins(16, 14, 16, 14);
    grid->setHorizontalSpacing(12);
    grid->setVerticalSpacing(9);
    grid->setColumnStretch(1, 1);

    int row = 0;
    grid->addWidget(heading(QObject::tr("Recording"), options), row, 0, 1, 3);
    ++row;
    ui.microphone = combo(options);
    addRow(grid, row, QObject::tr("Microphone"), ui.microphone);
    ui.language = combo(options);
    addRow(grid, row, QObject::tr("Language"), ui.language, QObject::tr("Auto picks one from the speech itself"));
    ui.mode = combo(options);
    ui.mode->addItem(QObject::tr("Toggle - press the shortcut again to stop"), QLatin1String("toggle"));
    ui.mode->addItem(QObject::tr("Push to talk - hold the shortcut"), QLatin1String("ptt"));
    addRow(grid, row, QObject::tr("Mode"), ui.mode);
    ui.hotkey = line(options);
    ui.hotkey->setPlaceholderText(QStringLiteral("Press the new shortcut"));
    addRow(grid, row, QObject::tr("Shortcut"), ui.hotkey,
           QObject::tr("Press the keys you want. Ctrl+Alt+Space by default; Escape leaves it unchanged."));
    ui.insertMode = combo(options);
    ui.insertMode->addItem(QObject::tr("Type as you speak"), QLatin1String("live"));
    ui.insertMode->addItem(QObject::tr("Type when the recording stops"), QLatin1String("type"));
    ui.insertMode->addItem(QObject::tr("Paste with the clipboard"), QLatin1String("clipboard"));
    ui.insertMode->addItem(QObject::tr("Show it here only"), QLatin1String("preview"));
    addRow(grid, row, QObject::tr("Output"), ui.insertMode);
    ui.punctuation = new QCheckBox(QObject::tr("Add punctuation automatically"), options);
    addRow(grid, row, QString(), ui.punctuation);
    ui.historyEnabled = new QCheckBox(QObject::tr("Keep a list of recent transcriptions on this machine"), options);
    addRow(grid, row, QString(), ui.historyEnabled);
    grid->setRowStretch(row, 1);
    outer->addWidget(control);
    outer->addWidget(text);
    outer->addWidget(options);
    outer->addStretch(1);
    return page;
}

QWidget *server(Ui &ui, QWidget *parent) {
    auto *page = new QWidget(parent);
    auto *outer = new QVBoxLayout(page);
    outer->setContentsMargins(20, 18, 20, 18);
    outer->setSpacing(14);

    auto *control = card(page);
    auto *layout = new QVBoxLayout(control);
    layout->setContentsMargins(16, 14, 16, 14);
    layout->setSpacing(10);

    auto *head = new QHBoxLayout;
    head->addWidget(heading(QObject::tr("HTTP transcription server"), control));
    head->addStretch(1);
    ui.serverState = new QLabel(QObject::tr("Stopped"), control);
    ui.serverState->setObjectName(QStringLiteral("PillIdle"));
    head->addWidget(ui.serverState);
    layout->addLayout(head);

    auto *buttons = new QHBoxLayout;
    buttons->setSpacing(8);
    ui.serverStart = button(QObject::tr("Start"), control);
    ui.serverStop = button(QObject::tr("Stop"), control);
    ui.serverRestart = button(QObject::tr("Restart"), control);
    ui.healthCheck = button(QObject::tr("Check health"), control, "Ghost");
    buttons->addWidget(ui.serverStart);
    buttons->addWidget(ui.serverStop);
    buttons->addWidget(ui.serverRestart);
    buttons->addStretch(1);
    buttons->addWidget(ui.healthCheck);
    layout->addLayout(buttons);

    auto *grid = new QGridLayout;
    grid->setHorizontalSpacing(12);
    grid->setVerticalSpacing(9);
    grid->setColumnStretch(1, 1);
    int row = 0;
    ui.localUrl = line(control);
    ui.localUrl->setReadOnly(true);
    ui.copyLocal = button(QObject::tr("Copy"), control, "Link");
    auto *localRow = new QHBoxLayout;
    localRow->setSpacing(6);
    localRow->addWidget(ui.localUrl, 1);
    localRow->addWidget(ui.copyLocal);
    auto *localName = caption(QObject::tr("Local address"), control);
    grid->addWidget(localName, row, 0);
    grid->addLayout(localRow, row, 1);
    ++row;

    ui.lanUrl = line(control);
    ui.lanUrl->setReadOnly(true);
    ui.copyLan = button(QObject::tr("Copy"), control, "Link");
    auto *lanRow = new QHBoxLayout;
    lanRow->setSpacing(6);
    lanRow->addWidget(ui.lanUrl, 1);
    lanRow->addWidget(ui.copyLan);
    grid->addWidget(caption(QObject::tr("LAN address"), control), row, 0);
    grid->addLayout(lanRow, row, 1);
    ++row;

    ui.endpoint = value(QStringLiteral("/v1/audio/transcriptions"), control);
    ui.copyEndpoint = button(QObject::tr("Copy"), control, "Link");
    auto *endpointRow = new QHBoxLayout;
    endpointRow->setSpacing(6);
    endpointRow->addWidget(ui.endpoint, 1);
    endpointRow->addWidget(ui.copyEndpoint);
    grid->addWidget(caption(QObject::tr("Endpoint"), control), row, 0);
    grid->addLayout(endpointRow, row, 1);
    ++row;

    ui.port = spin(1, 65535, 1, QString(), control);
    ui.host = combo(control);
    ui.host->addItem(QStringLiteral("0.0.0.0"), QLatin1String("0.0.0.0"));
    ui.host->addItem(QStringLiteral("127.0.0.1"), QLatin1String("127.0.0.1"));
    grid->addWidget(caption(QObject::tr("Port"), control), row, 0);
    grid->addWidget(ui.port, row, 1);
    ++row;
    grid->addWidget(caption(QObject::tr("Bind address"), control), row, 0);
    grid->addWidget(ui.host, row, 1);
    ++row;

    ui.lanAccess = new QCheckBox(QObject::tr("Accept connections from the local network"), control);
    grid->addWidget(ui.lanAccess, row, 0, 1, 2);
    ++row;
    ui.apiKey = line(control);
    ui.apiKey->setEchoMode(QLineEdit::Password);
    ui.apiKey->setPlaceholderText(QObject::tr("optional"));
    grid->addWidget(caption(QObject::tr("API key"), control), row, 0);
    grid->addWidget(ui.apiKey, row, 1);
    ++row;

    grid->setRowStretch(row, 1);
    layout->addLayout(grid);
    outer->addWidget(control);

    auto *status = card(page);
    auto *statusLayout = new QVBoxLayout(status);
    statusLayout->setContentsMargins(16, 14, 16, 14);
    statusLayout->setSpacing(8);
    statusLayout->addWidget(heading(QObject::tr("Activity"), status));
    auto *stats = new QGridLayout;
    stats->setHorizontalSpacing(18);
    stats->setVerticalSpacing(6);
    stats->addWidget(caption(QObject::tr("Health")), 0, 0);
    ui.serverHealth = value(QStringLiteral("-"), status);
    stats->addWidget(ui.serverHealth, 0, 1);
    stats->addWidget(caption(QObject::tr("Active requests")), 1, 0);
    ui.serverActive = value(QStringLiteral("0"), status);
    stats->addWidget(ui.serverActive, 1, 1);
    stats->addWidget(caption(QObject::tr("Requests served")), 2, 0);
    ui.serverRequests = value(QStringLiteral("0"), status);
    stats->addWidget(ui.serverRequests, 2, 1);
    stats->setColumnStretch(2, 1);
    statusLayout->addLayout(stats);

    statusLayout->addWidget(caption(QObject::tr("Recent errors"), status));
    ui.serverErrors = new QListWidget(status);
    ui.serverErrors->setMaximumHeight(110);
    statusLayout->addWidget(ui.serverErrors);
    outer->addWidget(status);

    auto *network = card(page);
    auto *networkLayout = new QVBoxLayout(network);
    networkLayout->setContentsMargins(16, 14, 16, 14);
    networkLayout->setSpacing(8);
    networkLayout->addWidget(heading(QObject::tr("Network and firewall"), network));
    ui.firewallState = hint(QString(), network);
    networkLayout->addWidget(ui.firewallState);
    ui.securityNotes = hint(QString(), network);
    networkLayout->addWidget(ui.securityNotes);
    outer->addWidget(network);
    outer->addStretch(1);
    return page;
}

QWidget *performance(Ui &ui, QWidget *parent) {
    auto *page = new QWidget(parent);
    auto *outer = new QVBoxLayout(page);
    outer->setContentsMargins(20, 18, 20, 18);
    outer->setSpacing(14);

    auto *memory = card(page);
    auto *grid = new QGridLayout(memory);
    grid->setContentsMargins(16, 14, 16, 14);
    grid->setHorizontalSpacing(18);
    grid->setVerticalSpacing(8);
    grid->addWidget(heading(QObject::tr("Memory"), memory), 0, 0, 1, 2);
    grid->addWidget(caption(QObject::tr("Interface"), memory), 1, 0);
    ui.frontendMemory = metric(QStringLiteral("-"), memory);
    grid->addWidget(ui.frontendMemory, 1, 1);
    grid->addWidget(caption(QObject::tr("Backend"), memory), 2, 0);
    ui.backendMemory = metric(QStringLiteral("-"), memory);
    grid->addWidget(ui.backendMemory, 2, 1);
    grid->addWidget(caption(QObject::tr("HTTP server"), memory), 3, 0);
    ui.serverMemory = metric(QStringLiteral("-"), memory);
    grid->addWidget(ui.serverMemory, 3, 1);
    grid->addWidget(caption(QObject::tr("Backend + server"), memory), 4, 0);
    ui.combinedMemory = metric(QStringLiteral("-"), memory);
    grid->addWidget(ui.combinedMemory, 4, 1);
    grid->setColumnStretch(2, 1);
    outer->addWidget(memory);

    auto *cpu = card(page);
    auto *cpuGrid = new QGridLayout(cpu);
    cpuGrid->setContentsMargins(16, 14, 16, 14);
    cpuGrid->setHorizontalSpacing(18);
    cpuGrid->setVerticalSpacing(8);
    cpuGrid->addWidget(heading(QObject::tr("Processor"), cpu), 0, 0, 1, 2);
    cpuGrid->addWidget(caption(QObject::tr("Backend"), cpu), 1, 0);
    ui.backendCpu = metric(QStringLiteral("-"), cpu);
    cpuGrid->addWidget(ui.backendCpu, 1, 1);
    cpuGrid->addWidget(caption(QObject::tr("HTTP server"), cpu), 2, 0);
    ui.serverCpu = metric(QStringLiteral("-"), cpu);
    cpuGrid->addWidget(ui.serverCpu, 2, 1);
    cpuGrid->addWidget(caption(QObject::tr("Inference threads"), cpu), 3, 0);
    ui.threadCount = metric(QStringLiteral("-"), cpu);
    cpuGrid->addWidget(ui.threadCount, 3, 1);
    cpuGrid->addWidget(caption(QObject::tr("Interface"), cpu), 4, 0);
    ui.frontendCpu = metric(QStringLiteral("-"), cpu);
    cpuGrid->addWidget(ui.frontendCpu, 4, 1);
    cpuGrid->setColumnStretch(2, 1);
    outer->addWidget(cpu);

    auto *models = card(page);
    auto *modelLayout = new QVBoxLayout(models);
    modelLayout->setContentsMargins(16, 14, 16, 14);
    modelLayout->setSpacing(8);
    modelLayout->addWidget(heading(QObject::tr("Models"), models));
    ui.modelList = hint(QObject::tr("Not loaded yet"), models);
    modelLayout->addWidget(ui.modelList);
    ui.modelStatus = hint(QString(), models);
    modelLayout->addWidget(ui.modelStatus);
    outer->addWidget(models);

    auto *speed = card(page);
    auto *speedGrid = new QGridLayout(speed);
    speedGrid->setContentsMargins(16, 14, 16, 14);
    speedGrid->setHorizontalSpacing(18);
    speedGrid->setVerticalSpacing(8);
    speedGrid->addWidget(heading(QObject::tr("Last transcription"), speed), 0, 0, 1, 2);
    speedGrid->addWidget(caption(QObject::tr("Recognition took"), speed), 1, 0);
    ui.latency = metric(QStringLiteral("-"), speed);
    speedGrid->addWidget(ui.latency, 1, 1);
    speedGrid->addWidget(caption(QObject::tr("Real-time factor"), speed), 2, 0);
    ui.realTimeFactor = metric(QStringLiteral("-"), speed);
    speedGrid->addWidget(ui.realTimeFactor, 2, 1);
    speedGrid->addWidget(caption(QObject::tr("Backend"), speed), 3, 0);
    ui.backendInfo = metric(QStringLiteral("-"), speed);
    speedGrid->addWidget(ui.backendInfo, 3, 1);
    speedGrid->setColumnStretch(2, 1);
    outer->addWidget(speed);
    outer->addStretch(1);
    return page;
}

QWidget *settings(Ui &ui, QWidget *parent) {
    auto *page = new QWidget(parent);
    auto *outer = new QVBoxLayout(page);
    outer->setContentsMargins(20, 18, 20, 18);
    outer->setSpacing(14);

    auto build = [parent](const QString &title) {
        auto *frame = card(parent);
        auto *layout = new QVBoxLayout(frame);
        layout->setContentsMargins(16, 14, 16, 14);
        layout->setSpacing(9);
        layout->addWidget(heading(title, frame));
        auto *grid = new QGridLayout;
        grid->setHorizontalSpacing(12);
        grid->setVerticalSpacing(9);
        grid->setColumnStretch(1, 1);
        layout->addLayout(grid);
        return qMakePair(frame, grid);
    };

    auto *app = card(page);
    {
        auto *layout = new QVBoxLayout(app);
        layout->setContentsMargins(16, 14, 16, 14);
        layout->setSpacing(9);
        layout->addWidget(heading(QObject::tr("Application"), app));
        auto *grid = new QGridLayout;
        grid->setHorizontalSpacing(12);
        grid->setVerticalSpacing(9);
        grid->setColumnStretch(1, 1);
        int row = 0;
        ui.startWithWindows = new QCheckBox(QObject::tr("Start with Windows"), app);
        grid->addWidget(ui.startWithWindows, row++, 0, 1, 2);
        ui.serverAutostart = new QCheckBox(QObject::tr("Start the HTTP server with the application"), app);
        grid->addWidget(ui.serverAutostart, row++, 0, 1, 2);
        ui.minimizeToTray = new QCheckBox(QObject::tr("Close the window to the tray instead of quitting"), app);
        grid->addWidget(ui.minimizeToTray, row++, 0, 1, 2);
        ui.themeChoice = combo(app);
        ui.themeChoice->addItem(QObject::tr("Dark"), QLatin1String("dark"));
        ui.themeChoice->addItem(QObject::tr("Light"), QLatin1String("light"));
        addRow(grid, row, QObject::tr("Theme"), ui.themeChoice);
        ui.overlayPosition = combo(app);
        for (const QString &p : { QStringLiteral("top-left"), QStringLiteral("top-center"), QStringLiteral("top-right"),
                                  QStringLiteral("bottom-left"), QStringLiteral("bottom-center"), QStringLiteral("bottom-right") }) {
            ui.overlayPosition->addItem(p, p);
        }
        // The setting keys stay `overlay_*`: they were written before the caption became an indicator, and
        // renaming them would silently reset the position anyone had chosen.
        addRow(grid, row, QObject::tr("Indicator position"), ui.overlayPosition);
        ui.overlayMargin = spin(0, 400, 4, QStringLiteral(" px"), app);
        addRow(grid, row, QObject::tr("Indicator margin"), ui.overlayMargin);
        grid->setRowStretch(row, 1);
        layout->addLayout(grid);
    }
    outer->addWidget(app);

    auto [dictationCard, dictationGrid] = build(QObject::tr("Dictation"));
    {
        int row = 0;
        ui.settingsMicrophone = combo(dictationCard);
        addRow(dictationGrid, row, QObject::tr("Microphone"), ui.settingsMicrophone);
        ui.settingsLanguage = combo(dictationCard);
        ui.settingsLanguage->addItem(QObject::tr("Automatic"), QLatin1String("auto"));
        ui.settingsLanguage->addItem(QStringLiteral("ar"), QLatin1String("ar"));
        ui.settingsLanguage->addItem(QStringLiteral("en"), QLatin1String("en"));
        addRow(dictationGrid, row, QObject::tr("Language"), ui.settingsLanguage);
        ui.settingsMode = combo(dictationCard);
        ui.settingsMode->addItem(QObject::tr("Toggle"), QLatin1String("toggle"));
        ui.settingsMode->addItem(QObject::tr("Push to talk"), QLatin1String("ptt"));
        addRow(dictationGrid, row, QObject::tr("Recording mode"), ui.settingsMode);
        ui.settingsHotkey = line(dictationCard);
        ui.settingsHotkey->setPlaceholderText(QStringLiteral("Press the new shortcut"));
        addRow(dictationGrid, row, QObject::tr("Shortcut"), ui.settingsHotkey,
               QObject::tr("Press the keys you want. Escape leaves it unchanged."));
        ui.settingsInsertMode = combo(dictationCard);
        ui.settingsInsertMode->addItem(QObject::tr("Type as you speak"), QLatin1String("live"));
        ui.settingsInsertMode->addItem(QObject::tr("Type when the recording stops"), QLatin1String("type"));
        ui.settingsInsertMode->addItem(QObject::tr("Paste with the clipboard"), QLatin1String("clipboard"));
        ui.settingsInsertMode->addItem(QObject::tr("Show it here only"), QLatin1String("preview"));
        addRow(dictationGrid, row, QObject::tr("Output"), ui.settingsInsertMode);
        ui.settingsPunctuation = new QCheckBox(QObject::tr("Add punctuation automatically"), dictationCard);
        addRow(dictationGrid, row, QString(), ui.settingsPunctuation);
        ui.partialInterval = spin(300, 10000, 100, QStringLiteral(" ms"), dictationCard);
        addRow(dictationGrid, row, QObject::tr("Live update interval"), ui.partialInterval);
        ui.settingsHistory = new QCheckBox(QObject::tr("Keep recent transcriptions"), dictationCard);
        addRow(dictationGrid, row, QString(), ui.settingsHistory);
        dictationGrid->setRowStretch(row, 1);
    }
    outer->addWidget(dictationCard);

    auto [vadCard, vadGrid] = build(QObject::tr("Voice activity"));
    {
        int row = 0;
        ui.vadThreshold = spin(5, 99, 1, QStringLiteral(" %"), vadCard);
        addRow(vadGrid, row, QObject::tr("Sensitivity"), ui.vadThreshold, QObject::tr("Higher waits for louder speech"));
        ui.vadSilence = spin(100, 5000, 50, QStringLiteral(" ms"), vadCard);
        addRow(vadGrid, row, QObject::tr("End of speech after"), ui.vadSilence);
        ui.vadMinSpeech = spin(0, 3000, 50, QStringLiteral(" ms"), vadCard);
        addRow(vadGrid, row, QObject::tr("Ignore shorter than"), ui.vadMinSpeech);
        ui.vadMaxSeconds = spin(5, 600, 5, QStringLiteral(" s"), vadCard);
        addRow(vadGrid, row, QObject::tr("Stop after"), ui.vadMaxSeconds);
        vadGrid->setRowStretch(row, 1);
    }
    outer->addWidget(vadCard);

    auto [engineCard, engineGrid] = build(QObject::tr("Recognition engine"));
    {
        int row = 0;
        ui.threads = spin(0, 64, 1, QString(), engineCard);
        addRow(engineGrid, row, QObject::tr("Threads"), ui.threads, QObject::tr("Cores available on this machine are the usual limit"));
        ui.beam = spin(1, 16, 1, QString(), engineCard);
        addRow(engineGrid, row, QObject::tr("Beam width"), ui.beam, QObject::tr("1 is fastest, larger is more accurate and slower"));
        ui.maxConcurrency = spin(0, 32, 1, QString(), engineCard);
        addRow(engineGrid, row, QObject::tr("Concurrent requests"), ui.maxConcurrency);
        ui.maxRequestBytes = spin(1, 512, 1, QStringLiteral(" MB"), engineCard);
        addRow(engineGrid, row, QObject::tr("Largest request"), ui.maxRequestBytes);
        ui.modelsDir = line(engineCard);
        addRow(engineGrid, row, QObject::tr("Model folder"), ui.modelsDir);
        ui.cacheDir = line(engineCard);
        addRow(engineGrid, row, QObject::tr("Cache folder"), ui.cacheDir);
        ui.autoLanguages = line(engineCard);
        addRow(engineGrid, row, QObject::tr("Languages to try"), ui.autoLanguages, QStringLiteral("comma separated, for example ar,en"));
        engineGrid->setRowStretch(row, 1);
    }
    outer->addWidget(engineCard);

    auto *footer = new QHBoxLayout;
    footer->addStretch(1);
    ui.resetSettings = button(QObject::tr("Reload from the saved file"), nullptr, "Ghost");
    footer->addWidget(ui.resetSettings);
    outer->addLayout(footer);
    outer->addStretch(1);
    return page;
}

} // namespace pages