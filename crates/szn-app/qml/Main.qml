import QtQuick
import QtQuick.Controls
import net.sazanami.app

// The main window: the first-start setup, the connection screens, or the app once connected (Shell).
Win {
    id: root
    objectName: "root"
    dialog: false
    width: 1180
    height: 780
    minimumWidth: 640
    minimumHeight: 480
    visible: true
    title: "Sazanami"
    property bool quitting: false
    // The first close asks whether to keep sharing (the test driver's quit does not).
    property bool askKeep: true

    // File → Quit and the tray's Quit: the app ends and the local node stops.
    function quit() {
        quitting = true;
        App.ending("quit", false);
        Nav.closeAll();
        Qt.quit();
    }
    // From the tray.
    function reopen() {
        Backend.quitOnClose(true);
        show();
        raise();
        requestActivate();
    }
    onClosing: (close) => {
        if (quitting) return;
        // The first close with the node running asks whether to keep sharing; the answer becomes the setting.
        if (askKeep && App.connected && !App.keepAsked()) {
            close.accepted = false;
            if (!keepAsk.visible) keepAsk.ask("Keep sharing when the window is closed?", [
                { label: "Keep sharing", value: true, primary: true },
                { label: "Quit", value: false }
            ], (v) => {
                if (v === null) return;
                App.setKeepSharing(v);
                Qt.callLater(root.close);
            });
            return;
        }
        Nav.closeAll();
        // With "Keep sharing when the window is closed" and a tray, the app stays there; without a tray it ends and
        // the node goes on.
        if (App.ending("close", !!tray.item && tray.item.available)) Backend.quitOnClose(false);
    }

    Loader {
        anchors.fill: parent
        sourceComponent: App.inSetup || Backend.state === "no-node" ? setup
            : App.connected && App.ready ? shell
            : App.connected ? booting : connect
    }
    Component { id: setup; Setup {} }
    Component { id: shell; Shell { main: root } }
    Component { id: connect; ConnectView {} }
    Component {
        id: booting
        Item {
            BusyIndicator { anchors.centerIn: parent; visible: App.bootError === ""; running: visible }
            Column {
                anchors.centerIn: parent
                width: Math.min(520, parent.width - 40)
                spacing: Theme.gap * 1.5
                visible: App.bootError !== ""
                Msg {
                    width: parent.width
                    text: App.bootError
                }
                Btn {
                    objectName: "boot-retry"
                    text: "Try again"
                    onClicked: App.boot()
                }
            }
        }
    }

    // Made only while the setting is on (Linux has a tray only through a desktop's StatusNotifier host).
    Loader {
        id: tray
        active: App.keepSharing
        sourceComponent: Tray {
            onOpenRequested: root.reopen()
            onQuitRequested: root.quit()
        }
    }

    Ask { id: keepAsk; objectName: "keep-ask" }

    Loader {
        // Test mode only (--control): commands on stdin.
        active: Backend.control
        source: Backend.control ? "Driver.qml" : ""
    }

    Component.onCompleted: Backend.connectLocal()
}
