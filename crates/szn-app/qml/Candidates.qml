import QtQuick
import QtQuick.Layouts

// The releases found in the library folders: import them, or look up records others signed of them. `offerAdd`: with
// no audio found, the form to add a folder follows (the first-run view).
ColumnLayout {
    id: c
    property bool offerAdd: false
    property var list: null
    property string error: ""
    property bool looking: false
    Layout.fillWidth: true
    spacing: Theme.gap

    function load() {
        App.get("/api/import/candidates", (v) => { c.list = v.candidates; }, (m) => { c.error = m; });
    }
    Component.onCompleted: load()
    Connections {
        target: App
        function onRefreshed() { c.load(); }
    }

    function lookupAll() {
        const rows = [];
        for (let i = 0; i < rep.count; i++) {
            const r = rep.itemAt(i);
            if (r && r.canLookUp) rows.push(r);
        }
        looking = true;
        const next = (i) => {
            if (i >= rows.length) { looking = false; return; }
            rows[i].lookup(() => next(i + 1));
        };
        next(0);
    }

    RowLayout {
        Layout.fillWidth: true
        Heading { level: 2; text: "In your folders"; Layout.fillWidth: true }
        Btn {
            objectName: "lookup-all"
            text: "Look up all"
            visible: !!c.list && c.list.filter((x) => !(x.imported && x.records.length)).length > 1
            busy: c.looking
            onClicked: c.lookupAll()
        }
    }
    Msg { text: c.error }
    Muted {
        visible: !!c.list && c.list.length === 0
        text: "No audio in your library folders."
    }
    AddFolderForm { visible: c.offerAdd && !!c.list && c.list.length === 0 }
    Repeater {
        id: rep
        model: c.list || []
        CandidateRow {
            required property var modelData
            item: modelData
            Layout.fillWidth: true
        }
    }
}
