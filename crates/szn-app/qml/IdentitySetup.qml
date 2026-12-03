import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import QtQuick.Dialogs
import net.sazanami.app

// The identity part of the first-start setup (`identity` false: makes the node, as `szn init`), and of "Add an
// identity" on a running node (`identity` true: `szn identity new|join`). A new identity, or one the user has: from its
// 24 recovery words or its root key file. `done(key)` once the identity is made (after its words, for a new one).
//
// The words and the passphrase go to `szn` through the backend only; they are cleared from the fields, and the words
// shown from this item, as soon as they are used.
ColumnLayout {
    id: s
    property bool identity: false
    // "choice", "new", "have" (`from`: "words" or "file"), "words".
    property string screen: "choice"
    property string from: "words"
    property bool busy: false
    property string error: ""
    // What `szn` made.
    property string key: ""
    property string file: ""
    property string words: ""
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

    function make() {
        error = "";
        const src = screen === "new" ? "new" : from;
        if (src !== "file" && pass.text !== again.text) { error = "The passphrases differ."; return; }
        busy = true;
        Backend.makeIdentity(s.identity, src, rootFile.text.trim(), pass.text, src === "words" ? recovery.text : "");
    }
    Connections {
        target: Backend
        enabled: s.busy
        function onMade(error, key, file, words) {
            s.busy = false;
            if (error) { s.error = error; return; }
            recovery.text = "";
            pass.text = "";
            again.text = "";
            s.key = key;
            s.file = file;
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
                    text: s.screen === "new" ? "Create" : s.from === "words" ? "Restore" : "Continue"
                    primary: true
                    busy: s.busy
                    enabled: !busy && rootFile.text.trim() !== "" && (s.screen !== "have" || s.from !== "words" || recovery.text.trim() !== "")
                    onClicked: s.make()
                }
            }
        }
        FileDialog {
            id: saveDlg
            title: "Root key file"
            fileMode: FileDialog.SaveFile
            currentFolder: "file://" + rootFile.text.replace(/\/[^\/]*$/, "")
            selectedFile: "file://" + rootFile.text
            onAccepted: rootFile.text = decodeURIComponent(String(selectedFile).replace(/^file:\/\//, ""))
        }
        FileDialog {
            id: openDlg
            title: "Root key file"
            fileMode: FileDialog.OpenFile
            onAccepted: rootFile.text = decodeURIComponent(String(selectedFile).replace(/^file:\/\//, ""))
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
            TextMetrics { id: numM; font.family: Theme.mono; font.pixelSize: Theme.base; text: "24" }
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
