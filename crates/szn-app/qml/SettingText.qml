import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import QtQuick.Dialogs
import net.sazanami.app

// A text setting of the node, sent when the field is left or Enter is pressed. `list`: a list of values, written
// separated by commas. `folder`: a Choose… button picks a folder. `nullable`: an emptied field unsets the setting.
RowLayout {
    id: s
    property var settings: null
    property string key: ""
    property string hint: ""
    property bool list: false
    property bool mono: false
    property bool folder: false
    property bool nullable: false
    property real fieldWidth: 0
    property alias field: f
    readonly property string want: {
        const v = settings ? settings.value(key) : undefined;
        if (v === undefined || v === null) return "";
        return Array.isArray(v) ? v.join(", ") : String(v);
    }
    Layout.fillWidth: true
    spacing: 6
    onWantChanged: if (!f.activeFocus) f.text = want

    function send() {
        if (!settings || f.text === want) return;
        const t = f.text.trim();
        const v = list ? t.split(",").map((x) => x.trim()).filter((x) => x !== "") : t;
        settings.set(key, nullable && t === "" ? null : v);
    }

    Field {
        id: f
        objectName: "set-" + s.key
        Layout.fillWidth: s.fieldWidth <= 0
        Layout.maximumWidth: 520
        Layout.preferredWidth: s.fieldWidth > 0 ? s.fieldWidth : -1
        hint: s.hint
        text: s.want
        enabled: !!s.settings && s.settings.loaded
        font.family: s.mono && text !== "" ? Theme.mono : Theme.font.family
        onEditingFinished: s.send()
        // A value from the node is shown from its start.
        onTextChanged: if (!activeFocus) cursorPosition = 0
    }
    Connections {
        target: s.settings
        function onConfChanged() { if (!f.activeFocus) f.text = s.want; }
    }
    PButton {
        objectName: "set-" + s.key + "-choose"
        visible: s.folder
        text: "Choose…"
        onClicked: dialog.open()
    }
    RestartNote { settings: s.settings; key: s.key }
    Item { Layout.fillWidth: s.fieldWidth > 0 }
    FolderDialog {
        id: dialog
        onAccepted: {
            const p = Backend.localPath(String(selectedFolder));
            if (p) { f.text = p; s.send(); }
        }
    }
}
