import QtQuick
import QtQuick.Controls
import net.sazanami.app

// A radio button with a plain-text label.
RadioButton {
    id: r
    focusPolicy: Qt.StrongFocus
    contentItem: PText {
        text: r.text
        leftPadding: r.indicator.width + r.spacing
        verticalAlignment: Text.AlignVCenter
        opacity: r.enabled ? 1 : 0.5
        wrapMode: Text.Wrap
    }
    Accessible.name: text
}
