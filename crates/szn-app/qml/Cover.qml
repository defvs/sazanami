import QtQuick
import net.sazanami.app

// A cover, scan or avatar from the node (`blob`: its file's hash), or a coloured square with the title's first
// letter while there is none.
Item {
    id: c
    property string blob: ""
    property string seed: ""
    property string title: ""
    // Cropped to fill the item, else fitted inside it.
    property bool fill: true
    property real radius: 4
    readonly property bool shown: pic.status === "ready"
    readonly property real dpr: Screen.devicePixelRatio > 0 ? Screen.devicePixelRatio : 1

    Rectangle {
        anchors.fill: parent
        visible: !c.shown
        radius: c.radius
        color: Theme.placeholders[(parseInt((c.seed || "00").slice(0, 2), 16) || 0) % 8]
        PText {
            anchors.centerIn: parent
            text: (Array.from((c.title || "").trim())[0] || "").toUpperCase()
            font.pixelSize: Math.max(10, Math.round(c.height * 0.38))
            color: Theme.muted
        }
    }
    Picture {
        id: pic
        anchors.fill: parent
        blob: /^[0-9a-f]{64}$/.test(c.blob) ? c.blob : ""
        fill: c.fill
        // Asked for in steps, so resizing the window does not scale the picture again at every pixel.
        pw: Math.ceil(c.width * c.dpr / 32) * 32
        ph: Math.ceil(c.height * c.dpr / 32) * 32
    }
}
