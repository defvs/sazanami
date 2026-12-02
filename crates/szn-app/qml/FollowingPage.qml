import QtQuick
import QtQuick.Layouts

// Those followed, in priority order, with their trusts and blocks; the authors they trust or block; and the trusts
// and blocks of the identity acted as.
Page {
    id: p
    property var f: null
    property string error: ""
    property string regError: ""
    readonly property var following: f ? f.following : []
    readonly property var own: f && f.own ? f.own : ({ trusts: [], blocks: [] })
    title: "Following"

    function load() {
        error = "";
        App.get(App.url("/api/follows", App.asParam()), (x) => {
            App.rememberAll(App.identities);
            App.rememberAll(x.following);
            App.rememberAll(x.trusted);
            App.rememberAll(x.blocked);
            App.rememberAll((x.own || {}).trusts);
            App.rememberAll((x.own || {}).blocks);
            p.f = x;
        }, (m) => { p.error = m; });
    }

    // Moves the author at `i` up (-1) or down (1) in the priority order; keeps the focus on the moved author.
    function move(i, dir, btn) {
        const keys = following.map((a) => a.key);
        const [k] = keys.splice(i, 1);
        keys.splice(i + dir, 0, k);
        error = "";
        // Taken before the button is disabled (which takes its focus).
        const had = btn.activeFocus;
        const wasUp = dir < 0;
        btn.busy = true;
        App.post("/api/follows/order", { keys: keys }, () => {
            btn.busy = false;
            App.get(App.url("/api/follows", App.asParam()), (x) => {
                p.f = x;
                if (!had) return;
                const row = rows.itemAt(i + dir);
                if (row) row.focusMove(wasUp);
            }, (m) => { p.error = m; });
        }, (m) => { btn.busy = false; p.error = m; });
    }
    function act(path, body, btn, onFail, onDone) {
        btn.busy = true;
        App.post(path, body, () => {
            btn.busy = false;
            if (onDone) onDone();
            App.refresh();
        }, (m) => { btn.busy = false; onFail(m); });
    }

    Heading { text: "Following" }
    FollowForm {}
    Msg { text: p.error }

    Heading { level: 2; text: "Followed" }
    Muted { visible: !!p.f && p.following.length === 0; text: "Nobody." }
    Repeater {
        id: rows
        // A count, so that a new order keeps the rows (and the focus).
        model: p.following.length
        Panel {
            id: row
            required property int index
            readonly property var a: p.following[index] || ({})
            objectName: "followed"
            function focusMove(up) {
                const b = up && up_.enabled ? up_ : !up && down.enabled ? down : up ? down : up_;
                b.forceActiveFocus();
            }
            GridLayout {
                Layout.fillWidth: true
                columns: width >= 320 + acts.implicitWidth ? 2 : 1
                columnSpacing: 12
                rowSpacing: 8
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 3
                    Flow {
                        Layout.fillWidth: true
                        spacing: 6
                        Author { objectName: "followed-name"; author: row.a; maxWidth: parent.width }
                    }
                    Muted {
                        text: row.a.fp || ""
                        font.family: Theme.mono
                        font.pixelSize: Theme.small
                        Layout.fillWidth: true
                        wrapMode: Text.WrapAnywhere
                    }
                    KeyList {
                        visible: !!row.a.trusts && row.a.trusts.length > 0
                        label: "Trusts"
                        keys: row.a.trusts || []
                        fontSize: Theme.small
                        Layout.fillWidth: true
                    }
                    KeyList {
                        visible: !!row.a.blocks && row.a.blocks.length > 0
                        label: "Blocks"
                        keys: row.a.blocks || []
                        fontSize: Theme.small
                        Layout.fillWidth: true
                    }
                    QuotaWarning { author: row.a; onDoubled: p.load() }
                }
                Row {
                    id: acts
                    Layout.alignment: Qt.AlignTop
                    spacing: 6
                    Btn {
                        id: up_
                        objectName: "move-up"
                        small: true
                        text: "↑"
                        implicitWidth: implicitHeight + 12
                        enabled: !busy && row.index > 0
                        Accessible.name: "Move up"
                        onClicked: p.move(row.index, -1, up_)
                    }
                    Btn {
                        id: down
                        objectName: "move-down"
                        small: true
                        text: "↓"
                        implicitWidth: implicitHeight + 12
                        enabled: !busy && row.index < p.following.length - 1
                        Accessible.name: "Move down"
                        onClicked: p.move(row.index, 1, down)
                    }
                    Btn {
                        id: unfollow
                        objectName: "unfollow"
                        small: true
                        text: "Unfollow"
                        onClicked: App.confirm("Unfollow " + App.authorName(row.a) + "?", "Unfollow",
                            () => p.act("/api/unfollow", { key: row.a.key }, unfollow, (m) => { p.error = m; }), true)
                    }
                }
            }
        }
    }

    // Authors trusted or blocked by those followed.
    Term {
        visible: !!p.f && p.f.trusted.length > 0
        word: "trusted"
        text: "Trusted"
        font.pixelSize: Theme.h2
        font.weight: Font.DemiBold
    }
    Repeater {
        model: p.f ? p.f.trusted : []
        ColumnLayout {
            id: trow
            required property var modelData
            readonly property var a: modelData
            readonly property var authors: by.authors
            objectName: "trusted-row"
            Layout.fillWidth: true
            spacing: 3
            KeyList {
                id: by
                Layout.fillWidth: true
                lead: trow.a
                label: trow.a.by && trow.a.by.length ? "· by" : ""
                keys: trow.a.by || []
            }
            QuotaWarning { author: trow.a; onDoubled: p.load() }
        }
    }
    Heading {
        visible: !!p.f && p.f.blocked.length > 0
        level: 2
        text: "Blocked"
    }
    Repeater {
        model: p.f ? p.f.blocked : []
        KeyList {
            required property var modelData
            readonly property var a: modelData
            objectName: "blocked-row"
            Layout.fillWidth: true
            lead: a
            label: a.by && a.by.length ? "· by" : ""
            keys: a.by || []
        }
    }

    // The trusts and blocks of the identity acted as.
    Heading {
        objectName: "own-heading"
        visible: !!p.f
        level: 2
        text: App.actAs ? "Trusts and blocks of " + App.actingName() : "Your trusts and blocks"
    }
    Heading { visible: p.own.trusts.length > 0; level: 3; text: "Trusted" }
    Repeater {
        model: p.own.trusts
        RowLayout {
            id: tr
            required property var modelData
            readonly property var a: modelData
            objectName: "own-trusted"
            Layout.fillWidth: true
            spacing: 8
            Author { author: tr.a; Layout.fillWidth: true; maxWidth: tr.width - untrust.width - 8 }
            Btn {
                id: untrust
                objectName: "untrust"
                small: true
                text: "Untrust"
                onClicked: p.act("/api/untrust", App.withAs({ key: tr.a.key }), untrust, (m) => { p.regError = m; })
            }
        }
    }
    Heading { visible: p.own.blocks.length > 0; level: 3; text: "Blocked" }
    Repeater {
        model: p.own.blocks
        RowLayout {
            id: br
            required property var modelData
            readonly property var a: modelData
            objectName: "own-blocked"
            Layout.fillWidth: true
            spacing: 8
            Author { author: br.a; Layout.fillWidth: true; maxWidth: br.width - unblock.width - 8 }
            Btn {
                id: unblock
                objectName: "unblock"
                small: true
                text: "Unblock"
                onClicked: p.act("/api/unblock", App.withAs({ key: br.a.key }), unblock, (m) => { p.regError = m; })
            }
        }
    }
    Panel {
        visible: !!p.f
        GridLayout {
            Layout.fillWidth: true
            columns: width >= 220 + regActs.implicitWidth ? 2 : 1
            columnSpacing: 8
            rowSpacing: 8
            Field {
                id: regKey
                objectName: "register-key"
                Layout.fillWidth: true
                hint: "szn1… key or follow link"
                Accessible.name: "Key or follow link"
            }
            Row {
                id: regActs
                spacing: 8
                Btn {
                    id: trustBtn
                    objectName: "register-trust"
                    text: App.signing("Trust")
                    enabled: !busy && regKey.text.trim() !== ""
                    onClicked: { p.regError = ""; p.act("/api/trust", App.withAs({ key: regKey.text.trim() }), trustBtn, (m) => { p.regError = m; }, () => regKey.clear()); }
                }
                Btn {
                    id: blockBtn
                    objectName: "register-block"
                    danger: true
                    text: App.signing("Block")
                    enabled: !busy && regKey.text.trim() !== ""
                    onClicked: { p.regError = ""; p.act("/api/block", App.withAs({ key: regKey.text.trim() }), blockBtn, (m) => { p.regError = m; }, () => regKey.clear()); }
                }
            }
        }
        Msg { text: p.regError }
    }
}
