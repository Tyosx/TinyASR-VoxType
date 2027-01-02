#include "indicator.h"

#include "icons.h"

#include <QApplication>
#include <QPainter>
#include <QPainterPath>
#include <QScreen>
#include <QTimer>
#include <windows.h>

namespace {

// The pill is small on purpose: it is a status light, not a window. Everything here is in device
// independent pixels, so at 200% scaling Windows draws it twice as large rather than cropping it.
constexpr int kWidth = 104;
constexpr int kHeight = 40;
constexpr int kPad = 13;
constexpr int kMicBox = 19;
constexpr int kWaveX = 42;
constexpr int kWaveHeight = 16;
/// Bars kept. Fewer than the old caption's 120, because the strip is 50 px wide and a bar nobody can
/// see is a bar painted for nothing.
constexpr int kBars = 14;

QRect monitorRectForFocus() {
    // The indicator belongs on the screen the user is working on, which means the screen of the window
    // that has focus - not the screen the mouse happens to be over.
    HWND foreground = GetForegroundWindow();
    HMONITOR monitor = foreground ? MonitorFromWindow(foreground, MONITOR_DEFAULTTONEAREST) : nullptr;
    if (!monitor) {
        return QRect();
    }
    MONITORINFO info {};
    info.cbSize = sizeof(info);
    if (!GetMonitorInfoW(monitor, &info)) {
        return QRect();
    }
    return QRect(QPoint(info.rcMonitor.left, info.rcMonitor.top),
                QPoint(info.rcMonitor.right, info.rcMonitor.bottom));
}

} // namespace

Indicator::Indicator(QWidget *parent) : QWidget(parent, Qt::Tool | Qt::FramelessWindowHint | Qt::WindowStaysOnTopHint | Qt::NoDropShadowWindowHint) {
    setAttribute(Qt::WA_ShowWithoutActivating, true);
    setAttribute(Qt::WA_TranslucentBackground, true);
    // Click-through. The indicator is a status light: if it could take a click it would take one from
    // whatever the user was pointing at, which is the opposite of what a passive thing should do.
    setAttribute(Qt::WA_TransparentForMouseEvents, true);
    setAttribute(Qt::WA_NoSystemBackground, true);
    setAttribute(Qt::WA_ShowModal, false);
    setFocusPolicy(Qt::NoFocus);
    setMouseTracking(false);
    setAccessibleName(tr("Dictation indicator"));

    m_wave = new Waveform(this);
    m_wave->setPaletteKind(m_kind);
    // `Waveform` asks for 56 px of its own; the pill has 16.
    m_wave->setMinimumHeight(1);
    m_wave->setSizePolicy(QSizePolicy::Fixed, QSizePolicy::Fixed);
    m_wave->setCapacity(kBars);
    m_wave->setGeometry(kWaveX, (kHeight - kWaveHeight) / 2, kWidth - kWaveX - kPad, kWaveHeight);

    setFixedSize(kWidth, kHeight);

    m_timer = new QTimer(this);
    m_timer->setInterval(110);
    connect(m_timer, &QTimer::timeout, this, &Indicator::tick);
}

void Indicator::setPaletteKind(theme::Kind kind) {
    m_kind = kind;
    m_wave->setPaletteKind(kind);
    update();
}

void Indicator::setPlacement(const QString &position, int margin) {
    m_placement = position;
    m_margin = qMax(0, margin);
    if (isVisible()) {
        place();
    }
}

void Indicator::place() {
    QRect monitor = monitorRectForFocus();
    QScreen *screen = nullptr;
    if (monitor.isValid()) {
        // Monitor rectangles are physical pixels; widget geometry is device independent.
        const qreal ratio = qMax<qreal>(0.5, QApplication::primaryScreen()->devicePixelRatio());
        monitor = QRect(qRound(monitor.x() / ratio), qRound(monitor.y() / ratio), qRound(monitor.width() / ratio),
                        qRound(monitor.height() / ratio));
        screen = QApplication::screenAt(monitor.center());
    }
    if (!screen) {
        screen = QApplication::primaryScreen();
    }
    if (!screen) {
        return;
    }
    const QRect area = screen->availableGeometry();
    int x = area.right() - kWidth - m_margin;
    int y = area.bottom() - kHeight - m_margin;
    if (m_placement.startsWith(QLatin1String("top"))) {
        y = area.top() + m_margin;
    }
    if (m_placement.contains(QLatin1String("center"))) {
        x = area.left() + (area.width() - kWidth) / 2;
    } else if (m_placement.endsWith(QLatin1String("left"))) {
        x = area.left() + m_margin;
    }
    move(x, y);
}

QColor Indicator::tint() const {
    const theme::Palette p = theme::paletteFor(m_kind);
    return m_state == State::Processing ? p.accent : p.danger;
}

void Indicator::showRecording() {
    const bool wasHidden = m_state == State::Hidden;
    m_state = State::Recording;
    m_pulse = 0;
    m_wave->reset();
    m_wave->setActive(true);
    m_wave->show();
    m_timer->stop();
    if (wasHidden) {
        place();
        // Shown without activating: a dictation that steals focus from the field it is typing into
        // would type into the indicator instead.
        show();
    }
    update();
}

void Indicator::setProcessing() {
    m_state = State::Processing;
    m_wave->setActive(false);
    m_wave->hide();
    if (!isVisible()) {
        place();
        show();
    }
    // The pulse is the only thing that animates in this state, and it stops with the indicator.
    if (!m_timer->isActive()) {
        m_timer->start();
    }
    update();
}

void Indicator::hideNow() {
    m_state = State::Hidden;
    m_pulse = 0;
    m_timer->stop();
    hide();
}

void Indicator::setLevel(float rms, float peak) {
    if (m_state != State::Recording) {
        return;
    }
    m_wave->push(rms, peak);
}

void Indicator::tick() {
    // Only the processing state animates: recording is driven by real audio levels, and a timer that
    // repaints a pill nobody is looking at is exactly the idle cost the design is meant to avoid.
    if (m_state == State::Processing) {
        m_pulse = (m_pulse + 1) % 6;
        update();
    }
}

void Indicator::paintEvent(QPaintEvent *) {
    QPainter painter(this);
    painter.setRenderHint(QPainter::Antialiasing, true);

    const theme::Palette p = theme::paletteFor(m_kind);
    QColor fill = p.surface;
    fill.setAlpha(238);
    QPainterPath path;
    path.addRoundedRect(QRectF(0.5, 0.5, width() - 1, height() - 1), height() / 2.0, height() / 2.0);
    painter.fillPath(path, fill);
    QPen border(p.border);
    border.setWidthF(1.0);
    painter.setPen(border);
    painter.setBrush(Qt::NoBrush);
    painter.drawPath(path);

    const QColor colour = tint();
    // Processing breathes; recording is already moving, so it holds still and lets the waveform speak.
    const qreal breathe = m_state == State::Processing ? 0.62 + 0.38 * qSin(m_pulse * 1.05) : 1.0;
    QColor glyph = colour;
    glyph.setAlphaF(qreal(qBound(0.0, breathe, 1.0)));

    icons::microphone(painter, QRectF(kPad, (kHeight - kMicBox) / 2.0, kMicBox, kMicBox), glyph, 1.7f);
}