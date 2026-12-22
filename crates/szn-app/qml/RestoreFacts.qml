import QtQuick
import QtQuick.Layouts
import net.sazanami.app

// What a backup's restore did (the report of `szn backup restore` or `szn init --backup`), as facts: what came back,
// the folders not on this computer, the identities that wait for their root key (with this node's new device key for
// each), the settings left out and those that wait for a restart, each setting by its name on the Settings page
// (`Backend.settingName`, the Android app's names too). `fresh`: a new node, which starts after the restore (no
// restart to wait for).
Facts {
    id: f
    property var report: null
    property bool fresh: false
    objectName: "restore-facts"

    function added(part, verb) {
        if (!part || !part.in_backup) return "";
        const n = part[verb] || 0;
        return Fmt.count(n) + " " + verb + (n < part.in_backup ? " of " + Fmt.count(part.in_backup) : "");
    }
    function groupName(id) {
        const g = ((report && report.groups) || []).find((x) => x.id === id);
        return g ? g.name : App.groupName(id);
    }
    // A folder with whom it is shared.
    function folder(x) {
        const names = (x.shared ? ["Everyone"] : []).concat((x.groups || []).map(f.groupName).filter((n) => n));
        return x.path + (names.length ? " (" + names.join(", ") + ")" : "");
    }
    function folders(state) {
        return ((report && report.folders) || []).filter((x) => x.state === state).map(f.folder).join("\n");
    }
    function entries() {
        const e = report && report.entries;
        if (!e || !e.in_backup) return "";
        const parts = [Fmt.count(e.stored || 0) + " restored"];
        if (e.known) parts.push(Fmt.count(e.known) + " here already");
        const refused = (e.refused || 0) + (e.invalid || 0);
        if (refused) parts.push(Fmt.count(refused) + " refused");
        return parts.join(", ");
    }
    function groups() {
        return ((report && report.groups) || []).map((g) => g.name + (g.role === "founder" ? " (founder)" : "")
            + (g.state === "joining" ? " (joining)" : "") + (g.added ? "" : " (here already)")).join("\n");
    }
    function names(keys) {
        return (keys || []).map((k) => Backend.settingName(k)).join(", ");
    }
    function settings() {
        const s = report && report.settings;
        if (!s) return "";
        return (s.applied || []).length ? f.names(s.applied) : "None changed";
    }
    function skipped() {
        const s = report && report.settings;
        return s ? (s.skipped || []).map((k) => Backend.settingName(k.key) + ": " + Backend.notSetWhy(k.key, k.why)).join("\n") : "";
    }
    function restart() {
        const s = report && report.settings;
        return s && !f.fresh ? f.names(s.restart) : "";
    }
    function waiting() {
        return ((report && report.identities) || []).filter((i) => i.state === "waiting")
            .map((i) => Fmt.groups(i.fp) + "\nDevice key fingerprint " + Fmt.groups(i.device_fp)).join("\n");
    }
    function revoked() {
        return ((report && report.revoked) || []).map((r) => Fmt.groups(r.device_fp)
            + (r.entry ? ", " + Fmt.plural(r.kept || 0, "entry", "entries") + " kept" : ", revoked already")).join("\n");
    }

    // "2026-12-17 14:05, Android, Sazanami 0.4.0", as the Android app shows it.
    function made() {
        return [Fmt.stamp(report.made), report.platform ? Backend.systemName(report.platform) : "",
            report.app ? "Sazanami " + report.app : ""].filter((x) => x).join(", ");
    }

    rows: !report ? [] : [
        ["Made", made()],
        ["Follows", added(report.follows, "added")],
        ["Limits", added(report.limits, "set")],
        ["Groups", groups()],
        ["Entries", entries()],
        ["Logs and cues", report.blobs && report.blobs.left_out ? "Not in this backup" : ""],
        ["Settings", settings()],
        ["Not set", skipped(), "bad"],
        ["Takes effect after a restart", restart()],
        ["Folders", [folders("added"), folders("kept")].filter((x) => x).join("\n")],
        ["Not on this computer", folders("missing"), "bad"],
        ["Not added", folders("failed"), "bad"],
        ["Waits for its root key", waiting()],
        ["Revoked", revoked()]
    ]
}
