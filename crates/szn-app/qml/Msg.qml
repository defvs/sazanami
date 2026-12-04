import QtQuick
import QtQuick.Layouts
import net.sazanami.app

// A message: `kind` "error", "warn", "ok" or "info". Hidden while its text is empty.
Rectangle {
    id: m
    property string text: ""
    property string kind: "error"
    Layout.fillWidth: true
    visible: text !== ""
    implicitWidth: t.implicitWidth + 24
    implicitHeight: visible ? t.implicitHeight + 16 : 0
    radius: Theme.radius
    color: kind === "error" ? Theme.dangerBg : kind === "warn" ? Theme.warnBg : kind === "ok" ? Theme.okBg : Theme.infoBg
    Accessible.role: kind === "error" ? Accessible.AlertMessage : Accessible.StaticText
    Accessible.name: text
    PText {
        id: t
        x: 12
        y: 8
        width: m.width - 24
        text: m.text
        wrapMode: Text.Wrap
        color: m.kind === "error" ? Theme.danger : m.kind === "warn" ? Theme.warn : m.kind === "ok" ? Theme.ok : Theme.text
    }
}
