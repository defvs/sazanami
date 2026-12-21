pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import QtQuick.Dialogs
import net.sazanami.app

// The download of a release (or of some tracks, from one release or several): where to, how files are named, which
// extras and tracks, the cover, the suggested corrections, or the release as one ZIP. One job per release.
Win {
    id: w
    objectName: "download-window"
    width: 780
    height: 720
    minimumWidth: 560
    minimumHeight: 460
    title: heading.text

    // The release (its id), "" for tracks of several releases.
    property string rid: ""
    // The tracks asked for: pcm ids of the release (empty: all), or track rows of several releases.
    property var asked: []
    readonly property bool multi: rid === ""
    // `GET /api/release/{id}` of each release here, by id.
    property var rels: ({})
    readonly property var r: multi ? null : rels[rid] || null
    // A release whose record is a group's: the node saves it into the group's folder (shared with that group only).
    readonly property var grp: r ? w.groupOf(r) : null
    // The node's download folder (its setting).
    property string baseDir: ""
    // The track rows listed.
    property var all: []
    property bool loading: false
    property string error: ""
    property bool busy: false
    property var kinds: []
    property string example: ""
    property string exampleError: ""
    property alias zip: zipBox.checked
    // A ZIP keeps the original layout: the template is put aside while it is ticked.
    property string keptTemplate: ""
    onZipChanged: {
        if (zip) {
            keptTemplate = template.text;
            template.text = "";
        } else if (keptTemplate !== "") {
            template.text = keptTemplate;
            keptTemplate = "";
        }
        name.restart();
    }
    property alias tracks: tracks
    property alias template: template
    property alias to: to
    property alias extras: extras
    property alias embed: embed
    property alias corrections: corr

    readonly property var picked: { void tracks.checked; return all.filter((t) => tracks.checked[t.pcm_id]); }
    readonly property var releaseIds: {
        const s = [];
        for (const t of picked) { const id = t.release ? t.release.id : rid; if (id && !s.includes(id)) s.push(id); }
        return s;
    }
    // A ZIP is the whole release, its other files with it.
    readonly property real bytes: zip && r ? r.size || 0 : picked.reduce((a, t) => a + (t.size || 0), 0)
    readonly property var kindsHere: {
        const s = [];
        const list = multi ? releaseIds.map((x) => rels[x]).filter((x) => !!x) : (r ? [r] : []);
        for (const rel of list) for (const f of rel.files || []) if (f.role !== "audio" && !s.includes(f.role)) s.push(f.role);
        return ["log", "cue", "playlist", "cover", "scan", "booklet", "other"].filter((k) => s.includes(k));
    }
    readonly property var fixes: !multi && r ? r.corrections || [] : []
    // The fields of metadata notes (Vorbis comment names), as the corrections table names them.
    readonly property var fieldNames: ({ TITLE: "title", ARTIST: "artist", ALBUM: "album", ALBUMARTIST: "album artist",
        DATE: "date", LABEL: "label", CATALOGNUMBER: "catalog number", GENRE: "genre", EVENT: "event" })

    function openFor(id, trackIds) {
        rid = id || "";
        asked = trackIds || [];
        rels = {};
        all = [];
        error = "";
        busy = false;
        example = "";
        exampleError = "";
        zipBox.checked = false;
        tracks.checked = {};
        tracks.current = -1;
        loading = true;
        App.fetch("/api/settings", (v) => w.defaults(v.settings || {}), (m) => w.error = m);
        if (!multi) {
            App.fetch("/api/release/" + encodeURIComponent(rid), (v) => {
                const m = {};
                m[w.rid] = v;
                w.rels = m;
                w.place();
                const list = [];
                for (const d of v.discs || []) for (const t of d.tracks || []) list.push(t);
                w.list(list, w.asked);
            }, (m) => { w.loading = false; w.error = m; });
        } else {
            list(asked, []);
            const ids = [];
            for (const t of asked) if (t.release && !ids.includes(t.release.id)) ids.push(t.release.id);
            for (const x of ids) App.fetch("/api/release/" + encodeURIComponent(x), (v) => {
                const m = Object.assign({}, w.rels);
                m[x] = v;
                w.rels = m;
            }, () => {});
        }
        show();
        raise();
        requestActivate();
        okButton.forceActiveFocus();
    }
    function list(rows, want) {
        all = rows;
        const m = {};
        for (const t of rows) if (!want.length || want.includes(t.pcm_id)) m[t.pcm_id] = true;
        tracks.checked = m;
        loading = false;
        name.restart();
    }
    function defaults(s) {
        baseDir = s.download_dir || "";
        place();
        template.text = s.download_name || "";
        const e = String(s.download_extras || "auto");
        if (["auto", "all", "none"].includes(e)) { extras.value = e; kinds = []; }
        else { extras.value = "some"; kinds = e.split(",").map((k) => k.trim()).filter((k) => k !== ""); }
        embed.checked = !!s.download_embed_cover;
        corr.checked = !!s.download_apply_corrections;
        name.restart();
    }
    // The group of a release's record (`group`: {id, name} or an id), as a summary of App.groups, or null.
    function groupOf(rel) {
        const x = rel ? rel.group : null;
        if (!x) return null;
        const id = typeof x === "object" ? x.id : x;
        return App.group(id) || { id: id, name: typeof x === "object" ? x.name || "" : "", folder: "" };
    }
    // Save to: the group's folder for a group's release (the node puts it there), else the download folder.
    function place() {
        to.text = grp ? grp.folder || "" : baseDir;
    }
    function trackNo(t) {
        const rel = rels[t.release ? t.release.id : rid] || r;
        const discs = rel && rel.discs ? rel.discs.length : 1;
        return discs > 1 ? t.disc + "-" + Fmt.p2(t.n) : String(t.n);
    }
    // What `get` takes for one release's tracks: none for all of them.
    function chosen(id) {
        const mine = picked.filter((t) => (t.release ? t.release.id : rid) === id).map((t) => t.pcm_id);
        const rel = rels[id];
        const total = !multi ? all.length : rel ? (rel.tracks || 0) : -1;
        return mine.length === total ? [] : mine;
    }
    function extrasValue() { return extras.value === "some" ? kinds.join(",") || "none" : extras.value; }
    function target(id) {
        const rel = rels[id];
        return rel ? { target: rel.version || id, record: rel.record || undefined } : { target: id };
    }
    function askName() {
        const id = releaseIds[0] || (multi ? "" : rid);
        if (!id || all.length === 0) { example = ""; exampleError = ""; return; }
        const b = Object.assign(target(id), { template: zip ? "" : template.text.trim(), tracks: zip ? [] : chosen(id), zip: zip });
        App.send("/api/name", b, (v) => {
            w.example = v.example || "";
            w.exampleError = template.reason(v.error);
        }, (m) => { w.example = ""; w.exampleError = template.reason(m); });
    }
    function start() {
        if (busy || picked.length === 0 || (to.text.trim() === "" && !grp)) return;
        error = "";
        busy = true;
        const ids = releaseIds.slice();
        let left = ids.length;
        let failed = "";
        const started = [];
        const one = () => {
            if (--left > 0) return;
            w.busy = false;
            if (failed) {
                // The releases that started are unticked: Download again starts the others only.
                const m = Object.assign({}, tracks.checked);
                for (const t of all) if (started.includes(t.release ? t.release.id : rid)) delete m[t.pcm_id];
                tracks.checked = m;
                w.error = failed;
                return;
            }
            Nav.changed();
            w.close();
        };
        for (const id of ids) {
            const b = Object.assign(target(id), { zip: zip, apply_corrections: corr.visible && corr.checked });
            // A group's download goes to the group's folder: the node takes no `to` for it.
            if (!groupOf(rels[id])) b.to = to.text.trim();
            if (!zip) {
                b.tracks = chosen(id);
                b.name = template.text.trim();
                b.extras = extrasValue();
                b.embed_cover = embed.checked;
            }
            App.send("/api/get", b, () => { started.push(id); one(); }, (m) => {
                const rel = w.rels[id];
                failed = (failed ? failed + "\n" : "") + (ids.length > 1 && rel ? rel.title + ": " : "") + m;
                one();
            });
        }
    }

    Timer { id: name; interval: 250; onTriggered: w.askName() }
    Connections {
        target: tracks
        function onCheckedChanged() { name.restart(); }
    }

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: 12
        spacing: 8

        RowLayout {
            Layout.fillWidth: true
            spacing: 10
            CoverImg {
                visible: !w.multi
                Layout.preferredWidth: 48
                Layout.preferredHeight: 48
                release: w.r
                markSize: 12
            }
            ColumnLayout {
                Layout.fillWidth: true
                spacing: 1
                T {
                    id: heading
                    objectName: "download-heading"
                    Layout.fillWidth: true
                    text: w.multi ? "Download " + Fmt.plural(w.all.length, "track", "tracks") : w.r ? "Download " + w.r.title : "Download"
                    font.pixelSize: Theme.big
                    font.bold: true
                    elide: Text.ElideRight
                }
                T {
                    Layout.fillWidth: true
                    muted: true
                    elide: Text.ElideRight
                    text: w.multi ? w.releaseIds.map((x) => { const rel = w.rels[x]; if (rel) return rel.title; const t = w.all.find((y) => y.release && y.release.id === x); return t ? t.release.title : ""; }).join(" · ")
                        : w.r ? [w.r.artist, Fmt.kind(w.r.kind), w.r.format ? "FLAC " + w.r.format : "", Fmt.size(w.r.size)].filter((x) => !!x).join(" · ") : ""
                }
            }
        }

        GridLayout {
            Layout.fillWidth: true
            columns: 2
            columnSpacing: 10
            rowSpacing: 6

            T { text: "Save to" }
            RowLayout {
                Layout.fillWidth: true
                spacing: 6
                Field {
                    id: to
                    objectName: "download-to"
                    Layout.fillWidth: true
                    hint: "Folder"
                    // A group's release goes to the group's folder: shown, not chosen here.
                    enabled: !w.grp
                }
                PButton { objectName: "download-choose"; text: "Choose…"; enabled: !w.grp; onClicked: folderDialog.open() }
            }
            Item { visible: groupNote.visible; implicitWidth: 1; implicitHeight: 1 }
            Row {
                id: groupNote
                objectName: "download-group"
                visible: !!w.grp
                spacing: 5
                Icon { anchors.verticalCenter: parent.verticalCenter; name: "group"; size: 14; color: Theme.muted }
                T { anchors.verticalCenter: parent.verticalCenter; muted: true; text: w.grp ? "Shared with " + w.grp.name + " only" : "" }
            }

            T { text: "Name template"; color: w.zip ? Theme.disabledText : Theme.windowText; Layout.alignment: Qt.AlignTop; Layout.topMargin: 6 }
            TemplateField {
                id: template
                maxWidth: Number.POSITIVE_INFINITY
                enabled: !w.zip
                onTextChanged: name.restart()
            }

            T { text: "Example" }
            T {
                objectName: "download-example"
                Layout.fillWidth: true
                text: w.exampleError !== "" ? w.exampleError : w.example
                color: w.exampleError !== "" ? Theme.bad : Theme.muted
                elide: Text.ElideMiddle
                font.family: w.exampleError !== "" ? Theme.font.family : Theme.mono
            }

            T { text: "Extras"; color: w.zip ? Theme.disabledText : Theme.windowText }
            Flow {
                Layout.fillWidth: true
                spacing: 10
                enabled: !w.zip
                Combo {
                    id: extras
                    objectName: "download-extras"
                    width: 120
                    choices: [["auto", "Auto"], ["all", "All"], ["none", "None"], ["some", "Some"]]
                    value: "auto"
                }
                Repeater {
                    model: extras.value === "some" ? w.kindsHere : []
                    Check {
                        required property string modelData
                        objectName: "download-kind-" + modelData
                        text: Fmt.role(modelData)
                        checked: w.kinds.includes(modelData)
                        onToggled: w.kinds = checked ? w.kinds.concat([modelData]) : w.kinds.filter((k) => k !== modelData)
                    }
                }
            }
        }

        Check {
            id: embed
            objectName: "download-embed"
            text: "Embed cover"
            enabled: !w.zip
        }
        Check {
            id: corr
            objectName: "download-corrections"
            visible: w.fixes.length > 0
            text: "Apply suggested corrections"
        }
        DataTable {
            id: corrTable
            objectName: "download-corrections-table"
            visible: corr.visible
            enabled: corr.checked
            opacity: corr.checked ? 1 : 0.55
            Layout.fillWidth: true
            Layout.leftMargin: 24
            fitRows: true
            maxRows: 6
            model: w.fixes
            keyField: ""
            columns: [
                { key: "field", title: "Field", w: 150 },
                { key: "current", title: "Current", w: 200, stretch: true, min: 120 },
                { key: "suggested", title: "Suggested", w: 220 },
                { key: "by", title: "By", kind: "link", w: 130 }
            ]
            cell: function (x, key) {
                if (!x) return "";
                if (key === "field") {
                    const f = w.fieldNames[x.field] || x.field;
                    return x.track ? "Track " + x.track.disc + "." + x.track.n + " " + f : f.charAt(0).toUpperCase() + f.slice(1);
                }
                if (key === "by") return x.by ? { text: Fmt.userName(x.by), target: x.by.key } : "";
                const v = x[key];
                return v === null || v === undefined ? "" : String(v);
            }
            onLinkClicked: (row, key, target) => { w.close(); Nav.open("user", target); }
        }
        Check {
            id: zipBox
            objectName: "download-zip"
            visible: !w.multi
            text: "One ZIP, as published"
            onToggled: if (checked) tracks.checkAll(true)
        }

        DataTable {
            id: tracks
            objectName: "download-tracks"
            Layout.fillWidth: true
            Layout.fillHeight: true
            Layout.minimumHeight: 120
            checkable: true
            enabled: !w.zip
            model: w.all
            keyField: "pcm_id"
            empty: w.loading ? "" : w.error
            columns: (w.multi ? [] : [{ key: "n", title: "#", kind: "num", align: "right", w: 44, sortable: true }]).concat([
                { key: "title", title: "Title", w: 240, stretch: true, min: 140, sortable: true },
                { key: "artist", title: "Artist", w: 170, sortable: true }])
                .concat(w.multi ? [{ key: "release.title", title: "Release", w: 180, sortable: true }] : []).concat([
                { key: "seconds", title: "Length", kind: "num", align: "right", w: 64, sortable: true },
                { key: "size", title: "Size", kind: "num", align: "right", w: 80, sortable: true }])
            cell: function (t, key) {
                if (!t) return "";
                if (key === "n") return w.trackNo(t);
                if (key === "title") return t.title || "";
                if (key === "artist") return t.artist || "";
                if (key === "release.title") return t.release ? t.release.title || "" : "";
                if (key === "seconds") return Fmt.length(t.seconds);
                if (key === "size") return Fmt.size(t.size || 0);
                return "";
            }
            sortValue: function (t, key) {
                return key === "n" ? (t.disc || 1) * 10000 + (t.n || 0) : key === "seconds" ? t.seconds || 0 : key === "size" ? t.size || 0 : undefined;
            }
            onActivated: (t) => setChecked(t.pcm_id, !checked[t.pcm_id])
        }

        PText {
            objectName: "download-error"
            Layout.fillWidth: true
            visible: w.error !== "" && w.all.length > 0
            text: w.error
            color: Theme.bad
            wrapMode: Text.Wrap
        }

        RowLayout {
            Layout.fillWidth: true
            spacing: 6
            T {
                objectName: "download-count"
                Layout.fillWidth: true
                muted: true
                text: Fmt.plural(w.picked.length, "track", "tracks") + " · " + Fmt.size(w.bytes)
            }
            PButton { objectName: "download-cancel"; text: "Cancel"; onClicked: w.close() }
            PButton {
                id: okButton
                objectName: "download-ok"
                text: "Download"
                iconName: "download"
                highlighted: true
                enabled: w.picked.length > 0 && (to.text.trim() !== "" || !!w.grp) && !w.busy && !w.loading
                onClicked: w.start()
            }
        }
    }
    FolderDialog {
        id: folderDialog
        title: "Save to"
        onAccepted: {
            const p = Backend.localPath(String(selectedFolder));
            if (p) to.text = p;
        }
    }
}
