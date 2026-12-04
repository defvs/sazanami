import QtQuick
import QtQuick.Layouts
import net.sazanami.app

// A framed box of content (a column).
Rectangle {
    id: p
    default property alias content: col.data
    property alias spacing: col.spacing
    property real padding: Theme.pad
    Layout.fillWidth: true
    implicitWidth: col.implicitWidth + 2 * padding
    implicitHeight: col.implicitHeight + 2 * padding
    // Dark fields are wells darker than the window, as dark as the base: on the base they would not show.
    color: Theme.dark ? Theme.window : Theme.surface
    border.color: Theme.border
    radius: 2
    ColumnLayout {
        id: col
        x: p.padding
        y: p.padding
        width: p.width - 2 * p.padding
        spacing: Theme.gap
    }
}
