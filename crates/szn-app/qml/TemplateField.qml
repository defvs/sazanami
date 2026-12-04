import QtQuick
import QtQuick.Layouts
import net.sazanami.app

// The name template of downloads: a field, and the placeholders, put in at the cursor when clicked. `edited` when
// the user is done with it (the field left, Enter, a placeholder put in).
ColumnLayout {
    id: t
    property alias field: f
    property alias text: f.text
    // Why the node refused the template ("" when it did not).
    property string error: ""
    // The field's widest (the placeholders under it wrap at the same width).
    property real maxWidth: 520
    signal edited()
    // The node's reason a template is refused, without the list of placeholders (they are shown under the field).
    function reason(m) {
        const r = String(m || "").replace(/^download_name: /, "").replace(/; the placeholders are .*$/, "");
        return r.charAt(0).toUpperCase() + r.slice(1);
    }
    readonly property var names: ["%artist%", "%albumartist%", "%album%", "%track%", "%tracknum%", "%disc%", "%label%", "%catalog%", "%date%", "%year%"]
    Layout.fillWidth: true
    spacing: 4

    Field {
        id: f
        objectName: "template-field"
        Layout.fillWidth: true
        Layout.maximumWidth: t.maxWidth
        hint: "Original layout"
        font.family: Theme.mono
        onEditingFinished: t.edited()
    }
    T {
        objectName: "template-error"
        visible: t.error !== ""
        Layout.fillWidth: true
        Layout.maximumWidth: t.maxWidth
        text: t.error
        color: Theme.bad
        wrapMode: Text.Wrap
    }
    Flow {
        visible: t.enabled
        Layout.fillWidth: true
        Layout.maximumWidth: t.maxWidth
        spacing: 8
        Repeater {
            model: t.names
            Link {
                required property string modelData
                objectName: "template-" + modelData.replace(/%/g, "")
                text: modelData
                font.family: Theme.mono
                font.pixelSize: Theme.small
                onClicked: {
                    f.insert(f.cursorPosition, modelData);
                    f.forceActiveFocus();
                    t.edited();
                }
            }
        }
    }
}
