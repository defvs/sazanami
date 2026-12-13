pragma Singleton
import QtQuick
import net.sazanami.app

// Formatting: sizes (decimal, as the node writes them), speeds, lengths, dates, counts and the words of the node's
// values.
QtObject {
    function size(n) {
        if (n === null || n === undefined || n === "") return "";
        n = Number(n) || 0;
        if (n < 1000) return n + " B";
        const u = ["kB", "MB", "GB", "TB", "PB"];
        let i = -1;
        do { n /= 1000; i++; } while (n >= 1000 && i < u.length - 1);
        return (n >= 100 ? n.toFixed(0) : n >= 10 ? n.toFixed(1) : n.toFixed(2)) + " " + u[i];
    }

    // Why a running download fetches nothing (its `waiting`); "" when it fetches. A group's download asks members.
    function waiting(j) {
        if (!j || !j.waiting) return "";
        const group = !!j.group;
        switch (j.waiting) {
        case "no_peers": return group ? "No member online" : "Looking for peers";
        case "not_held": return group ? "No member shares the rest" : "No peer has the rest";
        case "busy": return "Peers busy";
        case "not_answering": return "Peers not answering";
        }
        return "";
    }

    // "" when nothing moves.
    function speed(n) {
        if (!n || n < 1) return "";
        return size(Math.round(n)) + "/s";
    }

    // "3:07", "1:02:03".
    function length(secs) {
        if (secs === null || secs === undefined || secs === "") return "";
        secs = Math.round(Number(secs) || 0);
        const h = Math.floor(secs / 3600), m = Math.floor((secs % 3600) / 60), s = secs % 60;
        const ss = (s < 10 ? "0" : "") + s;
        if (h > 0) return h + ":" + (m < 10 ? "0" : "") + m + ":" + ss;
        return m + ":" + ss;
    }

    // "1 h 12 min", "48 min".
    function total(secs) {
        const m = Math.round((Number(secs) || 0) / 60);
        if (m < 60) return m + " min";
        return Math.floor(m / 60) + " h " + (m % 60) + " min";
    }

    function eta(secs) {
        if (secs === null || secs === undefined || !isFinite(secs) || secs <= 0) return "∞";
        secs = Math.round(secs);
        if (secs < 60) return secs + " s";
        if (secs < 3600) return Math.floor(secs / 60) + " min " + (secs % 60) + " s";
        if (secs < 86400) return Math.floor(secs / 3600) + " h " + Math.floor((secs % 3600) / 60) + " min";
        return Math.floor(secs / 86400) + " d " + Math.floor((secs % 86400) / 3600) + " h";
    }

    function p2(n) { return (n < 10 ? "0" : "") + n; }

    // "2024-03-09" (local time).
    function day(ms) {
        if (!ms) return "";
        const d = new Date(ms);
        if (isNaN(d)) return "";
        return d.getFullYear() + "-" + p2(d.getMonth() + 1) + "-" + p2(d.getDate());
    }

    // "2024-03-09 14:05".
    function stamp(ms) {
        if (!ms) return "";
        const d = new Date(ms);
        if (isNaN(d)) return "";
        return day(ms) + " " + p2(d.getHours()) + ":" + p2(d.getMinutes());
    }

    // "16/44.1" from bits and a sample rate in Hz.
    function format(bits, rate) {
        if (!bits || !rate) return "";
        return bits + "/" + (Math.round(rate / 100) / 10);
    }

    // "12,345".
    function count(n) { return String(n === undefined || n === null ? 0 : n).replace(/\B(?=(\d{3})+(?!\d))/g, ","); }

    function plural(n, one, many) { return count(n) + " " + (n === 1 ? one : many); }

    function kind(k) {
        return ({ cd: "CD", digital: "Digital", vinyl: "Vinyl", cassette: "Cassette", other: "Other" })[k] || (k || "");
    }

    function role(r) {
        return ({ log: "Log", cue: "Cue", playlist: "Playlist", cover: "Cover", scan: "Scan", booklet: "Booklet",
            other: "Other", audio: "Audio", tags: "Tags", thumb: "Thumbnail" })[r] || (r || "");
    }

    // Two letters for a circle without a picture: from the name, else from the key (after its `szn1`).
    function initials(name, key) {
        const n = String(name || "").trim();
        if (n) {
            const parts = n.split(/[\s_\-.]+/).filter((x) => x);
            if (parts.length > 1) return (Array.from(parts[0])[0] + Array.from(parts[1])[0]).toUpperCase();
            return Array.from(n).slice(0, 2).join("").toUpperCase();
        }
        return String(key || "").slice(4, 6).toUpperCase();
    }

    // A user's name; without one, the start of their fingerprint.
    function userName(u) {
        if (!u) return "";
        return u.name || groups(String(u.fp || "").slice(0, 16)) || String(u.key || "").slice(0, 16);
    }

    // How this node knows a user (a user row's `class`).
    function userClass(u) {
        if (!u) return "";
        if (u.class === "own") return u.key && u.key === App.mainKey() ? "You" : "Your identity";
        const known = ({ followed: "Followed", trusted: "Trusted", blocked: "Blocked" })[u.class];
        if (known) return known;
        const groups = App.groupNames(u.groups);
        return groups.length ? "Member of " + groups.join(", ") : "Not followed";
    }

    // "12 releases", "Appears on 3 releases".
    function artistFacts(a) {
        if (!a) return "";
        const n = Number(a.releases) || 0;
        return n ? plural(n, "release", "releases") : "Appears on " + plural(Number(a.appears) || 0, "release", "releases");
    }

    // "2 discs, 23 tracks, 1 h 12 min".
    function trackFacts(r) {
        if (!r) return "";
        const discs = Array.isArray(r.discs) ? r.discs.length : Number(r.discs) || 0;
        const n = Number(r.tracks) || (Array.isArray(r.discs) ? r.discs.reduce((a, d) => a + (d.tracks || []).length, 0) : 0);
        return (discs > 1 ? discs + " discs, " : "") + plural(n, "track", "tracks") + (r.seconds ? ", " + total(r.seconds) : "");
    }

    // What a user's feed takes of its limit: "120 MB of 500 MB", "40 of 100 entries a day".
    function quota(q) {
        if (!q) return "";
        if (q.measure === "per_day") return count(q.used) + " of " + count(q.of) + " entries a day";
        if (q.measure === "entries") return count(q.used) + " of " + count(q.of) + " entries";
        return size(q.used) + " of " + size(q.of);
    }

    // A key's fingerprint in groups of four, as `szn` prints it.
    function groups(fp) {
        const s = String(fp || "");
        const out = [];
        for (let i = 0; i < s.length; i += 4) out.push(s.slice(i, i + 4));
        return out.join(" ");
    }

    // The artists in a credit: "A feat. B & C, D" gives A, B, C, D (as the node splits credits).
    function credits(s) {
        const t = String(s || "").trim();
        if (!t) return [];
        return t.split(/\s+(?:feat\.?|ft\.?|featuring|with|vs\.?|x)\s+|\s+&\s+|\s*,\s*|\s*;\s*|\s+and\s+/i)
            .map((x) => x.trim()).filter((x) => x);
    }

    // A credit as parts for a table cell or a line of links: [[text, artist name or null], …], the joiners kept.
    function creditParts(s) {
        const t = String(s || "");
        const names = credits(t);
        const out = [];
        let at = 0;
        for (const n of names) {
            const i = t.indexOf(n, at);
            if (i < 0) continue;
            if (i > at) out.push([t.slice(at, i), null]);
            out.push([n, n]);
            at = i + n.length;
        }
        if (at < t.length) out.push([t.slice(at), null]);
        return out.length ? out : [[t, null]];
    }
}
