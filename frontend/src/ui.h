// The handles the interface needs to update itself from backend events.
//
// Every widget the pages create is registered here, so the code that reacts to a backend frame never has
// to search the widget tree and a missing control is a compile error rather than a silent no-op.
#pragma once

#include <QCheckBox>
#include <QComboBox>
#include <QDoubleSpinBox>
#include <QLabel>
#include <QLineEdit>
#include <QListWidget>
#include <QPushButton>
#include <QSpinBox>
#include <QString>
#include <QTextEdit>

#include "waveform.h"

struct Ui {
    // Dictation
    QPushButton *recordButton = nullptr;
    QComboBox *microphone = nullptr;
    QComboBox *language = nullptr;
    QComboBox *mode = nullptr;
    QLineEdit *hotkey = nullptr;
    QComboBox *insertMode = nullptr;
    QCheckBox *punctuation = nullptr;
    Waveform *waveform = nullptr;
    QLabel *dictationState = nullptr;
    QLabel *dictationLanguage = nullptr;
    QLabel *dictationTimer = nullptr;
    QTextEdit *committed = nullptr;
    QLabel *provisional = nullptr;
    QPushButton *copyButton = nullptr;
    QPushButton *clearButton = nullptr;
    QCheckBox *historyEnabled = nullptr;
    QListWidget *history = nullptr;
    QLabel *lastRun = nullptr;

    // API server
    QLabel *serverState = nullptr;
    QPushButton *serverStart = nullptr;
    QPushButton *serverStop = nullptr;
    QPushButton *serverRestart = nullptr;
    QPushButton *healthCheck = nullptr;
    QLineEdit *localUrl = nullptr;
    QLineEdit *lanUrl = nullptr;
    QLabel *endpoint = nullptr;
    QPushButton *copyLocal = nullptr;
    QPushButton *copyLan = nullptr;
    QPushButton *copyEndpoint = nullptr;
    QSpinBox *port = nullptr;
    QComboBox *host = nullptr;
    QCheckBox *lanAccess = nullptr;
    QLineEdit *apiKey = nullptr;
    QLabel *serverHealth = nullptr;
    QLabel *serverActive = nullptr;
    QLabel *serverRequests = nullptr;
    QListWidget *serverErrors = nullptr;
    QLabel *firewallState = nullptr;
    QLabel *securityNotes = nullptr;

    // Performance
    QLabel *frontendMemory = nullptr;
    QLabel *backendMemory = nullptr;
    QLabel *serverMemory = nullptr;
    QLabel *combinedMemory = nullptr;
    QLabel *frontendCpu = nullptr;
    QLabel *backendCpu = nullptr;
    QLabel *serverCpu = nullptr;
    QLabel *threadCount = nullptr;
    QLabel *modelList = nullptr;
    QLabel *modelStatus = nullptr;
    QLabel *latency = nullptr;
    QLabel *realTimeFactor = nullptr;
    QLabel *backendInfo = nullptr;

    // Settings
    QCheckBox *startWithWindows = nullptr;
    QCheckBox *serverAutostart = nullptr;
    QCheckBox *minimizeToTray = nullptr;
    QComboBox *themeChoice = nullptr;
    QComboBox *overlayPosition = nullptr;
    QSpinBox *overlayMargin = nullptr;
    QComboBox *settingsMicrophone = nullptr;
    QComboBox *settingsLanguage = nullptr;
    QLineEdit *settingsHotkey = nullptr;
    QComboBox *settingsMode = nullptr;
    QComboBox *settingsInsertMode = nullptr;
    QCheckBox *settingsPunctuation = nullptr;
    QSpinBox *vadThreshold = nullptr;
    QSpinBox *vadSilence = nullptr;
    QSpinBox *vadMinSpeech = nullptr;
    QSpinBox *vadMaxSeconds = nullptr;
    QSpinBox *partialInterval = nullptr;
    QCheckBox *settingsHistory = nullptr;
    QSpinBox *threads = nullptr;
    QSpinBox *beam = nullptr;
    QSpinBox *maxConcurrency = nullptr;
    QSpinBox *maxRequestBytes = nullptr;
    QLineEdit *modelsDir = nullptr;
    QLineEdit *cacheDir = nullptr;
    QLineEdit *autoLanguages = nullptr;
    QPushButton *resetSettings = nullptr;
};