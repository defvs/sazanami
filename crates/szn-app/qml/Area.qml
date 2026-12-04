import QtQuick
import QtQuick.Controls
import net.sazanami.app

// A text box of several lines (plain text).
TextArea {
    id: a
    property string hint: ""
    placeholderText: ""
    textFormat: TextEdit.PlainText
    wrapMode: TextEdit.Wrap
    color: Theme.text
    selectionColor: Theme.selection
    selectedTextColor: Theme.text
    font.pixelSize: Theme.px
    selectByMouse: true
    focusPolicy: Qt.StrongFocus
    PText {
        x: a.leftPadding
        y: a.topPadding
        width: a.width - a.leftPadding - a.rightPadding
        text: a.hint
        color: Theme.muted
        elide: Text.ElideRight
        visible: a.text === "" && !a.preeditText
    }
    Accessible.name: hint
}
