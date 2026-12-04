import QtQuick
import QtQuick.Controls
import net.sazanami.app

// A tool bar button: a drawn icon with its text beside it, or alone (`iconOnly`: the text shows on hover).
ToolButton {
    id: b
    property string iconName: ""
    property bool iconOnly: false
    property color iconColor: Theme.windowText
    property real iconSize: 14
    focusPolicy: Qt.StrongFocus
    Accessible.name: text
    Keys.onReturnPressed: clicked()
    Keys.onEnterPressed: clicked()
    contentItem: Row {
        spacing: 5
        opacity: b.enabled ? 1 : 0.4
        Icon {
            anchors.verticalCenter: parent.verticalCenter
            visible: b.iconName !== ""
            name: b.iconName
            size: b.iconSize
            color: b.iconColor
        }
        PText {
            anchors.verticalCenter: parent.verticalCenter
            visible: !b.iconOnly
            text: b.text
        }
    }
    Tip {
        text: b.text
        shown: b.iconOnly && b.hovered && b.enabled
    }
}
