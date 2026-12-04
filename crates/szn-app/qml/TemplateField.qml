import QtQuick
import QtQuick.Layouts
import net.sazanami.app

// The name template of downloads: a field, and the placeholders, put in at the cursor when clicked. `edited` when
// the user is done with it (the field left, Enter, a placeholder put in).
ColumnLayout {
    id: t
    property alias field: f
    property alias text: f.text
    signal edited()
    readonly property var names: ["%artist%", "%albumartist%", "%album%", "%track%", "%tracknum%", "%disc%", "%label%", "%catalog%", "%date%", "%year%"]
    Layout.fillWidth: true
    spacing: 4

    Field {
        id: f
        objectName: "template-field"
        Layout.fillWidth: true
        Layout.maximumWidth: 520
        hint: "Original layout"
        font.family: text !== "" ? Theme.mono : Theme.font.family
        onEditingFinished: t.edited()
    }
    Flow {
        Layout.fillWidth: true
        Layout.maximumWidth: 520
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
