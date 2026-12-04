import QtQuick
import QtQuick.Controls
import net.sazanami.app

// A one-line text field. `hint` shows while it is empty (and names it for screen readers).
TextField {
    id: f
    property string hint: ""
    placeholderText: ""
    color: Theme.text
    selectionColor: Theme.selection
    selectedTextColor: Theme.text
    font.pixelSize: Theme.px
    selectByMouse: true
    focusPolicy: Qt.StrongFocus
    leftPadding: 8
    rightPadding: 8
    inputMethodHints: Qt.ImhNoPredictiveText
    PText {
        x: f.leftPadding
        width: f.width - f.leftPadding - f.rightPadding
        anchors.verticalCenter: parent.verticalCenter
        text: f.hint
        color: Theme.muted
        elide: Text.ElideRight
        visible: f.text === "" && !f.preeditText
    }
    Accessible.name: hint
}
