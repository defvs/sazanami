import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import net.sazanami.app

// A user, by key (`GET /api/key/{key}`): their picture, name, facts and what you can do about them; then the releases
// they signed, the users they trust and those who trust them.
Flickable {
    id: pg
    objectName: "user-page"
    property string key: ""
    property var u: null
    property string uText: ""
    property string error: ""
    property bool loading: false
    property bool busy: false
    readonly property bool narrow: width < 720
    readonly property real margin: narrow ? 10 : 16
    readonly property real size: narrow ? 120 : 168
    readonly property real tile: narrow ? 110 : 140
    readonly property string cls: u ? (u.local ? "own" : u.class || "other") : ""
    readonly property var trusts: u ? (u.trusts || []).filter((x) => x.class !== "blocked") : []
    readonly property var trustedBy: u ? u.trusted_by || [] : []

    onKeyChanged: { contentY = 0; load(false); }
    Component.onCompleted: if (key !== "") load(false)

    function load(again) {
        if (key === "") return;
        if (!again) { u = null; uText = ""; }
        error = "";
        loading = !again;
        const want = key;
        App.get(App.url("/api/key/" + encodeURIComponent(key), App.asParam()), (v) => {
            if (want !== pg.key) return;
            pg.loading = false;
            const text = JSON.stringify(v);
            if (text === pg.uText) return;
            pg.uText = text;
            pg.u = v;
        }, (m) => {
            if (want !== pg.key) return;
            pg.loading = false;
            pg.error = m;
        });
    }
    Connections {
        target: Nav
        function onChanged() { pg.load(true); if (relModel.path !== "") relModel.refresh(); }
    }
    // Follow, trust, block and their undoing, as the identity acted as; the page and the lists follow.
    function act(path, body) {
        busy = true;
        App.send(path, App.withAs(body), () => { pg.busy = false; pg.load(true); Nav.changed(); },
            (m) => { pg.busy = false; App.fail(m); });
    }

    // The releases they signed, a page at a time.
    PagedModel {
        id: relModel
        path: pg.key === "" ? "" : App.url("/api/browse", Object.assign({ kind: "releases", by: pg.key, sort: "date", desc: "true" }, App.asParam()))
        key: "id"
        pageSize: 60
    }

    contentWidth: width
    contentHeight: col.implicitHeight + 2 * margin
    clip: true
    boundsBehavior: Flickable.StopAtBounds
    ScrollBar.vertical: ScrollBar { visible: size < 1 }
    // The releases load on as the page scrolls down to them.
    onContentYChanged: if (relModel.paged && contentHeight - contentY - height < 2 * pg.tile) relModel.fetchNext()

    BusyIndicator {
        x: (pg.width - width) / 2
        y: 60
        running: pg.loading && pg.u === null
        visible: running
    }
    T {
        objectName: "user-error"
        visible: pg.error !== "" && pg.u === null
        x: pg.margin
        y: pg.margin
        width: pg.width - 2 * pg.margin
        text: pg.error
        color: Theme.bad
        wrapMode: Text.Wrap
    }

    ColumnLayout {
        id: col
        visible: pg.u !== null
        x: pg.margin
        y: pg.margin
        width: pg.width - 2 * pg.margin - 12
        spacing: 12

        RowLayout {
            Layout.fillWidth: true
            spacing: pg.narrow ? 12 : 22
            Avatar {
                Layout.alignment: Qt.AlignTop
                Layout.preferredWidth: pg.size
                Layout.preferredHeight: pg.size
                user: pg.u
            }
            ColumnLayout {
                Layout.fillWidth: true
                Layout.alignment: Qt.AlignTop
                spacing: 4
                T {
                    objectName: "user-name"
                    Layout.fillWidth: true
                    text: Fmt.userName(pg.u)
                    font.pixelSize: pg.narrow ? Theme.big + 2 : Theme.huge
                    font.bold: true
                    font.family: pg.u && !pg.u.name ? Theme.mono : Theme.font.family
                    wrapMode: Text.Wrap
                    maximumLineCount: 2
                }
                T {
                    objectName: "user-fp"
                    Layout.fillWidth: true
                    visible: !!pg.u && !!pg.u.name
                    muted: true
                    font.family: Theme.mono
                    text: pg.u ? Fmt.groups(pg.u.fp) : ""
                }
                // How the node knows them.
                Flow {
                    objectName: "user-class"
                    Layout.fillWidth: true
                    Layout.topMargin: 4
                    T {
                        muted: true
                        text: !pg.u ? "" : pg.cls === "own" ? (pg.u.key === App.mainKey() ? "Your main identity" : "Your identity")
                            : pg.cls === "followed" ? "Followed · priority " + pg.u.priority
                            : pg.cls === "blocked" ? "Blocked" : pg.cls === "trusted" && pg.trustedBy.length ? "Trusted by " : "Not followed"
                    }
                    Repeater {
                        model: pg.cls === "trusted" ? pg.trustedBy : []
                        delegate: Row {
                            id: tb
                            required property var modelData
                            required property int index
                            T { text: tb.index > 0 ? ", " : ""; muted: true }
                            Link { text: Fmt.userName(tb.modelData); onClicked: Nav.open("user", tb.modelData.key) }
                        }
                    }
                }
                // The node's groups they are a member of.
                RowLayout {
                    objectName: "user-groups"
                    Layout.fillWidth: true
                    visible: !!pg.u && (pg.u.groups || []).length > 0
                    spacing: 6
                    Icon {
                        name: "group"
                        size: 14
                        color: Theme.muted
                    }
                    T {
                        Layout.fillWidth: true
                        muted: true
                        wrapMode: Text.Wrap
                        text: pg.u ? "Member of " + App.groupNames(pg.u.groups).join(", ") : ""
                    }
                }
                T {
                    objectName: "user-records"
                    Layout.fillWidth: true
                    muted: true
                    text: !pg.u ? "" : Fmt.plural(Number(pg.u.records) || 0, "record", "records")
                }
                RowLayout {
                    objectName: "user-quota"
                    visible: !!pg.u && !!pg.u.quota && pg.cls !== "own"
                    spacing: 6
                    readonly property string level: pg.u && pg.u.quota ? pg.u.quota.level : "ok"
                    Icon {
                        visible: parent.level !== "ok"
                        name: "warning"
                        size: 14
                        color: parent.level === "over" ? Theme.bad : Theme.warn
                        color2: Theme.window
                    }
                    T {
                        muted: parent.level === "ok"
                        color: muted ? Theme.muted : parent.level === "over" ? Theme.bad : Theme.warn
                        text: !pg.u || !pg.u.quota ? "" : "Feed " + Fmt.quota(pg.u.quota)
                            + (parent.level === "over" ? " · Over the limit" : parent.level === "near" ? " · Near the limit" : "")
                    }
                }
                T {
                    objectName: "user-about"
                    Layout.fillWidth: true
                    Layout.topMargin: 4
                    visible: !!pg.u && !!pg.u.about
                    text: pg.u ? pg.u.about || "" : ""
                    wrapMode: Text.Wrap
                    elide: Text.ElideNone
                }

                Flow {
                    Layout.topMargin: 8
                    Layout.fillWidth: true
                    spacing: 6
                    PButton {
                        objectName: "user-edit"
                        visible: pg.cls === "own"
                        text: "Edit profile"
                        iconName: "edit"
                        onClicked: Nav.settingsSection("identity")
                    }
                    PButton {
                        objectName: "user-follow"
                        visible: !!pg.u && pg.cls !== "own" && !pg.u.followed && pg.cls !== "blocked"
                        enabled: !pg.busy
                        text: "Follow"
                        iconName: "plus"
                        highlighted: true
                        onClicked: pg.act("/api/follow", { key: pg.u.key })
                    }
                    PButton {
                        objectName: "user-unfollow"
                        visible: !!pg.u && pg.cls !== "own" && !!pg.u.followed
                        enabled: !pg.busy
                        text: "Unfollow"
                        onClicked: Nav.ask("Unfollow " + Fmt.userName(pg.u) + "?", "Unfollow", () => pg.act("/api/unfollow", { key: pg.u.key }), "")
                    }
                    PButton {
                        objectName: "user-trust"
                        visible: !!pg.u && pg.cls !== "own" && pg.cls !== "blocked" && !pg.u.you_block
                        enabled: !pg.busy
                        text: pg.u && pg.u.you_trust ? "Stop trusting" : "Trust"
                        onClicked: pg.act(pg.u.you_trust ? "/api/untrust" : "/api/trust", { key: pg.u.key })
                    }
                    PButton {
                        objectName: "user-block"
                        visible: !!pg.u && pg.cls !== "own"
                        enabled: !pg.busy
                        text: pg.u && pg.u.you_block ? "Unblock" : "Block"
                        onClicked: {
                            if (pg.u.you_block) pg.act("/api/unblock", { key: pg.u.key });
                            else Nav.ask("Block " + Fmt.userName(pg.u) + "?", "Block", () => pg.act("/api/block", { key: pg.u.key }), "");
                        }
                    }
                    PButton {
                        objectName: "user-copy-link"
                        visible: !!pg.u && !!pg.u.link
                        text: "Copy follow link"
                        iconName: "copy"
                        onClicked: Backend.copy(pg.u.link)
                    }
                }
            }
        }

        Section {
            objectName: "user-releases"
            visible: relModel.count > 0
            Layout.fillWidth: true
            Layout.topMargin: 6
            title: "Releases"
            count: relModel.total
            Flow {
                Layout.fillWidth: true
                spacing: 14
                Repeater {
                    model: relModel
                    delegate: ReleaseTile {
                        required property var model
                        release: model.row
                        size: pg.tile
                    }
                }
            }
        }
        Section {
            objectName: "user-trusts"
            visible: pg.trusts.length > 0
            Layout.fillWidth: true
            title: "Trusts"
            Flow {
                Layout.fillWidth: true
                spacing: 10
                Repeater {
                    model: pg.trusts
                    delegate: UserTile {
                        required property var modelData
                        user: modelData
                        size: 80
                    }
                }
            }
        }
        Section {
            objectName: "user-trusted-by"
            visible: pg.trustedBy.length > 0
            Layout.fillWidth: true
            title: "Trusted by"
            Flow {
                Layout.fillWidth: true
                spacing: 10
                Repeater {
                    model: pg.trustedBy
                    delegate: UserTile {
                        required property var modelData
                        user: modelData
                        size: 80
                    }
                }
            }
        }
    }
}
