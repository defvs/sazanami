#include "helpers.h"

#include <QtCore/QFile>
#include <QtCore/QSettings>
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

bool grabWindow(const QString& path)
{
    for (QWindow* w : QGuiApplication::topLevelWindows()) {
        if (auto* q = qobject_cast<QQuickWindow*>(w); q && q->isVisible()) {
            const QImage img = q->grabWindow();
            return !img.isNull() && img.save(path, "PNG");
        }
    }
    return false;
}

}
