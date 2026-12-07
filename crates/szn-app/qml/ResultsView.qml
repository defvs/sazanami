import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import net.sazanami.app

// What the search finds (`/api/browse`). No chip: the best matches, then a sample of each category under its title
// (the start screen when there is no search). A chip: all of that category, a page at a time.
Item {
    id: v
    objectName: "results"
    readonly property bool narrow: width < 720
    readonly property real tile: narrow ? 118 : 148
    readonly property real gap: narrow ? 12 : 16
    readonly property real margin: narrow ? 10 : 16
    readonly property bool shown: visible && Nav.tab === 0

    // The search and filters as the API takes them, without the kind and the page.
    readonly property var base: {
        const p = Nav.params();
        if (Nav.query.trim() !== "") p.q = Nav.query.trim();
        if (App.actAs) p.as = App.actAs;
        return p;
    }
    // Every class, type or format unticked: nothing can match.
    readonly property bool none: base.show === "none" || base.type === "none" || base.format === "none"
    readonly property string chip: Nav.category

    // ---- Without a chip: one request for every category ----

    property var res: null
    property string resText: ""
    property bool loading: false
    property string error: ""
    property int seq: 0
    readonly property var best: res && res.best ? res.best : []
    readonly property var users: res && res.users ? res.users.items || [] : []
    readonly property var releases: res && res.releases ? res.releases.items || [] : []
    readonly property var tracks: res && res.tracks ? res.tracks.items || [] : []
    readonly property var artists: res && res.artists ? res.artists.items || [] : []
    function total(part) { return res && res[part] ? Number(res[part].total) || 0 : 0; }
    readonly property bool empty: !loading && error === "" && (none || (res !== null && best.length + users.length + releases.length + tracks.length + artists.length === 0))

    // `again`: the same search loaded again in place (the library changed).
    function load(again) {
        const id = ++seq;
        if (chip !== "all") return;
        if (!again) { res = null; resText = ""; }
        error = "";
        if (none) { loading = false; return; }
        loading = !again;
        App.fetch(App.url("/api/browse", Object.assign({ kind: "all", limit: 24 }, base)), (a) => {
            if (id !== v.seq) return;
            v.loading = false;
            const text = JSON.stringify(a);
            if (text !== v.resText) { v.resText = text; v.res = a; }
            v.found(a);
        }, (m) => {
            if (id !== v.seq) return;
            v.loading = false;
            v.error = m;
        });
    }
    // What an answer says beside its rows: the formats offered by the filter pane (those found, and those left out so
    // they can be ticked again), and whether the node is still reading tags (then the results load again soon).
    property bool reading: false
    function found(a) {
        reading = a.reading === true;
        const fs = new Set((a.formats || []).concat(Object.keys(Nav.formatsOff)));
        const list = Array.from(fs).sort((x, y) => (parseFloat(x) - parseFloat(y)) || (parseFloat(x.split("/")[1]) - parseFloat(y.split("/")[1])));
        if (JSON.stringify(list) !== JSON.stringify(Nav.formats)) Nav.formats = list;
    }
    onBaseChanged: reload.restart()
    onChipChanged: reload.restart()
    // Changes that come together (a chip and the page, the filters reset) make one request.
    Timer { id: reload; interval: 0; onTriggered: v.load(false) }
    Connections {
        target: Nav
        function onChanged() { v.refresh(); }
    }
    function refresh() {
        if (chip === "all") load(true);
        else if (chipModel.path !== "") chipModel.refresh();
    }
    // What the network brings changes the results: they load again in place now and then while shown.
    Timer {
        interval: v.reading ? 3000 : 30000
        repeat: true
        running: v.shown
        onTriggered: v.refresh()
    }
    // And when the node says the library changed (records, users, the library folders): at once while shown, else
    // when shown again.
    property string seenCatalog: ""
    property bool stale: false
    Connections {
        target: App
        function onStatusChanged() {
            const c = App.status && App.status.catalog || "";
            if (c === "" || c === v.seenCatalog) return;
            const first = v.seenCatalog === "";
            v.seenCatalog = c;
            if (first) return;
            if (v.shown) v.refresh();
            else v.stale = true;
        }
    }
    onShownChanged: if (shown && stale) { stale = false; refresh(); }
    Component.onCompleted: load(false)

    // ---- A chip: its category, a page at a time ----

    PagedModel {
        id: chipModel
        path: v.chip === "all" || v.none ? "" : App.url("/api/browse", Object.assign({ kind: v.chip }, v.base))
        key: v.chip === "tracks" ? "pcm_id,release.id" : v.chip === "users" ? "key" : v.chip === "artists" ? "name" : "id"
        pageSize: v.chip === "tracks" ? 200 : 60
        onFailed: (m) => { v.error = m; }
        onPathChanged: v.error = ""
        onLoaded: {
            try { v.found(JSON.parse(chipModel.extra)); } catch (e) { v.reading = false; }
        }
    }

    BusyIndicator {
        anchors.centerIn: parent
        running: v.chip === "all" ? v.loading && v.res === null : chipModel.loading && chipModel.count === 0
        visible: running
    }
    T {
        objectName: "results-error"
        visible: v.error !== ""
        x: v.margin
        y: v.margin
        width: parent.width - 2 * v.margin
        text: v.error
        color: Theme.bad
        wrapMode: Text.Wrap
    }
    T {
        objectName: "nothing-found"
        visible: v.error === "" && (v.chip === "all" ? v.empty : v.none || (chipModel.ready && chipModel.count === 0))
        x: v.margin
        y: v.margin
        text: "Nothing found."
        muted: true
    }

    Loader {
        anchors.fill: parent
        sourceComponent: v.chip === "all" ? allC : v.chip === "tracks" ? tracksC : gridC
    }

    // ---- Without a chip ----

    Component {
        id: allC
        Flickable {
            id: fl
            objectName: "results-all"
            contentWidth: width
            contentHeight: col.implicitHeight + 2 * v.margin
            clip: true
            boundsBehavior: Flickable.StopAtBounds
            ScrollBar.vertical: ScrollBar { visible: size < 1 }
            readonly property real inner: width - 2 * v.margin - 12
            function perRow(size) { return Math.max(1, Math.floor((inner + v.gap) / (size + v.gap))); }

            ColumnLayout {
                id: col
                visible: !v.empty && v.error === ""
                x: v.margin
                y: v.margin
                width: fl.inner
                spacing: 10

                // ---- Best matches ----
                Section {
                    objectName: "best"
                    visible: v.best.length > 0
                    Layout.fillWidth: true
                    title: "Best matches"
                    line: false
                    Flow {
                        Layout.fillWidth: true
                        spacing: v.gap
                        visible: v.best.some((b) => b.kind !== "track")
                        Repeater {
                            model: v.best.filter((b) => b.kind !== "track")
                            delegate: Loader {
                                required property var modelData
                                sourceComponent: modelData.kind === "user" ? bestUser : modelData.kind === "artist" ? bestArtist : bestRelease
                                Component { id: bestRelease; ReleaseTile { release: modelData; size: v.tile } }
                                Component { id: bestArtist; ArtistItem { artist: modelData; size: v.tile } }
                                Component { id: bestUser; UserTile { user: modelData; size: v.tile - 24 } }
                            }
                        }
                    }
                    TrackTable {
                        Layout.fillWidth: true
                        visible: count > 0
                        fitRows: true
                        model: v.best.filter((b) => b.kind === "track")
                    }
                }

                // ---- Users ----
                Section {
                    id: usersS
                    objectName: "users"
                    visible: v.users.length > 0
                    Layout.fillWidth: true
                    title: "Users"
                    count: v.total("users")
                    line: v.best.length > 0
                    readonly property int shown: fl.perRow(v.tile)
                    more: v.total("users") > shown
                    onExpand: Nav.showCategory("users")
                    Flow {
                        Layout.fillWidth: true
                        spacing: v.gap
                        Repeater {
                            model: v.users.slice(0, usersS.shown)
                            delegate: UserTile {
                                required property var modelData
                                user: modelData
                                size: v.tile - 24
                            }
                        }
                    }
                }

                // ---- Releases ----
                Section {
                    id: relS
                    objectName: "releases"
                    visible: v.releases.length > 0
                    Layout.fillWidth: true
                    title: "Releases"
                    count: v.total("releases")
                    line: usersS.visible || v.best.length > 0
                    readonly property int shown: fl.perRow(v.tile) * 2
                    more: v.total("releases") > shown
                    onExpand: Nav.showCategory("releases")
                    Flow {
                        Layout.fillWidth: true
                        spacing: v.gap
                        Repeater {
                            model: v.releases.slice(0, relS.shown)
                            delegate: ReleaseTile {
                                required property var modelData
                                release: modelData
                                size: v.tile
                            }
                        }
                    }
                }

                // ---- Tracks (a sample; the chip shows them all) ----
                Section {
                    objectName: "tracks"
                    visible: v.tracks.length > 0
                    Layout.fillWidth: true
                    title: "Tracks"
                    count: v.total("tracks")
                    line: usersS.visible || relS.visible || v.best.length > 0
                    more: v.total("tracks") > 6
                    onExpand: Nav.showCategory("tracks")
                    TrackTable {
                        Layout.fillWidth: true
                        fitRows: true
                        model: v.tracks.slice(0, 6)
                    }
                }

                // ---- Artists ----
                Section {
                    id: arS
                    objectName: "artists"
                    visible: v.artists.length > 0
                    Layout.fillWidth: true
                    title: "Artists"
                    count: v.total("artists")
                    readonly property int shown: fl.perRow(v.tile)
                    more: v.total("artists") > shown
                    onExpand: Nav.showCategory("artists")
                    Flow {
                        Layout.fillWidth: true
                        spacing: v.gap
                        Repeater {
                            model: v.artists.slice(0, arS.shown)
                            delegate: ArtistItem {
                                required property var modelData
                                artist: modelData
                                size: v.tile
                            }
                        }
                    }
                }
            }
        }
    }

    // ---- Tracks: every one, checkable ----

    Component {
        id: tracksC
        ColumnLayout {
            spacing: 6
            RowLayout {
                Layout.fillWidth: true
                Layout.leftMargin: v.margin
                Layout.rightMargin: v.margin
                Layout.topMargin: 8
                spacing: 6
                PButton {
                    objectName: "tracks-play"
                    text: "Play"
                    iconName: "play"
                    enabled: table.count > 0
                    onClicked: Player.play(table.playList(), 0)
                }
                PButton {
                    objectName: "tracks-download"
                    text: table.checkedCount > 0 ? "Download " + Fmt.plural(table.checkedCount, "track", "tracks") + "…" : "Download…"
                    iconName: "download"
                    enabled: table.checkedCount > 0
                    onClicked: Nav.downloadTracks(table.checkedRows())
                }
                Item { Layout.fillWidth: true }
            }
            TrackTable {
                id: table
                objectName: "tracks-table"
                visible: chipModel.count > 0
                Layout.fillWidth: true
                Layout.fillHeight: true
                Layout.leftMargin: v.margin
                Layout.rightMargin: v.margin
                Layout.bottomMargin: v.margin
                checkable: true
                model: chipModel
                sortKey: Nav.sort === "relevance" ? "" : Nav.sort
                sortDesc: Nav.desc
                onSortRequested: (key, desc) => { Nav.sort = key; Nav.desc = desc; }
            }
            Item { visible: !table.visible; Layout.fillHeight: true }
        }
    }

    // ---- Users, releases or artists: a grid ----

    Component {
        id: gridC
        GridView {
            id: grid
            objectName: "results-grid"
            readonly property real itemW: v.chip === "users" ? v.tile - 24 + 24 : v.tile
            readonly property real itemH: (v.chip === "users" ? v.tile - 24 : v.tile) + 6 + Theme.rowH * 2
            clip: true
            leftMargin: v.margin
            rightMargin: v.margin
            topMargin: v.margin
            bottomMargin: v.margin
            cellWidth: itemW + v.gap
            cellHeight: itemH + v.gap
            model: chipModel
            boundsBehavior: Flickable.StopAtBounds
            reuseItems: true
            cacheBuffer: 2 * cellHeight
            ScrollBar.vertical: ScrollBar { visible: size < 1 }
            onContentYChanged: if (contentHeight - contentY - height < 3 * cellHeight) chipModel.fetchNext()
            delegate: Loader {
                required property var model
                readonly property var row: model.row
                width: grid.itemW
                height: grid.itemH
                sourceComponent: v.chip === "users" ? userC : v.chip === "artists" ? artistC : releaseC
                Component { id: releaseC; ReleaseTile { release: row; size: v.tile } }
                Component { id: userC; UserTile { user: row; size: v.tile - 24 } }
                Component { id: artistC; ArtistItem { artist: row; size: v.tile } }
            }
        }
    }
}
