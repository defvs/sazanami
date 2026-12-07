import QtQuick
import QtQuick.Controls
import net.sazanami.app

// A group box with a plain-text title.
GroupBox {
    id: g
    label: PText {
        x: g.leftPadding
        width: g.availableWidth
        text: g.title
        elide: Text.ElideRight
    }
}
