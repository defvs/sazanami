import QtQuick

// An entry of the side bar.
Rectangle {
    id: n
    property string text: ""
    property string to: "/"
    property bool on: false
    implicitHeight: label.implicitHeight + 12
    radius: Theme.radius
    color: on ? Theme.surface2 : area.containsMouse ? Qt.alpha(Theme.surface2, 0.6) : "transparent"
    activeFocusOnTab: true
    Accessible.role: Accessible.PageTab
    Accessible.name: text
    Accessible.selected: on
    Keys.onReturnPressed: App.go(to)
    Keys.onEnterPressed: App.go(to)
    Keys.onSpacePressed: App.go(to)
    PText {
        id: label
        x: 10
        anchors.verticalCenter: parent.verticalCenter
        width: n.width - 20
        text: n.text
        elide: Text.ElideRight
        color: n.on ? Theme.text : Theme.muted
        font.weight: n.on ? Font.DemiBold : Font.Normal
    }
    MouseArea {
        id: area
        anchors.fill: parent
        hoverEnabled: true
        cursorShape: Qt.PointingHandCursor
        onClicked: App.go(n.to)
    }
    FocusRing { target: n }
}
