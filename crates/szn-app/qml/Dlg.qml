import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import net.sazanami.app

// A dialog: a title (plain text), optional fields, and buttons (put in `buttons`).
Dialog {
    id: d
    property string heading: ""
    property alias buttons: row.data
    property string error: ""
    readonly property alias buttonRow: row
    default property alias fields: body.data
    modal: true
    parent: Overlay.overlay
    anchors.centerIn: parent
    width: Math.min(Math.max(420, implicitWidth), parent ? parent.width - 40 : 560)
    padding: 18
    topPadding: 8
    closePolicy: Popup.CloseOnEscape
    focus: true
    background: Rectangle {
        color: Theme.window
        border.color: Theme.frame
        radius: 2
    }
    header: PText {
        text: d.heading
        font.pixelSize: Theme.h2
        font.weight: Font.DemiBold
        wrapMode: Text.Wrap
        leftPadding: 18
        rightPadding: 18
        topPadding: 16
        bottomPadding: 4
    }
    contentItem: ColumnLayout {
        spacing: Theme.gap
        ColumnLayout {
            id: body
            Layout.fillWidth: true
            spacing: Theme.gap
            visible: children.length > 0
        }
        Msg {
            text: d.error
            Layout.fillWidth: true
        }
        Flow {
            id: row
            Layout.fillWidth: true
            Layout.topMargin: 6
            spacing: 8
            layoutDirection: Qt.RightToLeft
        }
    }
    Overlay.modal: Rectangle { color: Qt.rgba(0, 0, 0, Theme.dark ? 0.6 : 0.4) }
}
