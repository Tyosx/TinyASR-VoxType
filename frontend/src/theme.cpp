#include "theme.h"

namespace theme {

Palette Palette::of(Kind kind) {
    if (kind == Kind::Light) {
        return Palette {
            /* window     */ QColor(0xf4, 0xf5, 0xf7),
            /* surface    */ QColor(0xff, 0xff, 0xff),
            /* surfaceAlt */ QColor(0xec, 0xee, 0xf2),
            /* border     */ QColor(0xd6, 0xda, 0xe1),
            /* borderSoft */ QColor(0xe4, 0xe7, 0xec),
            /* text       */ QColor(0x18, 0x1b, 0x21),
            /* textMuted  */ QColor(0x59, 0x62, 0x70),
            /* textFaint  */ QColor(0x8a, 0x93, 0xa1),
            /* accent     */ QColor(0x2f, 0x6b, 0xe0),
            /* accentText */ QColor(0xff, 0xff, 0xff),
            /* accentSoft */ QColor(0xe3, 0xec, 0xfd),
            /* danger     */ QColor(0xc8, 0x39, 0x2f),
            /* dangerSoft */ QColor(0xfa, 0xe6, 0xe4),
            /* success    */ QColor(0x1f, 0x8f, 0x4d),
            /* warning    */ QColor(0xa8, 0x6a, 0x11),
            /* waveform   */ QColor(0x2f, 0x6b, 0xe0),
            /* waveformPk */ QColor(0x18, 0x1b, 0x21),
        };
    }
    return Palette {
        /* window     */ QColor(0x14, 0x16, 0x1b),
        /* surface    */ QColor(0x1c, 0x1f, 0x26),
        /* surfaceAlt */ QColor(0x23, 0x27, 0x30),
        /* border     */ QColor(0x31, 0x36, 0x41),
        /* borderSoft */ QColor(0x27, 0x2b, 0x34),
        /* text       */ QColor(0xe7, 0xea, 0xf0),
        /* textMuted  */ QColor(0x9a, 0xa3, 0xb2),
        /* textFaint  */ QColor(0x6c, 0x75, 0x84),
        /* accent     */ QColor(0x4d, 0x8d, 0xff),
        /* accentText */ QColor(0x0b, 0x0d, 0x11),
        /* accentSoft */ QColor(0x22, 0x2c, 0x40),
        /* danger     */ QColor(0xff, 0x6b, 0x5e),
        /* dangerSoft */ QColor(0x3a, 0x22, 0x20),
        /* success    */ QColor(0x3d, 0xc9, 0x76),
        /* warning    */ QColor(0xe8, 0xa8, 0x3a),
        /* waveform   */ QColor(0x4d, 0x8d, 0xff),
        /* waveformPk */ QColor(0xe7, 0xea, 0xf0),
    };
}

Palette paletteFor(Kind kind) {
    return Palette::of(kind);
}

Kind kindFromString(const QString &name) {
    return name.compare(QLatin1String("light"), Qt::CaseInsensitive) == 0 ? Kind::Light : Kind::Dark;
}

QString stringFromKind(Kind kind) {
    return kind == Kind::Light ? QStringLiteral("light") : QStringLiteral("dark");
}

namespace {

QString rgba(const QColor &c, int alpha = 255) {
    return QStringLiteral("rgba(%1, %2, %3, %4)").arg(c.red()).arg(c.green()).arg(c.blue()).arg(alpha);
}

} // namespace

QString styleSheet(Kind kind) {
    const Palette p = Palette::of(kind);
    const QString surface = p.surface.name();
    const QString surfaceAlt = p.surfaceAlt.name();
    const QString border = p.border.name();
    const QString borderSoft = p.borderSoft.name();
    const QString text = p.text.name();
    const QString muted = p.textMuted.name();
    const QString faint = p.textFaint.name();
    const QString accent = p.accent.name();
    const QString accentSoft = p.accentSoft.name();

    return QStringLiteral(R"QSS(
/* No background here on purpose: a rule that set one would paint a box behind every label. The colour
   belongs to the windows, and everything inside them stays transparent so a card shows through. */
QMainWindow, QDialog, QStackedWidget { background-color: %(window)s; }
QScrollArea { background-color: %(window)s; border: none; }

QWidget {
    color: %(text)s;
    font-family: "Segoe UI", "Noto Naskh Arabic", sans-serif;
    font-size: %(point)spt;
    selection-background-color: %(accent)s;
    selection-color: %(accentText)s;
}

QMainWindow, QDialog { background-color: %(window)s; }

#NavRail {
    background-color: %(surface)s;
    border-right: 1px solid %(borderSoft)s;
}
#NavRail QToolButton {
    background: transparent;
    border: none;
    border-radius: 8px;
    padding: 9px 12px;
    color: %(muted)s;
    text-align: left;
}
#NavRail QToolButton:hover { background-color: %(surfaceAlt)s; color: %(text)s; }
#NavRail QToolButton:checked { background-color: %(accentSoft)s; color: %(accent)s; }

#TitleBar { background-color: %(window)s; }
#AppName { font-size: %(big)spt; font-weight: 600; }
#SubTitle { color: %(muted)s; font-size: %(small)spt; }

#Pill {
    border-radius: %(radius)spx;
    padding: 4px 11px;
    font-weight: 600;
    font-size: %(small)spt;
}
#PillIdle     { background-color: %(surfaceAlt)s; color: %(muted)s; }
#PillRecording{ background-color: %(dangerSoft)s; color: %(danger)s; }
#PillBusy     { background-color: %(accentSoft)s; color: %(accent)s; }
#PillError    { background-color: %(dangerSoft)s; color: %(danger)s; }

