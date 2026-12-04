import QtQuick
import QtQuick.Controls
import net.sazanami.app

// A push button whose label is plain text (the first-start setup's). `primary` for the main action, `danger` for a
// destructive one. A use that binds `enabled` includes `!busy` in it.
Button {
    id: b
    property bool primary: false
    property bool danger: false
    property bool small: false
    // Running the action it started: disabled meanwhile.
    property bool busy: false
    enabled: !busy
    highlighted: primary
    // As PButton: more room on the sides than Fusion's 4 px.
    horizontalPadding: small ? 8 : 12
    focusPolicy: Qt.StrongFocus
    font.pixelSize: small ? Theme.small : Theme.px
    contentItem: PText {
        text: b.text
        font: b.font
        color: b.danger ? Theme.bad : Theme.windowText
        opacity: b.enabled ? 1 : 0.5
        horizontalAlignment: Text.AlignHCenter
        verticalAlignment: Text.AlignVCenter
        elide: Text.ElideRight
    }
    Keys.onReturnPressed: clicked()
    Keys.onEnterPressed: clicked()
    Accessible.name: text
}
