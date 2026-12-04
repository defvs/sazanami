import QtQuick
import QtQuick.Shapes
import net.sazanami.app

// An artist's picture: a rounded square of up to four of their covers (a coloured square without any).
Item {
    id: t
    property var artist: null
    // The colour around it (painted over the corners).
    property color back: Theme.window
    readonly property var covers: artist && artist.covers ? artist.covers.filter((c) => /^[0-9a-f]{64}$/.test(c || "")) : []
    readonly property int shown: covers.length >= 4 ? 4 : covers.length >= 2 ? 2 : covers.length
    readonly property real radius: Math.round(width * 0.12)
    readonly property real dpr: Screen.devicePixelRatio > 0 ? Screen.devicePixelRatio : 1

    Rectangle {
        anchors.fill: parent
        color: Theme.placeholderFor(t.artist ? t.artist.name : "")
        PText {
            anchors.centerIn: parent
            visible: t.shown === 0
            text: Fmt.initials(t.artist ? t.artist.name : "", "")
            font.pixelSize: Math.max(9, Math.round(t.height * 0.32))
            color: Theme.placeholderText
        }
    }
    Grid {
        anchors.fill: parent
        columns: t.shown >= 2 ? 2 : 1
        Repeater {
            model: t.shown
            delegate: Picture {
                required property int index
                width: t.shown >= 2 ? t.width / 2 : t.width
                height: t.shown >= 4 ? t.height / 2 : t.height
                blob: t.covers[index] || ""
                fill: true
                pw: Math.ceil(width * t.dpr / 32) * 32
                ph: Math.ceil(height * t.dpr / 32) * 32
            }
        }
    }
    // The corners, in the colour around: the square minus a rounded square.
    Shape {
        anchors.fill: parent
        preferredRendererType: Shape.CurveRenderer
        layer.enabled: GraphicsInfo.api === GraphicsInfo.Software
        ShapePath {
            fillColor: t.back
            strokeColor: "transparent"
            fillRule: ShapePath.OddEvenFill
            PathSvg {
                readonly property real w: t.width
                readonly property real h: t.height
                readonly property real r: t.radius
                path: "M0 0 H" + w + " V" + h + " H0 Z M" + r + " 0 H" + (w - r) + " A" + r + " " + r + " 0 0 1 " + w + " " + r
                    + " V" + (h - r) + " A" + r + " " + r + " 0 0 1 " + (w - r) + " " + h + " H" + r + " A" + r + " " + r + " 0 0 1 0 "
                    + (h - r) + " V" + r + " A" + r + " " + r + " 0 0 1 " + r + " 0 Z"
            }
        }
    }
}
