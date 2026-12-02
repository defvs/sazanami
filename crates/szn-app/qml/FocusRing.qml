import QtQuick

// The outline drawn around the item with keyboard focus.
Rectangle {
    property Item target
    parent: target
    anchors.fill: parent
    anchors.margins: -3
    radius: 4
    color: "transparent"
    border.color: Theme.accent
    border.width: 2
    visible: target && target.activeFocus
    z: 10
}
