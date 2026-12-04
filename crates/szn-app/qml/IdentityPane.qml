pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import QtQuick.Dialogs
import net.sazanami.app

// Identity: the node's identities, the selected one's follow link, profile and devices.
ColumnLayout {
    id: ip
    objectName: "identity-pane"
    property var revoke: null
    // The identity shown (its key).
    property string uid: ""
    readonly property var me: App.local(uid)
    property string link: ""
    // `GET /api/profile` of the identity shown (null: none yet).
    property var profile: null
    property var devices: []
    // Facts the identities list lacks, by key: {avatar, records}.
    property var known: ({})
    // The picture chosen and not saved: undefined (none), "" (taken away) or a file.
    property var picture: undefined
    property alias identities: ids
    property alias devicesTable: devs
    property alias nameField: name
    property alias aboutField: about
    readonly property bool dirty: !!me && (name.text.trim() !== (profile ? profile.name || "" : "") || about.text !== (profile ? profile.about || "" : "") || picture !== undefined)
    spacing: 10

    function load() {
        if (!uid || !App.local(uid)) uid = App.asKey();
        listIdentities();
        for (const i of App.identities) {
            App.fetch("/api/key/" + i.key, (v) => {
                const k = Object.assign({}, ip.known);
                k[i.key] = { avatar: v.avatar || "", records: v.records || 0 };
                ip.known = k;
                ip.listIdentities();
            }, () => {});
        }
        loadIdentity();
    }
    function listIdentities() {
        rows.setJson(JSON.stringify(App.identities.map((i) => Object.assign({}, i, ip.known[i.key] || {}))));
        ids.selKey = uid;
        ids.sync();
    }
    function loadIdentity() {
        const k = uid;
        if (!k) return;
        App.fetch(App.url("/api/link", { as: k }), (v) => { if (k === ip.uid) ip.link = v.link || ""; }, () => {});
        App.fetch(App.url("/api/profile", { as: k }), (v) => { if (k === ip.uid) { ip.profile = v; ip.revert(); } }, (m) => App.fail ? App.fail(m) : App.say(m));
        loadDevices();
    }
    function loadDevices() {
        const k = uid;
        App.fetch(App.url("/api/devices", { as: k }), (v) => {
            if (k !== ip.uid) return;
            ip.devices = v.devices || [];
            devRows.setJson(JSON.stringify(ip.devices));
            devs.sync();
        }, (m) => App.fail ? App.fail(m) : App.say(m));
    }
    function revert() {
        name.text = profile ? profile.name || "" : "";
        about.text = profile ? profile.about || "" : "";
        picture = undefined;
    }
    function save() {
        const b = { name: name.text.trim(), about: about.text.trim(), as: uid };
        if (picture !== undefined) b.avatar = picture;
        App.send("/api/profile", b, () => {
            ip.picture = undefined;
            App.reloadIdentities(() => ip.load());
            Nav.changed();
        }, (m) => App.fail ? App.fail(m) : App.say(m));
    }
    function deviceName(d) {
        if (!d) return "";
        return d.this ? "This device" : d.label || "Unnamed";
    }
    function revokeDevice(d) {
        if (d) revoke.openFor(d, d.label || "device " + Fmt.groups(String(d.fp).slice(0, 8)));
    }

    onVisibleChanged: if (visible) load()
    onUidChanged: { profile = null; link = ""; devices = []; devRows.setJson("[]"); revert(); if (visible) loadIdentity(); }
    Connections {
        target: App
        function onIdentitiesChanged() { if (ip.visible) ip.listIdentities(); }
    }
    Connections {
        target: ip.revoke
        function onDone() { ip.loadDevices(); }
    }

    RowsModel { id: rows; key: "key" }
    RowsModel { id: devRows; key: "key" }

    RowLayout {
        spacing: 6
        PButton { objectName: "identity-add"; text: "Add an identity…"; iconName: "plus"; onClicked: Nav.addIdentityRequested() }
    }
    KeyTable {
        id: ids
        objectName: "identities-table"
        list: rows
        columns: [
            { key: "who", kind: "avatar", w: 30 },
            { key: "name", title: "Name", w: 220, stretch: true, min: 140 },
            { key: "fp", title: "Fingerprint", w: 190 },
            { key: "role", title: "", w: 130 },
            { key: "records", title: "Records", kind: "num", align: "right", w: 70 }
        ]
        cell: function (x, key) {
            if (!x) return "";
            if (key === "who") return x;
            if (key === "name") return x.name || "";
            if (key === "fp") return Fmt.groups(x.fp);
            if (key === "role") return x.state === "waiting" ? "Waiting to join" : x.state === "revoked" ? "Revoked" : x.main ? "Main" : "";
            if (key === "records") return x.records === undefined ? "" : x.records;
            return "";
        }
        onPicked: (i) => ip.uid = rows.keyAt(i)
    }

    Group {
        title: "Follow link"
        Layout.fillWidth: true
        RowLayout {
            anchors.left: parent.left
            anchors.right: parent.right
            spacing: 6
            Field {
                objectName: "identity-link"
                Layout.fillWidth: true
                readOnly: true
                font.family: Theme.mono
                text: ip.link
                // Shown from its start.
                onTextChanged: cursorPosition = 0
            }
            PButton {
                objectName: "identity-copy"
                text: "Copy"
                iconName: "copy"
                enabled: ip.link !== ""
                onClicked: Backend.copy(ip.link)
            }
        }
    }

    Group {
        title: "Profile"
        Layout.fillWidth: true
        GridLayout {
            anchors.left: parent.left
            anchors.right: parent.right
            columns: 2
            columnSpacing: 10
            rowSpacing: 6

            T { text: "Name" }
            Field {
                id: name
                objectName: "profile-name"
                Layout.fillWidth: true
                Layout.maximumWidth: 420
                hint: "None"
            }
            T { text: "About"; Layout.alignment: Qt.AlignTop; Layout.topMargin: 6 }
            Area {
                id: about
                objectName: "profile-about"
                Layout.fillWidth: true
                Layout.maximumWidth: 560
                Layout.preferredHeight: 64
                background: Rectangle { color: Theme.base; border.color: about.activeFocus ? Theme.highlight : Theme.frame }
            }
            T { text: "Picture"; Layout.alignment: Qt.AlignTop; Layout.topMargin: 10 }
            RowLayout {
                spacing: 8
                Avatar {
                    objectName: "profile-picture"
                    Layout.preferredWidth: 44
                    Layout.preferredHeight: 44
                    avatar: ip.picture === undefined && ip.profile ? ip.profile.avatar || "" : ""
                    name: name.text
                    key: ip.uid
                }
                T {
                    objectName: "profile-picture-file"
                    visible: typeof ip.picture === "string" && ip.picture !== ""
                    text: typeof ip.picture === "string" ? ip.picture.replace(/^.*[\\/]/, "") : ""
                    Layout.maximumWidth: 240
                }
                PButton { objectName: "profile-choose"; text: "Choose…"; onClicked: pictureDialog.open() }
                PButton {
                    objectName: "profile-remove"
                    text: "Remove"
                    enabled: ip.picture === undefined ? !!ip.profile && !!ip.profile.avatar : ip.picture !== ""
                    onClicked: ip.picture = ip.profile && ip.profile.avatar ? "" : undefined
                }
            }
            Item { implicitWidth: 1 }
            RowLayout {
                spacing: 6
                PButton { objectName: "profile-save"; text: "Save"; highlighted: ip.dirty; enabled: ip.dirty && name.text.trim() !== ""; onClicked: ip.save() }
                PButton { objectName: "profile-revert"; text: "Revert"; enabled: ip.dirty; onClicked: ip.revert() }
            }
        }
    }

    Group {
        title: "Devices"
        Layout.fillWidth: true
        ColumnLayout {
            anchors.left: parent.left
            anchors.right: parent.right
            spacing: 6
            KeyTable {
                id: devs
                objectName: "devices-table"
                list: devRows
                columns: [
                    { key: "label", title: "Device", w: 200, stretch: true, min: 140 },
                    { key: "fp", title: "Fingerprint", w: 190 },
                    { key: "added", title: "Added", w: 100 },
                    { key: "state", title: "", w: 90 }
                ]
                cell: function (d, key) {
                    if (!d) return "";
                    if (key === "label") return ip.deviceName(d);
                    if (key === "fp") return Fmt.groups(d.fp);
                    if (key === "added") return Fmt.day(d.added);
                    if (key === "state") return d.revoked ? "Revoked" : "";
                    return "";
                }
            }
            PButton {
                objectName: "device-revoke"
                Layout.alignment: Qt.AlignLeft
                text: "Revoke"
                enabled: !!devs.sel && !devs.sel.this && !devs.sel.revoked
                onClicked: ip.revokeDevice(devs.sel)
            }
        }
    }

    FileDialog {
        id: pictureDialog
        title: "Picture"
        fileMode: FileDialog.OpenFile
        nameFilters: ["Pictures (*.jpg *.jpeg *.png)"]
        onAccepted: {
            const p = Backend.localPath(String(selectedFile));
            if (p) ip.picture = p;
        }
    }
}
