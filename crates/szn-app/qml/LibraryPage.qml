import QtQuick
import QtQuick.Layouts

// The library: releases of those followed and trusted, or, before following anyone, the first-run view (own
// releases, then what is in the library folders).
Page {
    id: p
    property string error: ""
    // null while loading; then whether this is the first-run view.
    property var first: null
    property var releases: []
    property var next: null
    property bool more: false
    // First run.
    property var own: []
    property var folders: null
    readonly property bool held: query.held === "1"
    readonly property string sort: query.sort === "new" ? "new" : "name"

    function go(o) {
        App.go(App.url("/", Object.assign({ held: held ? "1" : null, sort: sort === "new" ? "new" : null }, o)), true);
    }
    function load() {
        error = "";
        App.get(App.url("/api/follows", App.asParam()), (f) => {
            if (!f.following.length) {
                App.get(App.url("/api/releases", { by: App.status.identity, limit: 500 }), (r) => { p.own = r.releases; }, (m) => { p.error = m; });
                App.get("/api/library", (l) => { p.folders = l.folders; watch.folders = l.folders; }, (m) => { p.error = m; });
                p.first = true;
            } else {
                App.get(App.url("/api/releases", { held: held ? "true" : null, sort: sort, limit: 60 }), (r) => {
                    p.releases = r.releases;
                    p.next = r.next === undefined ? null : r.next;
                    p.first = false;
                }, (m) => { p.error = m; });
            }
        }, (m) => { p.error = m; });
    }
    function loadMore() {
        more = true;
        App.get(App.url("/api/releases", { held: held ? "true" : null, sort: sort, limit: 60, offset: next }), (r) => {
            p.releases = p.releases.concat(r.releases);
            p.next = r.next === undefined ? null : r.next;
            p.more = false;
        }, (m) => { p.more = false; p.error = m; });
    }

    ScanWatch { id: watch }

    Msg { text: p.error }

    // The library.
    Flow {
        visible: p.first === false
        Layout.fillWidth: true
        spacing: 10
        Heading { text: "Library"; width: implicitWidth + 20 }
        Seg {
            objectName: "held"
            choices: [["all", "All"], ["held", "In your folders"]]
            value: p.held ? "held" : "all"
            onPicked: (v) => p.go({ held: v === "held" ? "1" : null })
        }
        Seg {
            objectName: "sort"
            choices: [["name", "By artist"], ["new", "Newest"]]
            value: p.sort
            onPicked: (v) => p.go({ sort: v === "new" ? "new" : null })
        }
    }
    Muted {
        visible: p.first === false && p.releases.length === 0
        text: "Nothing here."
    }
    CardGrid {
        objectName: "library-grid"
        visible: p.first === false
        releases: p.releases
    }
    Btn {
        objectName: "more"
        visible: p.first === false && p.next !== null
        text: "More"
        busy: p.more
        Layout.alignment: Qt.AlignHCenter
        onClicked: p.loadMore()
    }

    // The first-run view.
    ColumnLayout {
        visible: p.first === true
        Layout.fillWidth: true
        spacing: Theme.gap * 1.5
        Heading { text: "Library" }
        Muted { text: "Your own library, before you follow anyone."; Layout.fillWidth: true; wrapMode: Text.Wrap }
        FollowForm {}
        Heading { level: 2; text: "Your releases"; visible: p.own.length > 0 }
        CardGrid { releases: p.own; visible: p.own.length > 0 }
        Loader {
            Layout.fillWidth: true
            active: p.first === true && p.folders !== null
            sourceComponent: p.folders && p.folders.length ? cands : addForm
        }
        Component { id: cands; Candidates { offerAdd: true } }
        Component {
            id: addForm
            ColumnLayout {
                spacing: Theme.gap
                Heading { level: 2; text: "In your folders" }
                AddFolderForm {}
            }
        }
    }
}
