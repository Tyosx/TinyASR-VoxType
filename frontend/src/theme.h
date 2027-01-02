// One palette, two appearances. Everything the interface draws takes its colour from here, so the dark and
// light themes cannot drift apart and a widget never picks a colour of its own.
#pragma once

#include <QColor>
#include <QString>

namespace theme {

enum class Kind { Dark, Light };

struct Palette {
    QColor window;
    QColor surface;
    QColor surfaceAlt;
    QColor border;
    QColor borderSoft;
    QColor text;
    QColor textMuted;
    QColor textFaint;
    QColor accent;
    QColor accentText;
    QColor accentSoft;
    QColor danger;
    QColor dangerSoft;
    QColor success;
    QColor warning;
    QColor waveform;
    QColor waveformPeak;

    static Palette of(Kind kind);
};

/// The stylesheet for `kind`. Built once at start-up and again whenever the setting changes.
QString styleSheet(Kind kind);

/// Colours for text drawn outside a widget's own palette, such as the overlay.
Palette paletteFor(Kind kind);

Kind kindFromString(const QString &name);
QString stringFromKind(Kind kind);

} // namespace theme