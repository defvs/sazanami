import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import net.sazanami.app

// Add an identity: another identity on the running node, new or from its words or root key file (the identity part
// of the first-start setup), then its name.
Win {
    id: w
    objectName: "add-identity"
    width: 640
    height: 600
    minimumWidth: 420
    minimumHeight: 360
    flags: Qt.Dialog
    title: "Add an identity"
    property string key: ""
    property string fp: ""
    property string nameWas: ""
    property string error: ""
    property bool busy: false

    function open() {
        key = "";
        fp = "";
        nameWas = "";
        error = "";
        busy = false;
        setupLoader.active = false;
        setupLoader.active = true;
        show();
        raise();
        requestActivate();
    }
    function made(k) {
        key = k;
        App.reloadIdentities(() => {
            const i = App.local(k);
            w.fp = i ? i.fp : "";
        });
        App.fetch(App.url("/api/profile", { as: k }), (v) => {
            w.nameWas = v && v.name ? v.name : "";
            nameField.text = w.nameWas;
            nameField.forceActiveFocus();
        }, () => {});
    }
    function leave() { App.reloadIdentities(() => w.close()); }
    // The words and the passphrase leave memory with the setup's item.
    onClosing: setupLoader.active = false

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
            spacing: Theme.gap * 1.5

            Loader {
                id: setupLoader
                visible: !w.key
                Layout.fillWidth: true
                active: false
                sourceComponent: IdentitySetup {
                    identity: true
                    onDone: (k) => w.made(k)
                }
            }

            ColumnLayout {
                visible: !!w.key
                Layout.fillWidth: true
                spacing: Theme.gap * 1.5
                Heading { text: "Name"; Layout.fillWidth: true }
                Panel {
                    Facts { rows: [["Identity", w.fp]] }
                    Field {
                        id: nameField
                        objectName: "identity-name"
                        Layout.fillWidth: true
                        Accessible.name: "Name"
                        onAccepted: saveBtn.clicked()
                    }
                }
                Msg { text: w.error }
                RowLayout {
                    Layout.fillWidth: true
                    spacing: 8
                    PButton { objectName: "setup-skip"; text: "Skip"; onClicked: w.leave() }
                    Item { Layout.fillWidth: true }
                    PButton {
                        id: saveBtn
                        objectName: "setup-next"
                        text: "Save"
                        highlighted: true
                        enabled: !w.busy && nameField.text.trim() !== "" && nameField.text.trim() !== w.nameWas
                        onClicked: {
                            w.error = "";
                            w.busy = true;
                            App.send("/api/profile", { name: nameField.text.trim(), as: w.key }, () => { w.busy = false; w.leave(); },
                                (m) => { w.busy = false; w.error = m; });
                        }
                    }
                }
            }
        }
    }
}
