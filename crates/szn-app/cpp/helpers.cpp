#include "helpers.h"

#include <QtGui/QGuiApplication>
#include <QtGui/QIcon>
#include <QtGui/QImage>
#include <QtGui/QImageReader>
#include <QtQuick/QQuickWindow>

namespace szn {

void setup()
{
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
