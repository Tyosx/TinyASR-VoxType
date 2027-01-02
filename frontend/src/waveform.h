// The live level meter.
//
// It draws what the backend reports and nothing of its own: a fixed ring of samples, one per event. The
// repaint timer runs only while audio is arriving, so an idle window costs no frames at all.
#pragma once

#include <QWidget>

#include <deque>

#include "theme.h"

class Waveform : public QWidget {
    Q_OBJECT

public:
    explicit Waveform(QWidget *parent = nullptr);

    void setPaletteKind(theme::Kind kind);
    void setCapacity(std::size_t bars);
    void reset();
    /// `rms` and `peak` are both normalised to 0..1.
    void push(float rms, float peak);
    void setActive(bool active);

protected:
    void paintEvent(QPaintEvent *) override;

private:
    theme::Kind m_kind = theme::Kind::Dark;
    std::deque<float> m_rms;
    std::deque<float> m_peak;
    std::size_t m_capacity = 240;
    bool m_active = false;
};