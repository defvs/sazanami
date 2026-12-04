pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import net.sazanami.app

// Library folders: which are shared, adding, rescanning, removing; how they are scanned.
ColumnLayout {
    id: fp
    objectName: "folders-pane"
    property var settings: null
    property var prompt: null
    property string selKey: ""
    property int rev: 0
    readonly property var sel: { void rev; const i = selKey ? rows.indexOf(selKey) : -1; return i < 0 ? null : rows.get(i); }
    readonly property string downloadDir: settings && settings.loaded ? String(settings.conf.download_dir || "") : ""
    property alias table: table
    spacing: 8

    function load() {
        App.fetch("/api/library", (v) => {
            rows.setJson(JSON.stringify(v.folders || []));
            fp.sync();
        }, (m) => App.fail ? App.fail(m) : App.say(m));
    }
    function sync() {
        const i = selKey ? rows.indexOf(selKey) : -1;
        if (table.current !== i) table.current = i;
        rev++;
    }
    function isDownloads(f) { return !!f && downloadDir !== "" && f.path === downloadDir; }
    function setShared(f, on) {
        if (!f) return;
        // The download folder's sharing is a setting of its own (the node sets the folder from it at each start).
        if (isDownloads(f)) { settings.set("download_dir_shared", on); Qt.callLater(load); return; }
        App.send("/api/library/add", { path: f.path, shared: on, scan: false }, () => fp.load(), (m) => { App.fail ? App.fail(m) : App.say(m); fp.load(); });
    }
    function add() {
        prompt.ask({ heading: "Add a library folder", hint: "/path/to/music", checkText: "Share it", okText: "Add", folder: true,
            accept: (path, shared) => App.send("/api/library/add", { path: path, shared: shared, scan: true },
                (v) => { fp.prompt.close(); fp.selKey = String(v.path || path); fp.load(); }, (m) => fp.prompt.fail(m)) });
    }
    function rescan() {
        if (sel) App.send("/api/library/scan", { path: sel.path }, () => fp.load(), (m) => App.fail ? App.fail(m) : App.say(m));
    }
    function remove() {
        const p = sel ? sel.path : "";
        if (!p) return;
        Nav.ask("Remove " + p + " from the library?", "Remove",
            () => App.send("/api/library/remove", { path: p }, () => { fp.selKey = ""; fp.load(); Nav.changed(); }, (m) => App.fail ? App.fail(m) : App.say(m)));
    }

    RowsModel { id: rows; key: "path" }
    Timer {
        // Scans move on: the folders are read again while the pane is shown.
        interval: 2000
        repeat: true
        triggeredOnStart: true
        running: fp.visible && App.connected
        onTriggered: fp.load()
    }

    RowLayout {
        spacing: 6
        PButton { objectName: "folders-add"; text: "Add folder…"; iconName: "plus"; onClicked: fp.add() }
        PButton { objectName: "folders-rescan"; text: "Rescan"; enabled: !!fp.sel && !fp.sel.scanning; onClicked: fp.rescan() }
        PButton { objectName: "folders-remove"; text: "Remove"; iconName: "trash"; enabled: !!fp.sel; onClicked: fp.remove() }
    }
    DataTable {
        id: table
        objectName: "folders-table"
        Layout.fillWidth: true
        fitRows: true
        model: rows
        columns: [
            { key: "path", title: "Folder", kind: "path", w: 320, stretch: true, min: 200, sortable: true },
            { key: "shared", title: "Shared", kind: "custom", w: 64, component: sharedCell, sortable: true, desc: true },
            { key: "tracks", title: "Tracks", kind: "num", align: "right", w: 70, sortable: true, desc: true },
            { key: "bytes", title: "Size", kind: "num", align: "right", w: 84, sortable: true, desc: true },
            { key: "last_scan_ms", title: "Scanned", w: 150, sortable: true, desc: true }
        ]
        cell: function (f, key) {
            if (!f) return "";
            if (key === "path") return f.path + (fp.isDownloads(f) ? " (downloads)" : "");
            if (key === "shared") return !!f.shared;
            if (key === "tracks") return Fmt.count(f.tracks || 0);
            if (key === "bytes") return Fmt.size(f.bytes || 0);
            if (key === "last_scan_ms") return f.scanning ? "Scanning " + (f.scanning.seen > 0 ? Math.round(100 * f.scanning.done / f.scanning.seen) : 0) + " %" : Fmt.stamp(f.last_scan_ms);
            return "";
        }
        onSortRequested: (k, d) => { rows.sortKey = k; rows.sortDesc = d; fp.sync(); }
        onPicked: (i) => { fp.selKey = rows.keyAt(i); fp.rev++; }
    }
    Component {
        id: sharedCell
        Item {
            id: sc
            property var row
            onRowChanged: box.checked = !!row && !!row.shared
            Check {
                id: box
                objectName: "folder-shared"
                anchors.centerIn: parent
                checked: !!sc.row && !!sc.row.shared
                onToggled: fp.setShared(sc.row, checked)
                Accessible.name: "Shared"
            }
        }
    }
    Group {
        title: "Scanning"
        Layout.fillWidth: true
        GridLayout {
            anchors.left: parent.left
            anchors.right: parent.right
            columns: 2
            columnSpacing: 10
            rowSpacing: 4
            SettingCheck { Layout.columnSpan: 2; settings: fp.settings; key: "watch"; text: "Watch the folders for changes" }
            T { text: "Rescan every" }
            SettingNum { settings: fp.settings; key: "rescan_minutes"; unit: "min"; from: 0; to: 1440; step: 5; zeroText: "Never" }
        }
    }
}
