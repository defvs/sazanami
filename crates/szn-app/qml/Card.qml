import QtQuick
import QtQuick.Layouts

// A release in a grid: cover, title, artist, and a line of facts. Opens the release page.
Item {
    id: card
    property var release: ({})
    readonly property var r: release || {}
    implicitHeight: col.implicitHeight
    activeFocusOnTab: true
    Accessible.role: Accessible.Link
    Accessible.name: (r.title || "") + ", " + (r.artist || "")
    Keys.onReturnPressed: open()
    Keys.onEnterPressed: open()
    Keys.onSpacePressed: open()
    function open() { if (r.record) App.go("/release/" + r.record); }

    readonly property string year: (r.date || "").slice(0, 4)
    readonly property string bits: [year, App.kinds[r.kind] || ""].filter((x) => x).join(" · ")
    readonly property string cls: r.author && r.author.class && r.author.class !== "followed" ? r.author.class : ""
    readonly property bool held: !!r.tracks && r.held_tracks === r.tracks

    Column {
        id: col
        width: card.width
        spacing: 3
        Item {
            id: coverBox
            width: col.width
            height: col.width
            Cover {
                id: cover
                anchors.fill: parent
                blob: card.r.thumb || ""
                seed: card.r.version || card.r.record || ""
                title: card.r.title || ""
            }
            Rectangle {
                anchors.fill: parent
                anchors.margins: -3
                radius: 6
                color: "transparent"
                border.color: Theme.accent
                border.width: 2
                visible: hover.containsMouse || card.activeFocus
            }
        }
        PText {
            id: titleT
            width: col.width
            text: card.r.title || ""
            font.weight: Font.DemiBold
            wrapMode: Text.Wrap
            maximumLineCount: 2
            elide: Text.ElideRight
            topPadding: 3
        }
        PText {
            id: artistT
            width: col.width
            text: card.r.artist || ""
            color: Theme.muted
            elide: Text.ElideRight
        }
        Flow {
            width: col.width
            spacing: 6
            visible: card.cls !== "" || card.bits !== "" || card.held
            ClassBadge { cls: card.cls }
            PText {
                text: card.bits
                visible: text !== ""
                color: Theme.muted
                font.pixelSize: Theme.tiny
            }
            Badge {
                visible: card.held
                text: "in your folders"
            }
        }
    }
    MouseArea {
        id: hover
        width: col.width
        height: coverBox.height + titleT.height + artistT.height + 2 * col.spacing
        hoverEnabled: true
        cursorShape: Qt.PointingHandCursor
        onClicked: card.open()
    }
}
