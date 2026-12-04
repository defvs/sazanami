import QtQuick
import QtQuick.Layouts
import net.sazanami.app

// Labelled facts, one per row: `rows` of [label, value] or [label, value, tone] (tone "ok" or "bad"); rows with an
// empty value are left out.
GridLayout {
    id: f
    property var rows: []
    readonly property var shown: rows.filter((r) => r[1] !== null && r[1] !== undefined && r[1] !== "" && !(Array.isArray(r[1]) && !r[1].length))
    columns: 2
    columnSpacing: 14
    rowSpacing: 2
    Layout.fillWidth: true
    Repeater {
        model: f.shown.length * 2
        PText {
            required property int index
            readonly property var row: f.shown[Math.floor(index / 2)]
            readonly property bool key: index % 2 === 0
            text: row ? (key ? row[0] : (Array.isArray(row[1]) ? row[1].join(", ") : String(row[1]))) : ""
            color: key ? Theme.muted : !row ? Theme.text : row[2] === "ok" ? Theme.ok : row[2] === "bad" ? Theme.danger : Theme.text
            wrapMode: key ? Text.NoWrap : Text.Wrap
            Layout.fillWidth: !key
            Layout.alignment: Qt.AlignTop
        }
    }
}
