import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import net.sazanami.app

// A release (`GET /api/release/{id}`): cover, title, credits, facts and what can be done with it; then its tracks,
// versions, files and notes, the other releases holding the same audio, and more by the artist.
Flickable {
    id: pg
    objectName: "release-page"
    // A release id, or "<id>?record=<entry>" for another record of it.
    property string rid: ""
    property var r: null
    property string rText: ""
    property string error: ""
    property bool loading: false
    // The download of it under way (from the release, then followed on its own while it runs).
    property var job: null
    property alias tabs: tabBar
    readonly property string cls: r ? (r.class || "") : ""
    readonly property var signer: r ? (r.signer || null) : null
    readonly property var folder: r ? (r.folder || null) : null
    // The group the shown record is signed for ({id, name}: "" for everyone).
    readonly property string groupName: r && r.group ? App.groupNames([r.group])[0] || "a private group" : ""
    readonly property bool narrow: width < 720
    readonly property real margin: narrow ? 10 : 16
    readonly property real coverSize: narrow ? 132 : 200
    readonly property real tile: narrow ? 110 : 132
    // Every track in order, each with its release (the queue and the menus need it).
    readonly property var tracks: {
        const out = [];
        if (!r) return out;
        const rel = { id: r.id, record: r.record, title: r.title, artist: r.artist, year: r.year };
        for (const d of Array.isArray(r.discs) ? r.discs : [])
            for (const t of d.tracks || [])
                out.push(Object.assign({ release: rel, class: r.class, thumb: r.thumb }, t));
        return out;
    }
    readonly property int discCount: r && Array.isArray(r.discs) ? r.discs.length : 0
    readonly property bool playingThis: !!Player.current && !!Player.current.release && !!r
        && Player.current.release.id === r.id && (Player.playing || Player.buffering)

    onRidChanged: { contentY = 0; tabBar.currentIndex = 0; job = null; jobAskedAt = 0; load(false); }
    Component.onCompleted: if (rid !== "") load(false)

    function load(again) {
        if (rid === "") return;
        if (!again) { r = null; rText = ""; }
        error = "";
        loading = !again;
        const want = rid;
        App.get(App.releaseUrl(rid), (v) => {
            if (want !== pg.rid) return;
            pg.loading = false;
            const text = JSON.stringify(v);
            if (text === pg.rText) return;
            pg.rText = text;
            pg.r = v;
            pg.job = v.job || null;
        }, (m) => {
            if (want !== pg.rid) return;
            pg.loading = false;
            pg.error = m;
        });
    }
    Connections {
        target: Nav
        function onChanged() { pg.load(true); }
    }

    function jobState(j) { return !j ? "" : j.state || (j.paused ? "paused" : "running"); }
    readonly property bool jobLive: ["running", "paused", "rebuilding"].includes(jobState(job))
    // The download's progress, asked every second: one request at a time (another goes when one has had no answer for
    // 10 s, as an answer is dropped when the Library moves), and an answer older than the one shown is dropped.
    property int jobAsked: 0
    property int jobShown: 0
    property real jobAskedAt: 0
    Timer {
        interval: 1000
        repeat: true
        running: pg.visible && pg.jobLive
        onTriggered: {
            const now = Date.now();
            if (pg.jobAskedAt > 0 && now - pg.jobAskedAt < 10000) return;
            const n = ++pg.jobAsked;
            pg.jobAskedAt = now;
            App.get("/api/downloads/" + encodeURIComponent(pg.job.id), (j) => {
                if (n === pg.jobAsked) pg.jobAskedAt = 0;
                if (n <= pg.jobShown || !pg.job || j.id !== pg.job.id) return;
                pg.jobShown = n;
                const was = pg.jobState(pg.job);
                pg.job = j;
                // Done: the release is here now.
                if (was !== pg.jobState(j) && !pg.jobLive) pg.load(true);
            }, () => { if (n === pg.jobAsked) pg.jobAskedAt = 0; });
        }
    }

    // Download… with the tracks ticked (all when none are).
    function download() {
        const t = tracksTable.checkedKeys();
        Nav.downloadRequested(r.id, t);
    }
    // Shares the folder with everyone (its groups kept), or stops sharing it with anyone.
    function setShared(on) {
        const b = { path: pg.folder.path, shared: on, scan: false };
        if (!on && App.hasGroups) b.groups = [];
        App.send("/api/library/add", b, () => { pg.load(true); Nav.changed(); }, (m) => App.fail(m));
    }
    function shareWithGroup(id) {
        const gs = folderGroups.includes(id) ? folderGroups : folderGroups.concat([id]);
        App.send("/api/library/add", { path: pg.folder.path, shared: !!pg.folder.shared, groups: gs, scan: false },
            () => { pg.load(true); Nav.changed(); }, (m) => App.fail(m));
    }
    // The IDs of the groups the release's folder is shared with (the page gives them as {id, name}).
    readonly property var folderGroups: folder ? (folder.groups || []).map((g) => g && g.id ? g.id : g) : []
    // For your own record, who cannot download the release, no folder holding it here shared with them (`reach`; the
    // words of the review window), or "".
    readonly property string unreachable: {
        if (!r || cls !== "own" || !r.reach) return "";
        const gs = (r.reach.groups || []).map((g) => g && g.id ? g.id : g);
        const gid = r.group ? String(r.group.id || r.group) : "";
        if (gid) return gs.includes(gid) ? ""
            : "Members of " + groupName + " cannot download this release: its folder is not shared with the group.";
        return r.reach["public"] ? "" : "Others cannot download this release: its folder is not shared"
            + (gs.length ? " with everyone." : ".");
    }

    contentWidth: width
    contentHeight: col.implicitHeight + 2 * margin
    clip: true
    boundsBehavior: Flickable.StopAtBounds
    ScrollBar.vertical: ScrollBar { visible: size < 1 }

    BusyIndicator {
        x: (pg.width - width) / 2
        y: 60
        running: pg.loading && pg.r === null
        visible: running
    }
    T {
        objectName: "release-error"
        visible: pg.error !== "" && pg.r === null
        x: pg.margin
        y: pg.margin
        width: pg.width - 2 * pg.margin
        text: pg.error
        color: Theme.bad
        wrapMode: Text.Wrap
    }

    ColumnLayout {
        id: col
        visible: pg.r !== null
        x: pg.margin
        y: pg.margin
        width: pg.width - 2 * pg.margin - 12
        spacing: 12

        // ---- Header ----
        RowLayout {
            Layout.fillWidth: true
            spacing: pg.narrow ? 12 : 18
            CoverImg {
                objectName: "release-cover"
                Layout.alignment: Qt.AlignTop
                Layout.preferredWidth: pg.coverSize
                Layout.preferredHeight: pg.coverSize
                release: pg.r
                markSize: 24
            }
            ColumnLayout {
                Layout.fillWidth: true
                Layout.alignment: Qt.AlignTop
                spacing: 4
                T {
                    objectName: "release-title"
                    Layout.fillWidth: true
                    text: pg.r ? pg.r.title || "" : ""
                    font.pixelSize: pg.narrow ? Theme.big + 2 : Theme.huge
                    font.bold: true
                    wrapMode: Text.Wrap
                    maximumLineCount: 3
                }
                Credits {
                    objectName: "release-artist"
                    Layout.fillWidth: true
                    credit: pg.r ? pg.r.artist || "" : ""
                    pixelSize: Theme.big
                }
                T {
                    objectName: "release-facts"
                    Layout.fillWidth: true
                    Layout.topMargin: 4
                    muted: true
                    wrapMode: Text.Wrap
                    text: !pg.r ? "" : [Fmt.kind(pg.r.kind), pg.r.store ? pg.r.store.store : "", pg.r.date, Fmt.trackFacts(pg.r),
                        Fmt.format(pg.r.bits, pg.r.rate) ? "FLAC " + Fmt.format(pg.r.bits, pg.r.rate) : ""].filter((x) => x).join(" · ")
                }
                T {
                    Layout.fillWidth: true
                    visible: text !== ""
                    muted: true
                    wrapMode: Text.Wrap
                    text: !pg.r ? "" : [pg.r.label, pg.r.catalog, pg.r.event].filter((x) => x).join(" · ")
                }
                // Who signed it.
                Flow {
                    objectName: "release-signed"
                    Layout.fillWidth: true
                    spacing: 0
                    T {
                        visible: !pg.signer
                        text: "Not signed"
                        muted: true
                    }
                    T {
                        visible: !!pg.signer
                        text: "Signed by "
                        muted: true
                    }
                    Link {
                        objectName: "release-signer"
                        visible: !!pg.signer
                        text: Fmt.userName(pg.signer)
                        font.family: pg.signer && !pg.signer.name ? Theme.mono : Theme.font.family
                        onClicked: Nav.open("user", pg.signer.key)
                    }
                    // A record signed for a group: only its members see it.
                    T {
                        objectName: "release-group"
                        visible: !!pg.signer && pg.groupName !== ""
                        muted: true
                        text: " for " + pg.groupName
                    }
                    T {
                        visible: !!pg.signer
                        muted: true
                        text: !pg.r || !pg.signer ? "" : [Fmt.day(pg.r.signed_ms),
                            Number(pg.r.records) > 1 ? Fmt.plural(Number(pg.r.records), "record", "records") : "",
                            pg.r.kind === "cd" && pg.r.log && pg.r.log.score !== null && pg.r.log.score !== undefined ? "Log " + pg.r.log.score + " %" : "",
                            pg.r.kind === "cd" && pg.r.log && pg.r.log.accuraterip ? "AccurateRip" : ""].filter((x) => x).map((x) => " · " + x).join("")
                    }
                }
                // Where it is.
                T {
                    objectName: "release-path"
                    Layout.fillWidth: true
                    visible: !!pg.r && !!pg.r.path
                    muted: true
                    elide: Text.ElideMiddle
                    text: !pg.r || !pg.r.path ? "" : pg.r.path.replace(/(.)[\\/]+$/, "$1") + (pg.cls === "local" ? ""
                        : pg.folderGroups.length ? " · Shared with " + App.sharedWith(pg.folder)
                        : pg.cls === "unshared" || (pg.folder && !pg.folder.shared) ? " · Not shared" : " · Shared")
                }
                T {
                    objectName: "release-unshared"
                    Layout.fillWidth: true
                    visible: text !== "" && !!pg.r && !!pg.r.path
                    text: pg.unreachable
                    color: Theme.warn
                    wrapMode: Text.Wrap
                }

                Flow {
                    Layout.topMargin: 8
                    Layout.fillWidth: true
                    spacing: 6
                    PButton {
                        objectName: "release-sign"
                        visible: pg.cls === "local"
                        enabled: !!pg.r && !!pg.r.path
                        text: "Sign…"
                        iconName: "sign"
                        highlighted: true
                        font.pixelSize: Theme.big
                        font.bold: true
                        leftPadding: 22
                        rightPadding: 22
                        topPadding: 9
                        bottomPadding: 9
                        iconSize: 16
                        onClicked: Nav.signRelease(pg.r)
                    }
                    PButton {
                        objectName: "release-download"
                        visible: pg.cls === "net"
                        text: "Download…"
                        iconName: "download"
                        highlighted: !pg.jobLive
                        enabled: !pg.jobLive
                        onClicked: pg.download()
                    }
                    PButton {
                        objectName: "release-edit"
                        visible: pg.cls === "own"
                        text: "Edit…"
                        iconName: "edit"
                        onClicked: Nav.editRelease(pg.r)
                    }
                    PButton {
                        id: shareB
                        objectName: "release-share"
                        visible: pg.cls === "unshared" && !!pg.folder
                        text: App.hasGroups ? "Share folder…" : "Share folder"
                        iconName: "upload"
                        onClicked: {
                            if (App.hasGroups) shareMenu.popup(shareB, 0, shareB.height);
                            else Nav.ask("Share " + pg.folder.path + "?", "Share", () => pg.setShared(true), "");
                        }
                        // With groups: with everyone, or with a group it is not shared with yet.
                        Menu {
                            id: shareMenu
                            objectName: "release-share-menu"
                            MItem {
                                objectName: "release-share-public"
                                text: "With everyone"
                                onTriggered: Nav.ask("Share " + pg.folder.path + " with everyone?", "Share", () => pg.setShared(true), "")
                            }
                            Instantiator {
                                model: App.joinedGroups()
                                delegate: MItem {
                                    required property var modelData
                                    objectName: "release-share-group-" + modelData.id
                                    text: "With " + modelData.name
                                    enabled: !pg.folderGroups.includes(modelData.id)
                                    onTriggered: pg.shareWithGroup(modelData.id)
                                }
                                onObjectAdded: (i, o) => shareMenu.insertItem(1 + i, o)
                                onObjectRemoved: (i, o) => shareMenu.removeItem(o)
                            }
                        }
                    }
                    PButton {
                        objectName: "release-play"
                        text: pg.playingThis ? "Pause" : "Play"
                        iconName: pg.playingThis ? "pause" : "play"
                        enabled: pg.tracks.length > 0
                        onClicked: {
                            if (pg.playingThis || (Player.active && Player.current.release && Player.current.release.id === pg.r.id && Player.state === "paused"))
                                Player.toggle();
                            else Player.play(pg.tracks, 0);
                        }
                    }
                    PButton {
                        objectName: "release-open-folder"
                        visible: !!pg.r && !!pg.r.path
                        text: "Open folder"
                        iconName: "folder"
                        onClicked: if (!Backend.openFolder(pg.r.path)) App.fail("Could not open " + pg.r.path)
                    }
                    TButton {
                        id: moreB
                        objectName: "release-more"
                        text: "More"
                        iconName: "dots"
                        iconOnly: true
                        height: implicitHeight
                        onClicked: moreMenu.popup(moreB, 0, moreB.height)
                        Menu {
                            id: moreMenu
                            MItem {
                                objectName: "menu-copy-record"
                                text: "Copy record ID"
                                enabled: !!pg.r && !!pg.r.record
                                onTriggered: Backend.copy(pg.r.record)
                            }
                            MItem {
                                objectName: "menu-add-note"
                                text: "Add a note…"
                                enabled: !!pg.r && !!pg.r.record
                                onTriggered: {
                                    tabBar.currentIndex = 3;
                                    pg.contentY = Math.max(0, Math.min(pg.contentHeight - pg.height, tabBar.y));
                                    Qt.callLater(() => { if (notesLoader.item) notesLoader.item.focusNote(); });
                                }
                            }
                            MItem {
                                objectName: "menu-show-download"
                                text: "Show in Downloads"
                                enabled: !!pg.job
                                onTriggered: Nav.jobShown(String(pg.job.id))
                            }
                            MItem {
                                objectName: "menu-stop-sharing"
                                text: "Stop sharing folder"
                                enabled: !!pg.folder && (pg.cls === "shared" && pg.folder.shared || pg.folderGroups.length > 0)
                                onTriggered: Nav.ask("Stop sharing " + pg.folder.path + "?", "Stop sharing", () => pg.setShared(false), "")
                            }
                        }
                    }
                }
                // A download of it under way.
                RowLayout {
                    objectName: "release-job"
                    visible: pg.jobLive
                    Layout.fillWidth: true
                    spacing: 8
                    // What is held of what the download fetches (the decoded audio and the files), never past the end.
                    readonly property real part: !pg.job ? 0 : pg.jobState(pg.job) === "rebuilding" ? 1
                        : Number(pg.job.bytes_total) > 0 ? Math.min(1, Math.max(0, Number(pg.job.bytes_done) / Number(pg.job.bytes_total))) : 0
                    ProgressBar {
                        objectName: "release-job-bar"
                        Layout.preferredWidth: 220
                        value: parent.part
                        indeterminate: pg.jobState(pg.job) === "rebuilding"
                    }
                    T {
                        objectName: "release-job-text"
                        muted: true
                        Layout.fillWidth: true
                        readonly property string pct: (Math.floor(parent.part * 1000) / 10).toFixed(1) + " %"
                        readonly property string how: Fmt.waiting(pg.job) || Fmt.speed(Number(pg.job ? pg.job.down_rate : 0) || 0)
                        text: !pg.job ? "" : pg.jobState(pg.job) === "rebuilding" ? "Checking and writing files"
                            : pg.jobState(pg.job) === "paused" ? "Paused · " + pct
                            : how ? pct + " · " + how : pct
                    }
                    Link {
                        text: "Downloads"
                        onClicked: Nav.jobShown(String(pg.job.id))
                    }
                }
            }
        }

        // ---- Tracks, versions, files, notes ----
        TabBar {
            id: tabBar
            objectName: "release-tabs"
            Layout.fillWidth: true
            Layout.topMargin: 6
            Tab { objectName: "release-tab-tracks"; text: "Tracks" }
            Tab { objectName: "release-tab-versions"; text: "Versions"; enabled: !!pg.r && (pg.r.versions || []).length > 0 }
            Tab { objectName: "release-tab-files"; text: "Files"; enabled: !!pg.r && (pg.r.files || []).length > 0 }
            Tab { objectName: "release-tab-notes"; text: "Notes"; enabled: !!pg.r && !!pg.r.record }
        }
        TrackTable {
            id: tracksTable
            objectName: "release-tracks"
            Layout.fillWidth: true
            Layout.topMargin: -12
            visible: tabBar.currentIndex === 0
            fitRows: true
            showMark: false
            showCover: false
            showRelease: false
            numbered: true
            multiDisc: pg.discCount > 1
            checkable: pg.cls === "net"
            model: pg.tracks
        }
        Loader {
            Layout.fillWidth: true
            Layout.topMargin: -12
            active: tabBar.currentIndex === 1
            visible: active
            Layout.preferredHeight: item ? item.implicitHeight : 0
            sourceComponent: DataTable {
                objectName: "release-versions"
                fitRows: true
                keyField: "record"
                model: pg.r ? pg.r.versions || [] : []
                // With groups, who each record is for.
                columns: [{ key: "who", kind: "avatar", w: 30, sortable: false },
                    { key: "by", title: "Signed by", kind: "link", w: 200, stretch: true, min: 140 },
                    { key: "signed", title: "Signed", w: 100 }].concat(App.hasGroups ? [{ key: "for", title: "For", w: 120 }] : [],
                    [{ key: "kind", title: "Type", w: 80 },
                    { key: "log", title: "Log", kind: "num", w: 60 }, { key: "ar", title: "AccurateRip", w: 100 },
                    { key: "version", title: "Audio", w: 140 }])
                cell: function (x, key) {
                    if (!x) return "";
                    switch (key) {
                    case "who": return x.signer;
                    case "by": return { text: x.signer ? Fmt.userName(x.signer) : "Not signed", target: x.signer ? x.signer.key : "" };
                    case "signed": return x.signed_ms ? Fmt.day(x.signed_ms) : "";
                    case "for": return x.group ? App.groupNames([x.group])[0] || "" : x.signer ? "Everyone" : "";
                    case "kind": return Fmt.kind(x.kind);
                    case "log": return x.log && x.log.score !== null && x.log.score !== undefined ? x.log.score + " %" : "";
                    case "ar": return !x.log || x.log.accuraterip === null || x.log.accuraterip === undefined ? ""
                        : x.log.accuraterip ? "Match" : "No match";
                    case "version": return x.current ? "Shown" : x.version === pg.r.version ? "Same as shown" : "Other master";
                    }
                    return "";
                }
                onLinkClicked: (x, key, target) => { if (target) Nav.open("user", target); }
                onActivated: (x) => {
                    if (x.current) return;
                    // Another record of the same audio is this release seen through that record.
                    if (x.version === pg.r.version) Nav.open("release", pg.r.id.split("?")[0] + "?record=" + x.record);
                    else Nav.open("release", x.id || x.version);
                }
            }
        }
        Loader {
            Layout.fillWidth: true
            Layout.topMargin: -12
            active: tabBar.currentIndex === 2
            visible: active
            Layout.preferredHeight: item ? item.implicitHeight : 0
            sourceComponent: DataTable {
                objectName: "release-files"
                fitRows: true
                keyField: "path"
                model: pg.r ? pg.r.files || [] : []
                columns: [{ key: "path", title: "File", w: 300, stretch: true, min: 200 }, { key: "role", title: "Type", w: 90 },
                    { key: "size", title: "Size", kind: "num", w: 90 }]
                cell: function (f, key) {
                    if (!f) return "";
                    if (key === "path") return f.path;
                    if (key === "role") return Fmt.role(f.role);
                    if (key === "size") return Fmt.size(f.size);
                    return "";
                }
                sortValue: function (f, key) { return key === "size" ? Number(f.size) || 0 : undefined; }
                onActivated: (f) => {
                    if (["log", "cue", "playlist", "other"].includes(f.role)) Nav.textRequested(pg.r.id, f.path);
                }
            }
        }
        Loader {
            id: notesLoader
            Layout.fillWidth: true
            Layout.topMargin: -6
            active: tabBar.currentIndex === 3
            visible: active
            Layout.preferredHeight: item ? item.implicitHeight : 0
            sourceComponent: NotesPane {
                release: pg.r
                onEdited: pg.load(true)
            }
        }

        // ---- Elsewhere ----
        Section {
            id: alsoS
            objectName: "also-on"
            readonly property var list: pg.r ? pg.r.also_on || [] : []
            visible: list.length > 0
            Layout.fillWidth: true
            Layout.topMargin: 8
            title: "Also on"
            Flow {
                Layout.fillWidth: true
                spacing: 14
                Repeater {
                    model: alsoS.list
                    delegate: ReleaseTile {
                        required property var modelData
                        release: modelData
                        size: pg.tile
                    }
                }
            }
        }
        Section {
            id: moreS
            objectName: "more-by"
            readonly property var list: pg.r ? pg.r.more_by || [] : []
            readonly property string who: pg.r ? (Fmt.credits(pg.r.artist)[0] || "") : ""
            visible: list.length > 0
            Layout.fillWidth: true
            Layout.topMargin: alsoS.visible ? 0 : 8
            title: "More by " + who
            more: who !== ""
            onExpand: Nav.open("artist", who)
            Flow {
                Layout.fillWidth: true
                spacing: 14
                Repeater {
                    model: moreS.list
                    delegate: ReleaseTile {
                        required property var modelData
                        release: modelData
                        size: pg.tile
                    }
                }
            }
        }
    }
}
