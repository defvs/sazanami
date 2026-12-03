import QtQuick
import QtQuick.Layouts
import QtQuick.Dialogs

// The identity acted as: the node's identities (and which one signing actions act as), its follow link, profile and
// devices; and the node.
Page {
    id: p
    property var link: null
    property var devices: []
    property var st: null
    property bool loaded: false
    property string error: ""
    property string profileError: ""
    property string dirError: ""
    title: "Identity"

    function load() {
        error = "";
        const asq = App.asParam();
        Promise.all([
            App.req("/api/identities"), App.req(App.url("/api/link", asq)), App.req(App.url("/api/profile", asq)),
            App.req(App.url("/api/devices", asq)), App.req("/api/status")
        ]).then(([ids, link, profile, devices, st]) => {
            App.identities = ids.identities;
            App.status = st;
            if (App.actAs && !App.local(App.actAs)) { App.setAs(""); return; }
            p.link = link;
            // The link's start in view, not its end.
            linkField.cursorPosition = 0;
            p.devices = devices.devices;
            p.st = st;
            nameField.text = profile && profile.name ? profile.name : "";
            aboutField.text = profile && profile.about ? profile.about : "";
            copyBtn.text = "Copy";
            dirField.text = st.download_dir || "";
            p.loaded = true;
        }, (e) => { p.error = e.message; });
    }

    RowLayout {
        Layout.fillWidth: true
        spacing: 12
        Heading { text: "Identity"; Layout.fillWidth: true }
        Btn {
            // `szn identity` acts on the node of this computer's data folder.
            objectName: "add-identity"
            visible: !App.remote
            text: "Add an identity"
            onClicked: App.go("/identity/add")
        }
    }
    Msg { text: p.error }

    ColumnLayout {
        visible: p.loaded
        Layout.fillWidth: true
        spacing: Theme.gap * 1.5

        // The node's identities.
        Heading { visible: App.identities.length > 1; level: 2; text: "Identities" }
        Repeater {
            model: App.identities.length > 1 ? App.identities : []
            Panel {
                id: row
                required property var modelData
                readonly property var i: modelData
                readonly property bool acting: i.key === App.asKey()
                objectName: "identity"
                RowLayout {
                    Layout.fillWidth: true
                    spacing: 12
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 3
                        Flow {
                            Layout.fillWidth: true
                            spacing: 6
                            Link {
                                text: row.i.name || row.i.fp
                                to: "/key/" + row.i.key
                                width: Math.min(implicitWidth, parent.width)
                                elide: Text.ElideRight
                            }
                            Badge { visible: !!row.i.main; text: "main" }
                            Badge { visible: row.i.state !== "active"; text: row.i.state; kind: "unknown" }
                        }
                        Muted {
                            text: row.i.fp
                            font.family: Theme.mono
                            font.pixelSize: Theme.small
                            Layout.fillWidth: true
                            wrapMode: Text.WrapAnywhere
                        }
                    }
                    Badge {
                        objectName: "identity-signing"
                        visible: row.acting
                        text: "signing"
                        kind: "own"
                        Layout.alignment: Qt.AlignTop
                    }
                    Btn {
                        objectName: "identity-sign-as"
                        visible: !row.acting
                        small: true
                        text: "Sign as"
                        Layout.alignment: Qt.AlignTop
                        onClicked: App.setAs(row.i.key)
                    }
                }
            }
        }

        // The follow link.
        Heading { level: 2; text: "Follow link" }
        Panel {
            RowLayout {
                Layout.fillWidth: true
                spacing: 8
                Field {
                    id: linkField
                    objectName: "follow-link"
                    Layout.fillWidth: true
                    readOnly: true
                    Accessible.name: "Follow link"
                    text: p.link ? p.link.link : ""
                }
                Btn {
                    id: copyBtn
                    objectName: "copy-link"
                    text: "Copy"
                    onClicked: {
                        linkField.selectAll();
                        linkField.copy();
                        text = "Copied";
                    }
                }
            }
            GridLayout {
                Layout.fillWidth: true
                columns: 2
                columnSpacing: 14
                rowSpacing: 4
                Muted { text: "Key"; Layout.alignment: Qt.AlignTop }
                Selectable { objectName: "link-key"; mono: true; text: p.link ? p.link.key : ""; Layout.fillWidth: true }
                Muted { text: "Fingerprint"; Layout.alignment: Qt.AlignTop }
                Selectable { mono: true; text: p.link ? p.link.fp : ""; Layout.fillWidth: true }
            }
        }

        // The profile.
        Heading { level: 2; text: "Profile" }
        Panel {
            Muted { text: "Name"; font.pixelSize: Theme.small }
            Field {
                id: nameField
                objectName: "profile-name"
                Layout.fillWidth: true
                Accessible.name: "Name"
                onAccepted: saveBtn.clicked()
            }
            Muted { text: "About"; font.pixelSize: Theme.small }
            Area {
                id: aboutField
                objectName: "profile-about"
                Layout.fillWidth: true
                Layout.preferredHeight: Math.max(implicitHeight, 72)
                Accessible.name: "About"
            }
            Msg { text: p.profileError }
            RowLayout {
                Layout.fillWidth: true
                Item { Layout.fillWidth: true }
                Btn {
                    id: saveBtn
                    objectName: "profile-save"
                    primary: true
                    text: App.signing("Save")
                    onClicked: {
                        p.profileError = "";
                        busy = true;
                        App.post("/api/profile", App.withAs({ name: nameField.text, about: aboutField.text }), () => {
                            busy = false;
                            App.reloadIdentities(() => App.refresh());
                        }, (m) => { busy = false; p.profileError = m; });
                    }
                }
            }
        }

        // The devices.
        Heading { level: 2; text: "Devices" }
        TextMetrics { id: dayM; font.pixelSize: Theme.base; text: "0000-00-00" }
        ColumnLayout {
            id: devTable
            readonly property real addedW: Math.max(dayM.width, addedHead.implicitWidth) + 4
            Layout.fillWidth: true
            spacing: 6
            RowLayout {
                Layout.fillWidth: true
                spacing: 12
                Muted { text: "Fingerprint"; Layout.fillWidth: true; Layout.preferredWidth: 3 }
                Muted { text: "Label"; Layout.fillWidth: true; Layout.preferredWidth: 2 }
                Muted { id: addedHead; text: "Added"; Layout.preferredWidth: devTable.addedW }
            }
            Rectangle { Layout.fillWidth: true; implicitHeight: 1; color: Theme.border }
            Repeater {
                model: p.devices
                RowLayout {
                    id: dv
                    required property var modelData
                    readonly property var dev: modelData
                    objectName: "device"
                    Layout.fillWidth: true
                    spacing: 12
                    Flow {
                        Layout.fillWidth: true
                        Layout.preferredWidth: 3
                        spacing: 6
                        PText {
                            text: dv.dev.fp
                            font.family: Theme.mono
                            font.pixelSize: Theme.small
                            width: Math.min(implicitWidth, parent.width)
                            wrapMode: Text.WrapAnywhere
                        }
                        Badge { visible: !!dv.dev.this; text: "this computer"; kind: "own" }
                        Badge { visible: !!dv.dev.revoked; text: "revoked"; kind: "blocked" }
                    }
                    PText {
                        text: dv.dev.label || ""
                        Layout.fillWidth: true
                        Layout.preferredWidth: 2
                        Layout.alignment: Qt.AlignTop
                        wrapMode: Text.Wrap
                    }
                    PText {
                        text: App.day(dv.dev.added)
                        Layout.preferredWidth: devTable.addedW
                        Layout.alignment: Qt.AlignTop
                    }
                }
            }
        }

        // The node.
        Heading { level: 2; text: "Node" }
        Panel {
            Muted { text: "Download folder"; font.pixelSize: Theme.small }
            RowLayout {
                Layout.fillWidth: true
                spacing: 8
                Field {
                    id: dirField
                    objectName: "download-dir"
                    Layout.fillWidth: true
                    Accessible.name: "Download folder"
                    onAccepted: if (dirBtn.enabled) dirBtn.clicked()
                }
                Btn {
                    // The folder is on the node's machine: picking one here only makes sense for the local node.
                    visible: !App.remote
                    text: "Browse…"
                    onClicked: dirDlg.open()
                }
                Btn {
                    id: dirBtn
                    objectName: "download-dir-save"
                    text: "Save"
                    enabled: !busy && !!p.st && dirField.text.trim() !== "" && dirField.text.trim() !== p.st.download_dir
                    onClicked: {
                        p.dirError = "";
                        busy = true;
                        App.post("/api/settings", { download_dir: dirField.text.trim() }, () => { busy = false; App.refresh(); },
                            (m) => { busy = false; p.dirError = m; });
                    }
                }
            }
            Msg { objectName: "download-dir-error"; text: p.dirError }
            Facts {
                objectName: "node-facts"
                rows: p.st ? [
                    ["Data folder", p.st.data_dir],
                    ["Peers", p.st.net && p.st.net.running ? String(p.st.net.connected) : "network off"],
                    ["Library folders", String(p.st.library_folders)],
                    ["Version", p.st.version]
                ] : []
            }
        }
        FolderDialog {
            id: dirDlg
            currentFolder: "file://" + dirField.text
            onAccepted: dirField.text = decodeURIComponent(String(selectedFolder).replace(/^file:\/\//, ""))
        }
    }
}
