import QtQuick
import QtQuick.Controls
import net.sazanami.app

// A check box with a plain-text label.
CheckBox {
    id: c
    focusPolicy: Qt.StrongFocus
    contentItem: PText {
        text: c.text
        leftPadding: c.indicator.width + c.spacing
        verticalAlignment: Text.AlignVCenter
        opacity: c.enabled ? 1 : 0.5
        wrapMode: Text.Wrap
    }
    Accessible.name: text
}
