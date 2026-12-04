import QtQuick
import QtQuick.Layouts
import net.sazanami.app

// A setting of the node that is on or off: a check box, changed at once, with the note of a change that waits for a
// restart. `settings` is the Settings tab (its `value`, `set`, `pending`).
RowLayout {
    id: s
    property var settings: null
    property string key: ""
    property string text: ""
    readonly property bool on: !!settings && !!settings.value(key)
    Layout.fillWidth: true
    spacing: 10
    onOnChanged: box.checked = on
    Check {
        id: box
        objectName: "set-" + s.key
        text: s.text
        checked: s.on
        enabled: !!s.settings && s.settings.loaded
        onToggled: s.settings.set(s.key, checked)
    }
    Connections {
        target: s.settings
        function onConfChanged() { box.checked = s.on; }
    }
    RestartNote { settings: s.settings; key: s.key }
    Item { Layout.fillWidth: true }
}
