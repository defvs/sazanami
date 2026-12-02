import QtQuick
import QtQuick.Layouts

// A release: its cover and facts, suggested corrections, tracks, versions and their records, files, notes, and the
// releases sharing a track. Another kind of entry shows its facts only.
Page {
    id: p
    property var d: null
    property string error: ""
    property string fetchError: ""
    property string fileError: ""
    property string noteError: ""
    property bool fetching: false
    property bool publishing: false
    // Text files shown (path → text), the one being loaded, and those fetched from peers here.
    property var texts: ({})
    property string loadingText: ""
    property var fetched: ({})

    readonly property var rec: d && d.records ? d.records[d.record] || null : null
    readonly property var files: rec ? rec.files || [] : []
    readonly property var cover: files.find((f) => f.role === "cover") || null
    readonly property var pictures: files.filter((f) => f.role === "cover" || f.role === "scan")
    readonly property var missing: pictures.filter((f) => !f.held)
    readonly property var scans: pictures.filter((f) => f.held && f !== cover)
    // The pictures held, the cover first: what the picture dialog goes through.
    readonly property var held: (cover && cover.held ? [cover] : []).concat(scans)
    readonly property var logs: files.filter((f) => f.role === "log")
    readonly property var shownFiles: files.filter((f) => f.path)
    readonly property var corr: rec && rec.corrections ? rec.corrections : ({ album: {}, tracks: {} })
    readonly property var tracks: rec ? (rec.discs || []).reduce((all, disc) => all.concat(disc.tracks.map((t) => Object.assign({ disc: disc.n }, t))), []) : []
    readonly property bool multi: !!rec && (rec.discs || []).length > 1
    readonly property var notes: d && d.notes ? d.notes.slice().sort((a, b) => b.ts - a.ts) : []
    title: rec ? rec.shown.title : d && d.entry ? "Entry" : ""

    function load() {
        App.get("/api/show/" + args[0], (v) => { p.error = ""; p.d = v; }, (m) => { p.error = m; });
    }

    // ---- Facts ----

    readonly property string date: rec ? (corr.album.DATE || rec.date || "") : ""
    readonly property string label: rec ? (corr.album.LABEL || rec.label || "") : ""
    readonly property string catalog: rec ? (rec.shown.catalog || "") : ""
    readonly property string event: rec ? (corr.album.EVENT || rec.event || "") : ""
    readonly property string kind: rec ? [App.kinds[rec.kind] || rec.kind, rec.digital && rec.digital.store].filter((x) => x).join(" · ") : ""
    readonly property string trackCount: rec ? (rec.held_tracks ? rec.track_count + " (" + rec.held_tracks + " in your folders)" : String(rec.track_count)) : ""

    function trackNo(t) { return multi ? t.disc + "." + t.n : String(t.n); }
    function fixed(t, k, v) { return ((corr.tracks || {})[t.pcm_id] || {})[k] || v || ""; }

    // ---- Suggested corrections ----

    readonly property var corrRows: {
        if (!rec) return [];
        const rows = [];
        const orig = { ALBUM: rec.title, ALBUMARTIST: rec.artist, DATE: rec.date, CATALOGNUMBER: rec.catalog, LABEL: rec.label, EVENT: rec.event };
        for (const [k, v] of Object.entries(corr.album || {})) rows.push([App.fields[k] || k, orig[k] || "", String(v)]);
        for (const [pcm, m] of Object.entries(corr.tracks || {})) {
            const t = tracks.find((x) => x.pcm_id === pcm);
            for (const [k, v] of Object.entries(m)) {
                const was = t ? (k === "TITLE" ? t.title : k === "ARTIST" ? t.artist : "") : "";
                rows.push([(t ? "Track " + trackNo(t) + " " : "") + (App.fields[k] || k).toLowerCase(), was || "", String(v)]);
            }
        }
        return rows;
    }
    readonly property var corrBy: {
        const by = [];
        for (const n of notes.slice().reverse()) if (n.kind === "metadata" && n.applied && !by.some((a) => a.key === n.author.key)) by.push(n.author);
        return by;
    }

    // ---- Tracks ----

    readonly property bool showArtist: tracks.some((t) => { const a = fixed(t, "ARTIST", t.artist); return a && a !== rec.shown.artist; })
    readonly property var trackColumns: [{ title: "#", fit: true, right: true }, { title: "Title", weight: 3 }]
        .concat(showArtist ? [{ title: "Artist", weight: 2 }] : []).concat([{ title: "Length", fit: true, right: true }])
    readonly property var trackRows: {
        const rows = [];
        for (const disc of rec ? rec.discs || [] : []) {
            if (multi) rows.push({ head: "Disc " + disc.n });
            for (const t of disc.tracks) {
                const t2 = Object.assign({ disc: disc.n }, t);
                rows.push([String(t.n), fixed(t2, "TITLE", t.title)].concat(showArtist ? [fixed(t2, "ARTIST", t.artist)] : [])
                    .concat([App.length(t.frames, t.rate)]));
            }
        }
        return rows;
    }

    // ---- Files ----

    function textual(f) {
        if (f.role === "cue" || f.role === "playlist") return true;
        return f.role === "other" && /\.(txt|nfo|md|accurip|sfv|ffp|md5|m3u8?|json)$/i.test(f.path || "");
    }
    readonly property var fileRows: shownFiles.map((f) => {
        let act = "";
        if (f.role === "log") act = { text: "View", to: "/log/" + d.record, name: "file-log" };
        else if ((f.role === "cover" || f.role === "scan") && f.held) act = { act: "Open", name: "file-open", path: f.path };
        else if (textual(f)) act = { act: texts[f.path] !== undefined ? "Hide" : "View", name: "file-view", path: f.path, busy: loadingText === f.path };
        else if (!f.held) act = { text: "not fetched", tone: "muted" };
        return [f.path, App.roles[f.role] || f.role, App.size(f.size), act];
    })
    readonly property var fileDetails: {
        const m = {};
        shownFiles.forEach((f, i) => { if (texts[f.path] !== undefined) m[i] = texts[f.path]; });
        return m;
    }
    function fileAct(row, cell) {
        const f = shownFiles.find((x) => x.path === cell.path);
        if (!f) return;
        if (cell.act === "Open") { openPicture(f); return; }
        fileError = "";
        const i = shownFiles.indexOf(f);
        const setText = (t) => {
            const m = Object.assign({}, texts);
            if (t === undefined) delete m[f.path]; else m[f.path] = t;
            texts = m;
            Qt.callLater(() => filesTable.focusRow(i));
        };
        if (texts[f.path] !== undefined) { setText(undefined); return; }
        loadingText = f.path;
        const fail = (m) => { loadingText = ""; fileError = m; };
        const show = () => App.get("/api/text/" + f.blob, (t) => { loadingText = ""; setText(t.text); }, fail);
        if (f.held || fetched[f.path]) { show(); return; }
        App.post("/api/files/fetch", { record: d.record, paths: [f.path] }, (r) => {
            if (!r.files.every((x) => x.held)) { fail("Not found on the connected peers."); return; }
            fetched[f.path] = true;
            show();
        }, fail);
    }

    // ---- Pictures ----

    function openPicture(f) {
        const i = held.indexOf(f);
        if (i < 0) return;
        pics.show(held.map((x) => ({ blob: x.blob, path: x.path })), i);
    }
    function fetchPictures() {
        fetchError = "";
        fetching = true;
        App.post("/api/files/fetch", { record: d.record }, (r) => {
            fetching = false;
            if (r.files.some((x) => !x.held)) fetchError = "Not every picture was found on the connected peers.";
            App.refresh();
        }, (m) => { fetching = false; fetchError = m; });
    }

    // ---- Notes ----

    function noteTarget(t) {
        if (!rec) return "";
        if (t.entry) return t.entry === d.record ? "this record" : "record " + App.shortId(t.entry);
        if (t.version) return t.version === rec.version ? "this version" : "version " + App.shortId(t.version);
        if (t.track) {
            const x = tracks.find((y) => y.pcm_id === t.track);
            return x ? "track " + trackNo(x) : "track " + App.shortId(t.track);
        }
        if (t.toc) return "disc " + App.shortId(t.toc);
        return "";
    }
    function publish() {
        noteError = "";
        const body = { target: noteKind.value === "comment" ? d.record : "version:" + rec.version, kind: noteKind.value };
        const text = noteText.text.trim();
        if (text) body.text = text;
        publishing = true;
        App.post("/api/note", App.withAs(body), () => {
            publishing = false;
            noteText.text = "";
            App.refresh();
        }, (m) => { publishing = false; noteError = m; });
    }
    function retract(n) {
        App.confirm("Retract this note?", "Retract", () => {
            App.post("/api/retract", { entry: n.id, as: n.author.key }, () => App.refresh(), (m) => { p.noteError = m; });
        }, true);
    }

    function download() {
        App.get("/api/status", (s) => { App.status = s; dl.start(p.d.record, p.rec, s); }, () => dl.start(p.d.record, p.rec, App.status));
    }

    PictureDialog { id: pics }
    DownloadDialog { id: dl }

    Msg { text: p.error }

    // ---- Head ----

    GridLayout {
        id: head
        objectName: "release-head"
        visible: !!p.rec
        readonly property bool wide: width >= 540
        readonly property real artW: wide ? Math.round(Math.min(260, Math.max(150, width * 0.3))) : Math.min(260, width)
        Layout.fillWidth: true
        columns: wide ? 2 : 1
        columnSpacing: 20
        rowSpacing: 14

        ColumnLayout {
            Layout.alignment: Qt.AlignTop
            Layout.preferredWidth: head.artW
            Layout.maximumWidth: head.artW
            spacing: 8
            Item {
                id: art
                readonly property bool big: !!p.cover && p.cover.held
                objectName: "cover"
                Layout.preferredWidth: head.artW
                Layout.preferredHeight: head.artW
                activeFocusOnTab: big
                Accessible.role: big ? Accessible.Button : Accessible.Graphic
                Accessible.name: "Cover"
                function open() { if (big) p.openPicture(p.cover); }
                Keys.onReturnPressed: open()
                Keys.onEnterPressed: open()
                Keys.onSpacePressed: open()
                Cover {
                    id: artPic
                    objectName: "cover-picture"
                    anchors.fill: parent
                    radius: 6
                    blob: art.big ? p.cover.blob : (p.rec ? p.rec.thumb || "" : "")
                    seed: p.rec ? p.rec.version : ""
                    title: p.rec ? p.rec.shown.title : ""
                }
                MouseArea {
                    anchors.fill: parent
                    enabled: art.big
                    cursorShape: Qt.PointingHandCursor
                    onClicked: art.open()
                }
                FocusRing { target: art }
            }
            Flow {
                visible: p.scans.length > 0
                Layout.fillWidth: true
                spacing: 8
                Repeater {
                    model: p.scans
                    Item {
                        id: scan
                        required property var modelData
                        readonly property string path: modelData.path
                        objectName: "scan"
                        width: Math.floor((head.artW - 16) / 3)
                        height: width
                        activeFocusOnTab: true
                        Accessible.role: Accessible.Button
                        Accessible.name: modelData.path
                        Keys.onReturnPressed: p.openPicture(modelData)
                        Keys.onEnterPressed: p.openPicture(modelData)
                        Keys.onSpacePressed: p.openPicture(modelData)
                        Cover {
                            anchors.fill: parent
                            blob: scan.modelData.blob
                            seed: scan.modelData.blob
                            title: ""
                        }
                        MouseArea {
                            anchors.fill: parent
                            cursorShape: Qt.PointingHandCursor
                            onClicked: p.openPicture(scan.modelData)
                        }
                        FocusRing { target: scan }
                    }
                }
            }
        }

        ColumnLayout {
            Layout.alignment: Qt.AlignTop
            Layout.fillWidth: true
            spacing: 4
            Heading {
                objectName: "release-title"
                text: p.rec ? p.rec.shown.title : ""
                Layout.fillWidth: true
            }
            PText {
                objectName: "release-artist"
                text: p.rec ? p.rec.shown.artist : ""
                color: Theme.muted
                font.pixelSize: Theme.h3
                wrapMode: Text.Wrap
                Layout.fillWidth: true
                Layout.bottomMargin: 6
            }
            GridLayout {
                Layout.fillWidth: true
                columns: 2
                columnSpacing: 14
                rowSpacing: 3

                Muted { text: "Date"; visible: p.date !== "" }
                PText { text: p.date; visible: p.date !== ""; wrapMode: Text.Wrap; Layout.fillWidth: true }
                Muted { text: "Label"; visible: p.label !== "" }
                PText { text: p.label; visible: p.label !== ""; wrapMode: Text.Wrap; Layout.fillWidth: true }
                Muted { text: "Catalog"; visible: p.catalog !== "" }
                PText { text: p.catalog; visible: p.catalog !== ""; wrapMode: Text.Wrap; Layout.fillWidth: true }
                Muted { text: "Event"; visible: p.event !== "" }
                PText { text: p.event; visible: p.event !== ""; wrapMode: Text.Wrap; Layout.fillWidth: true }
                Muted { text: "Kind"; visible: p.kind !== "" }
                PText { text: p.kind; visible: p.kind !== ""; wrapMode: Text.Wrap; Layout.fillWidth: true }
                Muted { text: "Tracks" }
                PText { text: p.trackCount; wrapMode: Text.Wrap; Layout.fillWidth: true }
                Muted { text: "Signed by"; Layout.alignment: Qt.AlignTop }
                Flow {
                    Layout.fillWidth: true
                    spacing: 6
                    Author { author: p.rec ? p.rec.author : null }
                    PText { text: "·"; color: Theme.muted }
                    PText { text: p.rec ? App.day(p.rec.ts) : "" }
                }
                Term { objectName: "record-term"; word: "record"; text: "Record"; color: Theme.muted; Layout.alignment: Qt.AlignTop | Qt.AlignLeft }
                PText { objectName: "record-id"; text: p.d ? App.shortId(p.d.record) : ""; font.family: Theme.mono }
                Term { objectName: "version-term"; word: "version"; text: "Version"; color: Theme.muted; Layout.alignment: Qt.AlignTop | Qt.AlignLeft }
                PText { text: p.rec ? App.shortId(p.rec.version) : ""; font.family: Theme.mono }
                Muted { text: "Comment"; visible: !!p.rec && !!p.rec.comment; Layout.alignment: Qt.AlignTop }
                PText { text: p.rec ? p.rec.comment || "" : ""; visible: text !== ""; wrapMode: Text.Wrap; Layout.fillWidth: true }
            }
            Flow {
                Layout.fillWidth: true
                Layout.topMargin: 10
                spacing: 12
                Btn {
                    id: dlBtn
                    objectName: "download"
                    text: "Download"
                    primary: true
                    onClicked: p.download()
                }
                Link {
                    objectName: "log-link"
                    visible: p.logs.length > 0
                    text: p.logs.length > 1 ? "Logs" : "Log"
                    to: p.d ? "/log/" + p.d.record : ""
                    height: dlBtn.height
                    verticalAlignment: Text.AlignVCenter
                }
                Btn {
                    objectName: "fetch-pictures"
                    visible: p.missing.length > 0
                    text: p.missing.length === 1 && p.missing[0].role === "cover" ? "Fetch cover" : "Fetch pictures"
                    busy: p.fetching
                    onClicked: p.fetchPictures()
                }
            }
            Msg { text: p.fetchError }
        }
    }

    // ---- Suggested corrections ----

    ColumnLayout {
        visible: p.corrRows.length > 0
        Layout.fillWidth: true
        spacing: Theme.gap
        Heading { level: 2; text: "Suggested corrections" }
        Table {
            objectName: "corrections"
            rowName: "correction"
            columns: [{ title: "Field", fit: true }, { title: "In this record" }, { title: "Suggested" }]
            rows: p.corrRows
        }
        Flow {
            visible: p.corrBy.length > 0
            Layout.fillWidth: true
            spacing: 4
            Muted { text: "From"; font.pixelSize: Theme.small }
            Repeater {
                model: p.corrBy
                Row {
                    required property var modelData
                    required property int index
                    Author { author: modelData; badge: false; font.pixelSize: Theme.small }
                    Muted { text: index < p.corrBy.length - 1 ? "," : ""; font.pixelSize: Theme.small }
                }
            }
        }
    }

    // ---- Tracks ----

    ColumnLayout {
        visible: !!p.rec
        Layout.fillWidth: true
        spacing: Theme.gap
        Heading { level: 2; text: "Tracks" }
        Table {
            objectName: "tracks"
            rowName: "track"
            columns: p.trackColumns
            rows: p.trackRows
        }
    }

    // ---- Versions ----

    ColumnLayout {
        visible: !!p.d && !!p.d.versions && p.d.versions.length > 0
        Layout.fillWidth: true
        spacing: Theme.gap
        Term {
            objectName: "versions-term"
            word: "version"
            text: "Versions"
            font.pixelSize: Theme.h2
            font.weight: Font.DemiBold
            Accessible.role: Accessible.Heading
        }
        Repeater {
            model: p.d && p.d.versions ? p.d.versions : []
            Rectangle {
                id: vb
                required property var modelData
                readonly property var v: modelData
                readonly property bool current: v.records.includes(p.d.record)
                readonly property var recs: v.records.filter((id) => !!p.d.records[id])
                objectName: "version"
                Layout.fillWidth: true
                implicitHeight: vcol.implicitHeight + 20
                color: Theme.surface
                border.color: current ? Theme.accent : Theme.border
                radius: 8
                ColumnLayout {
                    id: vcol
                    x: 12
                    y: 10
                    width: vb.width - 24
                    spacing: 4
                    Flow {
                        Layout.fillWidth: true
                        spacing: 8
                        PText { text: vb.v.rank + "."; font.weight: Font.Bold }
                        PText { objectName: "version-id"; text: App.shortId(vb.v.version); font.family: Theme.mono }
                        Badge { visible: vb.v.preferred; text: "preferred"; y: 2 }
                        Badge { visible: vb.v.flagged; text: "bad rip"; kind: "blocked"; y: 2 }
                        Badge { visible: vb.v.verified; text: "verified"; y: 2 }
                    }
                    Repeater {
                        model: vb.v.reasons
                        RowLayout {
                            required property var modelData
                            Layout.fillWidth: true
                            Layout.leftMargin: 4
                            spacing: 8
                            Muted { text: "•"; font.pixelSize: Theme.small; Layout.alignment: Qt.AlignTop }
                            Muted {
                                objectName: "reason"
                                text: modelData.text || ""
                                font.pixelSize: Theme.small
                                wrapMode: Text.Wrap
                                Layout.fillWidth: true
                            }
                        }
                    }
                    Term {
                        word: "record"
                        text: vb.recs.length === 1 ? "Record" : "Records"
                        color: Theme.muted
                        font.pixelSize: Theme.small
                        Layout.topMargin: 4
                    }
                    Repeater {
                        model: vb.recs
                        RowLayout {
                            id: vr
                            required property var modelData
                            readonly property var r: p.d.records[modelData]
                            readonly property bool shown: modelData === p.d.record
                            readonly property bool other: !!p.rec && (r.shown.title !== p.rec.shown.title || r.shown.artist !== p.rec.shown.artist)
                            objectName: "version-record"
                            Layout.fillWidth: true
                            spacing: 8
                            Author { author: vr.r.author; maxWidth: vcol.width * 0.4 }
                            Muted { text: App.day(vr.r.ts); font.pixelSize: Theme.small }
                            PText {
                                visible: vr.other
                                text: vr.r.shown.title + " · " + vr.r.shown.artist
                                font.pixelSize: Theme.small
                                elide: Text.ElideRight
                                Layout.fillWidth: true
                            }
                            Item { visible: !vr.other; Layout.fillWidth: true }
                            Badge { visible: vr.shown; text: "shown" }
                            Link {
                                objectName: "show-record"
                                visible: !vr.shown
                                text: "Show"
                                to: "/release/" + vr.modelData
                            }
                        }
                    }
                }
            }
        }
    }

    // ---- Files ----

    ColumnLayout {
        visible: p.shownFiles.length > 0
        Layout.fillWidth: true
        spacing: Theme.gap
        Heading { level: 2; text: "Files" }
        Table {
            id: filesTable
            objectName: "files"
            rowName: "file"
            columns: [{ title: "Path" }, { title: "Role", fit: true }, { title: "Size", fit: true, right: true }, { title: "", fit: true }]
            rows: p.fileRows
            details: p.fileDetails
            onActed: (row, cell) => p.fileAct(row, cell)
        }
        Msg { text: p.fileError }
    }

    // ---- Notes ----

    ColumnLayout {
        visible: !!p.rec
        Layout.fillWidth: true
        spacing: Theme.gap
        Heading { level: 2; text: "Notes" }
        Muted { visible: p.notes.length === 0; text: "No notes." }
        ColumnLayout {
            visible: p.notes.length > 0
            Layout.fillWidth: true
            spacing: 0
            Repeater {
                model: p.notes
                ColumnLayout {
                    id: nt
                    required property var modelData
                    required property int index
                    readonly property var n: modelData
                    readonly property bool mine: !!App.local(n.author ? n.author.key : "")
                    objectName: "note"
                    Layout.fillWidth: true
                    spacing: 3
                    Rectangle {
                        visible: nt.index > 0
                        Layout.fillWidth: true
                        Layout.bottomMargin: 7
                        height: 1
                        color: Theme.border
                    }
                    Flow {
                        Layout.fillWidth: true
                        spacing: 8
                        PText { text: App.noteKinds[nt.n.kind] || nt.n.kind; font.weight: Font.DemiBold }
                        Muted { text: p.noteTarget(nt.n.target || {}) }
                        Author { author: nt.n.author; maxWidth: Math.max(120, nt.width * 0.5) }
                        Muted { text: App.day(nt.n.ts) }
                        Badge { visible: nt.n.applied && nt.n.kind !== "comment"; text: "applied"; y: 2 }
                        Link {
                            objectName: "retract"
                            visible: nt.mine
                            text: "Retract"
                            onClicked: p.retract(nt.n)
                        }
                    }
                    PText {
                        objectName: "note-text"
                        visible: !!nt.n.text
                        text: nt.n.text || ""
                        wrapMode: Text.Wrap
                        Layout.fillWidth: true
                    }
                    Facts {
                        visible: !!nt.n.fields
                        rows: Object.entries(nt.n.fields || {}).map(([k, v]) => [App.fields[k] || k, v])
                    }
                    Item { implicitHeight: 7; Layout.fillWidth: true }
                }
            }
        }
        Panel {
            objectName: "note-form"
            Heading { level: 3; text: "Add a note" }
            Combo {
                id: noteKind
                objectName: "note-kind"
                Layout.preferredWidth: Math.min(260, parent.width)
                choices: [["comment", "Comment"], ["preferred", "Preferred version"], ["bad_rip", "Bad rip"]]
                value: "comment"
            }
            Area {
                id: noteText
                objectName: "note-input"
                hint: "Note"
                Layout.fillWidth: true
                Layout.preferredHeight: Math.max(64, implicitHeight)
                KeyNavigation.tab: publishBtn
                KeyNavigation.backtab: noteKind
            }
            RowLayout {
                Layout.fillWidth: true
                Item { Layout.fillWidth: true }
                Btn {
                    id: publishBtn
                    objectName: "note-publish"
                    primary: true
                    text: App.signing("Publish")
                    busy: p.publishing
                    onClicked: p.publish()
                }
            }
            Msg { text: p.noteError }
        }
    }

    // ---- Also on ----

    ColumnLayout {
        visible: !!p.d && !!p.d.also_on && p.d.also_on.length > 0
        Layout.fillWidth: true
        spacing: Theme.gap
        Heading { level: 2; text: "Also on" }
        Repeater {
            model: p.d && p.d.also_on ? p.d.also_on : []
            ColumnLayout {
                id: ao
                required property var modelData
                objectName: "also-on"
                Layout.fillWidth: true
                spacing: 2
                PText {
                    text: (p.multi ? ao.modelData.disc + "." : "") + ao.modelData.n + ". " + (ao.modelData.title || "")
                    wrapMode: Text.Wrap
                    Layout.fillWidth: true
                }
                Repeater {
                    model: ao.modelData.records
                    Flow {
                        required property var modelData
                        Layout.fillWidth: true
                        Layout.leftMargin: 14
                        spacing: 6
                        Link { objectName: "also-on-release"; text: modelData.title || ""; to: "/release/" + modelData.entry; font.pixelSize: Theme.small }
                        Muted { text: "·"; font.pixelSize: Theme.small }
                        PText { text: modelData.artist || ""; font.pixelSize: Theme.small }
                        Muted { text: "·"; font.pixelSize: Theme.small }
                        Author { author: modelData.author; font.pixelSize: Theme.small }
                    }
                }
            }
        }
    }

    // ---- Another kind of entry ----

    ColumnLayout {
        visible: !!p.d && !p.d.records && !!p.d.entry
        Layout.fillWidth: true
        spacing: Theme.gap
        Heading { text: "Entry" }
        GridLayout {
            readonly property var e: p.d && p.d.entry ? p.d.entry : ({})
            Layout.fillWidth: true
            columns: 2
            columnSpacing: 14
            rowSpacing: 3
            Muted { text: "Type" }
            PText { objectName: "entry-type"; text: parent.e.type || ""; Layout.fillWidth: true; wrapMode: Text.Wrap }
            Muted { text: "Author" }
            Author { author: parent.e.author || null }
            Muted { text: "Date" }
            PText { text: App.day(parent.e.ts); Layout.fillWidth: true }
            Muted { text: "ID" }
            PText { text: parent.e.id || ""; font.family: Theme.mono; Layout.fillWidth: true; wrapMode: Text.WrapAnywhere }
        }
    }
}
