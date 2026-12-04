pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import net.sazanami.app

// Following and trusts: follow by link, the followed keys in priority order with their feed limits, the trusted and
// the blocked keys (trusts and blocks are those of the identity acted as).
ColumnLayout {
    id: fp
    objectName: "follow-pane"
    property string error: ""
    // The answer of `GET /api/follows`.
    property var follows: null
    property alias linkField: link
    property alias followed: followed
    property alias trusted: trusted
    property alias blocked: blocked
    readonly property var own: follows && follows.own ? follows.own : { key: "", trusts: [], blocks: [] }
    // Each followed key's place in the order, from 1 (the node's `priority` counts the user's own identities too).
    readonly property var places: {
        const m = {};
        if (follows) (follows.following || []).forEach((x, i) => { m[x.key] = i + 1; });
        return m;
    }
    spacing: 10

    function focusLink() { link.forceActiveFocus(); }
    function load() {
        App.fetch(App.url("/api/follows", App.asParam()), (v) => {
            fp.follows = v;
            followedRows.setJson(JSON.stringify(v.following || []));
            trustedRows.setJson(JSON.stringify(v.trusted || []));
            blockedRows.setJson(JSON.stringify(v.blocked || []));
            followed.sync();
            trusted.sync();
            blocked.sync();
        }, (m) => App.fail ? App.fail(m) : App.say(m));
    }
    function changed() {
        load();
        Nav.changed();
    }
    // A key's name: its profile's, else its fingerprint's start.
    function nameOf(u) { return Fmt.userName(u); }
    function byText(keys) {
        const all = follows ? (follows.following || []).concat(follows.trusted || [], follows.blocked || []) : [];
        return (keys || []).map((k) => {
            if (k === fp.own.key) return "You";
            const l = App.local(k);
            if (l) return l.name || Fmt.groups(String(l.fp).slice(0, 16));
            const u = all.find((x) => x.key === k);
            return u ? Fmt.userName(u) : String(k).slice(0, 16) + "…";
        }).join(", ");
    }
    function quotaText(q) {
        if (!q) return "";
        return Fmt.quota(q) + (q.level === "over" ? " · over the limit" : q.level === "near" ? " · near the limit" : "");
    }
    function feedCell(u) {
        if (!u.quota) return "";
        return { icon: u.quota.level === "ok" ? "" : "warning", color: u.quota.level === "over" ? Theme.bad : Theme.warn, text: quotaText(u.quota) };
    }
    function trusts(k) { return own.trusts.some((x) => x.key === k); }
    function blocks(k) { return own.blocks.some((x) => x.key === k); }

    function submit(how) {
        const t = link.text.trim();
        if (t === "") return;
        error = "";
        const done = () => { link.text = ""; fp.changed(); };
        const fail = (m) => { fp.error = m; };
        if (how === "follow") App.send("/api/follow", { key: t }, done, fail);
        else App.send("/api/" + how, App.withAs({ key: t }), done, fail);
    }
    function move(u, by) {
        const keys = (follows.following || []).map((x) => x.key);
        const i = keys.indexOf(u.key);
        const j = i + by;
        if (i < 0 || j < 0 || j >= keys.length) return;
        keys.splice(i, 1);
        keys.splice(j, 0, u.key);
        App.send("/api/follows/order", { keys: keys }, () => fp.changed(), (m) => App.fail ? App.fail(m) : App.say(m));
    }
    function setLimit(u, l) { App.send("/api/limit", { key: u.key, limit: l }, () => fp.changed(), (m) => App.fail ? App.fail(m) : App.say(m)); }
    function unfollow(u) {
        Nav.ask("Unfollow " + nameOf(u) + "?", "Unfollow", () => App.send("/api/unfollow", { key: u.key }, () => fp.changed(), (m) => App.fail ? App.fail(m) : App.say(m)));
    }
    function follow(u) { App.send("/api/follow", { key: u.key }, () => fp.changed(), (m) => App.fail ? App.fail(m) : App.say(m)); }
    function untrust(u) { App.send("/api/untrust", App.withAs({ key: u.key }), () => fp.changed(), (m) => App.fail ? App.fail(m) : App.say(m)); }
    function block(u) {
        Nav.ask("Block " + nameOf(u) + "?", "Block", () => App.send("/api/block", App.withAs({ key: u.key }), () => fp.changed(), (m) => App.fail ? App.fail(m) : App.say(m)));
    }
    function unblock(u) { App.send("/api/unblock", App.withAs({ key: u.key }), () => fp.changed(), (m) => App.fail ? App.fail(m) : App.say(m)); }

    onVisibleChanged: if (visible) load()
    Connections {
        target: App
        function onActAsChanged() { if (fp.visible) fp.load(); }
    }
    Connections {
        target: Nav
        function onChanged() { if (fp.visible) fp.load(); }
    }

    Timer {
        // The names and feeds of keys just followed come with the node's next fetch: read again while shown.
        interval: 5000
        repeat: true
        running: fp.visible && App.connected
        onTriggered: fp.load()
    }

    RowsModel { id: followedRows; key: "key" }
    RowsModel { id: trustedRows; key: "key" }
    RowsModel { id: blockedRows; key: "key" }

    RowLayout {
        Layout.fillWidth: true
        spacing: 6
        Field {
            id: link
            objectName: "follow-link"
            Layout.fillWidth: true
            Layout.maximumWidth: 560
            hint: "Follow link or key"
            onTextEdited: fp.error = ""
            onAccepted: fp.submit("follow")
        }
        PButton { objectName: "follow-follow"; text: "Follow"; highlighted: true; enabled: link.text.trim() !== ""; onClicked: fp.submit("follow") }
        PButton { objectName: "follow-trust"; text: "Trust"; enabled: link.text.trim() !== ""; onClicked: fp.submit("trust") }
        PButton { objectName: "follow-block"; text: "Block"; enabled: link.text.trim() !== ""; onClicked: fp.submit("block") }
    }
    T {
        objectName: "follow-error"
        Layout.fillWidth: true
        visible: fp.error !== ""
        text: fp.error
        color: Theme.bad
    }

    Group {
        title: "Followed"
        Layout.fillWidth: true
        ColumnLayout {
            anchors.left: parent.left
            anchors.right: parent.right
            spacing: 6
            KeyTable {
                id: followed
                objectName: "followed-table"
                list: followedRows
                columns: [
                    { key: "priority", title: "#", kind: "num", align: "right", w: 34, sortable: true },
                    { key: "who", kind: "avatar", w: 30 },
                    { key: "name", title: "Name", kind: "link", w: 220, stretch: true, min: 140, sortable: true },
                    { key: "records", title: "Records", kind: "num", align: "right", w: 70, sortable: true, desc: true },
                    { key: "feed", title: "Feed", kind: "state", w: 200 },
                    { key: "limit", title: "Limit", w: 70 }
                ]
                cell: function (u, key) {
                    if (!u) return "";
                    if (key === "priority") return fp.places[u.key] || "";
                    if (key === "who") return u;
                    if (key === "name") return { text: fp.nameOf(u), target: u.key };
                    if (key === "records") return u.records;
                    if (key === "feed") return fp.feedCell(u);
                    if (key === "limit") return u.quota && u.quota.custom ? "Raised" : "Default";
                    return "";
                }
            }
            Flow {
                Layout.fillWidth: true
                spacing: 6
                readonly property var u: followed.sel
                readonly property int n: fp.follows ? (fp.follows.following || []).length : 0
                readonly property int at: u && fp.follows ? (fp.follows.following || []).findIndex((x) => x.key === u.key) : -1
                PButton { objectName: "followed-up"; text: "Up"; iconName: "up"; enabled: parent.at > 0; onClicked: fp.move(parent.u, -1) }
                PButton { objectName: "followed-down"; text: "Down"; iconName: "down"; enabled: parent.at >= 0 && parent.at < parent.n - 1; onClicked: fp.move(parent.u, 1) }
                PButton { objectName: "followed-raise"; text: "Raise limit"; enabled: !!parent.u && !!parent.u.quota; onClicked: fp.setLimit(parent.u, "double") }
                PButton { objectName: "followed-default"; text: "Default limit"; enabled: !!parent.u && !!parent.u.quota && parent.u.quota.custom; onClicked: fp.setLimit(parent.u, "default") }
                PButton { objectName: "followed-unfollow"; text: "Unfollow"; enabled: !!parent.u; onClicked: fp.unfollow(parent.u) }
            }
        }
    }

    Group {
        title: "Trusted"
        Layout.fillWidth: true
        ColumnLayout {
            anchors.left: parent.left
            anchors.right: parent.right
            spacing: 6
            KeyTable {
                id: trusted
                objectName: "trusted-table"
                list: trustedRows
                columns: [
                    { key: "who", kind: "avatar", w: 30 },
                    { key: "name", title: "Name", kind: "link", w: 220, stretch: true, min: 140, sortable: true },
                    { key: "by", title: "Trusted by", w: 200 },
                    { key: "feed", title: "Feed", w: 200 }
                ]
                cell: function (u, key) {
                    if (!u) return "";
                    if (key === "who") return u;
                    if (key === "name") return { text: fp.nameOf(u), target: u.key };
                    if (key === "by") return fp.byText(u.by);
                    if (key === "feed") return fp.quotaText(u.quota);
                    return "";
                }
            }
            Flow {
                Layout.fillWidth: true
                spacing: 6
                readonly property var u: trusted.sel
                PButton { objectName: "trusted-follow"; text: "Follow"; enabled: !!parent.u; onClicked: fp.follow(parent.u) }
                PButton { objectName: "trusted-untrust"; text: "Stop trusting"; enabled: !!parent.u && fp.trusts(parent.u.key); onClicked: fp.untrust(parent.u) }
                PButton { objectName: "trusted-block"; text: "Block"; enabled: !!parent.u; onClicked: fp.block(parent.u) }
            }
        }
    }

    Group {
        title: "Blocked"
        Layout.fillWidth: true
        ColumnLayout {
            anchors.left: parent.left
            anchors.right: parent.right
            spacing: 6
            KeyTable {
                id: blocked
                objectName: "blocked-table"
                list: blockedRows
                columns: [
                    { key: "who", kind: "avatar", w: 30 },
                    { key: "name", title: "Name", w: 220, stretch: true, min: 140, sortable: true },
                    { key: "by", title: "Blocked by", w: 200 },
                    { key: "key", title: "Key", w: 220 }
                ]
                cell: function (u, key) {
                    if (!u) return "";
                    if (key === "who") return u;
                    if (key === "name") return fp.nameOf(u);
                    if (key === "by") return fp.byText(u.by);
                    if (key === "key") return String(u.key).slice(0, 24) + "…";
                    return "";
                }
            }
            PButton {
                objectName: "blocked-unblock"
                Layout.alignment: Qt.AlignLeft
                text: "Unblock"
                enabled: !!blocked.sel && fp.blocks(blocked.sel.key)
                onClicked: fp.unblock(blocked.sel)
            }
        }
    }
}
