import QtQuick
import QtQuick.Layouts

// Search results: one card per version.
Page {
    id: p
    readonly property string q: query.q || ""
    property var list: null
    property string error: ""
    title: q
    function load() {
        error = "";
        if (!q.trim()) { list = null; return; }
        App.get(App.url("/api/search", { q: q, limit: 200 }), (hits) => {
            const seen = {};
            const out = [];
            for (const x of hits) {
                if (seen[x.version]) continue;
                seen[x.version] = true;
                out.push({ record: x.entry, version: x.version, title: x.title, artist: x.artist, author: x.author, thumb: x.thumb, kind: x.kind, date: x.date });
            }
            p.list = out;
        }, (m) => { p.error = m; });
    }
    Heading { text: "Search" }
    Msg { text: p.error }
    Muted { visible: !!p.list && p.list.length === 0; text: "Nothing found." }
    CardGrid { objectName: "search-grid"; releases: p.list || [] }
}
