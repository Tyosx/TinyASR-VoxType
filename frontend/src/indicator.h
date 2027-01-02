// The floating recording indicator.
//
// It replaced a much larger caption that showed the transcription as it was recognised. That made sense
// while the text went nowhere until the recording stopped; once the words are typed into the document as
// they are spoken, a second copy floating over it is noise. What is left is the one thing the document
// cannot tell you: that the microphone is open.
//
// So it is a pill about the size of a keyboard shortcut hint - a microphone and a live waveform, no
// text - and it appears only while dictation is running or its tail is being recognised, and disappears
// when the recording ends.
//
// It is a tool window: no taskbar entry, no focus, and transparent to the mouse, so it can sit over any
// application without ever becoming the thing you are typing into. Everything it shows is pushed to it
// by the main window from backend events; it keeps no state of its own beyond what is on screen.
#pragma once

#include <QWidget>

#include "theme.h"
#include "waveform.h"

class QTimer;

class Indicator : public QWidget {
    Q_OBJECT

public:
    enum class State { Hidden, Recording, Processing };

    explicit Indicator(QWidget *parent = nullptr);

    void setPaletteKind(theme::Kind kind);
    void setPlacement(const QString &position, int margin);

    void showRecording();
    void setProcessing();
    void hideNow();

    void setLevel(float rms, float peak);

    State state() const { return m_state; }

protected:
    void paintEvent(QPaintEvent *) override;

private slots:
    void tick();

private:
    void place();
    QColor tint() const;

    theme::Kind m_kind = theme::Kind::Dark;
    State m_state = State::Hidden;
    QString m_placement = QStringLiteral("bottom-center");
    int m_margin = 24;

    Waveform *m_wave = nullptr;
    QTimer *m_timer = nullptr;
    /// Drives the processing pulse. Recording animates from real audio levels instead, so nothing here
    /// is needed for that and no timer runs while the indicator is hidden.
    int m_pulse = 0;
};