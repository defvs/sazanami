import QtQuick

// A library folder is scanned in the background after it is added: while one is being scanned (or waits for its
// first scan), look every 1.5 s and load the page again once none is, so the releases found show up.
Timer {
    id: w
    property var folders: []
    function pending(fs) { return (fs || []).some((f) => f.scanning || !f.last_scan_ms); }
    interval: 1500
    repeat: true
    running: pending(folders)
    onTriggered: App.get("/api/library", (l) => { if (!w.pending(l.folders)) { w.folders = l.folders; App.refresh(); } }, () => {})
}
