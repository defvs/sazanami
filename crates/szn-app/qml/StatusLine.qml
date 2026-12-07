import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import net.sazanami.app

// The status bar: a spinner while feeds sync, the last error, the peers connected, the download and upload rates
// (`/api/status`).
Rectangle {
    id: sb
    readonly property var st: App.status || ({})
    readonly property bool net: !!st.net && st.net.running !== false
    readonly property int peers: net ? (Number(st.net.connected) || 0) : 0
    // A sync asked from the menu is running.
    property bool asked: false
    readonly property bool syncing: asked || (net && st.net.syncing === true)
    implicitHeight: Theme.rowH + 2
    color: Theme.window
    Rectangle { width: parent.width; height: 1; color: Theme.line }

    RowLayout {
        anchors.fill: parent
        anchors.leftMargin: 8
        anchors.rightMargin: 8
        spacing: 12
        BusyIndicator {
            id: spin
            objectName: "status-syncing"
            visible: sb.syncing
            running: visible
            padding: 0
            Layout.preferredWidth: 16
            Layout.preferredHeight: 16
            HoverHandler { id: spinHover }
            Tip { parent: spin; text: "Syncing feeds"; shown: spinHover.hovered }
        }
        T {
            objectName: "status-message"
            Layout.fillWidth: true
            text: App.message
            color: App.messageBad ? Theme.bad : Theme.windowText
            MouseArea {
                anchors.fill: parent
                enabled: App.message !== ""
                onClicked: App.message = ""
            }
        }
        Rectangle { implicitWidth: 1; Layout.fillHeight: true; Layout.margins: 4; color: Theme.line }
        T {
            objectName: "status-peers"
            text: sb.net ? Fmt.plural(sb.peers, "peer", "peers") : "Offline"
            muted: !sb.net
            font.features: { "tnum": 1 }
        }
        Rectangle { implicitWidth: 1; Layout.fillHeight: true; Layout.margins: 4; color: Theme.line }
        Row {
            spacing: 4
            Icon { name: "download"; size: 12; color: Theme.ok; anchors.verticalCenter: parent.verticalCenter }
            T {
                objectName: "status-down"
                text: Fmt.speed(sb.st.down_rate) || "0 B/s"
                font.features: { "tnum": 1 }
                width: 78
            }
        }
        Row {
            spacing: 4
            Icon { name: "upload"; size: 12; color: Theme.barUp; anchors.verticalCenter: parent.verticalCenter }
            T {
                objectName: "status-up"
                text: Fmt.speed(sb.st.up_rate) || "0 B/s"
                font.features: { "tnum": 1 }
                width: 78
            }
        }
    }
}