QFrame#Card {
    background-color: %(surface)s;
    border: 1px solid %(borderSoft)s;
    border-radius: %(radius)spx;
}
QFrame#Card QFrame#Card { border: none; background: transparent; }

#CardTitle { font-weight: 600; font-size: %(big)spt; }
#CardHint  { color: %(muted)s; font-size: %(small)spt; }
#Label     { color: %(muted)s; }
#Mono      { font-family: "Cascadia Mono", "Consolas", monospace; font-size: %(small)spt; }
#Value     { font-family: "Cascadia Mono", "Consolas", monospace; }

QPushButton {
    background-color: %(surfaceAlt)s;
    border: 1px solid %(border)s;
    border-radius: %(radius)spx;
    padding: 7px 14px;
    min-height: %(button)spx;
}
QPushButton:hover { background-color: %(border)s; }
QPushButton:pressed { background-color: %(borderSoft)s; }
QPushButton:disabled { color: %(faint)s; }
QPushButton:focus-visible { border: 2px solid %(accent)s; }

QPushButton#Primary {
    background-color: %(accent)s;
    color: %(accentText)s;
    border: none;
    font-weight: 600;
}
QPushButton#Primary:hover { background-color: %(accent)s; }
QPushButton#Primary:pressed { background-color: %(accentSoft)s; color: %(accent)s; }

QPushButton#Danger {
    background-color: %(danger)s;
    color: %(accentText)s;
    border: none;
    font-weight: 600;
}

QPushButton#Ghost {
    background: transparent;
    border: 1px solid %(border)s;
}
QPushButton#Link {
    background: transparent;
    border: none;
    color: %(accent)s;
    padding: 2px 4px;
}
QPushButton#Link:hover { text-decoration: underline; }

QLineEdit, QComboBox, QSpinBox, QDoubleSpinBox {
    background-color: %(surfaceAlt)s;
    border: 1px solid %(border)s;
    border-radius: %(radius)spx;
    padding: 6px 9px;
    min-height: %(button)spx;
    selection-background-color: %(accent)s;
}
QLineEdit:focus, QComboBox:focus, QSpinBox:focus, QDoubleSpinBox:focus { border: 1px solid %(accent)s; }
QLineEdit:disabled, QComboBox:disabled { color: %(faint)s; }

QComboBox::drop-down { border: none; width: 22px; }
QComboBox::down-arrow {
    border-left: 4px solid transparent;
    border-right: 4px solid transparent;
    border-top: 5px solid %(muted)s;
    margin-right: 8px;
}
QComboBox QAbstractItemView {
    background-color: %(surface)s;
    border: 1px solid %(border)s;
    border-radius: %(radius)spx;
    selection-background-color: %(accentSoft)s;
    selection-color: %(text)s;
    padding: 4px;
}

