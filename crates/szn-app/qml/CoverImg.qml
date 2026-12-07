import QtQuick
import net.sazanami.app

// A release's cover (`thumb`: the blob of its picture) with its mark; drawn see-through when the release is here but
// signed by no one. A coloured square with the title's first letter while there is no picture. `release` sets all
// of it from a release row.
Item {
    id: c
    property var release: null
    property string thumb: release ? (release.thumb || "") : ""
    property string cls: release ? (release.class || "") : ""
    property var groups: release ? (release.groups || []) : []
    property string seed: release ? (release.id || "") : ""
    property string title: release ? (release.title || "") : ""
    property bool marked: true
    property real markSize: Math.max(14, Math.min(26, Math.round(width * 0.15)))
    readonly property bool shown: pic.status === "ready"
    readonly property real dpr: Screen.devicePixelRatio > 0 ? Screen.devicePixelRatio : 1
    implicitWidth: 64
    implicitHeight: 64

    Item {
        anchors.fill: parent
        opacity: c.cls === "local" ? Theme.dimmed : 1
        Rectangle {
            anchors.fill: parent
            visible: !c.shown
            color: Theme.placeholderFor(c.seed || c.title)
            PText {
                anchors.centerIn: parent
                text: (Array.from(String(c.title).trim())[0] || "").toUpperCase()
                font.pixelSize: Math.max(9, Math.round(c.height * 0.4))
                color: Theme.placeholderText
            }
        }
        Picture {
            id: pic
            anchors.fill: parent
            blob: /^[0-9a-f]{64}$/.test(c.thumb) ? c.thumb : ""
            fill: true
            // Asked for in steps, so resizing does not decode again at every pixel.
            pw: Math.ceil(c.width * c.dpr / 32) * 32
            ph: Math.ceil(c.height * c.dpr / 32) * 32
        }
        Rectangle {
            anchors.fill: parent
            color: "transparent"
            border.color: Theme.dark ? "#14ffffff" : "#1f000000"
        }
    }
    Mark {
        visible: c.marked && shows
        cls: c.cls
        groups: c.groups
        size: c.markSize
        anchors.top: parent.top
        anchors.right: parent.right
        anchors.margins: Math.max(3, Math.round(c.width * 0.035))
    }
}
