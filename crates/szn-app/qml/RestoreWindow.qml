import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import QtQuick.Dialogs
import net.sazanami.app

// Restoring a backup file into the running node: the file, the identity's root key (its 24 recovery words, or its
// file with its passphrase), what else to put back (each off until ticked), then what the restore did. The words and
// the passphrase go to `szn` through the backend only and leave the fields once used, and when the window closes.
Win {
    id: w
    objectName: "restore"
    // "words" or "file".
    property string from: "words"
    property string error: ""
    property bool busy: false
    // What the restore did (null until it did).
    property var report: null
    readonly property string file: backupFile.text.trim()
    readonly property string keyFile: rootFile.text.trim()
    readonly property bool locked: from === "file" && keyFile !== "" && Backend.rootFileLocked(keyFile)
    readonly property bool ready: file !== "" && (from === "words" ? words.text.trim() !== "" : keyFile !== "" && (!locked || pass.text !== ""))
    property alias facts: facts
    signal restored()
    width: 620
    height: Math.min(col.implicitHeight + 32, 760)
    minimumWidth: 420
    minimumHeight: Math.min(col.implicitHeight + 32, 420)
    flags: Qt.Dialog
    modality: Qt.ApplicationModal
    title: report ? "Backup restored" : "Restore a backup"

    function openFor(path) {
        backupFile.text = path || "";
        report = null;
        error = "";
        busy = false;
        forget();
        settingsBox.checked = false;
        foldersBox.checked = false;
        revokeBox.checked = false;
        if (rootFile.text === "") rootFile.text = Backend.foundRootFile();
        show();
        raise();
        requestActivate();
        if (from === "words") words.forceActiveFocus();
        else rootFile.forceActiveFocus();
    }
    function forget() {
        words.text = "";
        pass.text = "";
    }
    function go() {
        if (busy || !ready) return;
        error = "";
        busy = true;
        const what = (settingsBox.checked ? 1 : 0) | (foldersBox.checked ? 2 : 0) | (revokeBox.checked ? 4 : 0);
        Backend.restoreBackup(file, from, from === "file" ? keyFile : "", locked ? pass.text : "",
            from === "words" ? words.text : "", what);
    }

    // While it works the window stays: its outcome is shown when it comes.
    onClosing: (close) => {
        if (busy) { close.accepted = false; return; }
        forget();
    }
    Connections {
        target: Backend
        function onBackupRestored(e, report) {
            if (!w.busy) return;
            w.busy = false;
            if (e !== "") { w.error = e; return; }
            w.forget();
            try { w.report = JSON.parse(report); } catch (x) { w.report = {}; }
            w.restored();
        }
    }

    Flickable {
        id: flick
        anchors.fill: parent
        contentWidth: width
        contentHeight: col.implicitHeight + 32
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        ScrollBar.vertical: ScrollBar { visible: size < 1 }

        ColumnLayout {
            id: col
            x: 16
            y: 16
            width: flick.width - 32
            spacing: 10
            T {
                objectName: "restore-heading"
                Layout.fillWidth: true
                text: w.title
                font.bold: true
            }
            GridLayout {
                visible: !w.report
                Layout.fillWidth: true
                columns: 2
                columnSpacing: 10
                rowSpacing: 6
                T { text: "Backup file" }
                RowLayout {
                    Layout.fillWidth: true
                    spacing: 6
                    Field {
                        id: backupFile
                        objectName: "restore-file"
                        Layout.fillWidth: true
                        Accessible.name: "Backup file"
                        onTextEdited: w.error = ""
                        onAccepted: w.go()
                    }
                    PButton { objectName: "restore-choose"; text: "Choose…"; onClicked: backupDlg.open() }
                }
                Item { implicitWidth: 1; implicitHeight: 1 }
                Seg {
                    objectName: "restore-from"
                    choices: [["words", "Recovery words"], ["file", "Root key file"]]
                    value: w.from
                    onPicked: (v) => { w.from = v; w.error = ""; w.forget(); }
                }
                T { visible: w.from === "words"; text: "Recovery words"; Layout.alignment: Qt.AlignTop; Layout.topMargin: 6 }
                Area {
                    id: words
                    objectName: "restore-words"
                    visible: w.from === "words"
                    Layout.fillWidth: true
                    Layout.preferredHeight: Math.max(implicitHeight, 72)
                    Accessible.name: "Recovery words"
                    inputMethodHints: Qt.ImhNoPredictiveText | Qt.ImhSensitiveData | Qt.ImhNoAutoUppercase
                    onTextChanged: w.error = ""
                }
                T { visible: w.from === "file"; text: "Root key file" }
                RowLayout {
                    visible: w.from === "file"
                    Layout.fillWidth: true
                    spacing: 6
                    Field {
                        id: rootFile
                        objectName: "restore-root-file"
                        Layout.fillWidth: true
                        Accessible.name: "Root key file"
                        onTextEdited: w.error = ""
                        onAccepted: w.go()
                    }
                    PButton { objectName: "restore-root-choose"; text: "Choose…"; onClicked: rootDlg.open() }
                }
                T { visible: w.locked; text: "Passphrase" }
                Field {
                    id: pass
                    objectName: "restore-passphrase"
                    visible: w.locked
                    Layout.fillWidth: true
                    echoMode: TextInput.Password
                    inputMethodHints: Qt.ImhSensitiveData | Qt.ImhNoPredictiveText
                    Accessible.name: "Passphrase"
                    onTextEdited: w.error = ""
                    onAccepted: w.go()
                }
                Item { implicitWidth: 1; implicitHeight: 1 }
                Check { id: settingsBox; objectName: "restore-settings"; text: "Settings" }
                Item { implicitWidth: 1; implicitHeight: 1 }
                Check { id: foldersBox; objectName: "restore-folders"; text: "Library folders" }
                Item { implicitWidth: 1; implicitHeight: 1 }
                Check { id: revokeBox; objectName: "restore-revoke"; text: "Revoke the old install" }
            }
            PText {
                objectName: "restore-error"
                Layout.fillWidth: true
                visible: w.error !== ""
                text: w.error
                color: Theme.bad
                wrapMode: Text.Wrap
            }
            RestoreFacts {
                id: facts
                visible: !!w.report
                report: w.report
            }
            RowLayout {
                Layout.alignment: Qt.AlignRight
                spacing: 6
                BusyIndicator {
                    objectName: "restore-busy"
                    visible: w.busy
                    running: visible
                    padding: 0
                    Layout.preferredWidth: 20
                    Layout.preferredHeight: 20
                }
                PButton { objectName: "restore-cancel"; visible: !w.report; enabled: !w.busy; text: "Cancel"; onClicked: w.close() }
                PButton {
                    objectName: "restore-ok"
                    visible: !w.report
                    text: "Restore"
                    highlighted: true
                    enabled: !w.busy && w.ready
                    onClicked: w.go()
                }
                PButton { objectName: "restore-close"; visible: !!w.report; text: "Close"; highlighted: true; onClicked: w.close() }
            }
        }
    }
    FileDialog {
        id: backupDlg
        title: "Restore a backup"
        fileMode: FileDialog.OpenFile
        nameFilters: ["Sazanami backups (*.szbackup)", "All files (*)"]
        onAccepted: {
            const p = Backend.localPath(String(selectedFile));
            if (p) { backupFile.text = p; w.error = ""; }
        }
    }
    FileDialog {
        id: rootDlg
        title: "Root key file"
        fileMode: FileDialog.OpenFile
        onAccepted: {
            const p = Backend.localPath(String(selectedFile));
            if (p) { rootFile.text = p; w.error = ""; }
        }
    }
}
