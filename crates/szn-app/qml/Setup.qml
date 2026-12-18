import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import QtQuick.Dialogs
import net.sazanami.app

// The first-start setup, shown while the data folder holds no node: the identity (which makes the node and starts its
// daemon), then the name and the download folder, someone to follow, the music folder, and the rips found there to
// sign, one import review each. Every step after the identity can be skipped; the app then shows the library. An
// identity restored with a backup file shows what the restore did, then only the steps whose content the backup did
// not bring back: the name and download folder when the profile has no name or the download folder is not on this
// computer, Follow when nobody is followed, and the music folder when no library folder came back (the folders not on
// this computer listed to pick again, then the library).
Page {
    id: p
    objectName: "setup"
    maxWidth: 760
    // "identity", "restored", "name", "follow", "music", "rips", "review".
    property string step: "identity"
    // What the backup's restore did (step "restored").
    property var restored: null
    // The steps left out after a restore ({name, follow, music}: true when the backup brought their content back).
    property var skip: ({})
    // The library folders of the backup not on this computer, for the music step to pick again: [{path, shared,
    // groups, picked}] (`picked`: the folder chosen instead).
    property var again: []
    readonly property bool up: App.connected && App.ready
    property string error: ""

    function next(s) {
        error = "";
        step = s;
        contentY = 0;
        if (s === "name") enterName();
        if (s === "follow") loadFollows();
    }
    // The next step after `from` ("" for the first) that a restore did not leave out; the library after the last.
    function forward(from) {
        const order = ["name", "follow", "music"];
        for (let i = order.indexOf(from) + 1; i < order.length; i++) {
            if (!skip[order[i]]) { next(order[i]); return; }
        }
        finish();
    }
    // After the restore's report: what the backup brought back decides the steps.
    function afterRestore() {
        error = "";
        const r = restored || {};
        const s = r.settings;
        const dirBack = !s || !(s.skipped || []).some((k) => k.key === "download_dir");
        const folders = r.folders || [];
        const groups = (r.groups || []).map((g) => g.id);
        again = folders.filter((x) => x.state === "missing" || x.state === "failed").map((x) => ({
            path: x.path, shared: !!x.shared, groups: (x.groups || []).filter((g) => groups.includes(g)), picked: ""
        }));
        const back = folders.some((x) => x.state === "added" || x.state === "kept");
        restoredBtn.busy = true;
        const fail = (m) => { restoredBtn.busy = false; p.error = m; };
        call("/api/profile", undefined, (v) => call("/api/follows", undefined, (fl) => {
            restoredBtn.busy = false;
            p.skip = {
                name: !!(v && v.name) && dirBack,
                follow: ((fl && fl.following) || []).length > 0,
                music: back && !p.again.length
            };
            p.forward("");
        }, fail), fail);
    }
    function finish() {
        App.inSetup = false;
        // The name may have been set here: "Sign as" and the identity lists show it.
        App.reloadIdentities();
        Nav.home();
    }
    // A request that is answered whatever page the app shows meanwhile.
    function call(path, body, ok, fail) {
        App.call(path, body, ok, fail || ((m) => { p.error = m; }), true);
    }

    Ask { id: ask; objectName: "ask" }
    Component.onCompleted: App.asker = ask
    Component.onDestruction: if (App.asker === ask) App.asker = null

    Row {
        spacing: 10
        Image {
            source: "qrc:/sazanami/icon.png"
            width: 32
            height: 32
            sourceSize.width: 64
            sourceSize.height: 64
            mipmap: true
            anchors.verticalCenter: parent.verticalCenter
        }
        PText {
            text: "Sazanami"
            font.pixelSize: Theme.h2
            font.weight: Font.DemiBold
            anchors.verticalCenter: parent.verticalCenter
        }
    }

    // ---- 1. The identity: makes the node ----

    Loader {
        id: identityStep
        Layout.fillWidth: true
        active: p.step === "identity"
        visible: active
        sourceComponent: IdentitySetup {
            onDone: {
                p.restored = report;
                p.next(report ? "restored" : "name");
            }
        }
    }

    // While the node starts.
    ColumnLayout {
        visible: p.step !== "identity" && !p.up
        Layout.fillWidth: true
        spacing: Theme.gap * 1.5
        readonly property bool stuck: Backend.state === "failed" || Backend.state === "not-running" || App.bootError !== ""
        Heading { text: "Starting the node"; Layout.fillWidth: true }
        BusyIndicator { visible: !parent.stuck; running: visible }
        Msg { text: Backend.state === "failed" ? Backend.problem : App.bootError }
        Btn {
            objectName: "start"
            visible: parent.stuck
            text: "Try again"
            onClicked: Backend.state === "connected" ? App.boot() : Backend.startDaemon()
        }
    }

    // ---- The backup restored with the identity ----

    ColumnLayout {
        visible: p.step === "restored" && p.up
        Layout.fillWidth: true
        spacing: Theme.gap * 1.5
        Heading { text: "Backup restored"; Layout.fillWidth: true }
        Panel {
            RestoreFacts { report: p.restored; fresh: true }
        }
        Msg { text: p.step === "restored" ? p.error : "" }
        RowLayout {
            Layout.fillWidth: true
            Item { Layout.fillWidth: true }
            Btn {
                id: restoredBtn
                objectName: "setup-restored-done"
                text: "Continue"
                primary: true
                onClicked: p.afterRestore()
            }
        }
    }

    // ---- 2. The name and the download folder ----

    property string nameWas: ""
    property string dirWas: ""
    function enterName() {
        if (!up) return;
        dirWas = App.status && App.status.download_dir ? App.status.download_dir : "";
        dirField.text = dirWas;
        call("/api/profile", undefined, (v) => {
            p.nameWas = v && v.name ? v.name : "";
            nameField.text = p.nameWas;
        });
    }
    onUpChanged: if (up && step === "name") enterName()

    function saveName() {
        error = "";
        nameBtn.busy = true;
        const name = nameField.text.trim();
        const dir = dirField.text.trim();
        const fail = (m) => { nameBtn.busy = false; p.error = m; };
        const saveDir = () => {
            if (!dir || dir === dirWas) { nameBtn.busy = false; forward("name"); return; }
            call("/api/settings", { download_dir: dir }, () => { nameBtn.busy = false; forward("name"); }, fail);
        };
        if (name && name !== nameWas) call("/api/profile", { name: name }, saveDir, fail);
        else saveDir();
    }

    ColumnLayout {
        visible: p.step === "name" && p.up
        Layout.fillWidth: true
        spacing: Theme.gap * 1.5
        Heading { text: "Name and download folder"; Layout.fillWidth: true }
        Panel {
            Muted { text: "Name"; font.pixelSize: Theme.small }
            Field {
                id: nameField
                objectName: "setup-name"
                Layout.fillWidth: true
                Accessible.name: "Name"
                onAccepted: nameBtn.clicked()
            }
            Muted { text: "Download folder"; font.pixelSize: Theme.small }
            RowLayout {
                Layout.fillWidth: true
                spacing: 8
                Field {
                    id: dirField
                    objectName: "setup-download-dir"
                    Layout.fillWidth: true
                    Accessible.name: "Download folder"
                    onAccepted: nameBtn.clicked()
                }
                Btn { text: "Browse…"; onClicked: dirDlg.open() }
            }
        }
        Msg { text: p.step === "name" ? p.error : "" }
        RowLayout {
            Layout.fillWidth: true
            spacing: 8
            Btn { objectName: "setup-skip"; text: "Skip"; onClicked: p.forward("name") }
            Item { Layout.fillWidth: true }
            Btn {
                id: nameBtn
                objectName: "setup-next"
                text: "Continue"
                primary: true
                onClicked: p.saveName()
            }
        }
        FolderDialog {
            id: dirDlg
            currentFolder: Backend.fileUrl(dirField.text)
            onAccepted: dirField.text = Backend.localPath(selectedFolder)
        }
    }

    // ---- 3. Follow someone ----

    // The names of those followed, in the node's order.
    property var followed: []
    function loadFollows(then) {
        call("/api/follows", undefined, (v) => {
            p.followed = ((v && v.following) || []).map((u) => Fmt.userName(u));
            if (then) then();
        }, (m) => { p.error = m; if (then) then(); });
    }
    function follow() {
        error = "";
        followBtn.busy = true;
        call("/api/follow", { key: followKey.text.trim() }, (r) => {
            followKey.text = "";
            const done = () => p.loadFollows(() => { followBtn.busy = false; });
            call("/api/sync", {}, done, done);
        }, (m) => { followBtn.busy = false; p.error = m; });
    }

    ColumnLayout {
        visible: p.step === "follow" && p.up
        Layout.fillWidth: true
        spacing: Theme.gap * 1.5
        Heading { text: "Follow someone"; Layout.fillWidth: true }
        Panel {
            RowLayout {
                Layout.fillWidth: true
                spacing: 8
                Field {
                    id: followKey
                    objectName: "setup-follow-key"
                    Layout.fillWidth: true
                    hint: "Follow link or szn1… key"
                    onAccepted: followBtn.clicked()
                }
                Btn {
                    id: followBtn
                    objectName: "setup-follow"
                    text: "Follow"
                    primary: p.followed.length === 0 || followKey.text.trim() !== ""
                    enabled: !busy && followKey.text.trim() !== ""
                    onClicked: p.follow()
                }
            }
            Facts { objectName: "setup-followed"; rows: [["Following", p.followed]] }
        }
        Msg { text: p.step === "follow" ? p.error : "" }
        RowLayout {
            Layout.fillWidth: true
            Item { Layout.fillWidth: true }
            Btn {
                objectName: p.followed.length ? "setup-next" : "setup-skip"
                text: p.followed.length ? "Continue" : "Skip"
                primary: p.followed.length > 0 && followKey.text.trim() === ""
                enabled: !followBtn.busy
                onClicked: p.forward("follow")
            }
        }
    }

    // ---- 4. The music folder (after a restore: the backup's folders not on this computer, to pick again) ----

    property string music: ""
    // The folder picked in place of `again[i]`: added with its sharing (as `POST /api/backup/restore` would have).
    function pickAgain(i, path) {
        error = "";
        const x = again[i];
        call("/api/library/add", { path: path, shared: x.shared, groups: x.groups, scan: true }, (v) => {
            const list = p.again.slice();
            list[i] = Object.assign({}, x, { picked: v.path });
            p.again = list;
        });
    }
    property int againAt: -1
    readonly property bool againPicked: again.some((x) => x.picked)
    function addMusic(shared, btn) {
        error = "";
        btn.busy = true;
        call("/api/library/add", { path: musicField.text.trim(), shared: shared, scan: true }, (v) => {
            btn.busy = false;
            p.music = v.path;
            p.rips = null;
            p.reading = false;
            p.next("rips");
        }, (m) => { btn.busy = false; p.error = m; });
    }

    ColumnLayout {
        visible: p.step === "music" && p.up
        Layout.fillWidth: true
        spacing: Theme.gap * 1.5
        Heading { text: p.again.length ? "Folders to pick again" : "Your music folder"; Layout.fillWidth: true }
        Panel {
            visible: p.again.length > 0
            Repeater {
                model: p.again
                delegate: RowLayout {
                    required property var modelData
                    required property int index
                    Layout.fillWidth: true
                    spacing: 8
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 2
                        PText {
                            objectName: "setup-again-path-" + index
                            text: modelData.picked || modelData.path
                            Layout.fillWidth: true
                            wrapMode: Text.WrapAnywhere
                        }
                        Muted {
                            text: "Shared with " + App.sharedWith(modelData)
                            font.pixelSize: Theme.small
                            Layout.fillWidth: true
                        }
                    }
                    Btn {
                        objectName: "setup-again-" + index
                        visible: !modelData.picked
                        text: "Browse…"
                        onClicked: { p.againAt = index; againDlg.open(); }
                    }
                }
            }
        }
        Panel {
            visible: p.again.length === 0
            RowLayout {
                Layout.fillWidth: true
                spacing: 8
                Field {
                    id: musicField
                    objectName: "setup-music"
                    Layout.fillWidth: true
                    hint: "Folder path"
                }
                Btn { text: "Browse…"; onClicked: musicDlg.open() }
            }
            ColumnLayout {
                visible: musicField.text.trim() !== ""
                Layout.fillWidth: true
                spacing: Theme.gap
                Muted {
                    text: "Anyone on the network can download the music in a shared folder."
                    Layout.fillWidth: true
                    wrapMode: Text.Wrap
                }
                PText {
                    objectName: "setup-share-question"
                    text: "Share " + musicField.text.trim() + "?"
                    font.weight: Font.DemiBold
                    Layout.fillWidth: true
                    wrapMode: Text.WrapAnywhere
                }
                RowLayout {
                    spacing: 8
                    Btn {
                        id: shareBtn
                        objectName: "setup-share"
                        text: "Share"
                        primary: true
                        enabled: !busy && !noShareBtn.busy
                        onClicked: p.addMusic(true, shareBtn)
                    }
                    Btn {
                        id: noShareBtn
                        objectName: "setup-no-share"
                        text: "Don’t share"
                        enabled: !busy && !shareBtn.busy
                        onClicked: p.addMusic(false, noShareBtn)
                    }
                }
            }
        }
        Msg { text: p.step === "music" ? p.error : "" }
        RowLayout {
            Layout.fillWidth: true
            Item { Layout.fillWidth: true }
            Btn {
                objectName: p.againPicked ? "setup-next" : "setup-skip"
                text: p.againPicked ? "Continue" : "Skip"
                primary: p.againPicked
                onClicked: p.finish()
            }
        }
        FolderDialog {
            id: musicDlg
            onAccepted: musicField.text = Backend.localPath(selectedFolder)
        }
        FolderDialog {
            id: againDlg
            onAccepted: p.pickAgain(p.againAt, Backend.localPath(selectedFolder))
        }
    }

    // ---- 5. The rips in it ----

    // null while the folder is read; then [{cand, name, info, looking, signers, error, tick}].
    property var rips: null
    property var scanning: null
    property bool reading: false
    readonly property bool looking: !!rips && rips.some((r) => r.looking)
    readonly property var toSign: (rips || []).filter((r) => !r.looking && !r.signers.length && r.tick)
    readonly property bool unsigned: (rips || []).some((r) => !r.looking && !r.signers.length)

    function under(path) {
        if (Qt.platform.os !== "windows")
            return path === music || path.startsWith(music.replace(/\/$/, "") + "/");
        // Windows: either separator, any case.
        const norm = (s) => s.replace(/\//g, "\\").toLowerCase();
        const m = norm(music), q = norm(path);
        return q === m || q.startsWith(m.replace(/\\$/, "") + "\\");
    }
    function setRip(i, change) {
        const list = rips.slice();
        list[i] = Object.assign({}, list[i], change);
        rips = list;
    }
    function ripInfo(c) {
        const kind = c.kind === "rip" ? "CD rip" : c.kind === "store" ? (c.store ? c.store + " download" : "Store download") : "";
        const parts = [kind, App.plural(c.tracks || 0, "track", "tracks")].filter((x) => x);
        if (c.logs) parts.push(c.logs === 1 ? "log" : c.logs + " logs");
        return parts.join(" · ");
    }
    // Once the folder is read: the rips found in it, each looked up.
    function readRips() {
        call("/api/import/candidates", undefined, (v) => {
            p.rips = (v.candidates || []).filter((c) => p.under(c.path)).map((c) => ({
                cand: c,
                name: App.baseName(c.path),
                info: p.ripInfo(c),
                looking: !(c.imported && c.records && c.records.length),
                signers: c.imported && c.records && c.records.length ? [App.actingName() || "you"] : [],
                error: "",
                tick: true
            }));
            p.lookupFrom(0);
        });
    }
    function lookupFrom(i) {
        if (step !== "rips" || !rips) return;
        while (i < rips.length && !rips[i].looking) i++;
        if (i >= rips.length) return;
        App.call("/api/lookup", { pcm_ids: rips[i].cand.pcm_ids }, (res) => {
            const names = [];
            for (const r of res.records || []) {
                const n = App.authorName(r.author);
                if (n && !names.includes(n)) names.push(n);
            }
            p.setRip(i, { looking: false, signers: names });
            p.lookupFrom(i + 1);
        }, (m) => {
            p.setRip(i, { looking: false, error: m });
            p.lookupFrom(i + 1);
        }, true);
    }
    Timer {
        // Until the folder is read.
        interval: 600
        repeat: true
        triggeredOnStart: true
        running: p.step === "rips" && p.up && p.rips === null && !p.reading
        onTriggered: p.call("/api/library", undefined, (v) => {
            const f = (v.folders || []).find((x) => x.path === p.music);
            p.scanning = f ? f.scanning : null;
            if (f && !f.scanning && f.last_report && p.rips === null && !p.reading) {
                p.reading = true;
                p.readRips();
            }
        })
    }

    ColumnLayout {
        visible: p.step === "rips" && p.up
        Layout.fillWidth: true
        spacing: Theme.gap * 1.5
        Heading { text: "Your rips"; Layout.fillWidth: true }
        Muted {
            text: "The records you sign are public."
            Layout.fillWidth: true
            wrapMode: Text.Wrap
        }
        RowLayout {
            visible: p.rips === null
            spacing: 10
            BusyIndicator { running: parent.visible; Layout.preferredWidth: 32; Layout.preferredHeight: 32 }
            Muted {
                objectName: "setup-reading"
                text: "Reading " + p.music + (p.scanning && p.scanning.seen ? " · " + App.plural(p.scanning.seen, "file", "files") : "")
                Layout.fillWidth: true
                wrapMode: Text.WrapAnywhere
            }
        }
        Muted { visible: !!p.rips && p.rips.length === 0; text: "No rips in " + p.music + "."; Layout.fillWidth: true; wrapMode: Text.WrapAnywhere }
        Repeater {
            model: p.rips ? p.rips.length : 0
            Rectangle {
                id: row
                required property int index
                readonly property var r: p.rips[index] || ({ cand: {}, signers: [] })
                objectName: "setup-rip"
                Layout.fillWidth: true
                implicitHeight: ripRow.implicitHeight + 20
                color: Theme.surface
                border.color: Theme.border
                radius: 8
                RowLayout {
                    id: ripRow
                    x: 12
                    y: 10
                    width: row.width - 24
                    spacing: 12
                    Item {
                        // The tick's room, also on known rips, so that the names line up.
                        Layout.preferredWidth: tick.implicitWidth
                        Layout.preferredHeight: tick.implicitHeight
                        Layout.alignment: Qt.AlignTop
                        Check {
                            id: tick
                            objectName: "setup-rip-tick"
                            visible: !row.r.looking && !row.r.signers.length
                            checked: !!row.r.tick
                            Accessible.name: row.r.name
                            onToggled: p.setRip(row.index, { tick: checked })
                        }
                    }
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 2
                        PText { text: row.r.name || ""; font.weight: Font.DemiBold; Layout.fillWidth: true; elide: Text.ElideRight }
                        Muted { text: row.r.cand.path || ""; font.pixelSize: Theme.small; Layout.fillWidth: true; elide: Text.ElideMiddle }
                        PText { text: row.r.info || ""; font.pixelSize: Theme.small; Layout.fillWidth: true; wrapMode: Text.Wrap }
                        PText {
                            objectName: "setup-rip-known"
                            visible: row.r.signers.length > 0
                            text: "Signed by " + row.r.signers.join(", ")
                            color: Theme.ok
                            Layout.fillWidth: true
                            wrapMode: Text.Wrap
                        }
                        Msg { text: row.r.error || "" }
                    }
                    BusyIndicator {
                        visible: !!row.r.looking
                        running: visible
                        Layout.preferredWidth: 24
                        Layout.preferredHeight: 24
                        Layout.alignment: Qt.AlignTop
                    }
                }
            }
        }
        Msg { text: p.step === "rips" ? p.error : "" }
        RowLayout {
            Layout.fillWidth: true
            spacing: 8
            Btn {
                objectName: "setup-skip"
                visible: !(p.rips && !p.looking && !p.unsigned)
                text: "Skip"
                onClicked: p.finish()
            }
            Item { Layout.fillWidth: true }
            Btn {
                objectName: "setup-sign"
                visible: p.unsigned
                text: App.signing("Sign")
                primary: true
                enabled: !p.looking && p.toSign.length > 0
                onClicked: p.startReviews()
            }
            Btn {
                objectName: "setup-next"
                visible: !!p.rips && !p.looking && !p.unsigned
                text: "Continue"
                primary: true
                onClicked: p.finish()
            }
        }
    }

    // ---- Each rip ticked: its import review ----

    property var queue: []
    property string reviewId: ""
    function startReviews() {
        queue = toSign.map((r) => r.cand.path);
        next("review");
        reviewNext();
    }
    function reviewNext() {
        error = "";
        contentY = 0;
        if (!queue.length) { finish(); return; }
        const path = queue[0];
        queue = queue.slice(1);
        reviewId = "";
        call("/api/import", { path: path }, (v) => { p.reviewId = String(v.id); });
    }

    ColumnLayout {
        visible: p.step === "review" && p.up
        Layout.fillWidth: true
        spacing: Theme.gap * 1.5
        BusyIndicator { visible: p.reviewId === "" && p.error === ""; running: visible }
        ImportReview {
            visible: p.reviewId !== ""
            page: p
            setup: true
            importId: p.reviewId
            onSigned: p.reviewNext()
            onDiscarded: p.reviewNext()
        }
        Msg { text: p.step === "review" ? p.error : "" }
        Btn {
            objectName: "setup-skip"
            visible: p.error !== ""
            text: "Skip"
            onClicked: p.reviewNext()
        }
    }
}
