import QtQuick
import net.sazanami.app

// Text that is always shown as plain text: no HTML, no links, whatever it holds. The only text element the app uses
// (a test fails on any other). `muted` for secondary text.
Text {
    property bool muted: false
    textFormat: Text.PlainText
    color: muted ? Theme.muted : Theme.windowText
    font.family: Theme.font.family
    font.pixelSize: Theme.px
    linkColor: color
    elide: Text.ElideNone
    // Right-to-left text lays out by its own direction, as `<bdi>` does on the web page.
    horizontalAlignment: Text.AlignLeft
}
