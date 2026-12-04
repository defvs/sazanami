import QtQuick
import net.sazanami.app

// A small label: `kind` one of "", "own", "followed", "trusted", "unknown", "blocked", "blocking", "warning",
// "highlight".
Rectangle {
    id: b
    property string text: ""
    property string kind: ""
    readonly property color tone: kind === "trusted" ? Theme.ok
        : (kind === "unknown" || kind === "warning") ? Theme.warn
        : (kind === "blocked" || kind === "blocking") ? Theme.danger
        : (kind === "own" || kind === "followed" || kind === "highlight") ? Theme.link
        : Theme.muted
    implicitWidth: label.implicitWidth + 14
    implicitHeight: label.implicitHeight + 2
    radius: height / 2
    color: kind === "" ? Theme.surface2 : "transparent"
    border.color: kind === "" ? Theme.border : tone
    border.width: 1
    PText {
        id: label
        anchors.centerIn: parent
        text: b.text
        color: b.tone
        font.pixelSize: Theme.tiny
    }
}
