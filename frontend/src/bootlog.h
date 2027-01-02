#pragma once

#include <QString>

/// Append one line to the boot trace.
///
/// A GUI application has no console and is started by double-clicking, so the handful of lines that say
/// how the program came up - which screen it saw, what size it opened at, whether the backend answered -
/// are the only record there is when something looks wrong on a machine nobody can attach a debugger to.
///
/// It writes only when `TINYASR_DESKTOP_DEBUG` names a file, and says nothing at all otherwise: a program
/// that runs correctly should not be writing to disk on every start.
void bootTrace(const QString &step);