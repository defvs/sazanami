import QtQuick
import net.sazanami.app

// A table cell. Kinds and their values:
//   text, muted   a string
//   num           a number or string, right-aligned, figures of one width
//   path          a string, cut in the middle when it does not fit (a folder or file path)
//   link          {text, target} or a string (its own target); no target: plain text
//   parts         [[text, target or null], …]: links and text on one line (artists of a credit)
//   progress      {frac 0–1, color, text}
//   mark          a class ("net", "own", …) or {cls, groups}: its mark, with its meaning on hover
//   cover         a release row: its cover
//   avatar        a user row: their picture
//   state         {icon, color, text}
//   custom        `component`, given `value`, `row`, `fg` and `selected` when it has them
Item {
    id: c
    property string kind: "text"
    property string align: ""
    property var value
    property var row
    property color fg: Theme.windowText
    property bool selected: false
    property Component component: null
    signal link(var target)
    clip: true

    readonly property string text: {
        const v = value;
        if (v === null || v === undefined) return "";
        if (Array.isArray(v)) return v.map((p) => p[0]).join("");
        if (typeof v === "object") return String(v.text === undefined ? "" : v.text);
        return String(v);
    }
    readonly property int hAlign: align === "right" || (kind === "num" && align === "") ? Text.AlignRight
        : align === "center" ? Text.AlignHCenter : Text.AlignLeft

    Loader {
        id: l
        anchors.fill: parent
        anchors.leftMargin: 6
        anchors.rightMargin: 6
        sourceComponent: ({ text: plain, muted: plain, num: plain, path: plain, link: linkC, parts: partsC, progress: progressC,
            mark: markC, cover: coverC, avatar: avatarC, state: stateC, custom: c.component })[c.kind] || plain
        onLoaded: {
            if (c.kind !== "custom" || !item) return;
            if ("value" in item) item.value = Qt.binding(() => c.value);
            if ("row" in item) item.row = Qt.binding(() => c.row);
            if ("fg" in item) item.fg = Qt.binding(() => c.fg);
            if ("selected" in item) item.selected = Qt.binding(() => c.selected);
        }
    }

    Component {
        id: plain
        T {
            objectName: "cell-text"
            text: c.text
            verticalAlignment: Text.AlignVCenter
            horizontalAlignment: c.hAlign
            color: c.kind === "muted" && !c.selected ? Theme.muted : c.fg
            elide: c.kind === "path" ? Text.ElideMiddle : Text.ElideRight
            font.features: c.kind === "num" ? { "tnum": 1 } : {}
        }
    }
    Component {
        id: linkC
        Item {
            readonly property var target: c.value !== null && typeof c.value === "object" ? c.value.target : c.value
            Link {
                objectName: "cell-link"
                anchors.verticalCenter: parent.verticalCenter
                x: c.hAlign === Text.AlignRight ? parent.width - width : 0
                width: Math.min(implicitWidth, parent.width)
                text: c.text
                active: parent.target !== null && parent.target !== undefined && parent.target !== ""
                color: c.selected ? c.fg : active ? Theme.link : c.fg
                onClicked: c.link(parent.target)
            }
        }
    }
    Component {
        id: partsC
        Row {
            id: partsRow
            readonly property var parts: Array.isArray(c.value) ? c.value : []
            clip: true
            Repeater {
                model: partsRow.parts
                // The part that reaches the cell's edge is cut with "…".
                delegate: Link {
                    required property var modelData
                    objectName: "cell-part"
                    width: Math.max(0, Math.min(implicitWidth, partsRow.width - x))
                    height: c.height
                    verticalAlignment: Text.AlignVCenter
                    text: modelData[0]
                    active: modelData[1] !== null && modelData[1] !== undefined && modelData[1] !== ""
                    color: c.selected ? c.fg : active ? Theme.link : c.fg
                    elide: Text.ElideRight
                    onClicked: c.link(modelData[1])
                }
            }
        }
    }
    Component {
        id: progressC
        Item {
            readonly property var v: c.value || ({})
            // No bar for a row without a value (an upload has nothing to measure against).
            visible: c.value !== null && typeof c.value === "object"
            Rectangle {
                anchors.fill: parent
                anchors.topMargin: 3
                anchors.bottomMargin: 3
                color: Theme.base
                border.color: Theme.frame
                Rectangle {
                    id: bar
                    x: 1
                    y: 1
                    height: parent.height - 2
                    width: Math.max(0, Math.min(1, Number(parent.parent.v.frac) || 0)) * (parent.width - 2)
                    color: parent.parent.v.color || Theme.barRun
                }
                // The text in the window's colour over the empty part, in white over the bar.
                PText {
                    id: label
                    objectName: "cell-progress"
                    anchors.centerIn: parent
                    text: parent.parent.v.text || ""
                    font.pixelSize: Theme.small
                    font.features: { "tnum": 1 }
                }
                Item {
                    x: bar.x
                    y: bar.y
                    width: bar.width
                    height: bar.height
                    clip: true
                    PText {
                        x: label.x - parent.x
                        y: label.y - parent.y
                        text: label.text
                        color: "#ffffff"
                        font: label.font
                    }
                }
            }
        }
    }
    Component {
        id: markC
        Item {
            Mark {
                anchors.centerIn: parent
                cls: typeof c.value === "string" ? c.value : c.value ? c.value.cls || "" : ""
                groups: c.value && typeof c.value === "object" ? c.value.groups || [] : []
                onCover: false
                size: 14
                color: c.fg
            }
        }
    }
    Component {
        id: coverC
        Item {
            CoverImg {
                anchors.centerIn: parent
                width: Math.min(parent.width, c.height - 4)
                height: width
                release: c.value
                marked: false
            }
        }
    }
    Component {
        id: avatarC
        Item {
            Avatar {
                anchors.centerIn: parent
                width: Math.min(parent.width, c.height - 4)
                height: width
                user: c.value
            }
        }
    }
    Component {
        id: stateC
        Row {
            readonly property var v: c.value || ({})
            spacing: 5
            Icon {
                anchors.verticalCenter: parent.verticalCenter
                visible: !!parent.v.icon
                name: parent.v.icon || ""
                color: c.selected ? c.fg : (parent.v.color || Theme.windowText)
                color2: c.selected ? Theme.highlight : Theme.base
                size: 14
            }
            T {
                objectName: "cell-state"
                height: c.height
                width: Math.min(implicitWidth, c.width - 30)
                verticalAlignment: Text.AlignVCenter
                text: parent.v.text || ""
                color: c.fg
            }
        }
    }
}
