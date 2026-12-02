import QtQuick
import QtQuick.Controls

// A button whose label is plain text. `primary` for the main action, `danger` for a destructive one. A use that binds
// `enabled` includes `!busy` in it.
Button {
    id: b
    property bool primary: false
    property bool danger: false
    property bool small: false
    // Running the action it started: disabled meanwhile.
    property bool busy: false
    enabled: !busy
    focusPolicy: Qt.StrongFocus
    font.pixelSize: small ? Theme.small : Theme.base
    font.weight: primary ? Font.DemiBold : Font.Normal
    palette.button: primary && enabled ? Theme.accent : Theme.surface2
    palette.buttonText: primary && enabled ? Theme.accentText : danger ? Theme.danger : Theme.text
    topPadding: small ? 2 : 5
    bottomPadding: small ? 2 : 5
    leftPadding: small ? 8 : 12
    rightPadding: small ? 8 : 12
    contentItem: PText {
        text: b.text
        font: b.font
        color: b.palette.buttonText
        opacity: b.enabled ? 1 : 0.5
        horizontalAlignment: Text.AlignHCenter
        verticalAlignment: Text.AlignVCenter
        elide: Text.ElideRight
    }
    Keys.onReturnPressed: clicked()
    Keys.onEnterPressed: clicked()
    Accessible.name: text
}
