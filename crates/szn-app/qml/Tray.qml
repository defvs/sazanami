import QtQuick
import Qt.labs.platform as P
import net.sazanami.app

// The tray icon, where the desktop has a tray, while sharing goes on with the window closed: Open, Quit.
P.SystemTrayIcon {
    id: tray
    signal openRequested()
    signal quitRequested()
    visible: available
    icon.source: "qrc:/sazanami/icon.png"
    tooltip: "Sazanami"
    menu: P.Menu {
        P.MenuItem { text: "Open"; onTriggered: tray.openRequested() }
        P.MenuItem { text: "Quit"; onTriggered: tray.quitRequested() }
    }
    onActivated: (reason) => {
        if (reason === P.SystemTrayIcon.Trigger || reason === P.SystemTrayIcon.DoubleClick) tray.openRequested();
    }
}
