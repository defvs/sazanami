pragma Singleton
import QtQuick
import QtCore
import net.sazanami.app

// Where the window is: the tab; the Library's search, chip, filters and sort, its page and their history. Windows
// (review, download, text, questions) are asked for through the signals; the shell opens them.
QtObject {
    id: n

    property int tab: 0

    // ---- The Library ----

    property string query: ""
    // "all", "users", "releases", "tracks", "artists" (a chip toggles: clicking the one shown goes back to all).
    property string category: "all"
    property bool filtersShown: store.filters
    onFiltersShownChanged: store.filters = filtersShown
    // Classes shown and `trusted` (what trusted users alone bring shown), kept across restarts; kinds shown, formats
    // left out ("16/44.1" …: the formats come from the node), years (0: any).
    property var classes: ({ net: true, shared: true, unshared: true, own: true, trusted: true })
    onClassesChanged: {
        const j = JSON.stringify(classes);
        if (store.classes !== j) store.classes = j;
    }
    // Where releases come from: `public`, `unsigned` and each group by id, false when left out; kept across restarts.
    property var sources: ({})
    onSourcesChanged: {
        const j = JSON.stringify(sources);
        if (store.sources !== j) store.sources = j;
    }
    property var kinds: ({ cd: true, digital: true, vinyl: true, cassette: true })
    property var formatsOff: ({})
    property int yearFrom: 0
    property int yearTo: 0
    // "relevance", "date", "title", "artist".
    property string sort: "relevance"
    property bool desc: false
    // The formats the node has (from the last search), for the filter pane.
    property var formats: []

    // The page shown over the results: {kind: "release" | "artist" | "user", id}, or null for the results.
    property var page: null
    property var back: []
    property var forward: []

    property Settings store: Settings {
        category: "library"
        property bool filters: true
        property string classes: ""
        property string sources: ""
        // Once the stored values are read.
        Component.onCompleted: {
            n.classes = n.readClasses(classes);
            try { n.sources = JSON.parse(sources || "{}") || {}; } catch (e) {}
        }
    }

    readonly property var classOrder: ["net", "local", "shared", "unshared", "own"]
    // The filter pane's Show group: the classes but `local` (From's "Here, unsigned"), then what trusted users alone
    // bring.
    readonly property var showOrder: ["net", "shared", "unshared", "own", "trusted"]
    // The Show group's words (for the classes, also the marks' hover text).
    readonly property var classNames: ({ net: "On the network", local: "Here, unsigned", shared: "Here, shared",
        unshared: "Here, not shared", own: "Signed by you", trusted: "From trusted users" })
    readonly property var kindOrder: ["cd", "digital", "vinyl", "cassette"]
    // The filter pane's From group: the public network, the unsigned releases here, then the groups.
    readonly property var sourceKeys: ["public", "unsigned"].concat(App.sourceGroups.map((g) => g.id))

    // The classes stored as JSON, over all shown for a class it does not hold (`trusted` too). `local` is not one: the
    // unsigned releases are a source.
    function readClasses(json) {
        const m = { net: true, shared: true, unshared: true, own: true, trusted: true };
        try {
            const s = JSON.parse(json || "{}");
            for (const k in m) if (typeof s[k] === "boolean") m[k] = s[k];
        } catch (e) {}
        return m;
    }
    function setFlag(group, key, on) {
        const m = Object.assign({}, n[group]);
        m[key] = on;
        n[group] = m;
    }
    function setFormat(f, on) {
        const m = Object.assign({}, formatsOff);
        if (on) delete m[f]; else m[f] = true;
        formatsOff = m;
    }
    function resetFilters() {
        classes = { net: true, shared: true, unshared: true, own: true, trusted: true };
        kinds = { cd: true, digital: true, vinyl: true, cassette: true };
        formatsOff = {};
        sources = {};
        yearFrom = 0;
        yearTo = 0;
    }
    readonly property bool filtered: {
        for (const k in classes) if (!classes[k]) return true;
        for (const k in kinds) if (!kinds[k]) return true;
        for (const k in formatsOff) if (formatsOff[k]) return true;
        if (sourceKeys.some((k) => sources[k] === false)) return true;
        return yearFrom > 0 || yearTo > 0;
    }

    // The filters and sort as `/api/browse` takes them (filters only when they leave something out).
    function params() {
        const p = {};
        // `trusted` goes with the classes whenever they are sent (the node leaves it out of a list without it). `local`
        // always goes: From's `unsigned` keeps or leaves out those releases.
        const cl = classOrder.filter((c) => c === "local" || classes[c]);
        // With a source left out, the sources kept go too (`public`, `unsigned`, `group:<id>`: releases with a record
        // of one).
        const src = sourceKeys.filter((k) => sources[k] !== false);
        const srcOff = src.length < sourceKeys.length;
        const from = srcOff ? src.map((k) => k === "public" || k === "unsigned" ? k : "group:" + k) : [];
        // Nothing: no source, or no class but `local` without the unsigned releases.
        const none = !src.length || (cl.length === 1 && !src.includes("unsigned"));
        if (cl.length < classOrder.length || !classes.trusted || srcOff)
            p.show = none ? "none" : cl.concat(classes.trusted ? ["trusted"] : [], from).join(",");
        const ki = kindOrder.filter((k) => kinds[k]);
        if (ki.length < kindOrder.length) p.type = ki.length ? ki.join(",") : "none";
        const off = Object.keys(formatsOff).filter((f) => formatsOff[f]);
        if (off.length) {
            const on = formats.filter((f) => !formatsOff[f]);
            p.format = on.length ? on.join(",") : "none";
        }
        if (yearFrom > 0) p.from = yearFrom;
        if (yearTo > 0) p.to = yearTo;
        if (sort !== "relevance") p.sort = sort;
        if (desc && sort !== "relevance") p.desc = "true";
        return p;
    }

    function same(a, b) { return (!a && !b) || (!!a && !!b && a.kind === b.kind && a.id === b.id); }
    // Called before the page or the search changes: a page made by the change asks for its data at once, and its
    // answer must not count as one for the page left.
    function moved() { App.gen++; }
    function open(kind, id) {
        const to = { kind: kind, id: id };
        tab = 0;
        if (same(page, to)) return;
        moved();
        back = back.concat([page]);
        forward = [];
        page = to;
    }
    // The results (the search, the chips) instead of a page.
    function results() {
        tab = 0;
        if (page === null) return;
        moved();
        back = back.concat([page]);
        forward = [];
        page = null;
    }
    // The start screen: no page, no search, no chip. Back returns to the page left.
    readonly property bool atHome: page === null && query === "" && category === "all"
    function home() {
        tab = 0;
        if (atHome) return;
        moved();
        if (page !== null) {
            back = back.concat([page]);
            forward = [];
        }
        page = null;
        query = "";
        category = "all";
    }
    function goBack() {
        if (!back.length) return;
        tab = 0;
        moved();
        forward = [page].concat(forward);
        page = back[back.length - 1];
        back = back.slice(0, -1);
    }
    function goForward() {
        if (!forward.length) return;
        tab = 0;
        moved();
        back = back.concat([page]);
        page = forward[0];
        forward = forward.slice(1);
    }
    function search(q) {
        moved();
        query = q;
        results();
    }
    function showCategory(c) {
        moved();
        category = category === c ? "all" : c;
        results();
    }
    // Clears the history (another node, another identity).
    function reset() {
        moved();
        page = null;
        back = [];
        forward = [];
        query = "";
        category = "all";
        tab = 0;
    }

    // ---- Windows and menus (the shell opens them) ----

    // The review of an import (`id` from `POST /api/import`): Sign, Edit, a dropped folder or ZIP.
    signal reviewRequested(string importId)
    // The download window for a release (`trackIds`: pcm ids, empty for the whole release); with `releaseId` "",
    // tracks of several releases: `trackIds` then holds track rows (`pcm_id`, `release.id`).
    signal downloadRequested(string releaseId, var trackIds)
    // File → Import…
    signal importRequested()
    // A text file of a release (a log, a cue): its release and path.
    signal textRequested(string releaseId, string path)
    // "Add an identity".
    signal addIdentityRequested()
    // A question: its title, the default button's text, what it runs, and a line under the title ("" for none).
    signal confirm(string heading, string okText, var accept, string detail)
    // The context menus: a release row, and a track row with the rows to play from; opened at (x, y) in `at`, or at
    // the mouse when `at` is null.
    signal releaseMenu(var release, var at, real x, real y)
    signal trackMenu(var track, var playList, var at, real x, real y)
    signal focusSearch()
    // The library changed (an import signed, a download done): lists and pages load again.
    signal changed()
    // The main window closes: the other windows close with it.
    signal closeAll()
    // The Downloads tab, with this job selected.
    signal jobShown(string jobId)
    // The Settings tab at a section.
    signal settingsSection(string section)
    // File → New Group… and Join Group… (`link`: an invite link to fill in, or "").
    signal newGroupRequested()
    signal joinGroupRequested(string link)

    // Imports a folder or ZIP on the node's machine and opens its review.
    function importPath(path) {
        App.send("/api/import", { path: path }, (v) => n.reviewRequested(String(v.id)),
            (m) => n.confirm("Could not import " + path, "OK", null, m));
    }
    function review(importId) { reviewRequested(String(importId)); }
    // Sign… (a release here, unsigned: its folder or ZIP) and Edit… (an own release: its record) open a review.
    function signRelease(r) {
        App.send("/api/import", { path: r.path }, (v) => n.reviewRequested(String(v.id)),
            (m) => n.confirm("Could not open " + (r.title || r.path), "OK", null, m));
    }
    function editRelease(r) {
        App.send("/api/import", { record: r.record }, (v) => n.reviewRequested(String(v.id)),
            (m) => n.confirm("Could not open " + (r.title || ""), "OK", null, m));
    }
    // Ticked track rows: the download window for their release, or for several releases.
    function downloadTracks(rows) {
        if (!rows || !rows.length) return;
        const rel = rows[0].release ? rows[0].release.id : "";
        if (rel !== "" && rows.every((t) => t.release && t.release.id === rel)) downloadRequested(rel, rows.map((t) => t.pcm_id));
        else downloadRequested("", rows);
    }
    function ask(heading, okText, accept, detail) { confirm(heading, okText, accept, detail || ""); }
}
