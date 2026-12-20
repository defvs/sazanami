pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import QtQuick.Dialogs
import net.sazanami.app

// Backup: saving a backup file, restoring one (its window), and the daemon's automatic copies (their settings and
// `GET /api/backup`: the last copy, the error of the last attempt).
ColumnLayout {
    id: bp
    objectName: "backup-pane"
    property var settings: null
    property var restore: null
    // `GET /api/backup` (null until read).
    property var status: null
    // The file saved last from here: {path, size}.
    property var saved: null
    property string error: ""
    property bool saving: false
    readonly property real nameW: 130
    readonly property string dir: settings && settings.loaded ? String(settings.value("backup_dir") || "") : ""
    spacing: 10

    component Name: T {
        Layout.preferredWidth: bp.nameW
        Layout.maximumWidth: bp.nameW
        elide: Text.ElideRight
    }
    component Gap: Item {
        implicitWidth: 1
        Layout.preferredWidth: bp.nameW
        Layout.maximumWidth: bp.nameW
    }

    function load() {
        App.fetch("/api/backup", (v) => bp.status = v, (m) => App.fail(m));
    }
    // Writes a backup of the node to `path` (the file dialog's choice).
    function saveTo(path) {
        if (!path || saving) return;
        error = "";
        saved = null;
        saving = true;
        App.send("/api/backup/save", { path: path, blobs: true }, (v) => {
            bp.saving = false;
            bp.saved = { path: v.path, size: v.size };
        }, (m) => { bp.saving = false; bp.error = m; });
    }
    // Opens the restore window for a backup file (the file dialog's choice).
    function restoreFrom(path) {
        if (path) restore.openFor(path);
    }
    function lastCopy() {
        const l = status && status.last;
        return l ? Fmt.stamp(l.time) + " · " + Fmt.size(l.size) : "";
    }

    Timer {
        // A copy can be made at any time: the state is read again while the pane is shown.
        interval: 3000
        repeat: true
        triggeredOnStart: true
        running: bp.visible && App.connected
        onTriggered: bp.load()
    }
    Connections {
        target: bp.settings
        function onConfChanged() { if (bp.visible) bp.load(); }
    }

    RowLayout {
        spacing: 6
        PButton {
            objectName: "backup-save"
            text: "Save a backup…"
            enabled: !bp.saving
            onClicked: {
                const f = Backend.defaultBackupFile(bp.dir);
                saveDlg.currentFolder = Backend.folderUrl(f);
                saveDlg.selectedFile = Backend.fileUrl(f);
                saveDlg.open();
            }
        }
        PButton {
            objectName: "backup-restore"
            text: "Restore a backup…"
            onClicked: {
                if (bp.dir) openDlg.currentFolder = Backend.fileUrl(bp.dir);
                openDlg.open();
            }
        }
    }
    Facts {
        objectName: "backup-saved"
        visible: !!bp.saved
        rows: bp.saved ? [["Saved", bp.saved.path + " · " + Fmt.size(bp.saved.size)]] : []
    }
    PText {
        objectName: "backup-error"
        Layout.fillWidth: true
        visible: bp.error !== ""
        text: bp.error
        color: Theme.bad
        wrapMode: Text.Wrap
    }

    Group {
        title: "Automatic copies"
        Layout.fillWidth: true
        GridLayout {
            anchors.left: parent.left
            anchors.right: parent.right
            columns: 2
            columnSpacing: 10
            rowSpacing: 6
            Name { text: "Folder" }
            SettingText { settings: bp.settings; key: "backup_dir"; folder: true; nullable: true }
            Gap {}
            SettingCheck {
                settings: bp.settings
                key: "backup_auto"
                text: "Copy every day and after changes"
                enabled: bp.dir !== "" || on
            }
            Name { text: "Keep" }
            SettingNum { settings: bp.settings; key: "backup_keep"; unit: "copies"; from: 1; to: 1000 }
            Name { visible: last.visible; text: "Last copy" }
            T { id: last; objectName: "backup-last"; visible: text !== ""; text: bp.lastCopy() }
            Name { visible: fail.visible; text: "Error" }
            PText {
                id: fail
                objectName: "backup-last-error"
                Layout.fillWidth: true
                visible: text !== ""
                // The last attempt's, while the copies are on.
                text: bp.status && bp.status.auto && bp.status.error ? String(bp.status.error) : ""
                color: Theme.bad
                wrapMode: Text.Wrap
            }
        }
    }

    FileDialog {
        id: saveDlg
        title: "Save a backup"
        fileMode: FileDialog.SaveFile
        nameFilters: ["Sazanami backups (*.szbackup)", "All files (*)"]
        onAccepted: bp.saveTo(Backend.localPath(String(selectedFile)))
    }
    FileDialog {
        id: openDlg
        title: "Restore a backup"
        fileMode: FileDialog.OpenFile
        nameFilters: ["Sazanami backups (*.szbackup)", "All files (*)"]
        onAccepted: bp.restoreFrom(Backend.localPath(String(selectedFile)))
    }
}
