import QtQuick
import QtQuick.Shapes
import net.sazanami.app

// Small icons drawn here (on a 16 × 16 grid), so that no icon theme or font glyph is needed. `color` draws the icon;
// `color2` the marks inside it (the "!" of a warning, the cross of an error): the colour under it.
Item {
    id: i
    property string name: ""
    property color color: Theme.windowText
    property color color2: Theme.base
    property real size: 16
    implicitWidth: size
    implicitHeight: size
    // The software renderer (the offscreen tests) lets a Shape through clips; a layer is clipped like an image.
    layer.enabled: GraphicsInfo.api === GraphicsInfo.Software
    layer.smooth: true

    readonly property string ring: "M8 1.5 A6.5 6.5 0 1 0 8 14.5 A6.5 6.5 0 1 0 8 1.5 Z"
    readonly property string speaker: "M2 6 H5 L9 2.5 V13.5 L5 10 H2 Z"
    // [filled, stroked, filled in color2, stroked in color2, stroke width]
    readonly property var shapes: ({
        play: ["M4.5 2.5 L13 8 L4.5 13.5 Z"],
        resume: ["M4.5 2.5 L13 8 L4.5 13.5 Z"],
        pause: ["M4 2.5 H7 V13.5 H4 Z M9 2.5 H12 V13.5 H9 Z"],
        prev: ["M3 2.5 H5 V13.5 H3 Z M13.5 2.5 V13.5 L5.5 8 Z"],
        next: ["M11 2.5 H13 V13.5 H11 Z M2.5 2.5 V13.5 L10.5 8 Z"],
        stop: ["M3.5 3.5 H12.5 V12.5 H3.5 Z"],
        home: ["M8 1.5 L15 8 H13 V14.5 H9.5 V10 H6.5 V14.5 H3 V8 H1 Z"],
        lock: ["M3 7.5 H13 V14.5 H3 Z", "M5.25 7.5 V5.25 A2.75 2.75 0 0 1 10.75 5.25 V7.5", "", "", 1.75],
        folder: ["M1.5 3 H6 L7.5 4.5 H14.5 V13.5 H1.5 Z"],
        person: ["M5 5 A3 3 0 1 0 11 5 A3 3 0 1 0 5 5 Z M2.5 14.5 C2.5 11 5 9.5 8 9.5 C11 9.5 13.5 11 13.5 14.5 Z"],
        // A private group: two people, one behind the other.
        group: ["M3.3 5.6 A2.7 2.7 0 1 0 8.7 5.6 A2.7 2.7 0 1 0 3.3 5.6 Z M0.75 14.5 C0.75 11.6 3 10 6 10 C9 10 11.25 11.6 11.25 14.5 Z M9 4 A2.2 2.2 0 1 0 13.4 4 A2.2 2.2 0 1 0 9 4 Z M10.2 8.75 C10.7 8.55 11.2 8.5 11.6 8.5 C13.8 8.5 15.25 9.8 15.25 12.6 H12.5 C12.3 10.9 11.5 9.6 10.2 8.75 Z"],
        trusted: ["", "M8 1.5 L13.5 3.5 V7.75 C13.5 10.9 11.25 13.3 8 14.5 C4.75 13.3 2.5 10.9 2.5 7.75 V3.5 Z M5.5 8 L7.25 9.75 L10.5 6.25", "", "", 1.5],
        globe: ["", "M8 1.75 A6.25 6.25 0 1 0 8 14.25 A6.25 6.25 0 1 0 8 1.75 Z M1.75 8 H14.25 M8 1.75 C5.4 4.6 5.4 11.4 8 14.25 M8 1.75 C10.6 4.6 10.6 11.4 8 14.25 M3 4.75 H13 M3 11.25 H13", "", "", 1.25],
        filter: ["M1.5 2.5 H14.5 L9.5 8.5 V14 L6.5 12.5 V8.5 Z"],
        plus: ["M7 2.5 H9 V7 H13.5 V9 H9 V13.5 H7 V9 H2.5 V7 H7 Z"],
        up: ["M8 2.5 L13 8.5 H9.5 V13.5 H6.5 V8.5 H3 Z"],
        down: ["M8 13.5 L13 7.5 H9.5 V2.5 H6.5 V7.5 H3 Z"],
        download: ["M6.5 1.5 H9.5 V7 H12.5 L8 11.5 L3.5 7 H6.5 Z M2.5 13 H13.5 V14.75 H2.5 Z"],
        upload: ["M6.5 11 H9.5 V5.5 H12.5 L8 1 L3.5 5.5 H6.5 Z M2.5 13 H13.5 V14.75 H2.5 Z"],
        edit: ["M10.5 2 L14 5.5 L6 13.5 L2 14 L2.5 10 Z"],
        sign: ["M10.5 2 L14 5.5 L6 13.5 L2 14 L2.5 10 Z"],
        dots: ["M2 6.75 H4.5 V9.25 H2 Z M6.75 6.75 H9.25 V9.25 H6.75 Z M11.5 6.75 H14 V9.25 H11.5 Z"],
        warning: ["M8 1.5 L15 14 H1 Z", "", "M7.25 5.5 H8.75 V10 H7.25 Z M7.25 11 H8.75 V12.5 H7.25 Z"],
        error: [i.ring, "", "", "M5.5 5.5 L10.5 10.5 M10.5 5.5 L5.5 10.5", 1.75],
        info: [i.ring, "", "M7.25 7 H8.75 V12 H7.25 Z M7.25 4 H8.75 V5.5 H7.25 Z"],
        done: [i.ring, "", "", "M5 8.25 L7.25 10.5 L11 5.75", 1.75],
        dot: ["M8 4 A4 4 0 1 0 8 12 A4 4 0 1 0 8 4 Z"],
        volume: [i.speaker, "M11 5.5 C12.3 6.8 12.3 9.2 11 10.5 M12.8 3.5 C15 5.8 15 10.2 12.8 12.5", "", "", 1.5],
        mute: [i.speaker, "M11 6 L15 10 M15 6 L11 10", "", "", 1.5],
        note: ["M6 2 H14 V4.5 H8.25 V12.25 C8.25 13.6 7.1 14.6 5.6 14.6 C4.1 14.6 3 13.7 3 12.3 C3 10.9 4.2 9.9 5.6 9.9 C5.75 9.9 5.9 9.92 6 9.95 Z"],
        copy: ["M5.5 5 H14 V14.5 H5.5 Z M2 1.5 H10.5 V3.5 H4 V11 H2 Z"],
        zip: ["M3 1.5 H10 L13 4.5 V14.5 H3 Z", "", "M7 2.5 H8.5 V4 H7 Z M8.5 4 H10 V5.5 H8.5 Z M7 5.5 H8.5 V7 H7 Z M7 8.5 H10 V12 H7 Z"],
        file: ["M3 1.5 H10 L13 4.5 V14.5 H3 Z"],
        trash: ["M6 1.5 H10 V3 H13.5 V4.5 H2.5 V3 H6 Z M3.5 5.5 H12.5 L11.75 14.5 H4.25 Z"],
        sort: ["M4.5 2 L7.5 6 H5.5 V14 H3.5 V6 H1.5 Z M11.5 14 L14.5 10 H12.5 V2 H10.5 V10 H8.5 Z"],
        close: ["", "M4 4 L12 12 M12 4 L4 12", "", "", 1.75],
        back: ["", "M10 3 L5 8 L10 13", "", "", 1.75],
        forward: ["", "M6 3 L11 8 L6 13", "", "", 1.75],
        check: ["", "M3 8.5 L6.5 12 L13 4.5", "", "", 1.75],
        search: ["", "M6.75 2.25 A4.5 4.5 0 1 0 6.75 11.25 A4.5 4.5 0 1 0 6.75 2.25 Z M10.1 10.1 L14 14", "", "", 1.75],
        expand: ["", "M4 6 L8 10 L12 6", "", "", 1.75],
        collapse: ["", "M4 10 L8 6 L12 10", "", "", 1.75],
        refresh: ["M10 1.5 L14.5 2.25 L13.25 6.5 Z", "M13 8 A5 5 0 1 1 11.75 4.5", "", "", 1.75]
    })
    readonly property var shape: shapes[name] || ["", "", "", "", 1.75]

    Shape {
        width: 16
        height: 16
        scale: i.size / 16
        transformOrigin: Item.TopLeft
        preferredRendererType: Shape.CurveRenderer
        ShapePath {
            fillColor: i.shape[0] ? i.color : "transparent"
            strokeColor: "transparent"
            PathSvg { path: i.shape[0] || "M0 0" }
        }
        ShapePath {
            fillColor: "transparent"
            strokeColor: i.shape[1] ? i.color : "transparent"
            strokeWidth: i.shape[4] || 1.75
            capStyle: ShapePath.RoundCap
            joinStyle: ShapePath.RoundJoin
            PathSvg { path: i.shape[1] || "M0 0" }
        }
        ShapePath {
            fillColor: i.shape[2] ? i.color2 : "transparent"
            strokeColor: "transparent"
            PathSvg { path: i.shape[2] || "M0 0" }
        }
        ShapePath {
            fillColor: "transparent"
            strokeColor: i.shape[3] ? i.color2 : "transparent"
            strokeWidth: i.shape[4] || 1.75
            capStyle: ShapePath.RoundCap
            joinStyle: ShapePath.RoundJoin
            PathSvg { path: i.shape[3] || "M0 0" }
        }
    }
}
