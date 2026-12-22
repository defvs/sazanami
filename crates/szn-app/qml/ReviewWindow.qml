pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import net.sazanami.app

// The review before signing, in its own window: what was found in the files, the release's fields, its files (to
// drop or keep) and the tags of each audio file. For one of your releases (Edit) it opens filled in and signs a record
// that replaces the old one. The node holds the draft (`/api/import/{id}`): every change goes to it as it is made,
// one request at a time, and what it answers is what the window shows. Closing the window leaves the import on the
// node (nothing is signed).
Win {
    id: w
    objectName: "review-window"
    width: 1060
    height: 760
    minimumWidth: 640
    minimumHeight: 480
    title: w.rel.title || (w.v ? w.baseName(w.v.path) : "") || "Review"

    property string importId: ""
    // The import and its tags as the node has them (`GET /api/import/{id}`, `GET /api/import/{id}/tags`).
    property var v: null
    property var tv: null
    // Edit: the record being replaced (its author, date and cover), from `GET /api/show/{entry}`.
    property var old: null
    property string loadError: ""
    // What went wrong with the last change or with signing.
    property string actError: ""
    // What the node said of the last tag change (it takes all of a change or none of it).
    property string tagError: ""
    property bool signing: false
    property string signAs: ""
    // Whom the record is signed for: "" everyone, else a group's id (only once the node has a group).
    property string signFor: ""
    // Answers for an import opened before are dropped.
    property int gen: 0
    // Requests that change the draft run one at a time, in order: functions taking `done`.
    property var queue: []
    property bool working: false
    // The draft as it was when it first became ready (for "Sign replacement", which needs a change), by import.
    property var snap: null
    property string snapOf: ""
    // Opened and not read yet.
    property bool fresh: false
    // The import whose values the fields show.
    property string fieldsOf: ""
    // Field values typed and not sent yet, by key.
    property var pendingSet: ({})
    // Tags changed here, by path: [[name, value], …]; and the paths not sent yet.
    property var work: ({})
    property var tagDirty: ({})
    // Bumped by every change made here, for the bindings that read `pendingSet`, `work` and `tagDirty`.
    property int trev: 0
    property alias tabs: tabBar
    property alias filesTable: filesTable
    property alias tagsTable: tagsTable
    property alias tagList: tagList
    property alias share: shareBox

    readonly property var rel: w.v && w.v.release ? w.v.release : ({})
    readonly property bool ready: !!w.v && w.v.state === "ready"
    readonly property bool editing: !!w.v && !!w.v.edit
    readonly property string failure: w.loadError !== "" ? w.loadError
        : (w.v && w.v.state === "failed" ? (w.v.error || "The import failed.") : "")
    readonly property bool blocked: !!w.v && !!w.v.blocked
    readonly property bool digital: w.rel.kind === "digital"
    readonly property var fileMap: {
        const m = {};
        for (const f of (w.v ? w.v.files || [] : [])) if (f.path) m[f.path] = f;
        return m;
    }
    readonly property var tagMap: {
        const m = {};
        for (const f of (w.tv ? w.tv.files || [] : [])) if (f.path) m[f.path] = f;
        return m;
    }
    readonly property var formatOf: {
        const m = {};
        for (const p in w.tagMap) m[p] = w.tagMap[p].format || "";
        return m;
    }
    // Most serious first; the node's order within a severity.
    readonly property var findings: {
        const order = { blocking: 0, warning: 1, highlight: 2, info: 3 };
        const list = w.v ? (w.v.findings || []).map((f, i) => ({ f: f, i: i })) : [];
        list.sort((a, b) => ((order[a.f.severity] ?? 4) - (order[b.f.severity] ?? 4)) || a.i - b.i);
        return list.map((x) => x.f);
    }
    // Listed one per row: problems (blocking, warning) first, then notes. The node's "highlight" is something to look
    // at before sharing (a user name or an e-mail address in a log or a tag), not good news: those fold into one line
    // that Show opens, the same text in the same file once (a log names its ripper's user name on every track).
    readonly property var problems: w.findings.filter((f) => f.severity === "blocking" || f.severity === "warning")
    readonly property var notes: w.findings.filter((f) => !["blocking", "warning", "highlight"].includes(f.severity))
    readonly property var personal: {
        const seen = new Set();
        const out = [];
        for (const f of w.findings) {
            const k = (f.file || "") + "\n" + (f.message || "");
            if (f.severity === "highlight" && !seen.has(k)) {
                seen.add(k);
                out.push(f);
            }
        }
        return out;
    }
    property bool showPersonal: false
    readonly property var sevIcon: ({ blocking: "error", warning: "warning", highlight: "info", info: "info" })
    readonly property var sevColor: ({ blocking: Theme.bad, warning: Theme.warn, highlight: Theme.warn, info: Theme.link })
    readonly property int discCount: w.v ? new Set((w.v.tracks || []).map((t) => t.disc)).size : 0
    readonly property bool writeFixes: !!w.tv && w.tv.write_tag_fixes !== false
    // Rows of the tables: paths, set only when the list itself changes (the cells follow the node's answers).
    property var filePaths: []
    property var tagPaths: []

    // "CD · 12 tracks, 48 min · FLAC 16/44.1".
    readonly property string facts: {
        if (!w.v || !w.v.tracks) return "";
        const tracks = w.v.tracks;
        let secs = 0;
        const formats = [];
        for (const t of tracks) {
            if (t.rate) secs += (Number(t.frames) || 0) / t.rate;
            const f = [w.formatOf[t.file] || "", Fmt.format(t.bits, t.rate)].filter((x) => x).join(" ");
            if (f && !formats.includes(f)) formats.push(f);
        }
        return [Fmt.kind(w.rel.kind), Fmt.trackFacts({ discs: w.discCount, tracks: tracks.length, seconds: secs }),
            formats.join(", ")].filter((x) => x).join(" · ");
    }
    readonly property string coverBlob: {
        const f = (w.rel.files || []).find((x) => x.role === "cover" && !x.dropped && !!x.blob);
        if (f) return f.blob;
        return w.old && w.old.thumb ? w.old.thumb : "";
    }
    // The release fields and their names; the store for a digital release only.
    readonly property var fieldKeys: [["title", "Title"], ["artist", "Artist"], ["date", "Date"], ["label", "Label"],
        ["catalog", "Catalog number"], ["event", "Event"], ["folder", "Folder"]].concat(w.digital ? [["store", "Store"]] : [])
    // `w.v` is read again here: `ready` may not have followed it yet when the window is reset.
    readonly property bool canDiscard: w.ready && !!w.v && !w.editing && !!w.v.sharing && w.v.sharing.library === false
    readonly property bool canSign: w.ready && !w.signing && !w.blocked && (!w.editing || w.dirty)
    readonly property bool dirty: {
        void w.trev;
        if (!w.snap || !w.ready || !w.tv) return false;
        return JSON.stringify(w.state()) !== JSON.stringify(w.snap);
    }
    readonly property var choices: App.identities.map((i) => [i.key, i.name || Fmt.groups(i.fp)])
    readonly property var audiences: [["", "Everyone"]].concat(App.joinedGroups().map((g) => [g.id, g.name]))
    // Whom the library folder holding the release is shared with (`shared_with`), or null when none holds it.
    readonly property var sharedWith: w.v ? w.v.shared_with || null : null
    // The groups that folder is shared with when it is not shared with everyone.
    readonly property var folderGroups: w.sharedWith && !w.sharedWith["public"] ? w.sharedWith.groups || [] : []
    // The library folders (`GET /api/library`): the deepest one holding the release is the one shared with a group.
    property var libFolders: []
    readonly property var holder: {
        const p = w.v ? String(w.v.path || "") : "";
        let best = null;
        for (const f of w.libFolders)
            if (p === f.path || p.startsWith(f.path.replace(/[\\/]+$/, "") + (Qt.platform.os === "windows" ? "\\" : "/")))
                if (!best || f.path.length > best.path.length) best = f;
        return best;
    }
    // What the share box offers before signing: {text, body} (`POST /api/library/add`), or null.
    readonly property var shareOffer: {
        if (!w.ready || !w.v || w.editing) return null;
        const s = w.v.sharing;
        if (!w.signFor) {
            if (!s) return null;
            const n = Number(s.others) || 0;
            return { body: { path: s.folder, shared: true, scan: true },
                text: s.library ? "Share the library folder " + s.folder
                    : "Add " + s.folder + " to the library and share it"
                        + (n > 0 ? ", with the " + Fmt.plural(n, "other file or folder", "other files and folders") + " in it" : "") };
        }
        // For a group: the group needs the folder shared with it to fetch the audio.
        const name = App.groupName(w.signFor);
        if (w.sharedWith && (w.sharedWith.groups || []).includes(w.signFor)) return null;
        if (w.holder) return { body: { path: w.holder.path, shared: !!w.holder.shared, groups: (w.holder.groups || []).concat([w.signFor]), scan: true },
            text: "Share the library folder " + w.holder.path + " with " + name };
        if (!s || s.library) return null;
        const n = Number(s.others) || 0;
        return { body: { path: s.folder, shared: false, groups: [w.signFor], scan: true },
            text: "Add " + s.folder + " to the library and share it with " + name
                + (n > 0 ? ", with the " + Fmt.plural(n, "other file or folder", "other files and folders") + " in it" : "") };
    }
    // Who cannot download the release once signed, its folder not shared with them: the sentence (the words of
    // `szn import`), or "". Not in Edit, which has no share box: the folder it reads may be one of several holding
    // the release, and the release page says how it is shared.
    readonly property string unshared: {
        if (!w.ready || !w.v || w.editing) return "";
        if (w.signFor) {
            if (w.sharedWith && (w.sharedWith.groups || []).includes(w.signFor)) return "";
            return "Members of " + App.groupName(w.signFor) + " cannot download this release: its folder is not shared with the group.";
        }
        const s = w.v.sharing;
        if (!s) return "";
        return s.library ? "The library folder " + s.folder + " is not shared: others cannot download this release."
            : s.folder + " is not in a library folder: others cannot download this release.";
    }
    // The findings shown before their box scrolls: five; in a short window three at most, fewer when the Release tab
    // would not have room for its fields and a two-line comment.
    readonly property int findRows: {
        if (w.height >= 700) return 5;
        const first = inputs.count > 0 ? inputs.itemAt(0) : null;
        const release = w.fieldKeys.length * ((first ? first.implicitHeight : 25) + fieldGrid.rowSpacing) + 44 + 20;
        const gap = content.spacing;
        const shown = (x) => x.visible ? x.height + gap : 0;
        // The margins, the header, the tab bar and the Release tab, what shows below it and the box's own margins.
        const rest = 24 + head.height + 3 * gap + tabBar.height + release + shown(failureText) + shown(unsharedMsg)
            + shown(shareBox) + shown(errorText) + signRow.height + 8;
        return Math.max(1, Math.min(3, Math.floor((w.height - rest) / (Theme.rowH + 2))));
    }

    function baseName(p) {
        const parts = String(p || "").split(/[\\/]+/).filter((x) => x);
        return parts.length ? parts[parts.length - 1] : "";
    }

    function openFor(id) {
        const again = String(id) === w.importId && w.snapOf === String(id);
        w.gen++;
        w.queue = [];
        w.working = false;
        fieldTimer.stop();
        tagTimer.stop();
        w.importId = String(id);
        w.fresh = true;
        w.loadError = "";
        w.actError = "";
        w.tagError = "";
        w.signing = false;
        w.pendingSet = ({});
        w.work = ({});
        w.tagDirty = ({});
        w.trev++;
        tagList.sel = -1;
        if (!again) {
            w.v = null;
            w.tv = null;
            w.old = null;
            w.snap = null;
            w.snapOf = "";
            w.filePaths = [];
            w.tagPaths = [];
            w.signAs = App.asKey();
            w.signFor = "";
            w.libFolders = [];
            w.showPersonal = false;
            tabBar.currentIndex = 0;
        }
        w.load();
        show();
        raise();
        requestActivate();
    }
    // Changes typed and not sent yet are sent as the window closes.
    onClosing: {
        w.flushFields();
        w.flushTags();
    }

    // ---- The node's answers ----

    function path(rest) { return "/api/import/" + w.importId + (rest || ""); }
    function load() {
        if (!w.importId) return;
        const g = w.gen;
        App.fetch(w.path(), (x) => { if (g === w.gen) w.took(x); }, (m) => { if (g === w.gen) w.loadError = m; });
    }
    function took(x) {
        // Its tags (and in Edit the record replaced) are read when it becomes ready, and again when it is reopened.
        const first = w.fresh || !(w.v && w.v.state === "ready" && w.v.id === x.id);
        w.v = x;
        if (x.state !== "ready" || !first) return;
        w.fresh = false;
        const g = w.gen;
        App.fetch(w.path("/tags"), (t) => { if (g === w.gen) w.tookTags(t); }, (m) => { if (g === w.gen) w.tagError = m; });
        if (x.edit && x.supersedes) {
            App.fetch("/api/show/" + x.supersedes, (s) => {
                if (g !== w.gen) return;
                w.old = s && s.records ? s.records[x.supersedes] || null : null;
                if (w.old && w.old.author && w.old.author.key) w.signAs = w.old.author.key;
                // A replacement is for whom the record was.
                const og = w.old ? w.old.group : null;
                if (w.old) w.signFor = og ? String(og.id || og) : "";
            }, () => {});
        }
        shareBox.checked = !(x.sharing && x.sharing.others > 0);
        // A release in a folder shared with one group only is signed for that group unless changed.
        const sw = x.shared_with;
        if (!x.edit) w.signFor = sw && !sw["public"] && (sw.groups || []).length === 1
            && App.joinedGroups().some((j) => j.id === sw.groups[0]) ? sw.groups[0] : "";
        if (App.hasGroups) App.fetch("/api/library", (v) => { if (g === w.gen) w.libFolders = v.folders || []; }, () => {});
    }
    function tookTags(t) {
        w.tv = t;
        if (w.snapOf !== w.importId) {
            w.snap = w.state();
            w.snapOf = w.importId;
        }
    }
    onVChanged: {
        const paths = w.v ? (w.v.files || []).filter((f) => !!f.path).map((f) => f.path) : [];
        if (JSON.stringify(paths) !== JSON.stringify(w.filePaths)) w.filePaths = paths;
        const id = w.v ? String(w.v.id) : "";
        w.loadFields(id !== w.fieldsOf);
        w.fieldsOf = id;
    }
    onTvChanged: {
        const paths = w.tv ? (w.tv.files || []).filter((f) => !!f.path).map((f) => f.path) : [];
        if (JSON.stringify(paths) !== JSON.stringify(w.tagPaths)) w.tagPaths = paths;
        if (tagsTable.current < 0 && paths.length) Qt.callLater(() => tagsTable.select(0));
    }
    Timer {
        // While the files are read.
        interval: 700
        repeat: true
        running: w.visible && !!w.v && w.v.state === "running"
        onTriggered: w.load()
    }

    // What "Sign replacement" compares: the fields, the dropped files and every file's tags.
    function state() {
        return {
            fields: w.fieldKeys.concat([["comment", ""]]).map((k) => w.fieldNow(k[0])),
            dropped: (w.v ? w.v.dropped || [] : []).slice().sort(),
            tags: w.tagPaths.map((p) => [p, w.tagsOf(p).filter((x) => x[0].trim() !== "")])
        };
    }

    // ---- Changes, in order ----

    // Every change made here has reached the node.
    function settled() {
        return !w.working && w.queue.length === 0 && !fieldTimer.running && !tagTimer.running
            && Object.keys(w.pendingSet).length === 0 && Object.keys(w.tagDirty).length === 0;
    }
    function enqueue(fn) {
        w.queue.push(fn);
        w.pump();
    }
    function pump() {
        if (w.working || w.queue.length === 0) return;
        w.working = true;
        const g = w.gen;
        const fn = w.queue.shift();
        fn(() => {
            if (g !== w.gen) return;
            w.working = false;
            w.pump();
        });
    }

    // Fields.
    // Read from `v` itself: in `onVChanged`, `rel` can still hold the import before.
    function relField(k) {
        const r = w.v && w.v.release ? w.v.release : {};
        if (k === "store") return r.digital ? r.digital.store || "" : "";
        const x = r[k];
        return x === null || x === undefined ? "" : String(x);
    }
    function fieldNow(k) { void w.trev; return w.pendingSet[k] !== undefined ? w.pendingSet[k] : w.relField(k); }
    function fieldEdited(k, text) {
        w.pendingSet[k] = text;
        w.trev++;
        fieldTimer.restart();
    }
    function flushFields() {
        fieldTimer.stop();
        if (Object.keys(w.pendingSet).length) w.enqueue((done) => w.postFields(() => done()));
    }
    function postFields(done) {
        const set = w.pendingSet;
        const keys = Object.keys(set);
        if (!keys.length) { done(true); return; }
        w.pendingSet = ({});
        const g = w.gen;
        App.send(w.path("/edit"), { set: set }, (x) => {
            if (g !== w.gen) return;
            w.actError = "";
            w.took(x);
            w.trev++;
            done(true);
        }, (m) => {
            if (g !== w.gen) return;
            w.actError = m;
            for (const k of keys) if (w.pendingSet[k] === undefined) w.pendingSet[k] = set[k];
            w.trev++;
            done(false);
        });
    }
    // The fields show the node's values, except one being typed in or not sent yet (`all`: every one, for another
    // import).
    function loadFields(all) {
        for (let i = 0; i < inputs.count; i++) {
            const it = inputs.itemAt(i);
            if (it && (all || (!it.activeFocus && w.pendingSet[it.key] === undefined))) it.text = w.relField(it.key);
        }
        if (all || (!comment.activeFocus && w.pendingSet.comment === undefined)) comment.text = w.relField("comment");
    }
    Timer {
        id: fieldTimer
        interval: 700
        onTriggered: w.flushFields()
    }

    // Files.
    function toggleDrop(p) {
        const f = w.fileMap[p];
        if (!f || f.role === "audio") return;
        const body = f.dropped ? { undrop: [p] } : { drop: [p] };
        const g = w.gen;
        w.enqueue((done) => App.send(w.path("/edit"), body, (x) => {
            if (g !== w.gen) return;
            w.actError = "";
            w.took(x);
            done();
        }, (m) => {
            if (g !== w.gen) return;
            w.actError = m;
            done();
        }));
    }
    // Shows a file in the Files tab (from a finding's link).
    function showFile(p) {
        tabBar.currentIndex = 1;
        filesTable.forceActiveFocus();
        // Once the tab is laid out, so that the row scrolls into view.
        Qt.callLater(() => filesTable.select(filesTable.rows.indexOf(p)));
    }
    function hasText(p) { return !!w.v && !!w.v.texts && !!w.v.texts[p]; }
    // A log, cue or playlist of the import in the text window, which reads it from `GET /api/import/{id}` (`texts`).
    function viewText(p) {
        if (w.hasText(p)) Nav.textRequested("import:" + w.importId, p);
    }

    // Tags.
    function nodeTags(p) {
        const f = w.tagMap[p];
        return f ? (f.tags || []).map((t) => [t.name, t.value]) : [];
    }
    function tagsOf(p) { void w.trev; return w.work[p] || w.nodeTags(p); }
    function ownTags(p) {
        if (!w.work[p]) w.work[p] = w.nodeTags(p);
        return w.work[p];
    }
    function tagsChanged(p) {
        w.tagDirty[p] = true;
        w.trev++;
        tagTimer.restart();
    }
    function setTag(p, i, which, text) {
        const t = w.ownTags(p);
        if (i >= t.length) return;
        t[i] = which === 0 ? [text, t[i][1]] : [t[i][0], text];
        w.tagsChanged(p);
    }
    function addTag(p) { w.ownTags(p).push(["", ""]); w.tagsChanged(p); }
    function removeTag(p, i) { w.ownTags(p).splice(i, 1); w.tagsChanged(p); }
    function tagValue(p, name) {
        const x = w.tagsOf(p).find((t) => t[0].toUpperCase() === name);
        return x ? x[1] : "";
    }
    // The selected tag on every audio file.
    function tagToAll(p, i) {
        const t = w.tagsOf(p)[i];
        if (!t || t[0].trim() === "") return;
        tagTimer.stop();
        w.enqueue((done) => w.postTags({ name: t[0].trim().toUpperCase(), value: t[1] }, () => done()));
    }
    function flushTags() {
        tagTimer.stop();
        if (Object.keys(w.tagDirty).length) w.enqueue((done) => w.postTags(null, () => done()));
    }
    // Sends the files changed here (and `all`, a tag for every file); then reads the draft again, whose release
    // fields, track titles and findings follow the tags.
    function postTags(all, done) {
        const paths = Object.keys(w.tagDirty);
        if (!paths.length && !all) { done(true); return; }
        const files = paths.map((p) => ({ path: p, tags: (w.work[p] || []).filter((x) => x[0].trim() !== "")
            .map((x) => ({ name: x[0].trim().toUpperCase(), value: x[1] })) }));
        w.tagDirty = ({});
        const body = { files: files };
        if (all) body.all = all;
        const g = w.gen;
        App.send(w.path("/tags"), body, (x) => {
            if (g !== w.gen) return;
            w.tagError = "";
            w.tv = x;
            // After "Set on all tracks", every file not changed here since shows the node's tags.
            if (all) for (const f of x.files || []) if (f.path && !w.tagDirty[f.path]) delete w.work[f.path];
            w.trev++;
            App.fetch(w.path(), (y) => {
                if (g !== w.gen) return;
                w.took(y);
                done(true);
            }, () => { if (g === w.gen) done(true); });
        }, (m) => {
            if (g !== w.gen) return;
            w.tagError = m;
            for (const p of paths) w.tagDirty[p] = true;
            w.trev++;
            done(false);
        });
    }
    Timer {
        id: tagTimer
        interval: 600
        onTriggered: w.flushTags()
    }

    // ---- Signing ----

    // Signing for everyone a release whose folder is shared with groups only asks first.
    function signAsked() {
        if (!w.canSign) return;
        if (!w.signFor && !w.editing && w.folderGroups.length && App.hasGroups)
            Nav.confirm("Sign " + (w.fieldNow("title") || w.rel.title || "this release") + " for everyone?", "Sign for everyone",
                () => w.sign(), "Its folder is shared with " + w.folderGroups.map((id) => App.groupName(id)).join(", ") + " only");
        else w.sign();
    }
    function sign() {
        if (!w.canSign) return;
        fieldTimer.stop();
        tagTimer.stop();
        w.actError = "";
        w.signing = true;
        const g = w.gen;
        const title = () => w.fieldNow("title") || w.rel.title || "";
        const share = shareBox.visible && shareBox.checked && w.shareOffer ? w.shareOffer.body : null;
        const editing = w.editing;
        // An edit is signed as the author of the record it replaces; a record for a group as the node's identity in it.
        const body = editing || !w.signAs || w.signFor ? {} : { as: w.signAs };
        // A replacement stays in its record's group (SPEC: `supersedes` names a release of the same group).
        if (w.signFor) body.group = w.signFor;
        w.enqueue((done) => {
            const stop = (m) => {
                done();
                if (g !== w.gen) return;
                w.signing = false;
                if (m) w.actError = m;
            };
            w.postFields((ok) => {
                if (!ok) { stop(""); return; }
                w.postTags(null, (ok2) => {
                    if (!ok2) { stop(w.tagError); return; }
                    // The files whose fixes signing writes; one found then to take no tags is left as it is.
                    const planned = !w.writeFixes ? [] : (w.tv.files || []).filter((f) => f.path && f.edited && f.writable)
                        .map((f) => f.path);
                    const signNow = () => App.send(w.path("/sign"), body, (a) => {
                        done();
                        if (g !== w.gen) return;
                        w.signing = false;
                        const kept = planned.filter((p) => !(a.rewritten || []).includes(p));
                        const m = (editing ? "Signed a replacement record for " : "Signed ") + title() + "."
                            + (kept.length === 1 ? " " + w.baseName(kept[0]) + " keeps its old tags."
                            : kept.length ? " " + kept.length + " files keep their old tags." : "");
                        if (kept.length) App.fail(m);
                        else App.say(m);
                        Nav.changed();
                        w.close();
                    }, (m) => stop(m));
                    if (share) App.send("/api/library/add", share, signNow, (m) => stop(m));
                    else signNow();
                });
            });
        });
    }
    function discard() {
        const g = w.gen;
        const id = w.importId;
        Nav.confirm("Discard " + w.baseName(w.v.path) + "?", "Discard", () => {
            App.send("/api/import/" + id + "/discard", {}, () => { if (g === w.gen) w.close(); },
                (m) => { if (g === w.gen) w.actError = m; });
        }, "");
    }

    ColumnLayout {
        id: content
        objectName: "review"
        // What the shell's checks read: the import is ready to review, or why it is not.
        readonly property bool ready: w.ready
        readonly property string error: w.failure
        anchors.fill: parent
        anchors.margins: 12
        spacing: 10

        // The release.
        RowLayout {
            id: head
            Layout.fillWidth: true
            spacing: 12
            CoverImg {
                objectName: "review-cover"
                Layout.preferredWidth: 72
                Layout.preferredHeight: 72
                Layout.alignment: Qt.AlignTop
                thumb: w.coverBlob
                cls: w.editing ? "own" : "local"
                seed: w.v ? String(w.v.path || "") : ""
                title: w.rel.title || (w.v ? w.baseName(w.v.path) : "")
                markSize: 16
            }
            ColumnLayout {
                Layout.fillWidth: true
                Layout.alignment: Qt.AlignTop
                spacing: 2
                T {
                    objectName: "review-title"
                    Layout.fillWidth: true
                    text: { void w.trev; return w.fieldNow("title") || (w.v ? w.baseName(w.v.path) : ""); }
                    font.pixelSize: Theme.big + 2
                    font.bold: true
                }
                T {
                    objectName: "review-artist"
                    Layout.fillWidth: true
                    visible: text !== ""
                    text: { void w.trev; return w.fieldNow("artist"); }
                }
                T {
                    objectName: "review-facts"
                    Layout.fillWidth: true
                    visible: text !== ""
                    muted: true
                    text: w.v && w.v.state === "running" ? "Reading the files…" : w.facts
                }
                T {
                    objectName: "review-signed"
                    Layout.fillWidth: true
                    visible: w.editing && !!w.old
                    muted: true
                    text: !w.old ? "" : "Signed by " + Fmt.userName(w.old.author) + " · " + Fmt.day(w.old.ts)
                }
                T {
                    objectName: "review-path"
                    Layout.fillWidth: true
                    muted: true
                    elide: Text.ElideMiddle
                    text: w.v ? String(w.v.path || "") : ""
                }
            }
        }

        PText {
            id: failureText
            objectName: "review-failure"
            Layout.fillWidth: true
            visible: w.failure !== ""
            text: w.failure
            color: Theme.bad
            wrapMode: Text.Wrap
        }

        // What was found in the files.
        Rectangle {
            objectName: "review-findings"
            Layout.fillWidth: true
            visible: w.ready && w.findings.length > 0
            implicitHeight: Math.min(findCol.implicitHeight + 8, w.findRows * (Theme.rowH + 2) + 8)
            color: Theme.base
            border.color: Theme.frame
            ScrollView {
                anchors.fill: parent
                anchors.margins: 4
                clip: true
                contentWidth: availableWidth
                Column {
                    id: findCol
                    width: parent.width
                    spacing: 2
                    Repeater {
                        model: w.problems
                        delegate: findingRow
                    }
                    RowLayout {
                        objectName: "review-personal"
                        visible: w.personal.length > 0
                        width: findCol.width
                        height: Theme.rowH
                        spacing: 6
                        Icon {
                            Layout.leftMargin: 4
                            name: w.sevIcon.highlight
                            color: w.sevColor.highlight
                            color2: Theme.base
                            size: 14
                        }
                        T {
                            objectName: "review-personal-text"
                            text: w.personal.length === 1 ? "1 thing to check" : w.personal.length + " things to check"
                        }
                        Link {
                            objectName: "review-personal-toggle"
                            text: w.showPersonal ? "Hide" : "Show"
                            onClicked: w.showPersonal = !w.showPersonal
                        }
                        Item { Layout.fillWidth: true }
                    }
                    Repeater {
                        model: w.showPersonal ? w.personal : []
                        delegate: findingRow
                    }
                    Repeater {
                        model: w.notes
                        delegate: findingRow
                    }
                }
            }
            Component {
                id: findingRow
                RowLayout {
                    id: fr
                    required property var modelData
                    readonly property var file: w.fileMap[fr.modelData.file || ""] || null
                    readonly property bool gone: !!fr.file && !!fr.file.dropped
                    objectName: "review-finding"
                    width: findCol.width
                    height: Theme.rowH
                    spacing: 6
                    Icon {
                        Layout.leftMargin: 4
                        name: w.sevIcon[fr.modelData.severity] || "info"
                        color: w.sevColor[fr.modelData.severity] || Theme.link
                        color2: Theme.base
                        size: 14
                        opacity: fr.gone ? 0.4 : 1
                    }
                    T {
                        objectName: "review-finding-text"
                        Layout.fillWidth: true
                        text: fr.modelData.message || ""
                        muted: fr.gone
                        font.strikeout: fr.gone
                    }
                    Link {
                        objectName: "review-finding-file"
                        visible: !!fr.modelData.file
                        active: !!fr.file
                        Layout.maximumWidth: 360
                        elide: Text.ElideMiddle
                        text: (fr.modelData.file || "") + (fr.modelData.span ? ":" + fr.modelData.span.line : "")
                        onClicked: w.showFile(fr.modelData.file)
                    }
                }
            }
        }

        TabBar {
            id: tabBar
            objectName: "review-tabs"
            Layout.fillWidth: true
            visible: w.ready
            Tab { objectName: "review-tab-release"; text: "Release" }
            Tab { objectName: "review-tab-files"; text: "Files" }
            Tab { objectName: "review-tab-tags"; text: "Tags" }
        }
        StackLayout {
            Layout.fillWidth: true
            Layout.fillHeight: true
            Layout.topMargin: -10
            visible: w.ready
            enabled: !w.signing
            currentIndex: tabBar.currentIndex

            // ---- Release ----
            ScrollView {
                id: fieldsPane
                objectName: "review-release"
                clip: true
                contentWidth: availableWidth
                // The margins count, or the last field is cut with no scroll bar.
                contentHeight: fieldGrid.implicitHeight + 20
                GridLayout {
                    id: fieldGrid
                    x: 10
                    y: 10
                    width: fieldsPane.availableWidth - 20
                    columns: 2
                    columnSpacing: 12
                    rowSpacing: 6
                    Repeater {
                        model: w.fieldKeys
                        T {
                            required property var modelData
                            required property int index
                            text: modelData[1]
                            Layout.row: index
                            Layout.column: 0
                        }
                    }
                    Repeater {
                        id: inputs
                        model: w.fieldKeys
                        Field {
                            required property var modelData
                            required property int index
                            readonly property string key: modelData[0]
                            objectName: "review-field-" + key
                            Accessible.name: modelData[1]
                            Layout.row: index
                            Layout.column: 1
                            Layout.fillWidth: true
                            Layout.maximumWidth: 640
                            // A long value shows its start, not its end.
                            onTextChanged: if (!activeFocus) cursorPosition = 0
                            onTextEdited: w.fieldEdited(key, text)
                            onEditingFinished: w.flushFields()
                            Component.onCompleted: text = w.fieldNow(key)
                        }
                    }
                    T {
                        text: "Comment"
                        Layout.row: w.fieldKeys.length
                        Layout.column: 0
                        Layout.alignment: Qt.AlignTop
                        Layout.topMargin: 6
                    }
                    Area {
                        id: comment
                        objectName: "review-field-comment"
                        Accessible.name: "Comment"
                        Layout.row: w.fieldKeys.length
                        Layout.column: 1
                        Layout.fillWidth: true
                        Layout.maximumWidth: 640
                        // Shorter in a short window, so that it fits when it can.
                        Layout.preferredHeight: Math.max(44, Math.min(70, fieldsPane.availableHeight - 20 - y))
                        onTextChanged: if (activeFocus && text !== w.fieldNow("comment")) w.fieldEdited("comment", text)
                        onActiveFocusChanged: if (!activeFocus) w.flushFields()
                        background: Rectangle {
                            color: Theme.base
                            border.color: comment.activeFocus ? Theme.highlight : Theme.frame
                        }
                    }
                }
            }

            // ---- Files ----
            ColumnLayout {
                spacing: 6
                DataTable {
                    id: filesTable
                    objectName: "review-files"
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    model: w.filePaths
                    columns: [{ key: "path", title: "File", w: 360, stretch: true, min: 200, sortable: true },
                        { key: "role", title: "Type", w: 80, sortable: true },
                        { key: "size", title: "Size", kind: "num", w: 84, sortable: true },
                        { key: "note", title: "", kind: "state", w: 150 }]
                    cell: function (p, key) {
                        const f = w.fileMap[p];
                        if (!f) return "";
                        if (key === "path") return p;
                        if (key === "role") return Fmt.role(f.role);
                        if (key === "size") return f.size === null || f.size === undefined ? "" : Fmt.size(f.size);
                        if (key === "note") {
                            if (f.dropped) return { icon: "trash", color: Theme.muted, text: "Dropped" };
                            // The worst problem found in it (findings are most serious first).
                            const fd = w.findings.find((x) => x.file === p && (x.severity === "blocking" || x.severity === "warning"));
                            if (fd) return { icon: w.sevIcon[fd.severity], color: w.sevColor[fd.severity],
                                text: fd.severity === "blocking" ? "Blocking" : "Warning" };
                            return "";
                        }
                        return "";
                    }
                    sortValue: function (p, key) {
                        const f = w.fileMap[p];
                        return key === "size" ? (f ? Number(f.size) || 0 : 0) : undefined;
                    }
                    onActivated: (p) => w.viewText(p)
                }
                RowLayout {
                    id: fileButtons
                    spacing: 6
                    readonly property string sel: filesTable.current >= 0 ? (filesTable.rowAt(filesTable.current) || "") : ""
                    readonly property var file: w.fileMap[sel] || null
                    PButton {
                        objectName: "review-drop"
                        text: fileButtons.file && fileButtons.file.dropped ? "Keep" : "Drop"
                        iconName: fileButtons.file && fileButtons.file.dropped ? "" : "trash"
                        enabled: !!fileButtons.file && fileButtons.file.role !== "audio"
                        onClicked: w.toggleDrop(fileButtons.sel)
                    }
                    PButton {
                        objectName: "review-view"
                        text: "View"
                        enabled: fileButtons.sel !== "" && w.hasText(fileButtons.sel)
                        onClicked: w.viewText(fileButtons.sel)
                    }
                }
            }

            // ---- Tags of each audio file ----
            SplitView {
                id: tagsPane
                orientation: Qt.Horizontal
                readonly property string sel: tagsTable.current >= 0 ? (tagsTable.rowAt(tagsTable.current) || "") : ""
                readonly property var file: w.tagMap[sel] || null
                onSelChanged: tagList.sel = -1
                DataTable {
                    id: tagsTable
                    objectName: "review-tag-files"
                    SplitView.preferredWidth: 380
                    SplitView.minimumWidth: 220
                    model: w.tagPaths
                    columns: [{ key: "n", title: "#", kind: "num", w: 40, sortable: true },
                        { key: "title", title: "Title", w: 180, stretch: true, min: 120, sortable: true },
                        { key: "artist", title: "Artist", w: 140, sortable: true },
                        { key: "flag", title: "", kind: "state", w: 26 }]
                    function number(p) {
                        const f = w.tagMap[p];
                        if (!f) return "";
                        const tracks = f.tracks || [];
                        const one = (d, n) => w.discCount > 1 ? d + "-" + Fmt.p2(n) : String(n);
                        if (tracks.length > 1) return one(tracks[0].disc, tracks[0].n) + "–" + one(tracks[tracks.length - 1].disc, tracks[tracks.length - 1].n);
                        if (f.n === null || f.n === undefined) return "";
                        return one(f.disc || 1, f.n);
                    }
                    cell: function (p, key) {
                        void w.trev;
                        const f = w.tagMap[p];
                        if (!f) return "";
                        if (key === "n") return tagsTable.number(p);
                        if (key === "title") return w.tagValue(p, "TITLE") || (f.image ? w.tagValue(p, "ALBUM") || w.baseName(p) : "");
                        if (key === "artist") return w.tagValue(p, "ARTIST");
                        if (key === "flag") {
                            if ((w.writeFixes && f.writable === false) || w.findings.some((x) => x.file === p && (x.severity === "blocking" || x.severity === "warning")))
                                return { icon: "warning", color: Theme.warn, text: "" };
                            if (f.edited || w.tagDirty[p]) return { icon: "edit", color: Theme.link, text: "" };
                            return "";
                        }
                        return "";
                    }
                    sortValue: function (p, key) {
                        if (key !== "n") return undefined;
                        const f = w.tagMap[p];
                        const t = f && f.tracks && f.tracks.length ? f.tracks[0] : f;
                        return t ? (Number(t.disc) || 1) * 10000 + (Number(t.n) || 0) : 0;
                    }
                }
                ColumnLayout {
                    SplitView.fillWidth: true
                    spacing: 6
                    T {
                        objectName: "review-tag-path"
                        Layout.fillWidth: true
                        Layout.leftMargin: 8
                        Layout.rightMargin: 8
                        Layout.topMargin: 6
                        muted: true
                        elide: Text.ElideMiddle
                        text: tagsPane.sel
                    }
                    // Tags the node cannot write into this file: why (the record still takes them).
                    RowLayout {
                        objectName: "review-unwritable"
                        Layout.fillWidth: true
                        Layout.leftMargin: 8
                        Layout.rightMargin: 8
                        visible: w.writeFixes && !!tagsPane.file && tagsPane.file.writable === false
                        spacing: 6
                        Icon {
                            Layout.alignment: Qt.AlignTop
                            Layout.topMargin: 1
                            name: "warning"
                            color: Theme.warn
                            color2: Theme.window
                            size: 14
                        }
                        PText {
                            objectName: "review-unwritable-why"
                            Layout.fillWidth: true
                            text: tagsPane.file ? tagsPane.file.why || "" : ""
                            wrapMode: Text.Wrap
                        }
                    }
                    ListView {
                        id: tagList
                        objectName: "review-tag-list"
                        Layout.fillWidth: true
                        Layout.fillHeight: true
                        Layout.leftMargin: 8
                        clip: true
                        spacing: 2
                        boundsBehavior: Flickable.StopAtBounds
                        property int sel: -1
                        readonly property int rows: { void w.trev; return tagsPane.sel ? w.tagsOf(tagsPane.sel).length : 0; }
                        // Names are short; values get the rest.
                        readonly property real nameW: Math.min(170, Math.max(130, (width - 12) * 0.38))
                        model: rows
                        ScrollBar.vertical: ScrollBar {}
                        header: RowLayout {
                            width: tagList.width - 12
                            spacing: 4
                            T { text: "Name"; muted: true; Layout.preferredWidth: tagList.nameW; leftPadding: 2 }
                            T { text: "Value"; muted: true; Layout.fillWidth: true; leftPadding: 2 }
                        }
                        delegate: RowLayout {
                            id: tagRow
                            required property int index
                            readonly property var pair: { void w.trev; return tagsPane.sel ? (w.tagsOf(tagsPane.sel)[index] || ["", ""]) : ["", ""]; }
                            objectName: "review-tag"
                            width: tagList.width - 12
                            spacing: 4
                            Field {
                                objectName: "review-tag-name"
                                Layout.preferredWidth: tagList.nameW
                                text: tagRow.pair[0]
                                hint: "Name"
                                font.family: Theme.mono
                                font.capitalization: Font.AllUppercase
                                onTextChanged: if (!activeFocus) cursorPosition = 0
                                onTextEdited: w.setTag(tagsPane.sel, tagRow.index, 0, text)
                                onActiveFocusChanged: if (activeFocus) tagList.sel = tagRow.index
                            }
                            Field {
                                objectName: "review-tag-value"
                                Layout.fillWidth: true
                                text: tagRow.pair[1]
                                hint: "Value"
                                onTextChanged: if (!activeFocus) cursorPosition = 0
                                onTextEdited: w.setTag(tagsPane.sel, tagRow.index, 1, text)
                                onActiveFocusChanged: if (activeFocus) tagList.sel = tagRow.index
                            }
                            TButton {
                                objectName: "review-tag-remove"
                                text: "Remove tag"
                                iconName: "close"
                                iconOnly: true
                                onClicked: w.removeTag(tagsPane.sel, tagRow.index)
                            }
                        }
                    }
                    PText {
                        objectName: "review-tag-error"
                        Layout.fillWidth: true
                        Layout.leftMargin: 8
                        Layout.rightMargin: 8
                        visible: w.tagError !== ""
                        text: w.tagError
                        color: Theme.bad
                        wrapMode: Text.Wrap
                    }
                    RowLayout {
                        Layout.leftMargin: 8
                        Layout.bottomMargin: 4
                        spacing: 6
                        PButton {
                            objectName: "review-tag-add"
                            text: "Add tag"
                            iconName: "plus"
                            enabled: tagsPane.sel !== ""
                            onClicked: {
                                w.addTag(tagsPane.sel);
                                tagList.sel = tagList.rows - 1;
                                Qt.callLater(() => {
                                    tagList.positionViewAtEnd();
                                    const it = tagList.itemAtIndex(tagList.rows - 1);
                                    if (it) it.children[0].forceActiveFocus();
                                });
                            }
                        }
                        PButton {
                            objectName: "review-tag-all"
                            text: "Set on all tracks"
                            enabled: { void w.trev; return tagsPane.sel !== "" && tagList.sel >= 0 && tagList.sel < tagList.rows
                                && (w.tagsOf(tagsPane.sel)[tagList.sel] || [""])[0].trim() !== ""; }
                            onClicked: w.tagToAll(tagsPane.sel, tagList.sel)
                        }
                    }
                }
            }
        }

        // Signing.
        Msg {
            id: unsharedMsg
            objectName: "review-unshared"
            kind: "warn"
            // Until the box below shares the folder with them.
            text: w.unshared !== "" && !(shareBox.visible && shareBox.checked) ? w.unshared : ""
        }
        Check {
            id: shareBox
            objectName: "review-share"
            Layout.fillWidth: true
            visible: !!w.shareOffer
            enabled: !w.signing
            text: w.shareOffer ? w.shareOffer.text : ""
        }
        PText {
            id: errorText
            objectName: "review-error"
            Layout.fillWidth: true
            visible: w.actError !== ""
            text: w.actError
            color: Theme.bad
            wrapMode: Text.Wrap
        }
        RowLayout {
            id: signRow
            Layout.fillWidth: true
            spacing: 6
            T { text: "Sign as" }
            Combo {
                objectName: "review-sign-as"
                Layout.preferredWidth: 180
                choices: w.choices
                // A record for a group is signed as the node's identity in it.
                value: w.signFor && App.group(w.signFor) && App.group(w.signFor).as ? App.group(w.signFor).as.key : w.signAs
                enabled: !w.editing && !w.signing && !w.signFor
                // Picking sets the list's own value: it follows the window again after.
                onPicked: (k) => {
                    w.signAs = k;
                    value = Qt.binding(() => w.signFor && App.group(w.signFor) && App.group(w.signFor).as ? App.group(w.signFor).as.key : w.signAs);
                }
            }
            T { text: "for"; visible: App.hasGroups; Layout.leftMargin: 4 }
            Combo {
                objectName: "review-sign-for"
                visible: App.hasGroups
                Layout.preferredWidth: 180
                choices: w.audiences
                value: w.signFor
                enabled: !w.editing && !w.signing
                onPicked: (k) => {
                    w.signFor = k;
                    value = Qt.binding(() => w.signFor);
                }
            }
            Item { Layout.fillWidth: true }
            PButton {
                objectName: "review-discard"
                visible: w.canDiscard
                enabled: !w.signing
                text: "Discard"
                onClicked: w.discard()
            }
            PButton {
                objectName: "review-cancel"
                text: "Cancel"
                onClicked: w.close()
            }
            PButton {
                objectName: "review-sign"
                text: w.editing ? "Sign replacement" : "Sign"
                iconName: "sign"
                highlighted: true
                enabled: w.canSign
                onClicked: w.signAsked()
            }
        }
    }
}
