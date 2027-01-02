// The glyphs the interface draws itself.
//
// They are painted at run time rather than shipped as image files: there are only a handful, they must
// follow the theme, and the tray has to show five states without five sets of assets on disk.
#pragma once

#include <QIcon>
#include <QPainter>

#include "theme.h"

namespace icons {

/// The microphone glyph on its own: a capsule over a stand, drawn with paths so it stays sharp at every
/// size. Exposed because the floating indicator draws its own surface and must show the same shape as the
/// tray, rather than a second microphone that happens to look similar.
void microphone(QPainter &painter, const QRectF &box, const QColor &colour, float weight);

enum class State {
    Ready,      // idle, server state unknown or stopped
    Recording,  // the microphone is open
    Processing, // audio in flight, no text yet
    Server,     // the HTTP server is running
    Error,      // something needs attention
};

/// The tray glyph for `state`. Cached per state and theme, so repeated calls are free.
QIcon tray(State state, theme::Kind kind);

/// The window and taskbar icon.
QIcon app(theme::Kind kind);

/// A small monochrome glyph for the navigation rail.
QIcon nav(const QString &name, theme::Kind kind);

} // namespace icons