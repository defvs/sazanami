import QtQuick
import QtQuick.Layouts
import net.sazanami.app

// The import review: the record about to be signed, as read from the files. Files can be dropped, fields corrected;
// signing asks first whether to share the folder when it is not shared. On the import page, and in the first-start
// setup for each rip signed there.
ColumnLayout {
    id: p
    objectName: "review"
    property string importId: ""
    // The page that scrolls it (for `reveal`).
    property var page: null
    // In the first-start setup: "Skip" in place of "Discard" (without asking), no share question, and the answer goes
    // to the setup.
    property bool setup: false
    signal signed(string entry)
    signal discarded()
    property var v: null
    property string error: ""
    // An error from an action (edit, sign, discard).
    property string actError: ""
    property bool editing: false
    Layout.fillWidth: true
    spacing: Theme.gap * 1.5
    onImportIdChanged: { v = null; actError = ""; editing = false; load(); }
    onEditingChanged: if (!editing) Qt.callLater(() => editBtn.forceActiveFocus())

    readonly property var r: v && v.release ? v.release : ({})
    readonly property bool ready: !!v && v.state === "ready"
    readonly property var texts: v && v.texts ? v.texts : ({})
    readonly property var files: v ? (v.files || []).filter((f) => !!f.path) : []
    readonly property var findings: {
        const order = { blocking: 0, warning: 1, highlight: 2, info: 3 };
        return v ? (v.findings || []).slice().sort((a, b) => order[a.severity] - order[b.severity]) : [];
    }
    readonly property var tracks: v ? (v.tracks || []) : []
    readonly property bool multi: new Set(tracks.map((t) => t.disc)).size > 1

    function sharingText(s) {
        if (s.library) return "The library folder " + s.folder + " is not shared: others cannot download this release.";
        return s.folder + " is not in a library folder: others cannot download this release.";
    }
    function shareQuestion(s) {
        if (s.library) return "Share the library folder " + s.folder + "?";
        const n = s.others || 0;
        if (n === 0) return "Share " + s.folder + " as a new library folder?";
        if (n === 1) return "Share " + s.folder + " as a new library folder, with the 1 other file or folder in it?";
        return "Share " + s.folder + " as a new library folder, with the " + n + " other files and folders in it?";
    }

    function load() {
        error = "";
        if (!importId) return;
        const id = importId;
        App.call("/api/import/" + id, undefined, (x) => { if (id === p.importId) p.v = x; }, (m) => { p.error = m; }, true);
    }
    Timer {
        // While the files are read.
        interval: 700
        repeat: true
        running: !!p.v && p.v.state === "running"
        onTriggered: {
            const id = p.importId;
            App.call("/api/import/" + id, undefined, (x) => { if (id === p.importId) p.v = x; }, () => {}, true);
        }
    }

    // Drops or undrops files, or sets fields; `done(ok)` after.
    function edit(body, btn, done) {
        actError = "";
        if (btn) btn.busy = true;
        App.call("/api/import/" + importId + "/edit", body, (x) => {
            if (btn) btn.busy = false;
            p.v = x;
            if (done) done(true);
        }, (m) => {
            if (btn) btn.busy = false;
            p.actError = m;
            if (done) done(false);
        }, true);
    }

    function sign(btn) {
        const s = v.sharing;
        const go = (share) => {
            actError = "";
            btn.busy = true;
            const fail = (m) => { btn.busy = false; p.actError = m; };
            const signNow = () => App.call("/api/import/" + importId + "/sign", App.withAs({}), (res) => {
                btn.busy = false;
                p.signed(res.entry);
            }, fail, true);
            if (share) App.call("/api/library/add", { path: s.folder, shared: true, scan: true }, signNow, fail, true);
            else signNow();
        };
        // In the setup, the music folder's share question was asked already.
        if (!s || setup) { go(false); return; }
        App.ask(shareQuestion(s), [{ label: "Share", value: "yes", primary: true }, { label: "Don’t share", value: "no" }],
            (a) => { if (a !== null) go(a === "yes"); });
    }

    function discard(btn) {
        const go = () => {
            actError = "";
            btn.busy = true;
            App.call("/api/import/" + importId + "/discard", {}, () => { btn.busy = false; p.discarded(); },
                (m) => { btn.busy = false; p.actError = m; }, true);
        };
        if (setup) go();
        else App.confirm("Discard this import?", "Discard", go, true);
    }

    // Opens the text of a file at a line (from 1).
    function showText(path, line) {
        for (let i = 0; i < fileRows.count; i++) {
            const row = fileRows.itemAt(i);
            if (row && row.f.path === path) { row.showLine(line); return; }
        }
    }

    Heading { text: "Import review" }
    Muted {
        objectName: "import-lead"
        text: "The record you are about to sign, as read from your files."
        Layout.fillWidth: true
        wrapMode: Text.Wrap
    }
    Msg { text: p.error }
    Facts { visible: !!p.v; rows: [["Path", p.v ? p.v.path : ""]] }

    Muted { visible: !!p.v && p.v.state === "running"; text: "Reading the files…" }
    Msg { visible: !!p.v && p.v.state === "failed"; text: p.v && p.v.state === "failed" ? (p.v.error || "") : "" }
    Rectangle {
        objectName: "import-signed"
        visible: !p.setup && !!p.v && p.v.state === "signed"
        Layout.fillWidth: true
        implicitHeight: signedRow.implicitHeight + 16
        radius: Theme.radius
        color: Theme.okBg
        Row {
            id: signedRow
            x: 12
            y: 8
            spacing: 6
            PText { text: "Signed."; color: Theme.ok }
            Link { text: "Open the release"; active: !!(p.v && p.v.entry); onClicked: Nav.open("release", p.v.entry) }
        }
    }

    ColumnLayout {
        visible: p.ready
        Layout.fillWidth: true
        spacing: Theme.gap * 1.5

        Msg {
            objectName: "import-warn"
            kind: "warn"
            text: p.v && p.v.sharing ? p.sharingText(p.v.sharing) : ""
        }

        // The release, and its fields to correct.
        Panel {
            objectName: "import-release"
            RowLayout {
                Layout.fillWidth: true
                spacing: 12
                Heading {
                    objectName: "import-title"
                    level: 2
                    text: p.r.title || ""
                    Layout.fillWidth: true
                }
                Btn {
                    id: editBtn
                    objectName: "import-edit"
                    visible: !p.editing
                    small: true
                    text: "Edit"
                    Layout.alignment: Qt.AlignTop
                    onClicked: p.editing = true
                }
            }
            Muted {
                objectName: "import-artist"
                visible: !p.editing
                text: p.r.artist || ""
                Layout.fillWidth: true
                wrapMode: Text.Wrap
            }
            Facts {
                visible: !p.editing
                rows: [
                    ["Kind", [App.kinds[p.r.kind] || p.r.kind || "", p.r.digital ? p.r.digital.store : ""].filter((x) => x).join(" · ")],
                    ["Date", p.r.date], ["Label", p.r.label], ["Catalog", p.r.catalog], ["Event", p.r.event],
                    ["Folder", p.r.folder], ["Comment", p.r.comment]
                ]
            }
            Loader {
                Layout.fillWidth: true
                active: p.editing && p.ready
                visible: active
                sourceComponent: editor
            }
        }

        // Findings.
        Heading { level: 2; text: "Findings" }
        Muted { visible: p.findings.length === 0; text: "None." }
        Repeater {
            model: p.findings
            RowLayout {
                required property var modelData
                readonly property var f: modelData
                readonly property bool jumps: !!f.file && !!f.span && !!p.texts[f.file]
                objectName: "finding"
                Layout.fillWidth: true
                spacing: 8
                Badge {
                    text: f.severity
                    kind: f.severity
                    Layout.alignment: Qt.AlignTop
                    Layout.topMargin: 2
                }
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 1
                    PText { text: f.message || ""; Layout.fillWidth: true; wrapMode: Text.Wrap }
                    Link {
                        objectName: "finding-line"
                        visible: jumps
                        text: jumps ? f.file + ":" + f.span.line : ""
                        font.pixelSize: Theme.small
                        Layout.fillWidth: true
                        Layout.maximumWidth: Math.ceil(implicitWidth)
                        wrapMode: Text.WrapAnywhere
                        onClicked: p.showText(f.file, f.span.line)
                    }
                    Muted {
                        visible: !jumps && !!f.file
                        text: f.file ? f.file + (f.span ? ":" + f.span.line : "") : ""
                        font.pixelSize: Theme.small
                        Layout.fillWidth: true
                        wrapMode: Text.WrapAnywhere
                    }
                }
            }
        }

        // Files.
        Heading { level: 2; text: "Files" }
        TextMetrics { id: roleM; font.pixelSize: Theme.px; text: "Thumbnail" }
        TextMetrics { id: sizeM; font.pixelSize: Theme.px; text: "999.9 MB" }
        Row {
            // Sizes the action column (never shown).
            visible: false
            Btn { id: viewM; small: true; text: "View" }
            Btn { id: undoM; small: true; text: "Undo" }
            Btn { id: dropM; small: true; text: "Drop" }
        }
        ColumnLayout {
            id: fileTable
            readonly property real roleW: roleM.width + 4
            readonly property real sizeW: sizeM.width + 4
            readonly property real actW: viewM.implicitWidth + 6 + Math.max(undoM.implicitWidth, dropM.implicitWidth)
            Layout.fillWidth: true
            spacing: 6
            RowLayout {
                Layout.fillWidth: true
                spacing: 12
                Muted { text: "Path"; Layout.fillWidth: true }
                Muted { text: "Role"; Layout.preferredWidth: fileTable.roleW }
                Muted { text: "Size"; Layout.preferredWidth: fileTable.sizeW; horizontalAlignment: Text.AlignRight }
                Item { Layout.preferredWidth: fileTable.actW }
            }
            Rectangle { Layout.fillWidth: true; implicitHeight: 1; color: Theme.border }
            Repeater {
                id: fileRows
                // A count, so that a new answer (after a drop) keeps the rows and their open texts.
                model: p.files.length
                ColumnLayout {
                    id: fr
                    required property int index
                    readonly property var f: p.files[index] || ({})
                    readonly property var lines: p.texts[f.path] || null
                    property bool open: false
                    property int pending: 0
                    objectName: "import-file"
                    Layout.fillWidth: true
                    spacing: 6
                    function showLine(n) {
                        open = true;
                        pending = n;
                        jump.restart();
                    }
                    Timer {
                        // Once the text is laid out.
                        id: jump
                        interval: 30
                        onTriggered: { tv.showLine(fr.pending); if (p.page) p.page.reveal(tv); }
                    }
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 12
                        PText {
                            objectName: "file-path"
                            text: fr.f.path || ""
                            color: fr.f.dropped ? Theme.muted : Theme.text
                            font.strikeout: !!fr.f.dropped
                            Layout.fillWidth: true
                            wrapMode: Text.WrapAnywhere
                        }
                        PText {
                            text: App.roles[fr.f.role] || fr.f.role || ""
                            Layout.preferredWidth: fileTable.roleW
                            elide: Text.ElideRight
                        }
                        PText {
                            text: App.size(fr.f.size)
                            Layout.preferredWidth: fileTable.sizeW
                            horizontalAlignment: Text.AlignRight
                        }
                        Item {
                            Layout.preferredWidth: fileTable.actW
                            // Every row as high as one with buttons.
                            implicitHeight: viewM.implicitHeight
                            Row {
                                id: acts
                                anchors.right: parent.right
                                spacing: 6
                                Btn {
                                    objectName: "file-view"
                                    visible: !!fr.lines
                                    small: true
                                    text: "View"
                                    onClicked: fr.open = !fr.open
                                }
                                Btn {
                                    id: drop
                                    objectName: "file-drop"
                                    visible: fr.f.role !== "audio"
                                    small: true
                                    text: fr.f.dropped ? "Undo" : "Drop"
                                    onClicked: p.edit(fr.f.dropped ? { undrop: [fr.f.path] } : { drop: [fr.f.path] }, drop)
                                }
                            }
                        }
                    }
                    TextView {
                        id: tv
                        objectName: "file-text"
                        visible: fr.open
                        text: fr.lines ? fr.lines.join("\n") : ""
                        // Not from the text: a width that follows the content would loop through availableWidth.
                        implicitWidth: 0
                        Layout.fillWidth: true
                        Layout.preferredHeight: Math.min(implicitHeight + 16, 360)
                    }
                }
            }
        }

        // Tracks.
        Heading { level: 2; text: "Tracks" }
        Muted { visible: p.tracks.length === 0; text: "None." }
        TextMetrics { id: numM; font.pixelSize: Theme.px; text: "00.00" }
        TextMetrics { id: lenM; font.pixelSize: Theme.px; text: "00:00" }
        TextMetrics { id: crcM; font.family: Theme.mono; font.pixelSize: Theme.small; text: "DDDDDDDD" }
        ColumnLayout {
            id: trackTable
            visible: p.tracks.length > 0
            readonly property real numW: numM.width + 4
            readonly property real lenW: Math.max(lenM.width, lenHead.implicitWidth) + 4
            readonly property real crcW: Math.max(crcM.width, crcHead.implicitWidth) + 4
            Layout.fillWidth: true
            spacing: 6
            RowLayout {
                Layout.fillWidth: true
                spacing: 12
                Muted { text: "#"; Layout.preferredWidth: trackTable.numW; horizontalAlignment: Text.AlignRight }
                Muted { text: "File"; Layout.fillWidth: true }
                Muted { id: lenHead; text: "Length"; Layout.preferredWidth: trackTable.lenW; horizontalAlignment: Text.AlignRight }
                Muted { id: crcHead; text: "CRC32"; Layout.preferredWidth: trackTable.crcW }
            }
            Rectangle { Layout.fillWidth: true; implicitHeight: 1; color: Theme.border }
            Repeater {
                model: p.tracks
                RowLayout {
                    required property var modelData
                    readonly property var t: modelData
                    objectName: "import-track"
                    Layout.fillWidth: true
                    spacing: 12
                    PText {
                        text: (p.multi ? t.disc + "." : "") + t.n
                        Layout.preferredWidth: trackTable.numW
                        horizontalAlignment: Text.AlignRight
                    }
                    PText { text: t.file || ""; Layout.fillWidth: true; wrapMode: Text.WrapAnywhere }
                    PText {
                        text: App.length(t.frames, t.rate)
                        Layout.preferredWidth: trackTable.lenW
                        horizontalAlignment: Text.AlignRight
                    }
                    PText {
                        text: t.crc32 || ""
                        font.family: Theme.mono
                        font.pixelSize: Theme.small
                        Layout.preferredWidth: trackTable.crcW
                    }
                }
            }
        }

        Msg { objectName: "import-error"; text: p.editing ? "" : p.actError }
        Panel {
            RowLayout {
                Layout.fillWidth: true
                spacing: 8
                Item { Layout.fillWidth: true }
                Btn {
                    id: discardBtn
                    objectName: p.setup ? "import-skip" : "import-discard"
                    text: p.setup ? "Skip" : "Discard"
                    // Not while signing: the record would be signed all the same.
                    enabled: !busy && !signBtn.busy
                    onClicked: p.discard(discardBtn)
                }
                Btn {
                    id: signBtn
                    objectName: "import-sign"
                    text: App.signing("Sign")
                    primary: true
                    enabled: !busy && !!p.v && !p.v.blocked
                    onClicked: p.sign(signBtn)
                }
            }
        }
    }

    // The release's fields, to correct before signing.
    Component {
        id: editor
        ColumnLayout {
            id: ed
            spacing: Theme.gap
            readonly property var r: p.r
            readonly property var keys: [["title", "Title"], ["artist", "Artist"], ["date", "Date"], ["label", "Label"],
                ["catalog", "Catalog"], ["event", "Event"], ["folder", "Folder"]].concat(r.digital ? [["store", "Store"]] : [])
            function current(k) {
                if (k === "store") return r.digital ? (r.digital.store || "") : "";
                return r[k] || "";
            }
            function save() {
                const set = {};
                for (let i = 0; i < fieldRows.count; i++) {
                    const f = fieldRows.itemAt(i);
                    if (f.text !== current(f.key)) set[f.key] = f.text;
                }
                if (comment.text !== current("comment")) set.comment = comment.text;
                if (!Object.keys(set).length) { p.editing = false; return; }
                p.edit({ set: set }, saveBtn, (ok) => { if (ok) p.editing = false; });
            }
            Keys.onEscapePressed: p.editing = false
            Component.onCompleted: Qt.callLater(() => { if (fieldRows.count) fieldRows.itemAt(0).forceActiveFocus(); })
            GridLayout {
                Layout.fillWidth: true
                columns: 2
                columnSpacing: 14
                rowSpacing: 6
                Repeater {
                    id: labels
                    model: ed.keys
                    Muted {
                        required property var modelData
                        required property int index
                        text: modelData[1]
                        Layout.row: index
                        Layout.column: 0
                    }
                }
                Repeater {
                    id: fieldRows
                    model: ed.keys
                    Field {
                        required property var modelData
                        required property int index
                        readonly property string key: modelData[0]
                        objectName: "field-" + key
                        Accessible.name: modelData[1]
                        text: ed.current(key)
                        Layout.row: index
                        Layout.column: 1
                        Layout.fillWidth: true
                        onAccepted: ed.save()
                    }
                }
                Muted {
                    text: "Comment"
                    Layout.row: ed.keys.length
                    Layout.column: 0
                    Layout.alignment: Qt.AlignTop
                    Layout.topMargin: 6
                }
                Area {
                    id: comment
                    objectName: "field-comment"
                    Accessible.name: "Comment"
                    text: ed.current("comment")
                    Layout.row: ed.keys.length
                    Layout.column: 1
                    Layout.fillWidth: true
                    Layout.preferredHeight: Math.max(implicitHeight, 64)
                }
            }
            Msg { text: p.actError }
            RowLayout {
                Layout.fillWidth: true
                spacing: 8
                Item { Layout.fillWidth: true }
                Btn {
                    objectName: "import-cancel"
                    text: "Cancel"
                    onClicked: p.editing = false
                }
                Btn {
                    id: saveBtn
                    objectName: "import-save"
                    text: "Save"
                    primary: true
                    onClicked: ed.save()
                }
            }
        }
    }
}