QCheckBox { background: transparent; spacing: 8px; }
QCheckBox::indicator {
    width: 16px; height: 16px;
    border-radius: 4px;
    border: 1px solid %(border)s;
    background-color: %(surfaceAlt)s;
}
QCheckBox::indicator:checked { background-color: %(accent)s; border-color: %(accent)s; }

QRadioButton { background: transparent; spacing: 8px; }
QRadioButton::indicator { width: 14px; height: 14px; border-radius: 7px; border: 1px solid %(border)s; background: %(surfaceAlt)s; }
QRadioButton::indicator:checked { border: 4px solid %(accent)s; }

QTextEdit, QPlainTextEdit, QListWidget {
    background-color: %(surfaceAlt)s;
    border: 1px solid %(borderSoft)s;
    border-radius: %(radius)spx;
    padding: 8px;
}
QListWidget::item { padding: 5px 6px; border-radius: 4px; }
QListWidget::item:selected { background-color: %(accentSoft)s; color: %(text)s; }

QTabBar::tab {
    background: transparent;
    color: %(muted)s;
    padding: 8px 14px;
    border-bottom: 2px solid transparent;
}
QTabBar::tab:selected { color: %(text)s; border-bottom: 2px solid %(accent)s; }

QScrollBar:vertical { background: transparent; width: 10px; margin: 2px; }
QScrollBar::handle:vertical { background: %(border)s; border-radius: 4px; min-height: 28px; }
QScrollBar::handle:vertical:hover { background: %(faint)s; }
QScrollBar::add-line, QScrollBar::sub-line { height: 0; width: 0; }
QScrollBar:horizontal { background: transparent; height: 10px; margin: 2px; }
QScrollBar::handle:horizontal { background: %(border)s; border-radius: 4px; min-width: 28px; }
QScrollBar::add-line, QScrollBar::sub-line { height: 0; width: 0; }

QToolBar { background: %(surface)s; border: none; }
QStatusBar { background: %(window)s; color: %(muted)s; }
QMenu { background-color: %(surface)s; border: 1px solid %(border)s; border-radius: %(radius)spx; padding: 5px; }
QMenu::item { padding: 6px 22px 6px 12px; border-radius: 5px; }
QMenu::item:selected { background-color: %(accentSoft)s; }
QMenu::separator { height: 1px; background: %(borderSoft)s; margin: 5px 8px; }
QToolTip {
    background-color: %(surface)s;
    color: %(text)s;
    border: 1px solid %(border)s;
    padding: 5px 7px;
    border-radius: 5px;
}
)QSS")
        .replace(QStringLiteral("%(window)s"), rgba(p.window))
        .replace(QStringLiteral("%(surface)s"), surface)
        .replace(QStringLiteral("%(surfaceAlt)s"), surfaceAlt)
        .replace(QStringLiteral("%(border)s"), border)
        .replace(QStringLiteral("%(borderSoft)s"), borderSoft)
        .replace(QStringLiteral("%(text)s"), text)
        .replace(QStringLiteral("%(muted)s"), muted)
        .replace(QStringLiteral("%(faint)s"), faint)
        .replace(QStringLiteral("%(accent)s"), accent)
        .replace(QStringLiteral("%(accentText)s"), p.accentText.name())
        .replace(QStringLiteral("%(accentSoft)s"), accentSoft)
        .replace(QStringLiteral("%(danger)s"), p.danger.name())
        .replace(QStringLiteral("%(dangerSoft)s"), p.dangerSoft.name())
        .replace(QStringLiteral("%(radius)s"), QStringLiteral("8"))
        .replace(QStringLiteral("%(button)s"), QStringLiteral("20"))
        .replace(QStringLiteral("%(big)s"), QStringLiteral("11"))
        .replace(QStringLiteral("%(small)s"), QStringLiteral("9"))
        .replace(QStringLiteral("%(point)s"), QStringLiteral("10"));
}

} // namespace theme