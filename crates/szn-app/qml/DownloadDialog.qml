import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import QtQuick.Dialogs

// Downloading a release: where to, the name template, which extras and tracks, the cover embedded, corrections, or
// one ZIP as published. `start(record, rec, status)` opens it with the node's defaults.
Dlg {
    id: d
    property string record: ""
    property var rec: null
    property bool zipped: false
    property string extras: "auto"
    property var kinds: []
    property var kindsOn: ({})
    property var tracks: []
    property var tracksOn: ({})
    property bool busy: false
    readonly property var files: rec ? (rec.files || []).filter((f) => f.path) : []
    readonly property bool multi: !!rec && (rec.discs || []).length > 1
    readonly property bool hasCover: files.some((f) => f.role === "cover")
    readonly property bool hasCorr: {
        const c = rec && rec.corrections ? rec.corrections : { album: {}, tracks: {} };
        return Object.keys(c.album || {}).length + Object.keys(c.tracks || {}).length > 0;
    }
    readonly property int chosen: tracks.filter((x) => tracksOn[x.value]).length
    readonly property real listRoom: Math.max(84, (parent ? parent.height : 600) - 480)
    objectName: "dl-dialog"
    heading: rec ? "Download " + rec.shown.title : ""
    width: parent ? Math.min(600, parent.width - 40) : 600

    function start(id, r, st) {
        record = id;
        rec = r;
        error = "";
        busy = false;
        zipped = false;
        st = st || {};
        to.text = st.download_dir || "";
        name.text = st.download_name || "";
        const pre = String(st.download_extras || "auto").trim();
        extras = ["auto", "all", "none"].includes(pre) ? pre : "choose";
        extrasBox.value = extras;
        const picked = pre.split(",").map((s) => s.trim());
        kinds = ["log", "cue", "playlist", "cover", "scan", "booklet", "other"].filter((k) => files.some((f) => f.role === k));
        const on = {};
        for (const k of kinds) on[k] = extras === "choose" ? picked.includes(k) : true;
        kindsOn = on;
        const list = [];
        for (const disc of r.discs || []) {
            for (const t of disc.tracks) list.push({ value: disc.n + "." + t.n, label: (multi ? disc.n + "." : "") + t.n + ". " + (t.title || "") });
        }
        tracks = list;
        const all = {};
        for (const x of list) all[x.value] = true;
        tracksOn = all;
        embed.checked = !!st.download_embed_cover;
        corr.checked = false;
        open();
    }
    function setKind(k, on) { const m = Object.assign({}, kindsOn); m[k] = on; kindsOn = m; }
    function setTrack(v, on) { const m = Object.assign({}, tracksOn); m[v] = on; tracksOn = m; }
    function setAll(on) { const m = {}; for (const x of tracks) m[x.value] = on; tracksOn = m; }

    function run() {
        error = "";
        const req = { target: record, record: record };
        if (to.text.trim()) req.to = to.text.trim();
        if (zipped) {
            req.zip = true;
        } else {
            req.name = name.text;
            req.extras = extras === "choose" ? (kinds.filter((k) => kindsOn[k]).join(",") || "none") : extras;
            if (hasCover) req.embed_cover = embed.checked;
            if (hasCorr && corr.checked) req.apply_corrections = true;
            const picked = tracks.filter((x) => tracksOn[x.value]).map((x) => x.value);
            if (!picked.length) { error = "No track chosen."; return; }
            if (picked.length < tracks.length) req.tracks = picked;
        }
        busy = true;
        App.post("/api/get", req, () => { busy = false; d.close(); App.go("/downloads"); }, (m) => { busy = false; error = m; });
    }

    GridLayout {
        Layout.fillWidth: true
        columns: 2
        columnSpacing: 12
        rowSpacing: 8
        Muted { text: "Save to" }
        RowLayout {
            Layout.fillWidth: true
            spacing: 8
            Field {
                id: to
                objectName: "dl-to"
                Layout.fillWidth: true
                onAccepted: d.run()
            }
            Btn {
                // The folder is on the node's machine: picking one here only makes sense for the local node.
                visible: !App.remote
                text: "Browse…"
                onClicked: pick.open()
            }
        }
        Muted { text: "Name template" }
        Field {
            id: name
            objectName: "dl-name"
            Layout.fillWidth: true
            hint: "Original layout"
            enabled: !d.zipped
            onAccepted: d.run()
        }
        Muted { text: "Extras" }
        Combo {
            id: extrasBox
            objectName: "dl-extras"
            Layout.fillWidth: true
            choices: [["auto", "Auto"], ["all", "All"], ["none", "None"], ["choose", "Choose"]]
            value: d.extras
            enabled: !d.zipped
            onPicked: (v) => { d.extras = v; }
        }
        Item { visible: d.extras === "choose"; implicitWidth: 1 }
        Flow {
            visible: d.extras === "choose"
            Layout.fillWidth: true
            spacing: 4
            Repeater {
                model: d.kinds
                Check {
                    required property var modelData
                    readonly property string kind: modelData
                    objectName: "dl-kind"
                    text: (App.roles[modelData] || modelData) + (modelData === "scan" ? "s" : "")
                    checked: !!d.kindsOn[modelData]
                    enabled: !d.zipped
                    rightPadding: 10
                    onToggled: d.setKind(modelData, checked)
                }
            }
        }
    }

    ColumnLayout {
        visible: d.tracks.length > 1
        Layout.fillWidth: true
        spacing: 2
        Check {
            objectName: "dl-all-tracks"
            text: "All tracks"
            checked: d.chosen === d.tracks.length
            enabled: !d.zipped
            onToggled: d.setAll(checked)
        }
        ScrollView {
            id: list
            Layout.fillWidth: true
            Layout.preferredHeight: Math.min(trackCol.implicitHeight + 10, d.listRoom)
            clip: true
            contentWidth: availableWidth
            background: Rectangle { color: "transparent"; border.color: Theme.border; radius: Theme.radius }
            Column {
                id: trackCol
                x: 8
                y: 5
                width: list.availableWidth - 16
                Repeater {
                    model: d.tracks
                    Check {
                        required property var modelData
                        readonly property string value: modelData.value
                        objectName: "dl-track"
                        width: trackCol.width
                        text: modelData.label
                        checked: !!d.tracksOn[modelData.value]
                        enabled: !d.zipped
                        onToggled: d.setTrack(modelData.value, checked)
                    }
                }
            }
        }
    }
    Check {
        id: embed
        objectName: "dl-embed"
        visible: d.hasCover
        text: "Embed cover"
        enabled: !d.zipped
    }
    Check {
        id: corr
        objectName: "dl-corr"
        visible: d.hasCorr
        text: "Apply suggested corrections"
        enabled: !d.zipped
    }
    Check {
        objectName: "dl-zip"
        text: "One ZIP, as published"
        checked: d.zipped
        onToggled: d.zipped = checked
    }

    buttons: [
        Btn { objectName: "dl-start"; text: "Download"; primary: true; busy: d.busy; onClicked: d.run() },
        Btn { objectName: "dl-cancel"; text: "Cancel"; onClicked: d.close() }
    ]

    onOpened: to.forceActiveFocus()

    FolderDialog {
        id: pick
        onAccepted: to.text = decodeURIComponent(String(selectedFolder).replace(/^file:\/\//, ""))
    }
}
