// Builds the four pages. They create widgets and register them in `Ui`; they connect no signals and hold
// no state, because a page that decides something on its own is a page that can disagree with the backend.
#pragma once

#include "ui.h"

class QWidget;

namespace pages {

QWidget *dictation(Ui &ui, QWidget *parent);
QWidget *server(Ui &ui, QWidget *parent);
QWidget *performance(Ui &ui, QWidget *parent);
QWidget *settings(Ui &ui, QWidget *parent);

/// A page that is taller than the window has to be reachable, so each one is put in a scroll area.
/// The controls keep their natural size and the page scrolls instead of squeezing them flat.
QWidget *scrollable(QWidget *page);

} // namespace pages