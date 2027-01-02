#include "icons.h"

#include <QHash>
#include <cmath>
#include <functional>
#include <QPainter>
#include <QPainterPath>

namespace icons {

void microphone(QPainter &painter, const QRectF &box, const QColor &colour, float weight) {
    painter.setRenderHint(QPainter::Antialiasing, true);
    painter.setPen(Qt::NoPen);
    painter.setBrush(colour);

    const qreal w = box.width();
    const qreal capsuleW = w * 0.30f;
    const qreal capsuleH = w * 0.52f;
    const QRectF capsule(box.center().x() - capsuleW / 2, box.top() + w * 0.06f, capsuleW, capsuleH);
    painter.drawRoundedRect(capsule, capsuleW / 2, capsuleW / 2);

    // The arc that cradles the capsule, drawn as a stroked path.
    QPen pen(colour);
    pen.setWidthF(weight);
    pen.setCapStyle(Qt::RoundCap);
    painter.setPen(pen);
    painter.setBrush(Qt::NoBrush);
    const qreal r = capsuleW * 0.95f;
    const QRectF arc(capsule.center().x() - r, capsule.center().y() - r * 0.55f, r * 2, r * 1.9f);
    painter.drawArc(arc, 200 * 16, 140 * 16);

    const qreal stemTop = arc.bottom() - weight;
    painter.drawLine(QPointF(capsule.center().x(), stemTop), QPointF(capsule.center().x(), box.bottom() - w * 0.10f));
    painter.drawLine(QPointF(capsule.center().x() - w * 0.17f, box.bottom() - w * 0.10f),
                    QPointF(capsule.center().x() + w * 0.17f, box.bottom() - w * 0.10f));
}

namespace {

QHash<QString, QIcon> g_cache;

constexpr double kPi = 3.14159265358979323846;

QColor tintFor(State state, const theme::Palette &p) {
    switch (state) {
    case State::Recording:
        return p.danger;
    case State::Processing:
        return p.accent;
    case State::Server:
        return p.success;
    case State::Error:
        return p.warning;
    case State::Ready:
        break;
    }
    return p.textMuted;
}



QIcon makeTray(State state, theme::Kind kind) {
    const theme::Palette p = theme::paletteFor(kind);
    QIcon icon;
    // Every size the shell uses, generated once and kept.
    static const int sizes[] = { 16, 20, 24, 32, 40, 48, 64, 128, 256 };
    for (int size : sizes) {
        QPixmap pixmap(size, size);
        pixmap.fill(Qt::transparent);
        QPainter painter(&pixmap);
        const QRectF box(size * 0.14, size * 0.08, size * 0.72, size * 0.84);
        if (state == State::Ready) {
            // Idle is the quiet one: a thin outline rather than a filled shape.
            microphone(painter, box, p.textFaint, qMax(1.2f, size * 0.055f));
        } else {
            microphone(painter, box, tintFor(state, p), qMax(1.2f, size * 0.06f));
            // A dot in the corner so the state reads at 16 px, where the glyph itself does not.
            painter.setPen(Qt::NoPen);
            painter.setBrush(tintFor(state, p));
            const qreal d = size * 0.26f;
            painter.drawEllipse(QPointF(size - d * 0.72, size - d * 0.72), d / 2, d / 2);
            painter.setPen(QPen(p.window, qMax(1.0f, size * 0.045f)));
            painter.setBrush(Qt::NoBrush);
            painter.drawEllipse(QPointF(size - d * 0.72, size - d * 0.72), d / 2, d / 2);
        }
        painter.end();
        icon.addPixmap(pixmap);
    }
    return icon;
}

QIcon makeApp(theme::Kind kind) {
    const theme::Palette p = theme::paletteFor(kind);
    QIcon icon;
    static const int sizes[] = { 16, 20, 24, 32, 40, 48, 64, 96, 128, 256 };
    for (int size : sizes) {
        QPixmap pixmap(size, size);
        pixmap.fill(Qt::transparent);
        QPainter painter(&pixmap);
        painter.setRenderHint(QPainter::Antialiasing, true);

        const qreal radius = size * 0.22f;
        QLinearGradient gradient(0, 0, size, size);
        gradient.setColorAt(0.0, p.accent);
        gradient.setColorAt(1.0, p.accentSoft.darker(120));
        painter.setPen(Qt::NoPen);
        painter.setBrush(gradient);
        painter.drawRoundedRect(QRectF(0, 0, size, size), radius, radius);

        microphone(painter, QRectF(size * 0.18, size * 0.12, size * 0.64, size * 0.76), p.accentText, qMax(1.4f, size * 0.06f));
        painter.end();
        icon.addPixmap(pixmap);
    }
    return icon;
}

QIcon makeNav(const QString &name, theme::Kind kind) {
    const theme::Palette p = theme::paletteFor(kind);
    const int size = 18;
    QPixmap pixmap(size, size);
    pixmap.fill(Qt::transparent);
    QPainter painter(&pixmap);
    painter.setRenderHint(QPainter::Antialiasing, true);
    QPen pen(p.textMuted);
    pen.setWidthF(1.5);
    pen.setJoinStyle(Qt::RoundJoin);
    pen.setCapStyle(Qt::RoundCap);
    painter.setPen(pen);
    painter.setBrush(Qt::NoBrush);
    const qreal c = size / 2.0;

    if (name == QLatin1String("dictation")) {
        microphone(painter, QRectF(size * 0.2, size * 0.1, size * 0.6, size * 0.8), p.textMuted, 1.5f);
    } else if (name == QLatin1String("server")) {
        // Two stacked plates with a light on each, the shape of a rack unit.
        painter.drawRoundedRect(QRectF(2.5, 3.5, size - 5, 5), 1.5, 1.5);
        painter.drawRoundedRect(QRectF(2.5, size - 8.5, size - 5, 5), 1.5, 1.5);
        painter.setBrush(p.textMuted);
        painter.setPen(Qt::NoPen);
        painter.drawEllipse(QPointF(size - 5.5, 6.0), 1.1, 1.1);
        painter.drawEllipse(QPointF(size - 5.5, size - 6.0), 1.1, 1.1);
    } else if (name == QLatin1String("performance")) {
        // A gauge: an arc with a needle.
        QRectF arc(2.5, 3.5, size - 5, size - 5);
        painter.drawArc(arc, 200 * 16, 140 * 16);
        painter.drawLine(QPointF(c, c + 1), QPointF(c + 3.2, c - 3.0));
    } else {
        // Settings: a ring of teeth around a hole.
        painter.drawEllipse(QPointF(c, c), 2.6, 2.6);
        for (int i = 0; i < 8; ++i) {
            const qreal a = i * kPi / 4.0;
            const QPointF from(c + std::cos(a) * 4.4, c + std::sin(a) * 4.4);
            const QPointF to(c + std::cos(a) * 6.8, c + std::sin(a) * 6.8);
            painter.drawLine(from, to);
        }
    }
    painter.end();
    Q_UNUSED(p);
    return QIcon(pixmap);
}

} // namespace

QIcon cached(const QString &key, const std::function<QIcon()> &build) {
    auto it = g_cache.constFind(key);
    if (it != g_cache.constEnd()) {
        return it.value();
    }
    QIcon icon = build();
    g_cache.insert(key, icon);
    return icon;
}

QIcon tray(State state, theme::Kind kind) {
    const QString key = QStringLiteral("tray-%1-%2").arg(int(state)).arg(theme::stringFromKind(kind));
    return cached(key, [state, kind] { return makeTray(state, kind); });
}

QIcon app(theme::Kind kind) {
    const QString key = QStringLiteral("app-%1").arg(theme::stringFromKind(kind));
    return cached(key, [kind] { return makeApp(kind); });
}

QIcon nav(const QString &name, theme::Kind kind) {
    const QString key = QStringLiteral("nav-%1-%2").arg(name).arg(theme::stringFromKind(kind));
    return cached(key, [name, kind] { return makeNav(name, kind); });
}

} // namespace icons