import QtQuick
import QtQuick.Controls

// A drop-down list of plain-text choices. `model` is a list of [value, label] pairs; `value` the one chosen.
ComboBox {
    id: c
    property var choices: []
    property var value
    signal picked(var value)
    model: choices
    textRole: ""
    currentIndex: Math.max(0, choices.findIndex((x) => x[0] === value))
    displayText: choices.length ? (choices[Math.max(0, choices.findIndex((x) => x[0] === value))] || ["", ""])[1] : ""
    focusPolicy: Qt.StrongFocus
    onActivated: (i) => { c.value = c.choices[i][0]; c.picked(c.value); }
    contentItem: PText {
        leftPadding: 8
        rightPadding: c.indicator.width + c.spacing
        text: c.displayText
        verticalAlignment: Text.AlignVCenter
        elide: Text.ElideRight
        opacity: c.enabled ? 1 : 0.5
    }
    delegate: ItemDelegate {
        id: d
        required property var modelData
        required property int index
        width: ListView.view ? ListView.view.width : implicitWidth
        highlighted: c.highlightedIndex === index
        contentItem: PText {
            text: d.modelData[1]
            elide: Text.ElideRight
            font.weight: d.modelData[0] === c.value ? Font.DemiBold : Font.Normal
            color: d.highlighted ? Theme.text : Theme.text
        }
        background: Rectangle { color: d.highlighted ? Theme.selection : Theme.surface }
    }
    Accessible.name: displayText
}
