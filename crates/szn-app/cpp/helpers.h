// Small Qt helpers the Rust side calls.
#pragma once

#include <QtCore/QString>

namespace szn {

// Names the app (settings file, Wayland app id), sets its icon, and keeps Qt's own image readers (used only for the
// app's icon, from its resources) to small pictures. With a folder (a portable install), the app's settings go to an
// INI file in it instead of the user's settings (the registry on Windows).
void setup(const QString& settingsDir);

// Grabs one of the app's windows (popups included) and saves it as a PNG: the visible window whose objectName is
// `name`, or the first visible one when `name` is empty. False when there is no such window or the file could not be
// written.
bool grabWindow(const QString& path, const QString& name);

// Whether closing the last window ends the app.
void quitOnLastWindow(bool on);

// The local path of a file URL ("" for another kind of URL), and the file URL of a local path.
QString localPath(const QString& url);
QString fileUrl(const QString& path);

// Shows a local folder in the file manager (a file's folder for a file); false when there is no such folder. Only
// local folders: never a URL.
bool openFolder(const QString& path);

// Puts text on the clipboard (and the X11 selection), and reads the clipboard.
void copyText(const QString& text);
QString clipboardText();

}
