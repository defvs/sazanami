import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import QtQuick.Dialogs
import net.sazanami.app

// Revoking a device takes the identity's root key: its file, and its passphrase when it has one. The passphrase goes
// to `szn` through the backend only and leaves the field when the window closes.
Win {
    id: w
    objectName: "revoke"
    property var device: null
    property string label: ""
    property string error: ""
    property bool busy: false
    readonly property string file: rootFile.text.trim()
    readonly property bool locked: file !== "" && Backend.rootFileLocked(file)
    signal done()
    width: 520
    height: col.implicitHeight + 32
    minimumWidth: 380
    minimumHeight: col.implicitHeight + 32
    flags: Qt.Dialog
    modality: Qt.ApplicationModal
    title: "Revoke " + label + "?"

    function openFor(d, name) {
        device = d;
        label = name;
        error = "";
        busy = false;
        pass.text = "";
        if (rootFile.text === "") rootFile.text = Backend.foundRootFile();
        show();
        raise();
        requestActivate();
        rootFile.forceActiveFocus();
    }
    function go() {
        if (busy || !device || file === "") return;
        error = "";
        busy = true;
        Backend.revokeDevice(device.key, file, locked ? pass.text : "");
    }

    // While it works the window stays: its outcome is shown when it comes.
    onClosing: (close) => {
        if (busy) { close.accepted = false; return; }
        pass.text = "";
    }
    Connections {
        target: Backend
        function onRevoked(e) {
            if (!w.busy) return;
            w.busy = false;
            if (e !== "") { w.error = e; return; }
            pass.text = "";
            w.close();
            w.done();
        }
    }

    ColumnLayout {
        id: col
        anchors.fill: parent
        anchors.margins: 16
        spacing: 10
        T {
            objectName: "revoke-heading"
            Layout.fillWidth: true
            text: w.title
            font.bold: true
            elide: Text.ElideRight
        }
        GridLayout {
            Layout.fillWidth: true
            columns: 2
            columnSpacing: 10
            rowSpacing: 6
            T { text: "Root key file" }
            RowLayout {
                Layout.fillWidth: true
                spacing: 6
                Field {
                    id: rootFile
                    objectName: "revoke-file"
                    Layout.fillWidth: true
                    Accessible.name: "Root key file"
                    onTextEdited: w.error = ""
                    onAccepted: w.go()
                }
                PButton { objectName: "revoke-choose"; text: "Choose…"; onClicked: fileDialog.open() }
            }
            T { visible: w.locked; text: "Passphrase" }
            Field {
                id: pass
                objectName: "revoke-passphrase"
                visible: w.locked
                Layout.fillWidth: true
                echoMode: TextInput.Password
                inputMethodHints: Qt.ImhSensitiveData | Qt.ImhNoPredictiveText
                Accessible.name: "Passphrase"
                onTextEdited: w.error = ""
                onAccepted: w.go()
            }
        }
        PText {
            objectName: "revoke-error"
            Layout.fillWidth: true
            visible: w.error !== ""
            text: w.error
            color: Theme.bad
            wrapMode: Text.Wrap
        }
        RowLayout {
            Layout.alignment: Qt.AlignRight
            spacing: 6
            BusyIndicator {
                objectName: "revoke-busy"
                visible: w.busy
                running: visible
                padding: 0
                Layout.preferredWidth: 20
                Layout.preferredHeight: 20
            }
            PButton { objectName: "revoke-cancel"; enabled: !w.busy; text: "Cancel"; onClicked: w.close() }
            PButton {
                objectName: "revoke-ok"
                text: "Revoke"
                highlighted: true
                enabled: !w.busy && w.file !== "" && (!w.locked || pass.text !== "")
                onClicked: w.go()
            }
        }
    }
    FileDialog {
        id: fileDialog
        title: "Root key file"
        fileMode: FileDialog.OpenFile
        onAccepted: {
            const p = Backend.localPath(String(selectedFile));
            if (p) { rootFile.text = p; w.error = ""; }
        }
    }
}
