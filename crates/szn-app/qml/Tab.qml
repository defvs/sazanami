import QtQuick
import QtQuick.Controls
import net.sazanami.app

// A tab of a tab bar, with plain text.
TabButton {
    id: t
    width: implicitWidth
    leftPadding: 14
    rightPadding: 14
    contentItem: PText {
        text: t.text
        horizontalAlignment: Text.AlignHCenter
        verticalAlignment: Text.AlignVCenter
        elide: Text.ElideRight
        opacity: t.enabled ? 1 : 0.5
    }
    Accessible.name: text
}
