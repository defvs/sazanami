import QtQuick
import QtQuick.Controls
import net.sazanami.app

// A push button: plain text, with a drawn icon before it when `iconName` is set. `highlighted` for the default
// action (Fusion draws it with a highlighted frame; the text stays as it is). A little more room on the sides than
// Fusion's 4 px, so a longer label ("Stop trusting") does not touch the frame.
Button {
    id: b
    horizontalPadding: 10
    property string iconName: ""
    property color iconColor: Theme.windowText
    property real iconSize: 14
    focusPolicy: Qt.StrongFocus
    Accessible.name: text
    Keys.onReturnPressed: clicked()
    Keys.onEnterPressed: clicked()
    contentItem: Item {
        // From the icon's and the text's own widths (not the row's, which follows the button's width).
        implicitWidth: (ic.visible ? ic.width + row.spacing : 0) + label.implicitWidth
        implicitHeight: Math.max(ic.visible ? ic.height : 0, label.implicitHeight)
        Row {
            id: row
            anchors.centerIn: parent
            spacing: 6
            opacity: b.enabled ? 1 : 0.45
            Icon {
                id: ic
                anchors.verticalCenter: parent.verticalCenter
                visible: b.iconName !== ""
                name: b.iconName
                size: b.iconSize
                color: b.iconColor
            }
            T {
                id: label
                anchors.verticalCenter: parent.verticalCenter
                width: Math.max(0, Math.min(implicitWidth, b.availableWidth - (ic.visible ? ic.width + row.spacing : 0)))
                text: b.text.replace(/&(?!&)/g, "")
                font: b.font
                color: Theme.windowText
            }
        }
    }
}
