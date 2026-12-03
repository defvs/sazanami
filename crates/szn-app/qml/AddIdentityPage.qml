import QtQuick
import QtQuick.Layouts

// Another identity on the running node: new, or from its words or root key file (the identity part of the first-start
// setup), then its name.
Page {
    id: p
    property string key: ""
    property string fp: ""
    property string nameWas: ""
    property string error: ""
    title: "Add an identity"
    maxWidth: 760

    function made(k) {
        key = k;
        App.reloadIdentities(() => {
            const i = App.local(k);
            p.fp = i ? i.fp : "";
        });
        App.call(App.url("/api/profile", { as: k }), undefined, (v) => {
            p.nameWas = v && v.name ? v.name : "";
            nameField.text = p.nameWas;
            nameField.forceActiveFocus();
        }, () => {}, true);
    }
    function leave() { App.reloadIdentities(() => App.go("/identity", true)); }

    IdentitySetup {
        visible: !p.key
        identity: true
        onDone: (k) => p.made(k)
    }

    ColumnLayout {
        visible: !!p.key
        Layout.fillWidth: true
        spacing: Theme.gap * 1.5
        Heading { text: "Name"; Layout.fillWidth: true }
        Panel {
            Facts { rows: [["Identity", p.fp]] }
            Field {
                id: nameField
                objectName: "identity-name"
                Layout.fillWidth: true
                Accessible.name: "Name"
                onAccepted: saveBtn.clicked()
            }
        }
        Msg { text: p.error }
        RowLayout {
            Layout.fillWidth: true
            spacing: 8
            Btn { objectName: "setup-skip"; text: "Skip"; onClicked: p.leave() }
            Item { Layout.fillWidth: true }
            Btn {
                id: saveBtn
                objectName: "setup-next"
                text: "Save"
                primary: true
                enabled: !busy && nameField.text.trim() !== "" && nameField.text.trim() !== p.nameWas
                onClicked: {
                    p.error = "";
                    busy = true;
                    App.call("/api/profile", { name: nameField.text.trim(), as: p.key }, () => { busy = false; p.leave(); },
                        (m) => { busy = false; p.error = m; }, true);
                }
            }
        }
    }
}
