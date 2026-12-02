import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import net.sazanami.app

// Before the app is connected: the local node's state (with the offer to start its daemon), or a login link to a
// node elsewhere.
Flickable {
    id: v
    contentHeight: Math.max(height, box.implicitHeight + 80)
    clip: true
    boundsBehavior: Flickable.StopAtBounds
    readonly property string st: Backend.state
    readonly property bool busy: st === "unknown" || st === "starting"

    ColumnLayout {
        id: box
        width: Math.min(560, v.width - 40)
        x: (v.width - width) / 2
        y: Math.max(40, (v.height - implicitHeight) / 2.5)
        spacing: Theme.gap * 1.5

        Row {
            spacing: 10
            Image {
                source: "qrc:/sazanami/icon.png"
                width: 40
                height: 40
                sourceSize.width: 64
                sourceSize.height: 64
                mipmap: true
                anchors.verticalCenter: parent.verticalCenter
            }
            PText {
                text: "Sazanami"
                font.pixelSize: Theme.h1
                font.weight: Font.DemiBold
                anchors.verticalCenter: parent.verticalCenter
            }
        }

        BusyIndicator {
            objectName: "connecting"
            visible: v.busy
            running: visible
        }

        Panel {
            visible: !v.busy || v.st === "starting"
            objectName: "local-node"
            Heading {
                level: 3
                Layout.fillWidth: true
                text: App.loggedOut ? "Logged out"
                    : v.st === "no-node" ? "No node in this folder"
                    : v.st === "not-running" ? "The node is not running"
                    : v.st === "starting" ? "Starting the node"
                    : v.st === "failed" ? "Not connected"
                    : ""
            }
            Msg {
                text: v.st === "failed" && !App.loggedOut ? Backend.problem : ""
            }
            Facts {
                visible: !App.loggedOut
                rows: [["Data folder", Backend.dataDir]]
            }
            Muted {
                visible: v.st === "no-node" && !App.loggedOut
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                text: "Create one with szn init."
            }
            Muted {
                visible: App.loggedOut
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                text: "Run szn ui for a new login link."
            }
            RowLayout {
                visible: !App.loggedOut && (v.st === "not-running" || v.st === "failed" || v.st === "starting")
                spacing: 8
                Btn {
                    objectName: "start"
                    text: "Start"
                    primary: true
                    visible: v.st !== "failed" || Backend.remote === ""
                    busy: v.st === "starting"
                    onClicked: Backend.startDaemon()
                }
                Btn {
                    objectName: "retry"
                    text: "Try again"
                    visible: v.st === "failed" || v.st === "not-running"
                    enabled: v.st !== "starting"
                    onClicked: Backend.connectLocal()
                }
            }
        }

        Panel {
            visible: !v.busy
            Heading { level: 3; text: "Another node"; Layout.fillWidth: true }
            RowLayout {
                Layout.fillWidth: true
                spacing: 8
                Field {
                    id: link
                    objectName: "login-link"
                    Layout.fillWidth: true
                    hint: "Login link from szn ui"
                    onAccepted: go.clicked()
                }
                Btn {
                    id: go
                    objectName: "login"
                    text: "Connect"
                    enabled: link.text.trim() !== ""
                    onClicked: { App.loggedOut = false; Backend.connectLink(link.text.trim()); link.text = ""; }
                }
            }
        }
    }
}
