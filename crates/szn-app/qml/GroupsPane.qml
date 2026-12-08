pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import QtQuick.Dialogs
import net.sazanami.app

// Private groups: the node's groups; the selected one's members (who is online), its folder, and for the founder its
// invites (a link to copy, for one person, used once) and Remove; leaving. Shown in Settings once the node has a group;
// File → New Group… and Join Group… open the prompts.
ColumnLayout {
    id: gp
    objectName: "groups-pane"
    property var prompt: null
    // The group shown (its id) and its details (`GET /api/groups/{id}`: members, invites).
    property string gid: ""
    property var detail: null
    readonly property var g: { void App.groups; return App.group(gid); }
    readonly property bool founder: !!g && g.role === "founder"
    readonly property string gstate: g ? g.state || "" : ""
    // The invite shown with its link (the one just made, or the one selected): its id.
    property string inviteId: ""
    readonly property var invite: { void detail; return detail && inviteId ? (detail.invites || []).find((x) => x.id === inviteId) || null : null; }
    property alias groupsTable: table
    property alias membersTable: members
    property alias invitesTable: invites
    spacing: 10

    readonly property var refusals: ({ used: "The invite was used already", expired: "The invite expired",
        unknown: "The founder does not know this invite", cancelled: "The founder cancelled the invite",
        removed: "Removed by the founder" })

    function load() {
        App.reloadGroups(() => gp.list());
        loadDetail();
    }
    function list() {
        rows.setJson(JSON.stringify(App.groups));
        if (!gid || !App.group(gid)) gid = App.groups.length ? App.groups[0].id : "";
        table.selKey = gid;
        table.sync();
    }
    function loadDetail() {
        const id = gid;
        if (!id) { detail = null; return; }
        App.fetch("/api/groups/" + id, (v) => {
            if (id !== gp.gid) return;
            gp.detail = v;
            memberRows.setJson(JSON.stringify((v.members || []).filter((m) => m.state !== "removed")));
            members.sync();
            inviteRows.setJson(JSON.stringify(v.invites || []));
            invites.selKey = gp.inviteId;
            invites.sync();
        }, () => {});
    }
    // Shows a group: its row selected.
    function show(id) {
        gid = id;
        list();
        loadDetail();
    }

    // New Group…: a name; then the group shown, and the prompt for its first invite.
    function create() {
        prompt.ask({ heading: "New group", hint: "Name", okText: "Create",
            accept: (name) => App.send("/api/groups", App.withAs({ name: name }), (v) => {
                gp.prompt.close();
                Nav.settingsSection("groups");
                App.reloadGroups(() => { gp.show(String(v.id)); gp.inviteSomeone(); });
            }, (m) => gp.prompt.fail(m)) });
    }
    // Join Group…: an invite link (pasted, or handed over).
    function join(link) {
        prompt.ask({ heading: "Join a group", hint: "sazanami://join/…", okText: "Join", text: link || "",
            accept: (l) => App.send("/api/groups/join", App.withAs({ link: l }), (v) => {
                gp.prompt.close();
                Nav.settingsSection("groups");
                App.reloadGroups(() => gp.show(String(v.id)));
            }, (m) => gp.prompt.fail(m)) });
    }
    // Invite…: whom it is for (the name the members see until they have their own), then the link.
    function inviteSomeone() {
        const id = gid;
        if (!founder) return;
        prompt.ask({ heading: "Invite someone to " + g.name, hint: "Their name", okText: "Make link",
            accept: (who) => App.send("/api/groups/" + id + "/invite", { name: who }, (v) => {
                gp.prompt.close();
                if (id !== gp.gid) return;
                gp.inviteId = String(v.id);
                gp.loadDetail();
            }, (m) => gp.prompt.fail(m)) });
    }
    function cancelInvite() {
        const x = invites.sel;
        const id = gid;
        if (!x || x.state !== "open") return;
        App.send("/api/groups/" + id + "/invites/" + x.id + "/cancel", {}, () => gp.loadDetail(), (m) => App.fail(m));
    }
    function removeMember() {
        const m = members.sel;
        const id = gid;
        if (!g || !m || m.you || m.role === "founder") return;
        Nav.ask("Remove " + Fmt.userName(m) + " from " + g.name + "?", "Remove",
            () => App.send("/api/groups/" + id + "/remove", { key: m.key }, () => { gp.load(); Nav.changed(); }, (e) => App.fail(e)));
    }
    function leave() {
        const id = gid;
        if (!g || founder) return;
        // Leave a group the node is in; stop a join; forget a group it was refused or removed from.
        const verb = gstate === "joining" ? "Stop joining" : gstate === "joined" ? "Leave" : "Forget";
        Nav.ask(verb + " " + g.name + "?", verb,
            () => App.send("/api/groups/" + id + "/leave", {}, () => {
                gp.gid = "";
                App.reloadGroups(() => { gp.list(); gp.loadDetail(); if (!App.hasGroups) Nav.settingsSection("folders"); });
                Nav.changed();
            }, (e) => App.fail(e)));
    }
    function moveFolder(path) {
        const id = gid;
        App.send("/api/groups/" + id + "/folder", { path: path }, () => App.reloadGroups(), (m) => App.fail(m));
    }
    // The state of a group in a few words ("" for a group the node is in).
    function stateText(x) {
        if (!x) return "";
        if (x.state === "joining") return "Waiting for the founder";
        if (x.state === "refused") return gp.refusals[x.error] || x.error || "Refused";
        if (x.state === "removed") return "Removed";
        return x.role === "founder" ? "Founder" : "";
    }
    function inviteState(x) {
        if (x.state === "open") return "Open until " + Fmt.day(x.expires_ms);
        if (x.state === "used") return "Used by " + Fmt.userName(x.used_by);
        return x.state === "expired" ? "Expired" : x.state === "cancelled" ? "Cancelled" : "";
    }

    onVisibleChanged: if (visible) load()
    onGidChanged: {
        detail = null;
        inviteId = "";
        memberRows.setJson("[]");
        inviteRows.setJson("[]");
        members.selKey = "";
        invites.selKey = "";
        if (visible) loadDetail();
    }
    Connections {
        target: App
        function onGroupsChanged() { if (gp.visible) { gp.list(); gp.loadDetail(); } }
    }
    Timer {
        // Members come online and go, invites get used: read again while the pane is shown.
        interval: 5000
        repeat: true
        running: gp.visible && App.connected && gp.gid !== ""
        onTriggered: gp.loadDetail()
    }

    RowsModel { id: rows; key: "id" }
    RowsModel { id: memberRows; key: "key" }
    RowsModel { id: inviteRows; key: "id" }

    RowLayout {
        spacing: 6
        PButton { objectName: "groups-new"; text: "New group…"; iconName: "plus"; onClicked: gp.create() }
        PButton { objectName: "groups-join"; text: "Join group…"; onClicked: gp.join("") }
    }
    KeyTable {
        id: table
        objectName: "groups-table"
        list: rows
        columns: [
            { key: "icon", kind: "state", w: 30 },
            { key: "name", title: "Group", w: 240, stretch: true, min: 140, sortable: true },
            { key: "members", title: "Members", kind: "num", align: "right", w: 80, sortable: true, desc: true },
            { key: "state", title: "", w: 260 }
        ]
        cell: function (x, key) {
            if (!x) return "";
            if (key === "icon") return { icon: "group" };
            if (key === "name") return x.name || "";
            if (key === "members") return x.state === "joined" ? Fmt.count(x.members || 0) : "";
            if (key === "state") return gp.stateText(x);
            return "";
        }
        onPicked: (i) => gp.gid = rows.keyAt(i)
    }

    Group {
        objectName: "group-box"
        title: gp.g ? gp.g.name : ""
        visible: !!gp.g
        Layout.fillWidth: true
        ColumnLayout {
            anchors.left: parent.left
            anchors.right: parent.right
            spacing: 8
            RowLayout {
                spacing: 6
                PButton {
                    objectName: "group-invite"
                    visible: gp.founder
                    text: "Invite…"
                    iconName: "plus"
                    onClicked: gp.inviteSomeone()
                }
                PButton {
                    objectName: "group-remove"
                    visible: gp.founder
                    text: "Remove"
                    enabled: !!members.sel && !members.sel.you && members.sel.role !== "founder"
                    onClicked: gp.removeMember()
                }
                PButton {
                    objectName: "group-leave"
                    visible: !gp.founder
                    text: gp.gstate === "joining" ? "Stop joining" : gp.gstate === "joined" ? "Leave group" : "Forget group"
                    onClicked: gp.leave()
                }
            }
            // How long a join can wait for the founder's node.
            Muted {
                objectName: "group-state"
                visible: text !== ""
                text: gp.g && gp.gstate === "joining" && gp.g.expires_ms ? "Invite valid until " + Fmt.day(gp.g.expires_ms) : ""
            }
            KeyTable {
                id: members
                objectName: "group-members"
                visible: gp.gstate === "joined"
                list: memberRows
                columns: [
                    { key: "who", kind: "avatar", w: 30 },
                    { key: "name", title: "Member", kind: "link", w: 220, stretch: true, min: 140, sortable: true },
                    { key: "fp", title: "Fingerprint", w: 190 },
                    { key: "online", title: "", kind: "state", w: 90 },
                    { key: "role", title: "", w: 100 }
                ]
                cell: function (m, key) {
                    if (!m) return "";
                    if (key === "who") return m;
                    if (key === "name") return { text: Fmt.userName(m), target: m.key };
                    if (key === "fp") return Fmt.groups(m.fp);
                    if (key === "online") return m.you ? "" : m.online ? { icon: "dot", color: Theme.ok, text: "Online" } : "";
                    if (key === "role") return [m.role === "founder" ? "Founder" : "", m.you ? "You" : ""].filter((x) => x).join(", ");
                    return "";
                }
            }
            // Where the group's downloads go (a library folder shared with this group only).
            RowLayout {
                visible: gp.gstate === "joined" && !!gp.g.folder
                Layout.fillWidth: true
                spacing: 6
                T { text: "Folder" }
                T {
                    objectName: "group-folder"
                    Layout.fillWidth: true
                    text: gp.g && gp.g.folder ? gp.g.folder : ""
                    elide: Text.ElideMiddle
                }
                PButton { objectName: "group-folder-choose"; text: "Change…"; onClicked: folderDialog.open() }
            }
        }
    }

    Group {
        objectName: "group-invites"
        title: "Invites"
        visible: gp.founder && (inviteRows.count > 0 || !!gp.invite)
        Layout.fillWidth: true
        ColumnLayout {
            anchors.left: parent.left
            anchors.right: parent.right
            spacing: 8
            RowLayout {
                objectName: "group-invite-row"
                visible: !!gp.invite && gp.invite.state === "open" && !!gp.invite.link
                Layout.fillWidth: true
                spacing: 6
                Field {
                    objectName: "group-invite-link"
                    Layout.fillWidth: true
                    readOnly: true
                    font.family: Theme.mono
                    text: gp.invite && gp.invite.link ? gp.invite.link : ""
                    onTextChanged: cursorPosition = 0
                }
                PButton {
                    objectName: "group-invite-copy"
                    text: "Copy"
                    iconName: "copy"
                    onClicked: Backend.copy(gp.invite.link)
                }
            }
            Muted {
                objectName: "group-invite-note"
                visible: !!gp.invite && gp.invite.state === "open"
                text: gp.invite ? "For " + (gp.invite.name || "one person") + "; works once, until " + Fmt.day(gp.invite.expires_ms) : ""
            }
            KeyTable {
                id: invites
                objectName: "group-invites-table"
                list: inviteRows
                columns: [
                    { key: "name", title: "For", w: 200, stretch: true, min: 120 },
                    { key: "created_ms", title: "Made", w: 150 },
                    { key: "state", title: "", w: 220 }
                ]
                cell: function (x, key) {
                    if (!x) return "";
                    if (key === "name") return x.name || "";
                    if (key === "created_ms") return Fmt.stamp(x.created_ms);
                    if (key === "state") return gp.inviteState(x);
                    return "";
                }
                onPicked: (i) => gp.inviteId = inviteRows.keyAt(i)
            }
            RowLayout {
                spacing: 6
                PButton {
                    objectName: "group-invite-cancel"
                    text: "Cancel invite"
                    enabled: !!invites.sel && invites.sel.state === "open"
                    onClicked: gp.cancelInvite()
                }
            }
        }
    }

    FolderDialog {
        id: folderDialog
        title: gp.g ? gp.g.name : ""
        onAccepted: {
            const path = Backend.localPath(String(selectedFolder));
            if (path) gp.moveFolder(path);
        }
    }
}
