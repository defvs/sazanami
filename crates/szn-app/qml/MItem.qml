import QtQuick
import QtQuick.Controls
import net.sazanami.app

// A menu item: plain text ("&" marks the key that picks it), a check mark when checkable, its shortcut's text.
MenuItem {
    id: m
    property string shortcutText: ""
    contentItem: Item {
        implicitWidth: label.implicitWidth + (keys.visible ? keys.implicitWidth + 24 : 0) + label.leftPadding
        implicitHeight: label.implicitHeight
        PText {
            id: label
            anchors.left: parent.left
            anchors.right: keys.visible ? keys.left : parent.right
            anchors.verticalCenter: parent.verticalCenter
            leftPadding: m.checkable && m.indicator ? m.indicator.width + m.spacing : 0
            text: m.text.replace(/&(?!&)/g, "").replace(/&&/g, "&")
            elide: Text.ElideRight
            color: m.highlighted ? Theme.highlightedText : m.enabled ? Theme.windowText : Theme.disabledText
        }
        PText {
            id: keys
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter
            visible: m.shortcutText !== ""
            text: m.shortcutText
            color: m.highlighted ? Theme.highlightedText : Theme.muted
        }
    }
}
