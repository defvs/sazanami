pragma Singleton
import QtQuick
import QtCore
import net.sazanami.app

// The app's state: the connection, the node's identities, which one signing actions act as, the page shown and its
// history, and requests to the daemon.
//
// Everything that comes from the node (titles, names, paths, logs, notes) is shown through PText and the other
// plain-text components: it comes from other peers and may hold markup.
QtObject {
    id: app

    // ---- Connection ----

    readonly property string state: Backend.state
    readonly property bool connected: state === "connected"
    readonly property bool remote: Backend.remote !== ""
    // Status and identities are loaded: pages can be shown.
    property bool ready: false
    property bool loggedOut: false
    // The first-start setup goes on after the node it made is connected (Setup.qml).
    property bool inSetup: false
    property string bootError: ""
    property var status: null
    property var identities: []

    onConnectedChanged: if (connected) boot(); else ready = false

    function boot() {
        ready = false;
        loggedOut = false;
        bootError = "";
        let st = null, ids = null;
        const both = () => {
            if (!st || !ids) return;
            status = st;
            identities = ids.identities;
            const saved = store.value("as/" + mainKey(), "");
            actAs = saved && local(saved) && saved !== mainKey() ? saved : "";
            ready = true;
            go("/", true);
        };
        call("/api/status", undefined, (v) => { st = v; both(); }, (m) => { bootError = m; }, true);
        call("/api/identities", undefined, (v) => { ids = v; both(); }, (m) => { bootError = m; }, true);
    }

    function reloadIdentities(done) {
        call("/api/identities", undefined, (v) => {
            identities = v.identities;
            if (actAs && !local(actAs)) setAs("");
            if (done) done();
        }, undefined, true);
    }

    // ---- Identities ----

    // The identity signing actions act as ("" for the node's main one).
    property string actAs: ""

    function mainKey() { return identities.length ? identities[0].key : ""; }
    function asKey() { return actAs || mainKey(); }
    function asParam() { return actAs ? { as: actAs } : {}; }
    function withAs(b) { return actAs ? Object.assign({ as: actAs }, b) : b; }
    function local(key) { return identities.find((i) => i.key === key) || null; }
    function actingName() { const i = local(asKey()); return i ? (i.name || i.fp) : ""; }
    // A button label for a signing action: "Sign", or "Sign as <name>" when acting as another identity.
    function signing(verb) { return actAs ? verb + " as " + actingName() : verb; }

    function setAs(key) {
        actAs = key && key !== mainKey() ? key : "";
        store.setValue("as/" + mainKey(), actAs);
        refresh();
    }

    property Settings store: Settings { category: "node" }

    // ---- Pages ----

    // The page shown: a path ("/", "/release/<id>", …) and its query.
    property string path: "/"
    property var query: ({})
    property string route: "/"
    property var past: []
    property var future: []
    // Bumped on every page change: answers to requests made for an earlier page are dropped.
    property int gen: 0
    // Set by the page shown.
    property string title: ""
    signal refreshed()

    function parse(r) {
        const i = r.indexOf("?");
        const p = i < 0 ? r : r.slice(0, i);
        const q = {};
        if (i >= 0) {
            for (const part of r.slice(i + 1).split("&")) {
                if (!part) continue;
                const j = part.indexOf("=");
                const k = decodeURIComponent(j < 0 ? part : part.slice(0, j));
                q[k] = j < 0 ? "" : decodeURIComponent(part.slice(j + 1).replace(/\+/g, " "));
            }
        }
        return { path: p || "/", query: q };
    }

    function show(r) {
        const x = parse(r);
        title = "";
        route = r;
        query = x.query;
        path = x.path;
        // Last: the shell shows the page on this change.
        gen++;
    }

    // Shows a page; `replace` replaces the current one in the history.
    function go(r, replace) {
        if (r === route && !replace) { refresh(); return; }
        if (!replace) { past = past.concat([route]); future = []; }
        show(r);
    }
    function goBack() {
        if (!past.length) return;
        future = [route].concat(future);
        const r = past[past.length - 1];
        past = past.slice(0, -1);
        show(r);
    }
    function goForward() {
        if (!future.length) return;
        past = past.concat([route]);
        const r = future[0];
        future = future.slice(1);
        show(r);
    }
    // Loads the page shown again.
    function refresh() { refreshed(); }

    function tabOf(p) {
        if (p.startsWith("/files") || p.startsWith("/import")) return "files";
        if (p.startsWith("/downloads")) return "downloads";
        if (p.startsWith("/following") || p.startsWith("/key")) return "following";
        if (p.startsWith("/identity")) return "identity";
        if (p.startsWith("/search")) return "search";
        return "library";
    }

    function url(p, params) {
        const parts = [];
        for (const k in params || {}) {
            const v = params[k];
            if (v === null || v === undefined || v === "" || v === false) continue;
            parts.push(encodeURIComponent(k) + "=" + encodeURIComponent(String(v)));
        }
        return parts.length ? p + "?" + parts.join("&") : p;
    }

    // ---- Requests ----

    property int seq: 0
    property var pending: ({})
    // Requests not answered yet.
    property int inflight: 0

    // A request: `body` undefined for a GET, an object for a POST. `ok(value)` or `fail(message, status)` is called
    // with the answer, unless the page changed meanwhile (`keep`: call it anyway).
    function call(p, body, ok, fail, keep) {
        const id = ++seq;
        pending[id] = { ok: ok, fail: fail, gen: gen, keep: !!keep };
        inflight++;
        Backend.request(id, p, body === undefined ? "" : JSON.stringify(body));
        return id;
    }
    function get(p, ok, fail) { return call(p, undefined, ok, fail); }
    function post(p, body, ok, fail) { return call(p, body, ok, fail); }

    // The same as a promise (never settled when the page changed meanwhile).
    function req(p, body) {
        return new Promise((resolve, reject) => call(p, body, resolve, (m, s) => reject({ message: m, status: s })));
    }

    property Connections replies: Connections {
        target: Backend
        function onReply(id, status, body) {
            const r = app.pending[id];
            delete app.pending[id];
            if (!r) return;
            app.inflight--;
            let v = null;
            try { v = JSON.parse(body); } catch (e) { v = null; }
            if (status === 401) {
                if (app.remote) app.loggedOut = true;
                else Backend.connectLocal();
                return;
            }
            if (status === 0 && !app.remote && app.connected) Backend.connectLocal();
            if (!r.keep && r.gen !== app.gen) return;
            if (status >= 200 && status < 300) {
                if (r.ok) r.ok(v);
            } else {
                const msg = (v && typeof v.error === "string" && v.error) ? v.error : (status === 0 ? "The node does not answer." : "The node answered " + status + ".");
                if (r.fail) r.fail(msg, status);
                else app.failed(msg);
            }
        }
    }

    // An error no page took care of.
    signal failed(string message)

    // ---- Questions ----

    // The question dialog (set by the shell).
    property var asker: null

    // Asks a question: `buttons` {label, value, primary, danger}; `done(value)`, null on Escape.
    function ask(title, buttons, done) {
        if (asker) asker.ask(title, buttons, done);
    }
    // Asks yes or no: `done()` runs on yes.
    function confirm(title, yes, done, danger, no) {
        ask(title, [{ label: yes, value: true, primary: !danger, danger: !!danger }, { label: no || "Cancel", value: false }],
            (v) => { if (v === true) done(); });
    }

    // ---- Names ----

    // Names of the keys seen in answers, for lists that give keys only.
    property var names: ({})
    function remember(a) {
        if (a && a.key && (a.name || a.fp)) names[a.key] = a;
    }
    function rememberAll(list) { for (const a of list || []) if (a && a.key && !names[a.key]) names[a.key] = a; }
    function authorName(a) { return a ? (a.name || a.fp || "") : ""; }
    function isKey(k) { return /^szn1[0-9a-z]{8,200}$/.test(k || ""); }
    function isHex(h) { return /^[0-9a-f]{8,64}$/.test(h || ""); }

    // ---- Formatting ----

    function size(n) {
        if (n === null || n === undefined) return "";
        const u = ["B", "KB", "MB", "GB", "TB"];
        let x = n, i = 0;
        while (x >= 1000 && i < u.length - 1) { x /= 1000; i++; }
        return (i === 0 ? String(x) : x.toFixed(x < 10 ? 1 : 0)) + " " + u[i];
    }
    function count(n) { return String(n).replace(/\B(?=(\d{3})+(?!\d))/g, ","); }
    // What a key uses of its quota, on the measure closest to the limit: 812 MB of 1 GB.
    function quotaText(q) {
        if (q.measure === "entries") return count(q.used) + " of " + count(q.of) + " entries";
        if (q.measure === "per_day") return count(q.used) + " of " + count(q.of) + " entries in one day";
        return size(q.used).replace(".0 ", " ") + " of " + size(q.of).replace(".0 ", " ");
    }
    function length(frames, rate) {
        if (!frames || !rate) return "";
        const s = Math.round(frames / rate);
        return Math.floor(s / 60) + ":" + String(s % 60).padStart(2, "0");
    }
    function day(ms) {
        if (!ms) return "";
        const d = new Date(ms);
        return isNaN(d) ? "" : d.toISOString().slice(0, 10);
    }
    // (Not `short`: Qt 6.8 still takes it for a reserved word.)
    function shortId(hex) { return (hex || "").slice(0, 12); }
    function plural(n, one, many) { return n + " " + (n === 1 ? one : many); }
    // The last name of a local path (on Windows, `\` separates names too).
    function baseName(path) { return (path || "").split(Qt.platform.os === "windows" ? /[\/\\]/ : "/").filter((s) => s).pop() || path || ""; }

    readonly property var kinds: ({ cd: "CD", digital: "Digital", vinyl: "Vinyl", cassette: "Cassette" })
    readonly property var roles: ({ log: "Log", cue: "Cue", playlist: "Playlist", cover: "Cover", scan: "Scan", booklet: "Booklet", other: "Other", audio: "Audio", tags: "Tags", thumb: "Thumbnail" })
    readonly property var noteKinds: ({ preferred: "Preferred", bad_rip: "Bad rip", metadata: "Corrections", same_release: "Same release", comment: "Comment" })
    readonly property var rippers: ({ Eac: "EAC", Xld: "XLD", Whipper: "whipper" })
    readonly property var fields: ({ ALBUM: "Title", ALBUMARTIST: "Artist", DATE: "Date", CATALOGNUMBER: "Catalog", LABEL: "Label", EVENT: "Event", TITLE: "Title", ARTIST: "Artist" })

    // Words explained where they appear.
    readonly property var terms: ({
        version: ["Version", "One exact set of audio, identified by hashes of the audio itself. Two rips that differ by one sample are two versions."],
        record: ["Record", "A signed description of a release by one person: names, files and log. Several people can sign records of one version."],
        trusted: ["Trusted", "Trusted by someone you follow. Their releases count for you; their own trusts reach no further."],
        unknown: ["Unknown", "Neither followed by you nor trusted by anyone you follow."]
    })
}
