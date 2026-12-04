import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import net.sazanami.app

// An artist (`GET /api/artist?name=`): their picture, name and facts; then their tracks, their releases, the releases
// they appear on, and who signed them.
Flickable {
    id: pg
    objectName: "artist-page"
    property string name: ""
    property var a: null
    property string aText: ""
    property string error: ""
    property bool loading: false
    property bool allTracks: false
    readonly property bool narrow: width < 720
    readonly property real margin: narrow ? 10 : 16
    readonly property real tileSize: narrow ? 132 : 200
    readonly property real tile: narrow ? 110 : 140

    readonly property var releases: a ? a.releases || [] : []
    readonly property var appears: a ? a.appears || [] : []
    readonly property var someTracks: a && a.tracks ? a.tracks.items || [] : []
    readonly property int trackTotal: a && a.tracks ? Number(a.tracks.total) || 0 : 0
    // The picture: the artist's covers, else those of their releases.
    readonly property var picture: a ? { name: a.name, covers: a.covers || releases.concat(appears).map((r) => r.thumb).filter((x) => x).slice(0, 4) } : null
    // The signers of their releases, once each.
    readonly property var signers: {
        const seen = {};
        const out = [];
        for (const r of releases.concat(appears)) {
            if (!r.signer || seen[r.signer.key]) continue;
            seen[r.signer.key] = true;
            out.push(r.signer);
        }
        return out;
    }

    onNameChanged: { contentY = 0; allTracks = false; load(false); }
    Component.onCompleted: if (name !== "") load(false)

    function load(again) {
        if (name === "") return;
        if (!again) { a = null; aText = ""; }
        error = "";
        loading = !again;
        const want = name;
        App.get(App.url("/api/artist", Object.assign({ name: name }, App.asParam())), (v) => {
            if (want !== pg.name) return;
            pg.loading = false;
            const text = JSON.stringify(v);
            if (text === pg.aText) return;
            pg.aText = text;
            pg.a = v;
        }, (m) => {
            if (want !== pg.name) return;
            pg.loading = false;
            pg.error = m;
        });
    }
    Connections {
        target: Nav
        function onChanged() { pg.load(true); if (allModel.path !== "") allModel.refresh(); }
    }

    // All their tracks, a page at a time, once "Show all" is clicked.
    PagedModel {
        id: allModel
        path: pg.allTracks ? App.url("/api/browse", Object.assign({ kind: "tracks", artist: pg.name, sort: "date", desc: "true" }, App.asParam())) : ""
        key: "pcm_id,release.id"
        pageSize: 200
    }

    contentWidth: width
    contentHeight: col.implicitHeight + 2 * margin
    clip: true
    boundsBehavior: Flickable.StopAtBounds
    ScrollBar.vertical: ScrollBar { visible: size < 1 }

    BusyIndicator {
        x: (pg.width - width) / 2
        y: 60
        running: pg.loading && pg.a === null
        visible: running
    }
    T {
        objectName: "artist-error"
        visible: pg.error !== "" && pg.a === null
        x: pg.margin
        y: pg.margin
        width: pg.width - 2 * pg.margin
        text: pg.error
        color: Theme.bad
        wrapMode: Text.Wrap
    }

    ColumnLayout {
        id: col
        visible: pg.a !== null
        x: pg.margin
        y: pg.margin
        width: pg.width - 2 * pg.margin - 12
        spacing: 12

        RowLayout {
            Layout.fillWidth: true
            spacing: pg.narrow ? 12 : 18
            ArtistTile {
                Layout.alignment: Qt.AlignTop
                Layout.preferredWidth: pg.tileSize
                Layout.preferredHeight: pg.tileSize
                artist: pg.picture
                back: Theme.window
            }
            ColumnLayout {
                Layout.fillWidth: true
                Layout.alignment: Qt.AlignTop
                spacing: 4
                T {
                    objectName: "artist-name"
                    Layout.fillWidth: true
                    text: pg.a ? pg.a.name || pg.name : ""
                    font.pixelSize: pg.narrow ? Theme.big + 2 : Theme.huge
                    font.bold: true
                    wrapMode: Text.Wrap
                    maximumLineCount: 2
                }
                T {
                    objectName: "artist-facts"
                    Layout.fillWidth: true
                    Layout.topMargin: 4
                    muted: true
                    wrapMode: Text.Wrap
                    text: !pg.a ? "" : [pg.releases.length ? Fmt.plural(pg.releases.length, "release", "releases") : "",
                        pg.appears.length ? "on " + Fmt.plural(pg.appears.length, "other release", "other releases") : "",
                        Fmt.plural(pg.trackTotal, "track", "tracks") + (pg.a.seconds ? ", " + Fmt.total(pg.a.seconds) : "")].filter((x) => x).join(" · ")
                }
                RowLayout {
                    Layout.topMargin: 8
                    spacing: 6
                    PButton {
                        objectName: "artist-play"
                        text: "Play"
                        iconName: "play"
                        enabled: pg.someTracks.length > 0
                        onClicked: Player.play(pg.allTracks ? arTracks.playList() : pg.someTracks, 0)
                    }
                }
            }
        }

        Section {
            objectName: "artist-tracks"
            Layout.fillWidth: true
            Layout.topMargin: 6
            visible: pg.trackTotal > 0
            title: "Tracks"
            count: pg.trackTotal
            more: !pg.allTracks && pg.trackTotal > 5
            onExpand: pg.allTracks = true
            TrackTable {
                id: arTracks
                Layout.fillWidth: true
                fitRows: true
                maxRows: pg.allTracks ? 20 : 0
                checkable: true
                model: pg.allTracks ? allModel : pg.someTracks.slice(0, 5)
            }
            RowLayout {
                spacing: 12
                visible: pg.allTracks || arTracks.checkedCount > 0
                PButton {
                    objectName: "artist-download"
                    visible: arTracks.checkedCount > 0
                    text: "Download " + Fmt.plural(arTracks.checkedCount, "track", "tracks") + "…"
                    iconName: "download"
                    onClicked: Nav.downloadTracks(arTracks.checkedRows())
                }
                Link {
                    objectName: "show-fewer"
                    visible: pg.allTracks
                    text: "Show fewer"
                    onClicked: pg.allTracks = false
                }
            }
        }
        Section {
            objectName: "artist-releases"
            visible: pg.releases.length > 0
            Layout.fillWidth: true
            title: "Releases"
            Flow {
                Layout.fillWidth: true
                spacing: 14
                Repeater {
                    model: pg.releases
                    delegate: ReleaseTile {
                        required property var modelData
                        release: modelData
                        size: pg.tile
                    }
                }
            }
        }
        Section {
            objectName: "artist-appears"
            visible: pg.appears.length > 0
            Layout.fillWidth: true
            title: "Appears on"
            Flow {
                Layout.fillWidth: true
                spacing: 14
                Repeater {
                    model: pg.appears
                    delegate: ReleaseTile {
                        required property var modelData
                        release: modelData
                        size: pg.tile
                    }
                }
            }
        }
        Section {
            objectName: "artist-signers"
            visible: pg.signers.length > 0
            Layout.fillWidth: true
            title: "Signed by"
            Flow {
                Layout.fillWidth: true
                spacing: 10
                Repeater {
                    model: pg.signers
                    delegate: UserTile {
                        required property var modelData
                        user: modelData
                        size: 72
                    }
                }
            }
        }
    }
}
