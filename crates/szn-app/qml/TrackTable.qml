import QtQuick
import net.sazanami.app

// Tracks as table rows (`/api/browse` track rows; a release page's tracks). Double click or Enter plays from that
// row; names open their pages; ticks pick tracks of the network to download. On a PagedModel the header sorts through
// the node (`sortRequested`); on an array, here.
DataTable {
    id: tt
    property bool showMark: true
    property bool showCover: true
    property bool showRelease: true
    property bool numbered: false
    // More than one disc: "1-01" numbers.
    property bool multiDisc: false
    keyField: "pcm_id"
    canCheck: function (t) { return !!t && !t.held; }

    columns: {
        const c = [];
        if (showMark) c.push({ key: "mark", kind: "mark", w: 26, title: "", sortable: false });
        if (showCover) c.push({ key: "cover", kind: "cover", w: 30, title: "", sortable: false });
        if (numbered) c.push({ key: "n", kind: "num", w: 44, title: "#", sortable: !paged });
        c.push({ key: "title", title: "Title", w: 240, stretch: true, min: 150, sortable: true });
        c.push({ key: "artist", title: "Artist", kind: "parts", w: 210, sortable: true });
        if (showRelease) c.push({ key: "release", title: "Release", kind: "link", w: 230, sortable: true });
        if (showRelease) c.push({ key: "date", title: "Year", kind: "num", w: 52, sortable: true, desc: true });
        c.push({ key: "length", title: "Length", kind: "num", w: 62, sortable: true });
        return c;
    }
    cell: function (t, key) {
        if (!t) return "";
        const r = t.release || {};
        switch (key) {
        case "mark": {
            const gs = (t.groups || []).length ? t.groups : r.groups || [];
            return gs.length ? { cls: t.class || "", groups: gs } : t.class || "";
        }
        case "cover": return { thumb: t.thumb, class: t.class, id: r.id, title: r.title };
        case "n": return tt.multiDisc ? t.disc + "-" + Fmt.p2(t.n) : t.n;
        case "title": return t.title || "";
        case "artist": return Fmt.creditParts(t.artist || r.artist || "");
        case "release": return { text: r.title || "", target: r.id || "" };
        case "date": return r.year || "";
        case "length": return Fmt.length(t.seconds);
        }
        return "";
    }
    sortValue: function (t, key) {
        const r = t.release || {};
        if (key === "length") return Number(t.seconds) || 0;
        if (key === "n") return (Number(t.disc) || 1) * 1000 + (Number(t.n) || 0);
        if (key === "date") return String(r.year || "") + "/" + Fmt.p2(t.disc || 1) + Fmt.p2(t.n || 0);
        if (key === "title") return String(t.title || "").toLowerCase();
        if (key === "artist") return String(t.artist || r.artist || "").toLowerCase();
        if (key === "release") return String(r.title || "").toLowerCase() + "/" + Fmt.p2(t.disc || 1) + Fmt.p2(t.n || 0);
        return undefined;
    }
    // The rows to play from (those loaded, in the table's order).
    function playList() {
        const out = [];
        for (let i = 0; i < count; i++) out.push(rowAt(i));
        return out;
    }
    onActivated: (t, i) => Player.play(tt.playList(), i)
    onLinkClicked: (t, key, target) => {
        if (key === "release") Nav.open("release", target);
        else if (key === "artist") Nav.open("artist", target);
    }
    onMenuRequested: (t, i, at, x, y) => Nav.trackMenu(t, tt.playList(), at, x, y)
}
