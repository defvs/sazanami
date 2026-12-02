import QtQuick
import QtQuick.Layouts

// A release's cover or scan as large as the window allows, fitted. `show(pictures, index)`: pictures are {blob, path};
// Left and Right go through them.
Dlg {
    id: d
    property var pictures: []
    property int index: 0
    readonly property var pic: pictures[index] || null
    readonly property real room: Math.max(120, (parent ? parent.height : 600) - 170)
    objectName: "picture-dialog"
    heading: pic ? (pic.path || "") : ""
    width: parent ? Math.min(parent.width - 40, Math.max(420, room * 1.5)) : 600

    function show(list, i) {
        pictures = list;
        index = Math.max(0, Math.min(i, list.length - 1));
        open();
    }
    function step(k) {
        if (pictures.length > 1) index = (index + k + pictures.length) % pictures.length;
    }

    Item {
        id: frame
        focus: true
        Layout.fillWidth: true
        Layout.preferredHeight: d.room
        Keys.onLeftPressed: d.step(-1)
        Keys.onRightPressed: d.step(1)
        Cover {
            objectName: "picture-big"
            anchors.fill: parent
            fill: false
            radius: 0
            blob: d.pic ? d.pic.blob : ""
            seed: blob
            title: d.pic ? (d.pic.path || "").split("/").pop() : ""
        }
    }

    buttons: [
        Btn { objectName: "picture-close"; text: "Close"; onClicked: d.close() },
        Btn { objectName: "picture-next"; text: "Next"; visible: d.pictures.length > 1; onClicked: d.step(1) },
        Btn { objectName: "picture-previous"; text: "Previous"; visible: d.pictures.length > 1; onClicked: d.step(-1) }
    ]
    onOpened: frame.forceActiveFocus()
}
