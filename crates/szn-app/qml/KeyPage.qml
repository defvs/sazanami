import QtQuick
import QtQuick.Layouts

// A key's page: its profile, class, who trusts or blocks it, what it trusts or blocks, its releases; follow, trust and
// block.
Page {
    id: p
    readonly property string key: args[0] || ""
    property var k: null
    property var releases: null
    property string error: ""
    readonly property bool isSelf: !!k && k.key === App.asKey()
    title: k ? App.authorName(k) : ""

    function load() {
        error = "";
        App.get(App.url("/api/key/" + key, App.asParam()), (x) => {
            p.k = x;
            App.get(App.url("/api/releases", { by: x.key, limit: 120 }), (r) => { p.releases = r.releases; }, (m) => { p.error = m; });
        }, (m) => { p.error = m; });
    }
    function act(path, body, btn) {
        error = "";
        btn.busy = true;
        App.post(path, body, () => { btn.busy = false; App.refresh(); }, (m) => { btn.busy = false; p.error = m; });
    }
    function follow(btn) {
        error = "";
        btn.busy = true;
        App.post("/api/follow", { key: k.key }, () => {
            const done = () => { btn.busy = false; App.refresh(); };
            App.post("/api/sync", {}, done, done);
        }, (m) => { btn.busy = false; p.error = m; });
    }

    Msg { text: p.error }

    RowLayout {
        visible: !!p.k
        Layout.fillWidth: true
        spacing: 16
        Cover {
            objectName: "key-avatar"
            visible: !!p.k && !!p.k.avatar
            blob: p.k && p.k.avatar ? p.k.avatar : ""
            title: p.k ? App.authorName(p.k) : ""
            Layout.preferredWidth: 96
            Layout.preferredHeight: 96
            Layout.alignment: Qt.AlignTop
            radius: 48
        }
        ColumnLayout {
            Layout.fillWidth: true
            Layout.alignment: Qt.AlignVCenter
            spacing: Theme.gap
            RowLayout {
                Layout.fillWidth: true
                spacing: 10
                Heading {
                    objectName: "key-name"
                    text: p.k ? App.authorName(p.k) : ""
                    Layout.fillWidth: true
                    Layout.maximumWidth: Math.ceil(implicitWidth)
                }
                ClassBadge {
                    cls: p.k ? p.k.class || "" : ""
                    Layout.alignment: Qt.AlignVCenter
                }
                Badge {
                    visible: !!p.k && p.k.key === App.mainKey()
                    text: "main identity"
                    Layout.alignment: Qt.AlignVCenter
                }
                Item { Layout.fillWidth: true }
            }
            PText {
                objectName: "key-about"
                visible: text !== ""
                text: p.k && p.k.about ? p.k.about : ""
                Layout.fillWidth: true
                wrapMode: Text.Wrap
            }
        }
    }

    GridLayout {
        visible: !!p.k
        Layout.fillWidth: true
        columns: 2
        columnSpacing: 14
        rowSpacing: 4
        Muted { text: "Key"; Layout.alignment: Qt.AlignTop }
        Selectable {
            objectName: "key-key"
            mono: true
            text: p.k ? p.k.key : ""
            Layout.fillWidth: true
        }
        Muted { text: "Fingerprint"; Layout.alignment: Qt.AlignTop }
        Selectable {
            mono: true
            text: p.k ? p.k.fp : ""
            Layout.fillWidth: true
        }
        Muted { text: "Records"; Layout.alignment: Qt.AlignTop }
        PText { text: p.k ? String(p.k.records) : ""; Layout.fillWidth: true }
        Term {
            visible: trustedBy.visible
            word: "trusted"
            text: "Trusted by"
            Layout.alignment: Qt.AlignTop
        }
        KeyList {
            id: trustedBy
            objectName: "key-trusted-by"
            visible: !!p.k && p.k.trusted_by.length > 0
            keys: p.k ? p.k.trusted_by : []
            Layout.fillWidth: true
        }
        Muted { visible: blockedBy.visible; text: "Blocked by"; Layout.alignment: Qt.AlignTop }
        KeyList {
            id: blockedBy
            objectName: "key-blocked-by"
            visible: !!p.k && p.k.blocked_by.length > 0
            keys: p.k ? p.k.blocked_by : []
            Layout.fillWidth: true
        }
        Muted { visible: trusts.visible; text: "Trusts"; Layout.alignment: Qt.AlignTop }
        KeyList {
            id: trusts
            objectName: "key-trusts"
            visible: !!p.k && p.k.trusts.length > 0
            keys: p.k ? p.k.trusts : []
            Layout.fillWidth: true
        }
        Muted { visible: blocks.visible; text: "Blocks"; Layout.alignment: Qt.AlignTop }
        KeyList {
            id: blocks
            objectName: "key-blocks"
            visible: !!p.k && p.k.blocks.length > 0
            keys: p.k ? p.k.blocks : []
            Layout.fillWidth: true
        }
        Muted { visible: quota.visible; text: "Quota"; Layout.alignment: Qt.AlignVCenter }
        QuotaWarning {
            id: quota
            author: p.k
            onDoubled: p.load()
        }
    }

    Flow {
        visible: !!p.k
        Layout.fillWidth: true
        spacing: 8
        Btn {
            id: followBtn
            objectName: "key-follow"
            visible: !!p.k && !p.k.local
            primary: !!p.k && !p.k.followed
            text: p.k && p.k.followed ? "Unfollow" : "Follow"
            onClicked: {
                if (!p.k.followed) p.follow(followBtn);
                else App.confirm("Unfollow " + App.authorName(p.k) + "?", "Unfollow",
                    () => p.act("/api/unfollow", { key: p.k.key }, followBtn), true);
            }
        }
        Btn {
            id: trustBtn
            objectName: "key-trust"
            visible: !!p.k && !p.isSelf
            text: App.signing(p.k && p.k.you_trust ? "Untrust" : "Trust")
            onClicked: p.act(p.k.you_trust ? "/api/untrust" : "/api/trust", App.withAs({ key: p.k.key }), trustBtn)
        }
        Btn {
            id: blockBtn
            objectName: "key-block"
            visible: !!p.k && !p.isSelf
            danger: true
            text: App.signing(p.k && p.k.you_block ? "Unblock" : "Block")
            onClicked: p.act(p.k.you_block ? "/api/unblock" : "/api/block", App.withAs({ key: p.k.key }), blockBtn)
        }
    }

    Heading { visible: !!p.k; level: 2; text: "Releases" }
    Muted { visible: !!p.releases && p.releases.length === 0; text: "None." }
    CardGrid {
        objectName: "key-releases"
        visible: !!p.releases && p.releases.length > 0
        releases: p.releases || []
    }
}
