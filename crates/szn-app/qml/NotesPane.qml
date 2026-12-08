import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import net.sazanami.app

// Notes on a release (comments, metadata, bad rip, preferred) and the corrections suggested to it; add one, retract
// one of yours. Notes go on the release's record; on a private group's record, they are signed for that group (as the
// node's identity in it), so that only its members see them.
ColumnLayout {
    id: n
    objectName: "notes"
    property var release: null
    readonly property var notes: release ? release.notes || [] : []
    readonly property var corrections: release ? release.corrections || [] : []
    // The private group of the release's record ({id, name}), or null.
    readonly property var group: release && release.group ? release.group : null
    readonly property var kinds: ({ comment: "Comment", metadata: "Metadata", bad_rip: "Bad rip", preferred: "Preferred",
        same_release: "Same release" })
    // The fields a metadata note sets (Vorbis comment names).
    readonly property var fieldNames: [["TITLE", "Title"], ["ARTIST", "Artist"], ["DATE", "Date"], ["LABEL", "Label"],
        ["CATALOGNUMBER", "Catalog number"], ["ALBUM", "Album"], ["GENRE", "Genre"]]
    property bool busy: false
    property string error: ""
    // A note was added or retracted: the page loads again.
    signal edited()
    spacing: 8

    function focusNote() { noteField.forceActiveFocus(); }
    function who(u) { return typeof u === "object" && u ? u : { key: String(u || "") }; }
    function noteText(x) {
        const label = (k) => (n.fieldNames.find((p) => p[0] === k) || [k, k])[1];
        const f = x.fields ? Object.keys(x.fields).map((k) => label(k) + ": " + x.fields[k]) : [];
        return f.concat(x.text ? [x.text] : []).join(" · ");
    }

    DataTable {
        id: table
        objectName: "notes-table"
        Layout.fillWidth: true
        visible: n.notes.length > 0
        fitRows: true
        keyField: "id"
        model: n.notes
        columns: [{ key: "kind", title: "Kind", w: 100 }, { key: "by", title: "By", kind: "link", w: 160 },
            { key: "date", title: "Date", w: 96 }, { key: "text", title: "Note", w: 300, stretch: true, min: 160 }]
        cell: function (x, key) {
            if (!x) return "";
            if (key === "kind") return n.kinds[x.kind] || x.kind;
            if (key === "by") return { text: Fmt.userName(x.author), target: x.author ? x.author.key : "" };
            if (key === "date") return Fmt.day(x.ts);
            if (key === "text") return n.noteText(x);
            return "";
        }
        sortValue: function (x, key) { return key === "date" ? Number(x.ts) || 0 : undefined; }
        onLinkClicked: (x, key, target) => { if (target) Nav.open("user", target); }
    }
    T {
        objectName: "no-notes"
        visible: n.notes.length === 0
        text: "No notes."
        muted: true
    }

    Group {
        objectName: "corrections"
        Layout.fillWidth: true
        visible: n.corrections.length > 0
        title: "Suggested corrections"
        DataTable {
            anchors.left: parent.left
            anchors.right: parent.right
            fitRows: true
            keyField: ""
            model: n.corrections
            columns: [{ key: "field", title: "Field", w: 130 }, { key: "current", title: "Current", w: 200, stretch: true, min: 120 },
                { key: "suggested", title: "Suggested", w: 220 }, { key: "by", title: "By", kind: "link", w: 140 }]
            cell: function (x, key) {
                if (!x) return "";
                if (key === "field") return x.track ? x.field + " (" + x.track + ")" : x.field;
                if (key === "by") { const u = n.who(x.by); return { text: Fmt.userName(u), target: u.key }; }
                return x[key] === undefined || x[key] === null ? "" : String(x[key]);
            }
            onLinkClicked: (x, key, target) => { if (target) Nav.open("user", target); }
        }
    }

    RowLayout {
        Layout.fillWidth: true
        spacing: 6
        Combo {
            id: kind
            objectName: "note-kind"
            choices: [["comment", "Comment"], ["metadata", "Metadata"], ["bad_rip", "Bad rip"], ["preferred", "Preferred"]]
            value: "comment"
            implicitContentWidthPolicy: ComboBox.WidestText
        }
        Combo {
            id: field
            objectName: "note-field"
            visible: kind.value === "metadata"
            choices: n.fieldNames
            value: "TITLE"
            implicitContentWidthPolicy: ComboBox.WidestText
        }
        Field {
            id: noteField
            objectName: "note-text"
            Layout.fillWidth: true
            hint: kind.value === "metadata" ? "Value" : n.group ? "Note for " + n.group.name : "Note"
            Accessible.name: hint
            onAccepted: add.clicked()
        }
        PButton {
            id: add
            objectName: "note-add"
            text: "Add note"
            enabled: !n.busy && !!n.release && !!n.release.record && (noteField.text.trim() !== "" || kind.value === "preferred")
            onClicked: {
                const t = noteField.text.trim();
                const b = { target: n.release.record, kind: kind.value };
                if (kind.value === "metadata") { b.fields = {}; b.fields[field.value] = t; }
                else if (t !== "") b.text = t;
                n.busy = true;
                n.error = "";
                if (n.group) b.group = n.group.id;
                App.send("/api/note", n.group ? b : App.withAs(b), () => { n.busy = false; noteField.text = ""; n.edited(); },
                    (m) => { n.busy = false; n.error = m; });
            }
        }
        PButton {
            objectName: "note-retract"
            text: "Retract"
            readonly property var sel: table.current >= 0 ? table.rowAt(table.current) : null
            enabled: !n.busy && !!sel && !!sel.retractable
            onClicked: {
                const x = sel;
                Nav.ask("Retract this note?", "Retract", () => {
                    n.busy = true;
                    n.error = "";
                    // A group's note is retracted as its author (the node's identity in the group).
                    const body = x.group && x.author && x.author.key ? { entry: x.id, as: x.author.key } : App.withAs({ entry: x.id });
                    App.send("/api/retract", body, () => { n.busy = false; table.current = -1; n.edited(); },
                        (m) => { n.busy = false; n.error = m; });
                }, "");
            }
        }
    }
    T {
        objectName: "note-error"
        visible: n.error !== ""
        Layout.fillWidth: true
        text: n.error
        color: Theme.bad
        wrapMode: Text.Wrap
    }
}
