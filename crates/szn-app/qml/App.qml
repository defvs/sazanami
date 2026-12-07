pragma Singleton
import QtQuick
import QtCore
import net.sazanami.app

// The app's state: the connection, the node's status and identities, which identity signing actions act as, the
// app's own settings, and requests to the daemon.
//
// Everything that comes from the node (titles, names, paths, logs, notes) is shown through PText and the components
// built on it: it comes from other peers and may hold markup.
QtObject {
    id: app

    // ---- Connection ----

    readonly property string state: Backend.state
    readonly property bool connected: state === "connected"
    // Status and identities are loaded: the window can show the node.
    property bool ready: false
    // The first-start setup goes on after the node it made is connected (Setup.qml).
    property bool inSetup: false
    property string bootError: ""
    // `/api/status`, polled while connected (the status line's peers and rates).
    property var status: null
    property var identities: []
    // What the status line shows until clicked: news (`say`) or an error no view took care of (`fail`).
    property string message: ""
    property bool messageBad: false
    function say(m) { message = m || ""; messageBad = false; }
    function fail(m) { message = m || ""; messageBad = true; }

    onConnectedChanged: if (connected) boot(); else ready = false

    function boot() {
        ready = false;
        bootError = "";
        message = "";
        let st = null, ids = null, gs = null;
        const both = () => {
            if (!st || !ids || !gs) return;
            status = st;
            identities = ids.identities;
            groups = gs;
            const saved = store.value("as/" + mainKey(), "");
            actAs = saved && local(saved) && saved !== mainKey() ? saved : "";
            ready = true;
        };
        call("/api/status", undefined, (v) => { st = v; both(); }, (m) => { bootError = m; }, true);
        call("/api/identities", undefined, (v) => { ids = v; both(); }, (m) => { bootError = m; }, true);
        // A node without groups (or one that knows none) starts the app as before.
        call("/api/groups", undefined, (v) => { gs = v.groups || []; both(); }, () => { gs = []; both(); }, true);
    }

    function reloadIdentities(done) {
        call("/api/identities", undefined, (v) => {
            identities = v.identities;
            if (actAs && !local(actAs)) setAs("");
            if (done) done();
        }, undefined, true);
    }

    // The status, every 2 s while connected: the status line, and a node that stops is noticed.
    property Timer poll: Timer {
        interval: 2000
        repeat: true
        running: app.connected && app.ready
        onTriggered: app.call("/api/status", undefined, (v) => { app.status = v; }, () => {}, true)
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
    }

    property Settings store: Settings { category: "node" }

    // ---- Private groups ----

    // `GET /api/groups`: the groups this node founded, is in, is joining, or was refused or removed from. Most nodes
    // have none, and then the app shows nothing of groups but File → New Group… and Join Group….
    property var groups: []
    readonly property bool hasGroups: groups.length > 0
    // A group by id (a summary of `/api/groups`), or null.
    function group(id) { return id ? groups.find((g) => g.id === id) || null : null; }
    function groupName(id) { const g = group(id); return g ? g.name || "" : ""; }
    // The groups the node is in (not joining, refused or removed): those records can be signed for and folders shared
    // with.
    function joinedGroups() { return groups.filter((g) => g.state === "joined"); }
    // The groups whose records the node holds (the filter pane's From): joined, or removed from and not left yet.
    readonly property var sourceGroups: groups.filter((g) => g.state === "joined" || g.state === "removed")
    // The groups of a row (`[{id, name}]` or ids) as names.
    function groupNames(list) {
        return (list || []).map((x) => typeof x === "object" && x ? x.name || groupName(x.id) : groupName(x)).filter((n) => n);
    }
    // Whom a library folder (a row of `GET /api/library`) is shared with: "Everyone", its groups' names, both, or
    // "Nobody".
    function sharedWith(f) {
        if (!f) return "";
        const names = (f.shared ? ["Everyone"] : []).concat(groupNames(f.groups));
        return names.length ? names.join(", ") : "Nobody";
    }
    // The status lists the groups with their state and members online: when that changes (a join goes through, a
    // member is removed or comes online), the groups are read again.
    property string groupsSeen: ""
    onStatusChanged: {
        const j = JSON.stringify(status && status.groups || []);
        if (j === groupsSeen) return;
        groupsSeen = j;
        if (ready) reloadGroups();
    }
    function reloadGroups(done) {
        call("/api/groups", undefined, (v) => { groups = v.groups || []; if (done) done(); }, () => {}, true);
    }

    // ---- The app's own settings ----

    // "Keep sharing when the window is closed", per data folder: closing the window leaves the node running (and the
    // app in the tray when there is one); File → Quit stops both.
    readonly property string folderKey: Backend.dataDir.replace(/[\\/:]+/g, "_")
    property bool keepSharing: store.value("keep/" + folderKey, "false") === "true"
    function setKeepSharing(on) {
        keepSharing = !!on;
        store.setValue("keep/" + folderKey, keepSharing ? "true" : "false");
    }
    // The setting was chosen (in Settings or at the first close, which asks): later closes do not ask.
    function keepAsked() { return store.value("keep/" + folderKey, "") !== ""; }
    // The local node was left running by this app when its window closed: the next app that closes with the
    // setting off stops it, as if it had started it.
    function leftRunning() { return store.value("left/" + folderKey, "false") === "true"; }
    function setLeftRunning(on) { store.setValue("left/" + folderKey, on ? "true" : "false"); }

    // What happens to the local node as the app ends: "close" (the window closed) or "quit" (File → Quit: the node
    // stops too). Returns whether the app lives on in the tray.
    function ending(how, tray) {
        // Quit stops the node the app started, or one it left running earlier; a node started another way (a
        // service) is left alone.
        if (how === "quit") {
            if (connected && leftRunning()) Backend.onExit("stop");
            else Backend.onExit("stop-started");
            if (connected) setLeftRunning(false);
            return false;
        }
        if (keepSharing && connected) {
            Backend.onExit("leave");
            setLeftRunning(true);
            return !!tray;
        }
        if (connected && leftRunning()) {
            Backend.onExit("stop");
            setLeftRunning(false);
        } else Backend.onExit("stop-started");
        return false;
    }

    // ---- Requests ----

    // Bumped when the Library shows another page or search (Nav): answers to requests made for an earlier one are
    // dropped, unless made with `keep`.
    property int gen: 0
    property int seq: 0
    property var pending: ({})
    // Requests not answered yet.
    property int inflight: 0

    // A request: `body` undefined for a GET, an object for a POST. `ok(value)` or `fail(message, status)` is called
    // with the answer; without `fail`, the status line shows the error. Without `keep`, nothing is called when the
    // Library moved to another page meanwhile.
    function call(p, body, ok, fail, keep) {
        const id = ++seq;
        pending[id] = { ok: ok, fail: fail, gen: gen, keep: !!keep };
        inflight++;
        Backend.request(id, p, body === undefined ? "" : JSON.stringify(body));
        return id;
    }
    // For the Library's pages (dropped when the page changes).
    function get(p, ok, fail) { return call(p, undefined, ok, fail); }
    function post(p, body, ok, fail) { return call(p, body, ok, fail); }
    // For everything else (windows, other tabs): always answered.
    function fetch(p, ok, fail) { return call(p, undefined, ok, fail, true); }
    function send(p, body, ok, fail) { return call(p, body, ok, fail, true); }

    // The same as a promise (never settled when the Library moved meanwhile).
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
                Backend.connectLocal();
                return;
            }
            if (status === 0 && app.connected) Backend.connectLocal();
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

    // An error no view took care of.
    signal failed(string message)
    onFailed: (m) => fail(m)

    // URL query text from an object; empty, null, undefined and false values are left out.
    function url(p, params) {
        const parts = [];
        for (const k in params || {}) {
            const v = params[k];
            if (v === null || v === undefined || v === "" || v === false) continue;
            parts.push(encodeURIComponent(k) + "=" + encodeURIComponent(String(v)));
        }
        return parts.length ? p + "?" + parts.join("&") : p;
    }
    // `GET /api/release/{id}` for a page id: a release id, or "<id>?record=<entry>" for another record of it.
    function releaseUrl(id) {
        const s = String(id || "");
        const i = s.indexOf("?record=");
        const base = i < 0 ? s : s.slice(0, i);
        return url("/api/release/" + encodeURIComponent(base), Object.assign({ record: i < 0 ? "" : s.slice(i + 8) }, asParam()));
    }

    // ---- Questions (the first-start setup's dialog) ----

    // The question dialog (set by the setup).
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

    function authorName(a) { return a ? (a.name || a.fp || "") : ""; }
    function isKey(k) { return /^szn1[0-9a-z]{8,200}$/.test(k || ""); }
    function isHex(h) { return /^[0-9a-f]{8,64}$/.test(h || ""); }

    // ---- Formatting (the setup's; Fmt has the rest) ----

    function size(n) { return Fmt.size(n); }
    function count(n) { return String(n).replace(/\B(?=(\d{3})+(?!\d))/g, ","); }
    function length(frames, rate) {
        if (!frames || !rate) return "";
        return Fmt.length(frames / rate);
    }
    function day(ms) { return Fmt.day(ms); }
    function plural(n, one, many) { return Fmt.plural(n, one, many); }
    // The last name of a local path (on Windows, `\` separates names too).
    function baseName(path) { return (path || "").split(Qt.platform.os === "windows" ? /[\/\\]/ : "/").filter((s) => s).pop() || path || ""; }

    readonly property var kinds: ({ cd: "CD", digital: "Digital", vinyl: "Vinyl", cassette: "Cassette" })
    readonly property var roles: ({ log: "Log", cue: "Cue", playlist: "Playlist", cover: "Cover", scan: "Scan", booklet: "Booklet", other: "Other", audio: "Audio", tags: "Tags", thumb: "Thumbnail" })
}
