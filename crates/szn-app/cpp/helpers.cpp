#include "helpers.h"

#include <QtCore/QDir>
#include <QtCore/QFile>
#include <QtCore/QFileInfo>
#include <QtCore/QSettings>
#include <QtCore/QUrl>
#include <QtGui/QDesktopServices>
#include <QtGui/QClipboard>
#include <QtGui/QGuiApplication>
#include <QtGui/QIcon>
#include <QtGui/QImage>
#include <QtGui/QImageReader>
#include <QtQuick/QQuickWindow>

namespace szn {

void setup(const QString& settingsDir)
{
    if (!settingsDir.isEmpty()) {
        QSettings::setDefaultFormat(QSettings::IniFormat);
        QSettings::setPath(QSettings::IniFormat, QSettings::UserScope, settingsDir);
        // The compiled QML cache too, which otherwise goes to the user's cache folder.
        if (!qEnvironmentVariableIsSet("QML_DISK_CACHE_PATH"))
            qputenv("QML_DISK_CACHE_PATH", QFile::encodeName(settingsDir + QStringLiteral("/qmlcache")));
    }
    QCoreApplication::setOrganizationName(QStringLiteral("sazanami"));
    QCoreApplication::setApplicationName(QStringLiteral("sazanami"));
    QGuiApplication::setApplicationDisplayName(QStringLiteral("Sazanami"));
    QGuiApplication::setDesktopFileName(QStringLiteral("sazanami"));
    QImageReader::setAllocationLimit(8);
    QGuiApplication::setWindowIcon(QIcon(QStringLiteral(":/sazanami/icon.png")));
}

bool grabWindow(const QString& path, const QString& name)
{
    for (QWindow* w : QGuiApplication::topLevelWindows()) {
        auto* q = qobject_cast<QQuickWindow*>(w);
        if (q && q->isVisible() && (name.isEmpty() || q->objectName() == name)) {
            const QImage img = q->grabWindow();
            return !img.isNull() && img.save(path, "PNG");
        }
    }
    return false;
}

void quitOnLastWindow(bool on)
{
    QGuiApplication::setQuitOnLastWindowClosed(on);
}

QString localPath(const QString& url)
{
    // With the system's separators (`\` on Windows).
    const QUrl u(url);
    return u.isLocalFile() ? QDir::toNativeSeparators(u.toLocalFile()) : QString();
}

QString fileUrl(const QString& path)
{
    return QUrl::fromLocalFile(path).toString();
}

bool openFolder(const QString& path)
{
    if (path.isEmpty())
        return false;
    QFileInfo f(path);
    if (f.exists() && !f.isDir())
        f = QFileInfo(f.absolutePath());
    if (!f.isDir())
        return false;
    return QDesktopServices::openUrl(QUrl::fromLocalFile(f.absoluteFilePath()));
}

void copyText(const QString& text)
{
    QClipboard* c = QGuiApplication::clipboard();
    c->setText(text, QClipboard::Clipboard);
    if (c->supportsSelection())
        c->setText(text, QClipboard::Selection);
}

QString clipboardText()
{
    return QGuiApplication::clipboard()->text(QClipboard::Clipboard);
}

}
