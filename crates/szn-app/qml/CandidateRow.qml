import QtQuick
import QtQuick.Layouts

// A release found in a library folder.
Rectangle {
    id: r
    property var item: ({})
    readonly property var cand: item || {}
    readonly property bool canLookUp: !(cand.imported && cand.records && cand.records.length)
    property var found: null
    property string error: ""
    property bool busy: false
    objectName: "candidate"
    implicitHeight: row.implicitHeight + 20
    color: Theme.surface
    border.color: Theme.border
    radius: 8

    readonly property string name: (cand.path || "").split("/").filter((s) => s).pop() || cand.path || ""
    readonly property string info: {
        const kind = cand.kind === "rip" ? "CD rip" : cand.kind === "store" ? (cand.store ? cand.store + " download" : "Store download") : "";
        const parts = [kind, App.plural(cand.tracks || 0, "track", "tracks")].filter((s) => s);
        if (cand.logs) parts.push(cand.logs === 1 ? "log" : cand.logs + " logs");
        return parts.join(" · ");
    }

    function lookup(done) {
        error = "";
        busy = true;
        App.post("/api/lookup", { pcm_ids: cand.pcm_ids }, (res) => {
            busy = false;
            found = res.records;
            if (done) done();
        }, (m) => { busy = false; error = m; if (done) done(); });
    }

    RowLayout {
        id: row
        x: 12
        y: 10
        width: r.width - 24
        spacing: 12
        ColumnLayout {
            Layout.fillWidth: true
            spacing: 2
            PText { text: r.name; font.weight: Font.DemiBold; Layout.fillWidth: true; elide: Text.ElideRight }
            Muted { text: r.cand.path || ""; font.pixelSize: Theme.small; Layout.fillWidth: true; elide: Text.ElideMiddle }
            PText { text: r.info; font.pixelSize: Theme.small; Layout.fillWidth: true; wrapMode: Text.Wrap }
            Muted { visible: !!r.found && r.found.length === 0; text: "Nothing found." }
            Repeater {
                model: r.found || []
                Flow {
                    required property var modelData
                    Layout.fillWidth: true
                    spacing: 6
                    Link { text: modelData.title || ""; to: "/release/" + modelData.entry }
                    Muted { text: "·" }
                    PText { text: modelData.artist || "" }
                    Muted { text: "·" }
                    Author { author: modelData.author }
                }
            }
            Msg { text: r.error }
        }
        Row {
            Layout.alignment: Qt.AlignTop
            spacing: 8
            Link {
                visible: !r.canLookUp
                text: "Your record"
                to: r.cand.records && r.cand.records.length ? "/release/" + r.cand.records[0] : ""
            }
            Btn {
                objectName: "lookup"
                visible: r.canLookUp
                text: "Look up"
                busy: r.busy
                onClicked: r.lookup()
            }
            Btn {
                objectName: "import"
                visible: r.canLookUp
                text: "Import"
                onClicked: {
                    r.error = "";
                    busy = true;
                    App.post("/api/import", { path: r.cand.path }, (res) => App.go("/import/" + res.id), (m) => { busy = false; r.error = m; });
                }
            }
        }
    }
}
