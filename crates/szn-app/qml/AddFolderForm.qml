import QtQuick
import QtQuick.Layouts
import QtQuick.Dialogs

// Adds a library folder, shared or not.
Panel {
    id: f
    property string error: ""
    Heading { level: 3; text: "Add a library folder"; Layout.fillWidth: true }
    RowLayout {
        Layout.fillWidth: true
        spacing: 8
        Field {
            id: path
            objectName: "folder-path"
            Layout.fillWidth: true
            hint: "Folder path"
            onAccepted: add.clicked()
        }
        Btn {
            // The folder is on the node's machine: picking one here only makes sense for the local node.
            visible: !App.remote
            text: "Browse…"
            onClicked: pick.open()
        }
    }
    RowLayout {
        spacing: 12
        Check {
            id: shared
            objectName: "folder-shared"
            text: "Shared"
            checked: true
        }
        Btn {
            id: add
            objectName: "folder-add"
            text: "Add"
            primary: true
            enabled: path.text.trim() !== "" && !busy
            onClicked: {
                f.error = "";
                busy = true;
                App.post("/api/library/add", { path: path.text.trim(), shared: shared.checked, scan: true }, () => {
                    busy = false;
                    path.text = "";
                    App.refresh();
                }, (m) => { busy = false; f.error = m; });
            }
        }
    }
    Msg { text: f.error }
    FolderDialog {
        id: pick
        onAccepted: path.text = decodeURIComponent(String(selectedFolder).replace(/^file:\/\//, ""))
    }
}
