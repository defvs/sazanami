// Small Qt helpers the Rust side calls.
#pragma once

#include <QtCore/QString>

namespace szn {

// Names the app (settings file, Wayland app id), sets its icon, and keeps Qt's own image readers (used only for the
// app's icon, from its resources) to small pictures.
void setup();

// Grabs the app's window (popups and dialogs included) and saves it as a PNG. False when there is no window or the
// file could not be written.
bool grabWindow(const QString& path);

}
