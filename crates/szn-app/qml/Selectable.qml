import QtQuick

// Text that can be selected and copied (keys, fingerprints), always as plain text.
TextEdit {
    property bool mono: false
    textFormat: TextEdit.PlainText
    readOnly: true
    selectByMouse: true
    selectByKeyboard: true
    persistentSelection: false
    activeFocusOnTab: false
    wrapMode: TextEdit.WrapAnywhere
    color: Theme.text
    selectionColor: Theme.selection
    selectedTextColor: Theme.text
    font.family: mono ? Theme.mono : Theme.font.family
    font.pixelSize: mono ? Theme.small : Theme.base
}
