#include "text.h"

#include <QLabel>
#include <QPlainTextEdit>
#include <QTextEdit>
#include <QWidget>

namespace text {

bool hasArabic(const QString &view) {
    for(const QChar c : view) {
        const ushort u = c.unicode();
        // Arabic, Arabic Supplement, Arabic Extended-A/B and the Arabic Presentation Forms blocks.
        if ((u >= 0x0600 && u <= 0x06ff) || (u >= 0x0750 && u <= 0x077f) || (u >= 0x08a0 && u <= 0x08ff) ||
            (u >= 0xfb50 && u <= 0xfdff) || (u >= 0xfe70 && u <= 0xfeff)) {
            return true;
        }
    }
    return false;
}

Qt::LayoutDirection directionFor(const QString &view) {
    if (view.isEmpty()) {
        return Qt::LayoutDirectionAuto;
    }
    int arabic = 0;
    int latin = 0;
    for (const QChar c : view) {
        const ushort u = c.unicode();
        if ((u >= 0x0600 && u <= 0x06ff) || (u >= 0x0750 && u <= 0x077f) || (u >= 0x08a0 && u <= 0x08ff) ||
            (u >= 0xfb50 && u <= 0xfdff) || (u >= 0xfe70 && u <= 0xfeff)) {
            ++arabic;
        } else if ((u >= 'a' && u <= 'z') || (u >= 'A' && u <= 'Z')) {
            ++latin;
        }
    }
    if (arabic == 0) {
        return Qt::LeftToRight;
    }
    // A line that is mostly Latin with an Arabic word in it still reads better left to right; only text
    // that begins in Arabic, or is mostly Arabic, is treated as right to left.
    if (arabic * 2 >= latin) {
        return Qt::RightToLeft;
    }
    const QChar first = view.trimmed().isEmpty() ? QChar() : view.trimmed().at(0);
    return hasArabic(first) ? Qt::RightToLeft : Qt::LeftToRight;
}

void show(Qt::LayoutDirection base, QWidget *widget, const QString &view) {
    if (auto *label = qobject_cast<QLabel *>(widget)) {
        label->setText(view);
        label->setLayoutDirection(base);
        return;
    }
    const Qt::LayoutDirection dir = directionFor(view);
    if (auto *edit = qobject_cast<QTextEdit *>(widget)) {
        edit->setPlainText(view);
        edit->setLayoutDirection(dir);
        return;
    }
    if (auto *edit = qobject_cast<QPlainTextEdit *>(widget)) {
        edit->setPlainText(view);
        edit->setLayoutDirection(dir);
    }
}

} // namespace text