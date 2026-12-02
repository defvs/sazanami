import QtQuick

// Text that is always shown as plain text: no HTML, no links, whatever it holds. The only text element the app uses
// (a test fails on any other).
Text {
    textFormat: Text.PlainText
    color: Theme.text
    font.family: Theme.font.family
    font.pixelSize: Theme.base
    linkColor: color
    elide: Text.ElideNone
    // Right-to-left text lays out by its own direction, as `<bdi>` does on the web page.
    horizontalAlignment: Text.AlignLeft
}
