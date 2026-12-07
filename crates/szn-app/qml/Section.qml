import QtQuick
import QtQuick.Layouts
import net.sazanami.app

// A part of a page: a line, its title with the number of items, "Show all" when there are more than shown, then
// what it holds (its children).
ColumnLayout {
    id: s
    property string title: ""
    property int count: -1
    property bool more: false
    property bool line: true
    property bool header: true
    signal expand()
    spacing: 8

    Rectangle {
        visible: s.line
        Layout.fillWidth: true
        Layout.topMargin: 6
        implicitHeight: 1
        color: Theme.line
    }
    RowLayout {
        visible: s.header
        Layout.fillWidth: true
        spacing: 8
        Link {
            objectName: "section-title"
            text: s.title
            active: s.more
            color: Theme.windowText
            font.bold: true
            font.pixelSize: Theme.big
            onClicked: s.expand()
        }
        T {
            visible: s.count >= 0
            text: Fmt.count(s.count)
            muted: true
        }
        Item { Layout.fillWidth: true }
        Link {
            objectName: "show-all"
            visible: s.more
            text: "Show all"
            onClicked: s.expand()
        }
    }
}
