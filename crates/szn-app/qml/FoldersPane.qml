pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import net.sazanami.app

// Library folders: which are shared (with a group too, once the node has one), adding, rescanning, removing; how they
// are scanned.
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
        }, (m) => App.fail(m));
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
        if (isDownloads(f)) { settings.set("download_dir_shared", on, (m) => { App.fail(m); fp.load(); }, () => fp.load()); return; }
        App.send("/api/library/add", { path: f.path, shared: on, scan: false }, () => fp.load(), (m) => { App.fail(m); fp.load(); });
    }
    // Shares a folder with everyone (`shared`) and with groups (`groups`, their ids), or neither. A folder shared
    // with groups only asks before it goes public.
    function shareWith(f, shared, groups) {
        if (!f) return;
        const send = () => {
            const same = groups.slice().sort().join(",") === (f.groups || []).slice().sort().join(",");
            if (same) { if (!!f.shared !== shared) fp.setShared(f, shared); return; }
            // The download folder's public sharing is its setting: its groups change first.
            const dl = fp.isDownloads(f);
            App.send("/api/library/add", { path: f.path, shared: dl ? !!f.shared : shared, groups: groups, scan: false },
                () => { if (dl && !!f.shared !== shared) fp.setShared(f, shared); else fp.load(); }, (m) => { App.fail(m); fp.load(); });
        };
        if (shared && !f.shared && (f.groups || []).length)
            Nav.ask("Share " + f.path + " with everyone?", "Share", send, "Shared with " + App.sharedWith(f) + " now");
        else send();
    }
    function add() {
        const groups = App.joinedGroups();
        prompt.ask({ heading: "Add a library folder", hint: "/path/to/music", okText: "Add", folder: true,
            checkText: groups.length ? "" : "Share it",
            share: groups.length ? [["public", "Everyone"]].concat(groups.map((g) => [g.id, g.name]), [["", "Nobody"]]) : null,
            accept: (path, shared) => App.send("/api/library/add", fp.addBody(path, shared),
                (v) => { fp.prompt.close(); fp.selKey = String(v.path || path); fp.load(); }, (m) => fp.prompt.fail(m)) });
    }
    // `shared`: the check box (true or false), or the share choice ("public", a group's id, "").
    function addBody(path, shared) {
        if (typeof shared === "boolean") return { path: path, shared: shared, scan: true };
        return { path: path, shared: shared === "public", groups: shared === "public" || shared === "" ? [] : [shared], scan: true };
    }
    function rescan() {
        if (sel) App.send("/api/library/scan", { path: sel.path }, () => fp.load(), (m) => App.fail(m));
    }
    function remove() {
        const p = sel ? sel.path : "";
        if (!p) return;
        Nav.ask("Remove " + p + " from the library?", "Remove",
            () => App.send("/api/library/remove", { path: p }, () => { fp.selKey = ""; fp.load(); Nav.changed(); }, (m) => App.fail(m)));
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
            App.hasGroups ? { key: "shared", title: "Shared with", kind: "custom", w: 170, component: shareCell, sortable: true, desc: true }
                : { key: "shared", title: "Shared", kind: "custom", w: 64, component: sharedCell, sortable: true, desc: true },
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
    // With groups: whom the folder is shared with, changed from a menu.
    Component {
        id: shareCell
        Item {
            id: hc
            property var row
            property bool selected: false
            property color fg: Theme.windowText
            TButton {
                id: hb
                objectName: "folder-share"
                readonly property var folder: hc.row
                anchors.verticalCenter: parent.verticalCenter
                width: Math.min(implicitWidth, parent.width)
                height: parent.height - 2
                padding: 2
                text: App.sharedWith(hc.row)
                iconName: hc.row && (hc.row.groups || []).length ? "group" : ""
                iconColor: hc.fg
                onClicked: shareMenu.popup(hb, 0, hb.height)
                contentItem: Row {
                    spacing: 4
                    Icon {
                        anchors.verticalCenter: parent.verticalCenter
                        visible: hb.iconName !== ""
                        name: hb.iconName
                        size: 14
                        color: hc.fg
                    }
                    PText {
                        anchors.verticalCenter: parent.verticalCenter
                        width: Math.min(implicitWidth, hc.width - 40)
                        text: hb.text
                        elide: Text.ElideRight
                        color: hc.fg
                    }
                    Icon { anchors.verticalCenter: parent.verticalCenter; name: "expand"; size: 10; color: hc.fg }
                }
            }
            Menu {
                id: shareMenu
                objectName: "folder-share-menu"
                readonly property var on: hc.row ? hc.row.groups || [] : []
                // A triggered item toggles its own check: each is set again from the folder as the menu opens.
                onAboutToShow: {
                    for (let i = 0; i < count; i++) {
                        const it = itemAt(i);
                        if (it && it.want !== undefined) it.checked = it.want;
                    }
                }
                MItem {
                    objectName: "share-public"
                    readonly property bool want: !!hc.row && !!hc.row.shared
                    text: "Everyone"
                    checkable: true
                    checked: want
                    onTriggered: fp.shareWith(hc.row, !want, shareMenu.on)
                }
                MenuSeparator {}
                Instantiator {
                    model: App.joinedGroups()
                    delegate: MItem {
                        required property var modelData
                        readonly property bool want: shareMenu.on.indexOf(modelData.id) >= 0
                        objectName: "share-group-" + modelData.id
                        text: modelData.name
                        checkable: true
                        checked: want
                        onTriggered: {
                            const id = modelData.id;
                            const now = shareMenu.on.filter((x) => x !== id);
                            fp.shareWith(hc.row, !!hc.row.shared, want ? now : now.concat([id]));
                        }
                    }
                    onObjectAdded: (i, o) => shareMenu.insertItem(2 + i, o)
                    onObjectRemoved: (i, o) => shareMenu.removeItem(o)
                }
                MenuSeparator {}
                MItem {
                    objectName: "share-nobody"
                    readonly property bool want: !!hc.row && !hc.row.shared && !shareMenu.on.length
                    text: "Nobody"
                    checkable: true
                    checked: want
                    onTriggered: fp.shareWith(hc.row, false, [])
                }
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
