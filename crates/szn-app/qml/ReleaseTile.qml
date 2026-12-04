import QtQuick
import net.sazanami.app

// A release in a grid: its cover with its mark, its title, artist and year. Click opens it; right click, its menu.
Item {
    id: t
    property var release: null
    property real size: 148
    readonly property var r: release
    objectName: "release-tile"
    width: size
    height: size + 6 + Theme.rowH * 2
    activeFocusOnTab: true
    Accessible.role: Accessible.Button
    Accessible.name: r ? (r.title || "") : ""
    Keys.onReturnPressed: Nav.open("release", r.id)
    Keys.onEnterPressed: Nav.open("release", r.id)
    Keys.onMenuPressed: Nav.releaseMenu(r, t, 0, t.size)

    Rectangle {
        x: -3
        y: -3
        width: t.size + 6
        height: t.size + 6
        color: "transparent"
        border.color: Theme.highlight
        border.width: 2
        visible: t.activeFocus || hh.hovered
        opacity: t.activeFocus ? 1 : 0.45
    }
    CoverImg {
        width: t.size
        height: t.size
        release: t.r
    }
    T {
        objectName: "tile-title"
        y: t.size + 5
        width: t.size
        text: t.r ? (t.r.title || "") : ""
    }
    T {
        objectName: "tile-sub"
        y: t.size + 5 + Theme.rowH * 0.95
        width: t.size
        muted: true
        text: t.r ? (t.r.artist || "") + (t.r.year ? " · " + t.r.year : "") : ""
    }
    // Hover through a handler, so that the mark on the cover still gets it for its hover text.
    HoverHandler {
        id: hh
        cursorShape: Qt.PointingHandCursor
    }
    TapHandler {
        acceptedButtons: Qt.LeftButton
        onTapped: Nav.open("release", t.r.id)
    }
    TapHandler {
        acceptedButtons: Qt.RightButton
        onTapped: (point) => Nav.releaseMenu(t.r, t, point.position.x, point.position.y)
    }
}
