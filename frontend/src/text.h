// Arabic and English in the same run of text.
//
// Qt shapes and orders text with HarfBuzz, so bidi is already correct once the paragraph direction is
// right. What is not automatic is the direction itself: an Arabic sentence typed into a left-to-right
// paragraph starts in the wrong place and its punctuation lands on the wrong side. These helpers pick the
// direction from the text actually being shown, per widget, so a mixed line keeps whichever end it began at.
#pragma once

#include <QString>
#include <Qt>
#include <QWidget>

namespace text {

/// True when the string holds Arabic-script characters.
bool hasArabic(const QString &view);

/// The paragraph direction a piece of transcribed text should be laid out in.
Qt::LayoutDirection directionFor(const QString &view);

/// Point a widget at text and set its direction to match. `base` is used when the text is empty.
void show(Qt::LayoutDirection base, QWidget *widget, const QString &view);

} // namespace text