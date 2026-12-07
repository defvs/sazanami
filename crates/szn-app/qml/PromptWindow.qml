import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import QtQuick.Dialogs
import net.sazanami.app

// A title, one field (and a check box, when it has a text), the buttons. `accept(text, checked)` runs on the default
// button; it calls `fail(message)` to keep the window open with the message, or `close()`. With `folder` the field
// has a Choose… button that picks a folder. With `share` ([value, label] pairs) a "Share with" list replaces the check
// box, and `accept` gets the value chosen.
Win {
    id: p
    objectName: "prompt"
    property string heading: ""
    property string hint: ""
    property string checkText: ""
    property string okText: "OK"
    property bool folder: false
    property var share: null
    property var accept: null
    property string error: ""
    property bool busy: false
    width: 520
    height: col.implicitHeight + 32
    minimumWidth: 360
    minimumHeight: col.implicitHeight + 32
    flags: Qt.Dialog
    modality: Qt.ApplicationModal
    title: heading

    function ask(o) {
        heading = o.heading;
        hint = o.hint || "";
        checkText = o.checkText || "";
        okText = o.okText || "OK";
        folder = !!o.folder;
        share = o.share || null;
        shareList.value = share ? share[0][0] : "";
        accept = o.accept;
        field.text = o.text || "";
        check.checked = o.checked !== undefined ? o.checked : true;
        error = "";
        busy = false;
        show();
        raise();
        requestActivate();
        field.forceActiveFocus();
        field.selectAll();
    }
    function fail(m) {
        busy = false;
        error = m || "";
    }
    function done() {
        if (busy || field.text.trim() === "") return;
        error = "";
        if (typeof accept !== "function") { close(); return; }
        busy = true;
        accept(field.text.trim(), share ? shareList.value : check.checked);
    }

    ColumnLayout {
        id: col
        anchors.fill: parent
        anchors.margins: 16
        spacing: 10
        T {
            objectName: "prompt-heading"
            Layout.fillWidth: true
            text: p.heading
            font.bold: true
        }
        RowLayout {
            Layout.fillWidth: true
            spacing: 6
            Field {
                id: field
                objectName: "prompt-field"
                Layout.fillWidth: true
                hint: p.hint
                onAccepted: p.done()
                onTextEdited: p.error = ""
            }
            PButton {
                objectName: "prompt-choose"
                visible: p.folder
                text: "Choose…"
                onClicked: folderDialog.open()
            }
        }
        Check {
            id: check
            objectName: "prompt-check"
            visible: p.checkText !== "" && !p.share
            text: p.checkText
        }
        RowLayout {
            visible: !!p.share
            spacing: 8
            T { text: "Share with" }
            Combo {
                id: shareList
                objectName: "prompt-share"
                Layout.preferredWidth: 220
                choices: p.share || []
            }
        }
        PText {
            objectName: "prompt-error"
            Layout.fillWidth: true
            visible: p.error !== ""
            text: p.error
            color: Theme.bad
            wrapMode: Text.Wrap
        }
        RowLayout {
            Layout.alignment: Qt.AlignRight
            spacing: 6
            PButton { objectName: "prompt-cancel"; text: "Cancel"; onClicked: p.close() }
            PButton {
                objectName: "prompt-ok"
                text: p.okText
                highlighted: true
                enabled: field.text.trim() !== "" && !p.busy
                onClicked: p.done()
            }
        }
    }
    FolderDialog {
        id: folderDialog
        title: p.heading
        onAccepted: {
            const path = Backend.localPath(String(selectedFolder));
            if (path) field.text = path;
        }
    }
}
