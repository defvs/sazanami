import QtQuick
import QtQuick.Layouts

// Releases as a grid of cards, as many columns as fit.
Flow {
    id: g
    property var releases: []
    property real minCard: 150
    readonly property int columns: Math.max(2, Math.floor((width + spacing) / (minCard + spacing)))
    readonly property real cardWidth: Math.floor((width - (columns - 1) * spacing) / columns)
    Layout.fillWidth: true
    spacing: 16
    Repeater {
        model: g.releases
        Card {
            required property var modelData
            release: modelData
            width: g.cardWidth
        }
    }
}
