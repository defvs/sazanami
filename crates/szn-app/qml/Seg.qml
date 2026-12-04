import QtQuick
import QtQuick.Controls
import net.sazanami.app

// Buttons of which one is on. `choices`: [value, label] pairs.
Row {
    id: s
    property var choices: []
    property var value
    signal picked(var value)
    spacing: -1
    Repeater {
        model: s.choices
        Button {
            id: b
            required property var modelData
            required property int index
            readonly property bool on: modelData[0] === s.value
            checkable: false
            focusPolicy: Qt.StrongFocus
            palette.button: on ? Theme.midlight : Theme.button
            topPadding: 5
            bottomPadding: 5
            leftPadding: 12
            rightPadding: 12
            onClicked: { s.value = modelData[0]; s.picked(modelData[0]); }
            Keys.onReturnPressed: clicked()
            contentItem: PText {
                text: b.modelData[1]
                font.weight: b.on ? Font.DemiBold : Font.Normal
                horizontalAlignment: Text.AlignHCenter
                verticalAlignment: Text.AlignVCenter
            }
            Accessible.role: Accessible.RadioButton
            Accessible.checked: on
            Accessible.name: modelData[1]
        }
    }
}
