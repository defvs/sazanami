pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import net.sazanami.app

// Tab 2, in the way of torrent programs: downloads (going and finished) and uploads in one table, a list of states to
// show, and the selected row's details under it. Finished downloads stay until Clear finished; the node drops an
// upload 30 s after its last activity.
Item {
    id: dl
    objectName: "downloads-tab"

    // The selected row, by key: rows move as their speeds change.
    property string selKey: ""
    // Bumped when the rows change.
    property int rev: 0
    readonly property var sel: { void rev; const i = selKey ? tm.indexOf(selKey) : -1; return i < 0 ? null : tm.get(i); }
    readonly property bool selDown: !!sel && sel.dir === "down"
    // The selected download as `GET /api/downloads/{id}` gives it (files, peers, pieces), or the selected upload.
    property var detail: null
    property bool detailBusy: false
    property alias details: dtabs
    property alias table: table
    property alias model: tm

    // Selects a job (a download just started).
    function show(jobId) {
        tm.filter = "all";
        selKey = "d:" + jobId;
        detail = null;
        sync();
        tm.refresh();
    }
    function setFilter(f) {
        tm.filter = f;
        sync();
    }
    // Puts the table's current row on the selected key.
    function sync() {
        const i = selKey ? tm.indexOf(selKey) : -1;
        if (table.current !== i) table.current = i;
        rev++;
        if (!sel) detail = null;
        else if (sel.dir === "up") detail = plain(sel.upload);
    }
    // An upload as the model holds it, as plain JavaScript (its lists are not arrays otherwise).
    function plain(v) { return v === undefined || v === null ? null : JSON.parse(JSON.stringify(v)); }
    function refresh() {
        tm.refresh();
        loadDetail();
    }
    function loadDetail() {
        const s = sel;
        if (!s || s.dir !== "down" || s.id === null || s.id === undefined || detailBusy) return;
        const key = s.key;
        detailBusy = true;
        App.fetch("/api/downloads/" + s.id, (v) => {
            detailBusy = false;
            if (key === selKey) detail = v;
        }, () => { detailBusy = false; });
    }

    function stateText(r) {
        if (!r) return "";
        if (r.dir === "up") return r.state === "uploading" ? "Uploading" : "Idle";
        if (r.state === "running") return Fmt.waiting(r.job) || "Downloading";
        return ({ running: "Downloading", orphaned: "Downloading", rebuilding: "Rebuilding", paused: "Paused", done: "Done",
            failed: "Failed", cancelled: "Cancelled" })[r.state] || r.state;
    }
    function nameOf(r) {
        if (r.dir === "up") {
            const u = r.upload || {};
            if (!r.name) return Fmt.plural(u.tracks || 0, "track", "tracks");
            return u.what === "tracks" ? r.name + " (" + Fmt.plural(u.tracks || 0, "track", "tracks") + ")" : r.name;
        }
        const j = r.job || {};
        if (r.state === "orphaned") return "Download " + j.download;
        return j.what === "tracks" && j.chosen ? r.name + " (" + Fmt.plural(j.chosen.length, "track", "tracks") + ")" : r.name;
    }
    function barColor(state) {
        return state === "done" ? Theme.barDone : state === "failed" ? Theme.barFail
            : state === "paused" || state === "cancelled" ? Theme.barPaused : Theme.barRun;
    }
    function pieceSize(n) {
        return n > 0 && n % 1048576 === 0 ? (n / 1048576) + " MiB" : Fmt.size(n);
    }
    function extrasText(e) {
        if (!e || e === "auto") return "Auto";
        if (e === "none") return "None";
        if (e === "all") return "All";
        const words = { log: "logs", cue: "cues", playlist: "playlists", cover: "covers", scan: "scans", booklet: "booklets", other: "other files" };
        const s = String(e).split(",").map((k) => words[k.trim()] || k.trim()).join(", ");
        return s.charAt(0).toUpperCase() + s.slice(1);
    }

    readonly property bool canPause: selDown && sel.state === "running"
    readonly property bool canResume: selDown && sel.state === "paused"
    readonly property bool canCancel: selDown && (sel.state === "running" || sel.state === "paused" || sel.state === "rebuilding")
    readonly property string folder: !selDown || sel.state !== "done" ? "" : (sel.job.output || sel.job.out_dir || "")
    readonly property bool canOpen: folder !== ""

    function act(what) {
        const s = sel;
        if (!s || s.dir !== "down") return;
        App.send("/api/downloads/" + s.id + "/" + what, {}, () => dl.refresh(), (m) => { App.fail(m); dl.refresh(); });
    }
    function pause() { act("pause"); }
    function resume() { act("resume"); }
    function cancel() {
        const s = sel;
        if (!s || !canCancel) return;
        Nav.ask("Cancel the download of " + nameOf(s) + "?", "Cancel download",
            () => App.send("/api/downloads/" + s.id + "/cancel", {}, () => dl.refresh(), (m) => { App.fail(m); dl.refresh(); }));
    }
    function openFolder() {
        if (canOpen && !Backend.openFolder(folder)) App.fail("Could not open " + folder);
    }
    function clearFinished() {
        App.send("/api/downloads/clear", {}, () => dl.refresh(), (m) => App.fail(m));
    }
    function openRelease(r) {
        if (r && r.release) Nav.open("release", r.release);
    }

    TransferModel {
        id: tm
        onLoaded: dl.sync()
    }
    Timer {
        interval: 1000
        repeat: true
        triggeredOnStart: true
        running: dl.visible && App.connected
        onTriggered: dl.refresh()
    }
    onSelKeyChanged: {
        detail = sel && sel.dir === "up" ? plain(sel.upload) : null;
        loadDetail();
    }

    // The General tab's facts.
    readonly property var facts: {
        const r = sel;
        if (!r) return [];
        const out = [];
        if (r.dir === "up") {
            const u = r.upload || {};
            out.push(["Release", u.release ? u.release.title : "", u.release ? "link" : ""]);
            if (u.release && u.release.artist) out.push(["Artist", u.release.artist]);
            if (u.what === "tracks") out.push(["Tracks", String(u.tracks || 0)]);
            if (u.files) out.push(["Files", String(u.files)]);
            if (u.size !== null && u.size !== undefined) out.push(["Size", Fmt.size(u.size)]);
            out.push(["Uploaded", Fmt.size(u.sent || 0)]);
            if (u.state === "uploading") {
                out.push(["Speed", Fmt.speed(u.up_rate) || "0 B/s"]);
                out.push(["Peers", String((u.peers || []).length)]);
            }
            out.push(["Started", Fmt.stamp(u.started_ms)]);
            if (u.state !== "uploading") out.push(["Last activity", Fmt.stamp(u.last_ms)]);
            return out;
        }
        const j = Object.assign({}, r.job || {}, detail && detail.id === r.id ? detail : {});
        if (r.state === "orphaned") {
            out.push(["Done", Fmt.size(j.bytes_done || 0) + " · " + ((r.frac || 0) * 100).toFixed(1) + " %"]);
            return out;
        }
        const nfiles = Array.isArray(j.files) ? j.files.length : (j.tracks || 0) + (j.files || 0);
        out.push(["Release", j.title || "", j.version ? "link" : ""]);
        // Until it is written, the folder the files go to.
        const into = !j.output && !j.zip && j.out_dir && fileTop && detail && detail.id === r.id
            ? j.out_dir.replace(/[\\/]+$/, "") + (j.out_dir.includes("\\") && !j.out_dir.includes("/") ? "\\" : "/") + fileTop.slice(0, -1) : "";
        out.push(["Saved to", j.output || into || j.out_dir || ""]);
        // A group's download: in the group's folder, shared with that group alone.
        if (j.group) out.push(["Shared with", (App.groupNames([j.group])[0] || "") + " only"]);
        out.push(["Size", Fmt.size(j.size !== null && j.size !== undefined ? j.size : j.bytes_total) + " (" + Fmt.plural(nfiles, "file", "files") + ")"]);
        // Of the size written (the bytes fetched are the decoded audio, larger).
        const size = j.size !== null && j.size !== undefined ? j.size : j.bytes_total;
        out.push(["Done", Fmt.size(Math.round((r.frac || 0) * (Number(size) || 0))) + " · " + ((r.frac || 0) * 100).toFixed(1) + " %"]);
        if (j.pieces && typeof j.pieces === "object") out.push(["Pieces", Fmt.count(j.pieces.total) + " × " + pieceSize(j.pieces.size) + " · " + Fmt.count(j.pieces.held) + " held"]);
        out.push(["Uploaded", Fmt.size(j.uploaded || 0)]);
        out.push(["Added", Fmt.stamp(j.started_ms)]);
        if (j.state === "done" && j.finished_ms) out.push(["Completed", Fmt.stamp(j.finished_ms)]);
        out.push(["Name template", j.name || "Original layout"]);
        out.push(["Extras", extrasText(j.extras)]);
        if (j.embed_cover) out.push(["Cover", "Embedded in the tracks"]);
        if (j.zip) out.push(["ZIP", "One file, as published"]);
        if (j.error) out.push(["Error", j.error, "bad"]);
        if (j.missing && j.missing.length) out.push(["Missing", j.missing.join(", "), "warn"]);
        return out;
    }

    // The peers and files of the selected row.
    readonly property var peerRows: {
        const d = detail;
        if (!sel || !d || !Array.isArray(d.peers)) return [];
        const up = sel.dir === "up";
        const on = up ? sel.state === "uploading" : sel.state === "running";
        return d.peers.map((p) => ({ peer: p.peer, address: p.address || "", key: p.key || "", name: p.name || "",
            pieces: p.pieces || 0, down: on && !up ? (p.down_rate || 0) : 0, up: on ? (p.up_rate || 0) : 0 }));
    }
    onPeerRowsChanged: peersModel.setJson(JSON.stringify(peerRows))
    // The folder, with its separator, that every file of the selected download is in ("" when not one).
    readonly property string fileTop: {
        const d = detail;
        if (!selDown || !d || !Array.isArray(d.files) || !d.files.length) return "";
        const top = (p) => { const i = String(p).search(/[\\/]/); return i > 0 ? String(p).slice(0, i + 1) : ""; };
        const t = top(d.files[0].path);
        return d.files.every((f) => top(f.path) === t) ? t : "";
    }
    readonly property var fileRows: {
        const d = detail;
        if (!selDown || !d || !Array.isArray(d.files)) return [];
        // Paths are below the download folder; the release folder they all share is left out.
        const shared = fileTop.length;
        return d.files.map((f) => ({ path: String(f.path).slice(shared), size: f.size || 0, done: f.done || 0,
            frac: f.size > 0 ? Math.min(1, (f.done || 0) / f.size) : (f.state === "held" || f.state === "written" ? 1 : 0), state: f.state }));
    }
    onFileRowsChanged: filesModel.setJson(JSON.stringify(fileRows))
    RowsModel { id: peersModel; key: "peer" }
    RowsModel { id: filesModel; key: "path" }

    ColumnLayout {
        anchors.fill: parent
        spacing: 0

        ToolBar {
            Layout.fillWidth: true
            RowLayout {
                anchors.fill: parent
                spacing: 2
                TButton { objectName: "dl-resume"; text: "Resume"; iconName: "resume"; iconColor: Theme.ok; enabled: dl.canResume; onClicked: dl.resume() }
                TButton { objectName: "dl-pause"; text: "Pause"; iconName: "pause"; enabled: dl.canPause; onClicked: dl.pause() }
                ToolSeparator {}
                TButton { objectName: "dl-cancel"; text: "Cancel"; iconName: "stop"; iconColor: Theme.bad; enabled: dl.canCancel; onClicked: dl.cancel() }
                ToolSeparator {}
                TButton { objectName: "dl-open"; text: "Open folder"; iconName: "folder"; enabled: dl.canOpen; onClicked: dl.openFolder() }
                ToolSeparator {}
                TButton { objectName: "dl-clear"; text: "Clear finished"; enabled: tm.finished > 0; onClicked: dl.clearFinished() }
                Item { Layout.fillWidth: true }
            }
        }

        SplitView {
            Layout.fillWidth: true
            Layout.fillHeight: true
            orientation: Qt.Horizontal

            // States to show.
            Rectangle {
                SplitView.preferredWidth: 160
                SplitView.minimumWidth: 110
                color: Theme.base
                ListView {
                    id: stateList
                    objectName: "dl-states"
                    anchors.fill: parent
                    anchors.margins: 1
                    clip: true
                    activeFocusOnTab: true
                    readonly property var counts: { void dl.rev; try { return JSON.parse(tm.counts); } catch (e) { return {}; } }
                    model: [["all", "All"], ["downloading", "Downloading"], ["paused", "Paused"], ["done", "Done"],
                        ["failed", "Failed"], ["cancelled", "Cancelled"], ["uploading", "Uploading"]]
                    currentIndex: model.findIndex((m) => m[0] === tm.filter)
                    Keys.onUpPressed: if (currentIndex > 0) dl.setFilter(model[currentIndex - 1][0])
                    Keys.onDownPressed: if (currentIndex < model.length - 1) dl.setFilter(model[currentIndex + 1][0])
                    delegate: Rectangle {
                        id: st
                        required property var modelData
                        required property int index
                        readonly property bool on: tm.filter === modelData[0]
                        objectName: "dl-state-" + modelData[0]
                        width: ListView.view.width
                        height: Theme.rowH + 2
                        color: on ? (stateList.activeFocus ? Theme.highlight : Theme.selection) : "transparent"
                        T {
                            anchors.fill: parent
                            anchors.leftMargin: 8
                            anchors.rightMargin: 8
                            verticalAlignment: Text.AlignVCenter
                            text: st.modelData[1] + " (" + (stateList.counts[st.modelData[0]] || 0) + ")"
                            color: st.on && stateList.activeFocus ? Theme.highlightedText : Theme.windowText
                        }
                        MouseArea {
                            anchors.fill: parent
                            onClicked: { dl.setFilter(st.modelData[0]); stateList.forceActiveFocus(); }
                        }
                    }
                }
                Rectangle { anchors.fill: parent; color: "transparent"; border.color: Theme.frame }
            }

            SplitView {
                SplitView.fillWidth: true
                orientation: Qt.Vertical

                DataTable {
                    id: table
                    objectName: "dl-table"
                    SplitView.fillHeight: true
                    SplitView.minimumHeight: 120
                    model: tm
                    sortKey: "added"
                    sortDesc: true
                    empty: tm.error
                    columns: [
                        { key: "name", title: "Name", kind: "state", w: 300, stretch: true, min: 180, sortable: true },
                        { key: "size", title: "Size", kind: "num", align: "right", w: 80, sortable: true, desc: true },
                        { key: "progress", title: "Progress", kind: "progress", w: 130, sortable: true, desc: true },
                        { key: "state", title: "State", w: 100, sortable: true },
                        { key: "down", title: "Down speed", kind: "num", align: "right", w: 96, sortable: true, desc: true },
                        { key: "up", title: "Up speed", kind: "num", align: "right", w: 90, sortable: true, desc: true },
                        { key: "sent", title: "Uploaded", kind: "num", align: "right", w: 90, sortable: true, desc: true },
                        { key: "peers", title: "Peers", w: 70, sortable: true, desc: true },
                        { key: "eta", title: "ETA", kind: "num", align: "right", w: 84, sortable: true },
                        { key: "added", title: "Added", w: 128, sortable: true, desc: true }
                    ]
                    cell: function (r, key) {
                        if (!r) return "";
                        const up = r.dir === "up";
                        switch (key) {
                        case "name": return { icon: up ? "upload" : "download", color: up ? Theme.barUp : Theme.ok, text: dl.nameOf(r) };
                        case "size": return Fmt.size(r.size);
                        case "progress": {
                            // An upload has no end to measure against: no bar.
                            if (up) return "";
                            const f = r.frac || 0;
                            return { frac: f, color: dl.barColor(r.state), text: (f * 100).toFixed(1) + " %" };
                        }
                        case "state": return dl.stateText(r);
                        case "down": return Fmt.speed(r.down);
                        case "up": return Fmt.speed(r.up);
                        case "sent": return r.sent > 0 ? Fmt.size(r.sent) : "";
                        case "peers": return (up && r.state === "uploading") || (!up && r.state === "running") ? String(r.peers) : "";
                        case "eta": return !up && r.state === "running" ? Fmt.eta(r.eta) : "";
                        case "added": return Fmt.stamp(r.added);
                        }
                        return "";
                    }
                    onSortRequested: (k, d) => { tm.sortKey = k; tm.sortDesc = d; dl.sync(); }
                    onPicked: (i) => { dl.selKey = tm.keyAt(i); dl.rev++; }
                    onActivated: (r) => dl.openRelease(r)
                    onMenuRequested: (r, i, at, x, y) => {
                        table.current = i;
                        dl.selKey = tm.keyAt(i);
                        dl.rev++;
                        rowMenu.popup(at, x, y);
                    }
                    Menu {
                        id: rowMenu
                        objectName: "dl-menu"
                        MItem { objectName: "dl-menu-resume"; text: "Resume"; enabled: dl.canResume; onTriggered: dl.resume() }
                        MItem { objectName: "dl-menu-pause"; text: "Pause"; enabled: dl.canPause; onTriggered: dl.pause() }
                        MItem { objectName: "dl-menu-cancel"; text: "Cancel"; enabled: dl.canCancel; onTriggered: dl.cancel() }
                        MenuSeparator {}
                        MItem { objectName: "dl-menu-open"; text: "Open folder"; enabled: dl.canOpen; onTriggered: dl.openFolder() }
                        MItem { objectName: "dl-menu-release"; text: "Open release"; enabled: !!dl.sel && !!dl.sel.release; onTriggered: dl.openRelease(dl.sel) }
                    }
                }

                // Details of the selected row.
                ColumnLayout {
                    SplitView.preferredHeight: Math.round(Math.min(300, dl.height * 0.4))
                    SplitView.minimumHeight: 120
                    spacing: 0
                    TabBar {
                        id: dtabs
                        objectName: "dl-details"
                        Layout.fillWidth: true
                        Tab { objectName: "dl-tab-general"; text: "General" }
                        Tab { objectName: "dl-tab-peers"; text: "Peers" }
                        Tab { objectName: "dl-tab-files"; text: "Files" }
                        Tab { objectName: "dl-tab-pieces"; text: "Pieces" }
                    }
                    StackLayout {
                        Layout.fillWidth: true
                        Layout.fillHeight: true
                        currentIndex: dtabs.currentIndex
                        JobFacts {
                            objectName: "dl-general"
                            rows: dl.facts
                            onOpened: dl.openRelease(dl.sel)
                        }
                        DataTable {
                            objectName: "dl-peers"
                            model: peersModel
                            columns: [
                                { key: "address", title: "Address", w: 250, sortable: true },
                                { key: "key", title: "Key", kind: "link", w: 200, stretch: true, min: 140 },
                                { key: "peer", title: "Peer ID", w: 170, sortable: true },
                                { key: "pieces", title: "Pieces", kind: "num", align: "right", w: 70, sortable: true, desc: true },
                                { key: "down", title: "Down speed", kind: "num", align: "right", w: 96, sortable: true, desc: true },
                                { key: "up", title: "Up speed", kind: "num", align: "right", w: 90, sortable: true, desc: true }
                            ]
                            cell: function (p, key) {
                                if (!p) return "";
                                if (key === "key") return p.key ? { text: p.name || p.key.slice(0, 24) + "…", target: p.key } : { text: "Unknown key", target: "" };
                                if (key === "peer") return p.peer.length > 20 ? p.peer.slice(0, 20) + "…" : p.peer;
                                if (key === "down") return Fmt.speed(p.down);
                                if (key === "up") return Fmt.speed(p.up);
                                return p[key];
                            }
                            onSortRequested: (k, d) => { peersModel.sortKey = k; peersModel.sortDesc = d; }
                            onLinkClicked: (row, key, target) => Nav.open("user", target)
                        }
                        DataTable {
                            objectName: "dl-files"
                            model: filesModel
                            columns: [
                                { key: "path", title: "File", kind: "path", w: 300, stretch: true, min: 180, sortable: true },
                                { key: "size", title: "Size", kind: "num", align: "right", w: 84, sortable: true, desc: true },
                                { key: "frac", title: "Progress", kind: "progress", w: 140, sortable: true, desc: true },
                                { key: "state", title: "", w: 90 }
                            ]
                            cell: function (f, key) {
                                if (!f) return "";
                                const miss = f.state === "missing";
                                if (key === "size") return Fmt.size(f.size);
                                if (key === "frac") return { frac: miss ? 0 : f.frac, color: dl.sel && dl.sel.state === "done" ? Theme.barDone : Theme.barRun,
                                    text: miss ? "" : (f.frac * 100).toFixed(1) + " %" };
                                if (key === "state") return miss ? "Missing" : "";
                                return f[key];
                            }
                            onSortRequested: (k, d) => { filesModel.sortKey = k; filesModel.sortDesc = d; }
                        }
                        ScrollView {
                            id: piecesView
                            objectName: "dl-pieces"
                            clip: true
                            contentWidth: availableWidth
                            readonly property var pieces: dl.selDown && dl.detail && dl.detail.pieces && typeof dl.detail.pieces === "object" ? dl.detail.pieces : null
                            ColumnLayout {
                                width: piecesView.availableWidth
                                spacing: 8
                                RowLayout {
                                    Layout.margins: 8
                                    Layout.bottomMargin: 0
                                    spacing: 14
                                    visible: !!piecesView.pieces
                                    T {
                                        objectName: "dl-pieces-count"
                                        text: !piecesView.pieces ? "" : Fmt.plural(piecesView.pieces.total, "piece", "pieces") + " of "
                                            + dl.pieceSize(piecesView.pieces.size) + " · " + Fmt.count(piecesView.pieces.held) + " held"
                                    }
                                    Repeater {
                                        model: [["Held", piecesMap.held], ["Arriving", piecesMap.arriving], ["Missing", piecesMap.missing]]
                                        Row {
                                            id: legend
                                            required property var modelData
                                            spacing: 4
                                            Rectangle { width: 10; height: 10; color: legend.modelData[1]; border.color: Theme.frame; anchors.verticalCenter: parent.verticalCenter }
                                            T { text: legend.modelData[0]; muted: true }
                                        }
                                    }
                                }
                                PiecesMap {
                                    id: piecesMap
                                    objectName: "dl-pieces-map"
                                    Layout.fillWidth: true
                                    Layout.margins: 8
                                    map: piecesView.pieces ? piecesView.pieces.map || "" : ""
                                    done: !!dl.sel && dl.sel.state === "done"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
