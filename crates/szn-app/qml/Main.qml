import QtQuick
import QtQuick.Controls
import net.sazanami.app

ApplicationWindow {
    id: root
    objectName: "root"
    width: 1180
    height: 780
    minimumWidth: 640
    minimumHeight: 480
    visible: true
    title: App.title ? App.title + " – Sazanami" : "Sazanami"
    color: Theme.bg

    palette.window: Theme.bg
    palette.windowText: Theme.text
    palette.base: Theme.surface
    palette.alternateBase: Theme.surface2
    palette.text: Theme.text
    palette.button: Theme.surface2
    palette.buttonText: Theme.text
    palette.brightText: Theme.text
    palette.highlight: Theme.accent
    palette.highlightedText: Theme.accentText
    palette.placeholderText: Theme.muted
    palette.toolTipBase: Theme.surface
    palette.toolTipText: Theme.text
    palette.light: Theme.dark ? "#2e3338" : "#ffffff"
    palette.midlight: Theme.dark ? "#2a2e33" : "#f2f3f2"
    palette.mid: Theme.border
    palette.dark: Theme.dark ? "#0c0d0f" : "#b9bdc1"
    palette.shadow: Theme.dark ? "#000000" : "#9a9ea2"
    palette.link: Theme.link

    Loader {
        anchors.fill: parent
        sourceComponent: App.inSetup || (Backend.state === "no-node" && !App.loggedOut) ? setup
            : App.connected && App.ready && !App.loggedOut ? shell
            : App.connected && !App.loggedOut ? booting : connect
    }
    Component { id: setup; Setup {} }
    Component { id: shell; Shell {} }
    Component { id: connect; ConnectView {} }
    Component {
        id: booting
        Item {
            BusyIndicator { anchors.centerIn: parent; visible: App.bootError === ""; running: visible }
            Msg {
                anchors.centerIn: parent
                width: Math.min(520, parent.width - 40)
                text: App.bootError
            }
        }
    }

    Loader {
        // macOS: the system's menu bar, for the app menu's "Install Command Line Tool…" (not offscreen, which has
        // no native menus).
        active: Qt.platform.pluginName === "cocoa"
        source: active ? "MacMenu.qml" : ""
    }

    Loader {
        // Test mode only (--control): commands on stdin.
        active: Backend.control
        source: Backend.control ? "Driver.qml" : ""
    }

    Component.onCompleted: Backend.connectLocal()
}
