import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import net.sazanami.app

// A log, cue or playlist of a release, as text (`GET /api/text`). A file the node does not hold is fetched from peers
// first (`POST /api/files/fetch`). For an import (`import:<id>`), the text the node read from the file
// (`texts` of `GET /api/import/{id}`).
Win {
    id: w
    objectName: "text-window"
    width: 760
    height: 620
    minimumWidth: 420
    minimumHeight: 300
    title: path

    property string rid: ""
    property string path: ""
    property var r: null
    property string error: ""
    property bool loading: false
    property bool lossy: false
    property alias view: view
    // Each opening counts, so that a late answer for another file is dropped.
    property int ask: 0

    function openFor(id, p) {
        rid = id;
        path = p;
        r = null;
        error = "";
        lossy = false;
        view.text = "";
        loading = true;
        const n = ++ask;
        if (id.startsWith("import:")) App.fetch("/api/import/" + encodeURIComponent(id.slice(7)), (v) => {
            if (n !== w.ask) return;
            w.r = v.release || null;
            const lines = (v.texts || {})[p];
            if (!Array.isArray(lines)) { w.fail("No such file in this import."); return; }
            w.loading = false;
            w.view.text = lines.join("\n");
        }, (m) => { if (n === w.ask) w.fail(m); });
        else App.fetch("/api/release/" + encodeURIComponent(id), (v) => {
            if (n !== w.ask) return;
            w.r = v;
            const f = (v.files || []).find((x) => x.path === p);
            if (!f || !f.blob) { w.fail("No such file in this release."); return; }
            if (f.held) w.read(f.blob, n);
            else App.send("/api/files/fetch", { record: v.record, paths: [p] }, (a) => {
                if (n !== w.ask) return;
                const g = (a.files || []).find((x) => x.path === p);
                if (g && g.held) w.read(g.blob || f.blob, n);
                else w.fail("Not found on the network.");
            }, (m) => { if (n === w.ask) w.fail(m); });
        }, (m) => { if (n === w.ask) w.fail(m); });
        show();
        raise();
        requestActivate();
        view.forceActiveFocus();
    }
    function read(blob, n) {
        App.fetch("/api/text/" + blob, (t) => {
            if (n !== w.ask) return;
            w.loading = false;
            w.lossy = !!t.lossy;
            w.view.text = t.text || "";
        }, (m) => { if (n === w.ask) w.fail(m); });
    }
    function fail(m) {
        loading = false;
        error = m || "";
    }

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: 12
        spacing: 8
        T {
            objectName: "text-path"
            Layout.fillWidth: true
            text: w.path
            font.bold: true
            elide: Text.ElideMiddle
        }
        T {
            objectName: "text-release"
            Layout.fillWidth: true
            muted: true
            elide: Text.ElideRight
            text: w.r ? [w.r.artist, w.r.title].filter((x) => !!x).join(" · ") : ""
        }
        TextView {
            id: view
            objectName: "text-view"
            Layout.fillWidth: true
            Layout.fillHeight: true
            BusyIndicator {
                anchors.centerIn: parent
                running: w.loading
                visible: w.loading
            }
        }
        PText {
            objectName: "text-error"
            Layout.fillWidth: true
            visible: w.error !== ""
            text: w.error
            color: Theme.bad
            wrapMode: Text.Wrap
        }
        RowLayout {
            Layout.fillWidth: true
            spacing: 6
            T {
                objectName: "text-lossy"
                Layout.fillWidth: true
                visible: w.lossy
                muted: true
                text: "Some bytes are not text."
            }
            Item { Layout.fillWidth: true; visible: !w.lossy }
            PButton { objectName: "text-close"; text: "Close"; onClicked: w.close() }
        }
    }
}
