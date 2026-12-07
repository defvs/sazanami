import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import net.sazanami.app

// Before the app is connected: the local node starting (the app starts its daemon when none runs), or why it could
// not connect. A data folder without a node shows the first-start setup instead (Setup.qml).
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
                text: v.st === "starting" ? "Starting the node"
                    : v.st === "failed" ? "Not connected"
                    : ""
            }
            Msg {
                text: v.st === "failed" ? Backend.problem : ""
            }
            Facts {
                rows: [["Data folder", Backend.dataDir]]
            }
            Btn {
                objectName: "retry"
                text: "Try again"
                visible: v.st === "failed"
                onClicked: Backend.connectLocal()
            }
        }
    }
}
