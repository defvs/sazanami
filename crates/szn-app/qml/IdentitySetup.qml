import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import QtQuick.Dialogs
import net.sazanami.app

// The identity part of the first-start setup (`identity` false: makes the node, as `szn init`), and of "Add an
// identity" on a running node (`identity` true: `szn identity new|join`). A new identity, or one the user has: from its
// 24 recovery words or its root key file. `done(key)` once the identity is made (after its words, for a new one).
// At first start, one the user has may come with a backup file of it (`szn init … --backup`): `report` is then what
// its restore did.
//
// The words and the passphrase go to `szn` through the backend only; they are cleared from the fields, and the words
// shown from this item, as soon as they are used.
ColumnLayout {
    id: s
    property bool identity: false
    // "choice", "new", "have" (`from`: "words" or "file"), "backup" (first start, after "have"), "words".
    property string screen: "choice"
    property string from: "words"
    property bool busy: false
    property string error: ""
    // What `szn` made.
    property string key: ""
    property string file: ""
    property string words: ""
    // The restore's report (`restored` of `szn init --backup`), null without a backup.
    property var report: null
    // The backup file being restored (the request now running).
    property string restoring: ""
    readonly property var wordList: words ? words.split(" ") : []
    readonly property bool locked: screen === "have" && from === "file" && rootFile.text.trim() !== "" && Backend.rootFileLocked(rootFile.text.trim())
    signal done(string key)
    spacing: Theme.gap * 1.5
    Layout.fillWidth: true

    function show(name) {
        error = "";
        pass.text = "";
        again.text = "";
        screen = name;
        if (name === "new" || (name === "have" && from === "words")) rootFile.text = Backend.defaultRootFile();
        else if (name === "have") rootFile.text = "";
    }
    function forget() {
        words = "";
        recovery.text = "";
        pass.text = "";
        again.text = "";
    }
    Component.onDestruction: forget()

    // At first start, the identity the user has goes on to the backup step before the node is made.
    function next() {
        error = "";
        if (from !== "file" && pass.text !== again.text) { error = "The passphrases differ."; return; }
        screen = "backup";
    }
    // With `backup` (a file), the node is made with it.
    function make(backup) {
        error = "";
        const src = screen === "new" ? "new" : from;
        if (src !== "file" && pass.text !== again.text) { error = "The passphrases differ."; return; }
        busy = true;
        restoring = backup || "";
        const words = src === "words" ? recovery.text : "";
        if (restoring) Backend.makeFromBackup(src, rootFile.text.trim(), pass.text, words, restoring, revokeOld.checked);
        else Backend.makeIdentity(s.identity, src, rootFile.text.trim(), pass.text, words);
    }
    Connections {
        target: Backend
        enabled: s.busy
        function onMade(error, key, file, words, restored) {
            s.busy = false;
            if (error) {
                s.error = error;
                // Without a backup, the error is the identity's.
                if (s.screen === "backup" && !s.restoring) s.screen = "have";
                return;
            }
            recovery.text = "";
            pass.text = "";
            again.text = "";
            s.key = key;
            s.file = file;
            if (restored) {
                try { s.report = JSON.parse(restored); } catch (x) { s.report = {}; }
            }
            if (!s.identity) {
                // The setup goes on once the node runs.
                App.inSetup = true;
                Backend.startDaemon();
            }
            if (words) { s.words = words; s.screen = "words"; }
            else s.done(key);
        }
    }

    // ---- The choice ----

    ColumnLayout {
        visible: s.screen === "choice"
        Layout.fillWidth: true
        spacing: Theme.gap * 1.5
        Heading { text: s.identity ? "Add an identity" : "Your identity"; Layout.fillWidth: true }
        Muted {
            text: s.identity ? "Another identity on this node, a group for example." : "The key that signs your records, your follows and your profile."
            Layout.fillWidth: true
            wrapMode: Text.Wrap
        }
        Flow {
            Layout.fillWidth: true
            spacing: 8
            Btn { objectName: "setup-new"; text: "New identity"; primary: true; onClicked: s.show("new") }
            Btn { objectName: "setup-have"; text: "I already have one"; onClicked: s.show("have") }
        }
    }

    // ---- New, or one the user has ----

    ColumnLayout {
        visible: s.screen === "new" || s.screen === "have"
        Layout.fillWidth: true
        spacing: Theme.gap * 1.5
        Heading { text: s.screen === "new" ? "New identity" : s.identity ? "Add an identity" : "Your identity"; Layout.fillWidth: true }
        Seg {
            objectName: "have-from"
            visible: s.screen === "have"
            choices: [["words", "Recovery words"], ["file", "Root key file"]]
            value: s.from
            onPicked: (v) => { s.from = v; s.show("have"); }
        }
        Panel {
            Muted { visible: s.screen === "have" && s.from === "words"; text: "Recovery words"; font.pixelSize: Theme.small }
            Area {
                id: recovery
                objectName: "recovery-input"
                visible: s.screen === "have" && s.from === "words"
                Layout.fillWidth: true
                Layout.preferredHeight: Math.max(implicitHeight, 72)
                Accessible.name: "Recovery words"
                inputMethodHints: Qt.ImhNoPredictiveText | Qt.ImhSensitiveData | Qt.ImhNoAutoUppercase
                onTextChanged: s.error = ""
            }
            Muted { text: "Root key file"; font.pixelSize: Theme.small }
            RowLayout {
                Layout.fillWidth: true
                spacing: 8
                Field {
                    id: rootFile
                    objectName: "root-file"
                    Layout.fillWidth: true
                    Accessible.name: "Root key file"
                    onAccepted: makeBtn.clicked()
                    onTextChanged: s.error = ""
                }
                Btn {
                    objectName: "root-browse"
                    text: "Browse…"
                    onClicked: s.screen === "have" && s.from === "file" ? openDlg.open() : saveDlg.open()
                }
            }
            Muted {
                visible: s.screen === "new" || s.from === "words" || s.locked
                text: s.locked ? "Passphrase" : "Passphrase (optional)"
                font.pixelSize: Theme.small
            }
            RowLayout {
                visible: s.screen === "new" || s.from === "words" || s.locked
                Layout.fillWidth: true
                spacing: 8
                Field {
                    id: pass
                    objectName: "passphrase"
                    Layout.fillWidth: true
                    echoMode: TextInput.Password
                    inputMethodHints: Qt.ImhSensitiveData | Qt.ImhNoPredictiveText
                    Accessible.name: "Passphrase"
                    onAccepted: makeBtn.clicked()
                    onTextChanged: s.error = ""
                }
                Field {
                    id: again
                    objectName: "passphrase-again"
                    visible: s.screen === "new" || s.from === "words"
                    enabled: pass.text !== ""
                    Layout.fillWidth: true
                    echoMode: TextInput.Password
                    inputMethodHints: Qt.ImhSensitiveData | Qt.ImhNoPredictiveText
                    hint: "Again"
                    onAccepted: makeBtn.clicked()
                    onTextChanged: s.error = ""
                }
            }
            Msg { objectName: "setup-error"; text: s.error }
            RowLayout {
                Layout.fillWidth: true
                spacing: 8
                Btn {
                    objectName: "setup-back"
                    text: "Back"
                    enabled: !s.busy
                    onClicked: { s.forget(); s.show("choice"); }
                }
                Item { Layout.fillWidth: true }
                Btn {
                    id: makeBtn
                    objectName: "setup-make"
                    text: s.screen === "new" ? "Create" : s.from === "words" && s.identity ? "Restore" : "Continue"
                    primary: true
                    busy: s.busy
                    enabled: !busy && rootFile.text.trim() !== "" && (s.screen !== "have" || s.from !== "words" || recovery.text.trim() !== "")
                    onClicked: s.screen === "have" && !s.identity ? s.next() : s.make()
                }
            }
        }
        FileDialog {
            id: saveDlg
            title: "Root key file"
            fileMode: FileDialog.SaveFile
            currentFolder: Backend.folderUrl(rootFile.text)
            selectedFile: Backend.fileUrl(rootFile.text)
            onAccepted: rootFile.text = Backend.localPath(selectedFile)
        }
        FileDialog {
            id: openDlg
            title: "Root key file"
            fileMode: FileDialog.OpenFile
            onAccepted: rootFile.text = Backend.localPath(selectedFile)
        }
    }

    // ---- First start: a backup of the identity ----

    ColumnLayout {
        visible: s.screen === "backup"
        Layout.fillWidth: true
        spacing: Theme.gap * 1.5
        Heading { text: "Restore a backup"; Layout.fillWidth: true }
        Muted {
            text: "Restores a backup file made by Sazanami."
            Layout.fillWidth: true
            wrapMode: Text.Wrap
        }
        Panel {
            Muted { text: "Backup file"; font.pixelSize: Theme.small }
            RowLayout {
                Layout.fillWidth: true
                spacing: 8
                Field {
                    id: backupFile
                    objectName: "setup-backup-file"
                    Layout.fillWidth: true
                    Accessible.name: "Backup file"
                    onAccepted: restoreBtn.clicked()
                    onTextChanged: s.error = ""
                }
                Btn { objectName: "setup-backup-browse"; text: "Browse…"; onClicked: backupDlg.open() }
            }
            Check { id: revokeOld; objectName: "setup-backup-revoke"; text: "Revoke the old install" }
            Msg { objectName: "setup-backup-error"; text: s.screen === "backup" ? s.error : "" }
            RowLayout {
                Layout.fillWidth: true
                spacing: 8
                Btn {
                    objectName: "setup-backup-back"
                    text: "Back"
                    enabled: !s.busy
                    onClicked: { s.error = ""; s.screen = "have"; }
                }
                Item { Layout.fillWidth: true }
                Btn {
                    objectName: "setup-backup-skip"
                    text: "Skip"
                    enabled: !s.busy
                    busy: s.busy && !s.restoring
                    onClicked: s.make("")
                }
                Btn {
                    id: restoreBtn
                    objectName: "setup-backup-restore"
                    text: "Restore"
                    primary: true
                    busy: s.busy && !!s.restoring
                    enabled: !s.busy && backupFile.text.trim() !== ""
                    onClicked: s.make(backupFile.text.trim())
                }
            }
        }
        FileDialog {
            id: backupDlg
            title: "Restore a backup"
            fileMode: FileDialog.OpenFile
            nameFilters: ["Sazanami backups (*.szbackup)", "All files (*)"]
            onAccepted: backupFile.text = Backend.localPath(selectedFile)
        }
    }

    // ---- The words of a new identity ----

    ColumnLayout {
        visible: s.screen === "words"
        Layout.fillWidth: true
        spacing: Theme.gap * 1.5
        Heading { text: "Recovery words"; Layout.fillWidth: true }
        Muted {
            text: "Write them down and keep them offline. They restore the root key."
            Layout.fillWidth: true
            wrapMode: Text.Wrap
        }
        Panel {
            GridLayout {
                objectName: "recovery-words"
                flow: GridLayout.TopToBottom
                rows: Math.ceil(s.wordList.length / 4)
                columnSpacing: Theme.gap * 3
                rowSpacing: Theme.gap * 0.6
                Repeater {
                    model: s.wordList.length
                    Row {
                        required property int index
                        spacing: 6
                        Muted {
                            text: String(index + 1)
                            width: numM.width
                            horizontalAlignment: Text.AlignRight
                            font.family: Theme.mono
                        }
                        PText { objectName: "recovery-word"; text: s.wordList[index] || ""; font.family: Theme.mono }
                    }
                }
            }
            TextMetrics { id: numM; font.family: Theme.mono; font.pixelSize: Theme.px; text: "24" }
        }
        Facts { rows: [["Root key file", s.file]] }
        Muted {
            text: "Keep a copy of it offline: this computer does not need it."
            Layout.fillWidth: true
            wrapMode: Text.Wrap
        }
        RowLayout {
            Layout.fillWidth: true
            Item { Layout.fillWidth: true }
            Btn {
                objectName: "words-done"
                text: "Continue"
                primary: true
                onClicked: { s.words = ""; s.done(s.key); }
            }
        }
    }
}
