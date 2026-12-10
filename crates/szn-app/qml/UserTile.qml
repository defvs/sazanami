import QtQuick
import net.sazanami.app

// A user in a grid: their picture, name and how this node knows them; the group mark on the picture for a member of
// the node's groups.
Item {
    id: t
    property var user: null
    property real size: 112
    readonly property var u: user
    objectName: "user-tile"
    width: size + 24
    height: size + 6 + Theme.rowH * 2
    activeFocusOnTab: true
    Accessible.role: Accessible.Button
    Accessible.name: Fmt.userName(u)
    Keys.onReturnPressed: Nav.open("user", u.key)
    Keys.onEnterPressed: Nav.open("user", u.key)

    Rectangle {
        x: 12 - 3
        y: -3
        width: t.size + 6
        height: t.size + 6
        radius: width / 2
        color: "transparent"
        border.color: Theme.highlight
        border.width: 2
        visible: t.activeFocus || ma.containsMouse
        opacity: t.activeFocus ? 1 : 0.45
    }
    Avatar {
        x: 12
        width: t.size
        height: t.size
        user: t.u
    }
    T {
        objectName: "tile-title"
        y: t.size + 5
        width: t.width
        horizontalAlignment: Text.AlignHCenter
        text: Fmt.userName(t.u)
        font.family: t.u && !t.u.name ? Theme.mono : Theme.font.family
    }
    T {
        objectName: "tile-sub"
        y: t.size + 5 + Theme.rowH * 0.95
        width: t.width
        horizontalAlignment: Text.AlignHCenter
        muted: true
        text: Fmt.userClass(t.u)
    }
    MouseArea {
        id: ma
        anchors.fill: parent
        hoverEnabled: true
        cursorShape: Qt.PointingHandCursor
        onClicked: Nav.open("user", t.u.key)
    }
    Mark {
        objectName: "user-mark"
        x: 12 + t.size - width
        y: t.size - height
        groups: t.u ? t.u.groups || [] : []
        size: Math.max(18, Math.round(t.size * 0.22))
    }
}
