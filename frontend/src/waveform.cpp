#include "waveform.h"

#include <QPainter>
#include <QPainterPath>

#include <algorithm>

Waveform::Waveform(QWidget *parent) : QWidget(parent) {
    setMinimumHeight(56);
    setSizePolicy(QSizePolicy::Expanding, QSizePolicy::Fixed);
    setAttribute(Qt::WA_OpaquePaintEvent, false);
}

void Waveform::setPaletteKind(theme::Kind kind) {
    m_kind = kind;
    update();
}

void Waveform::setCapacity(std::size_t bars) {
    m_capacity = std::max<std::size_t>(16, bars);
    while (m_rms.size() > m_capacity) {
        m_rms.pop_front();
    }
    while (m_peak.size() > m_capacity) {
        m_peak.pop_front();
    }
    update();
}

void Waveform::reset() {
    m_rms.clear();
    m_peak.clear();
    update();
}

void Waveform::push(float rms, float peak) {
    m_rms.push_back(std::clamp(rms, 0.0f, 1.0f));
    m_peak.push_back(std::clamp(peak, 0.0f, 1.0f));
    while (m_rms.size() > m_capacity) {
        m_rms.pop_front();
    }
    while (m_peak.size() > m_capacity) {
        m_peak.pop_front();
    }
    // Only repaint when something is actually on screen to change.
    if (isVisible() && !isMinimized()) {
        update();
    }
}

void Waveform::setActive(bool active) {
    m_active = active;
    if (!active) {
        reset();
    }
    update();
}

void Waveform::paintEvent(QPaintEvent *) {
    QPainter painter(this);
    painter.setRenderHint(QPainter::Antialiasing, true);

    const theme::Palette p = theme::paletteFor(m_kind);
    const QRect area = rect().adjusted(1, 1, -1, -1);
    painter.setPen(Qt::NoPen);
    painter.setBrush(p.surfaceAlt);
    painter.drawRoundedRect(area, 8, 8);

    const qreal mid = area.center().y();
    const qreal maxHalf = area.height() / 2.0 - 6;

    // A quiet centre line, so an idle meter still reads as a meter rather than an empty box.
    painter.setPen(QPen(p.border, 1));
    painter.drawLine(area.left() + 8, qRound(mid), area.right() - 8, qRound(mid));

    if (m_rms.empty()) {
        return;
    }

    const qreal usable = area.width() - 16;
    const qreal barWidth = 3.0;
    const qreal gap = 2.0;
    const int bars = int(usable / (barWidth + gap));
    const int count = int(std::min<std::size_t>(m_rms.size(), std::size_t(bars)));
    // Newest on the right, oldest scrolling away to the left.
    const auto rmsIt = m_rms.end() - count;
    const auto peakIt = m_peak.end() - count;

    QPainterPath path;
    for (int i = 0; i < count; ++i) {
        const float rms = *(rmsIt + i);
        const float peak = *(peakIt + i);
        const qreal h = std::max<qreal>(1.5, rms * maxHalf);
        const qreal x = area.right() - 8 - qreal(count - i) * (barWidth + gap);
        path.addRoundedRect(QRectF(x, mid - h, barWidth, h * 2), 1.5, 1.5);
        if (peak > rms + 0.02f) {
            const qreal ph = std::max<qreal>(1.5, peak * maxHalf);
            path.addRoundedRect(QRectF(x, mid - ph, barWidth, ph * 2), 1.5, 1.5);
        }
    }
    painter.setBrush(m_active ? p.waveform : p.border);
    painter.drawPath(path);
}