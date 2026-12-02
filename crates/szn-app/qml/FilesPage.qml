import QtQuick
import QtQuick.Layouts

// Library folders, imports by path, and the releases found in the folders.
Page {
    id: p
    property var folders: null
    property var imports: []
    property string error: ""
    property string importError: ""
    title: "Files"

    function load() {
        error = "";
        App.get("/api/library", (l) => { p.folders = l.folders; watch.folders = l.folders; }, (m) => { p.error = m; });
        App.get("/api/import", (v) => { p.imports = v; }, (m) => { p.error = m; });
    }
    function folderAct(path, body, btn) {
        btn.busy = true;
        App.post(path, body, () => { btn.busy = false; App.refresh(); }, (m) => { btn.busy = false; p.error = m; });
    }

    ScanWatch { id: watch }

    Heading { text: "Files" }
    Msg { text: p.error }

    Heading { level: 2; text: "Library folders" }
    Repeater {
        model: p.folders || []
        Rectangle {
            id: row
            required property var modelData
            readonly property var f: modelData
            objectName: "folder"
            Layout.fillWidth: true
            implicitHeight: lay.implicitHeight + 20
            color: Theme.surface
            border.color: Theme.border
            radius: 8
            readonly property string facts: [
                f.shared ? "Shared" : "Not shared",
                App.plural(f.tracks || 0, "track", "tracks"),
                App.size(f.bytes),
                f.scanning ? "scanning " + f.scanning.done + "/" + f.scanning.seen : f.last_scan_ms ? "scanned " + App.day(f.last_scan_ms) : ""
            ].filter((s) => s).join(" · ")
            ColumnLayout {
                id: lay
                x: 12
                y: 10
                width: row.width - 24
                spacing: 4
                PText { text: row.f.path; font.weight: Font.DemiBold; Layout.fillWidth: true; wrapMode: Text.WrapAnywhere }
                RowLayout {
                    Layout.fillWidth: true
                    spacing: 12
                    ColumnLayout {
                        Layout.fillWidth: true
                        Layout.alignment: Qt.AlignVCenter
                        spacing: 2
                        Muted { text: row.facts; font.pixelSize: Theme.small; Layout.fillWidth: true; wrapMode: Text.Wrap }
                        PText {
                            visible: !!row.f.errors && row.f.errors.length > 0
                            text: row.f.errors ? App.plural(row.f.errors.length, "error", "errors") : ""
                            color: Theme.danger
                            font.pixelSize: Theme.small
                        }
                        PText {
                            visible: !!row.f.watch_error
                            text: row.f.watch_error || ""
                            color: Theme.danger
                            font.pixelSize: Theme.small
                            Layout.fillWidth: true
                            wrapMode: Text.Wrap
                        }
                    }
                    Row {
                        Layout.alignment: Qt.AlignTop
                        spacing: 6
                        Btn {
                            id: share
                            objectName: "folder-share"
                            small: true
                            text: row.f.shared ? "Stop sharing" : "Share"
                            onClicked: p.folderAct("/api/library/add", { path: row.f.path, shared: !row.f.shared, scan: false }, share)
                        }
                        Btn {
                            id: scan
                            objectName: "folder-scan"
                            small: true
                            text: "Scan"
                            onClicked: p.folderAct("/api/library/scan", { path: row.f.path }, scan)
                        }
                        Btn {
                            id: remove
                            objectName: "folder-remove"
                            small: true
                            danger: true
                            text: "Remove"
                            onClicked: App.confirm("Remove " + row.f.path + " from the library?", "Remove",
                                () => p.folderAct("/api/library/remove", { path: row.f.path }, remove), true)
                        }
                    }
                }
            }
        }
    }
    AddFolderForm {}

    Heading { level: 2; text: "Import" }
    Panel {
        RowLayout {
            Layout.fillWidth: true
            spacing: 8
            Field {
                id: path
                objectName: "import-path"
                Layout.fillWidth: true
                hint: "Release folder or ZIP"
                onAccepted: review.clicked()
            }
            Btn {
                id: review
                objectName: "import-review"
                text: "Review"
                primary: true
                enabled: path.text.trim() !== "" && !busy
                onClicked: {
                    p.importError = "";
                    busy = true;
                    App.post("/api/import", { path: path.text.trim() }, (r) => App.go("/import/" + r.id), (m) => { busy = false; p.importError = m; });
                }
            }
        }
        Msg { text: p.importError }
    }
    Repeater {
        model: p.imports
        RowLayout {
            required property var modelData
            Layout.fillWidth: true
            spacing: 8
            Link {
                text: modelData.path
                to: "/import/" + modelData.id
                elide: Text.ElideMiddle
                Layout.maximumWidth: Math.ceil(implicitWidth)
                Layout.fillWidth: true
            }
            Badge { text: modelData.state }
            Item { Layout.fillWidth: true }
        }
    }

    Loader {
        Layout.fillWidth: true
        active: !!p.folders && p.folders.length > 0
        sourceComponent: Candidates {}
    }
}
