import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import net.sazanami.app

// The General tab of a download or upload: facts in two columns, the names muted. `rows` of [name, value, how], `how`
// "" (text), "link" (`opened`), "bad" or "warn" (coloured).
ScrollView {
    id: g
    property var rows: []
    property real nameWidth: 120
    signal opened(int index)
    clip: true
    contentWidth: availableWidth

    GridLayout {
        width: g.availableWidth - 16
        x: 8
        y: 8
        columns: 2
        columnSpacing: 14
        rowSpacing: 3
        Repeater {
            model: g.rows.length * 2
            Item {
                id: c
                required property int index
                readonly property var row: g.rows[Math.floor(index / 2)] || ["", ""]
                readonly property bool name: index % 2 === 0
                objectName: name ? "fact-name" : "fact-value"
                Layout.fillWidth: !name
                Layout.preferredWidth: name ? g.nameWidth : -1
                Layout.minimumWidth: name ? g.nameWidth : 40
                implicitHeight: Theme.rowH - 2
                T {
                    anchors.fill: parent
                    visible: c.name || c.row[2] !== "link"
                    verticalAlignment: Text.AlignVCenter
                    text: c.name ? c.row[0] : String(c.row[1] === undefined || c.row[1] === null ? "" : c.row[1])
                    elide: c.name ? Text.ElideRight : Text.ElideMiddle
                    color: c.name ? Theme.muted : c.row[2] === "bad" ? Theme.bad : c.row[2] === "warn" ? Theme.warn : Theme.windowText
                }
                Link {
                    anchors.verticalCenter: parent.verticalCenter
                    width: Math.min(implicitWidth, parent.width)
                    visible: !c.name && c.row[2] === "link"
                    text: c.row[1] || ""
                    onClicked: g.opened(Math.floor(c.index / 2))
                }
            }
        }
    }
}
