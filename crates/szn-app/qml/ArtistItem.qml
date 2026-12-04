import QtQuick
import net.sazanami.app

// An artist in a grid: their picture, name and how many releases.
Item {
    id: t
    property var artist: null
    property real size: 148
    objectName: "artist-tile"
    width: size
    height: size + 6 + Theme.rowH * 2
    activeFocusOnTab: true
    Accessible.role: Accessible.Button
    Accessible.name: artist ? (artist.name || "") : ""
    Keys.onReturnPressed: Nav.open("artist", artist.name)
    Keys.onEnterPressed: Nav.open("artist", artist.name)

    Rectangle {
        x: -3
        y: -3
        width: t.size + 6
        height: t.size + 6
        radius: Math.round(t.size * 0.12) + 3
        color: "transparent"
        border.color: Theme.highlight
        border.width: 2
        visible: t.activeFocus || ma.containsMouse
        opacity: t.activeFocus ? 1 : 0.45
    }
    ArtistTile {
        width: t.size
        height: t.size
        artist: t.artist
        back: Theme.window
    }
    T {
        objectName: "tile-title"
        y: t.size + 5
        width: t.size
        text: t.artist ? (t.artist.name || "") : ""
    }
    T {
        objectName: "tile-sub"
        y: t.size + 5 + Theme.rowH * 0.95
        width: t.size
        muted: true
        text: Fmt.artistFacts(t.artist)
    }
    MouseArea {
        id: ma
        anchors.fill: parent
        hoverEnabled: true
        cursorShape: Qt.PointingHandCursor
        onClicked: Nav.open("artist", t.artist.name)
    }
}
