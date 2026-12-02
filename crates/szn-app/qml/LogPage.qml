import QtQuick
import QtQuick.Layouts

// A record's logs: what each says, how it scores, its checks against the audio, and its text. A value or deduction
// opens its line in the text.
Page {
    id: p
    property var d: null
    property string error: ""
    title: d ? "Log · " + d.title : ""

    function load() {
        App.get("/api/log/" + args[0], (v) => { p.error = ""; p.d = v; }, (m) => { p.error = m; });
    }

    // ---- Lines of the log ----

    readonly property var trackHead: /^\s*Track\s+0*(\d+)\s*$/i

    function linesOf(text) { return String(text || "").replace(/\r\n?/g, "\n").split("\n"); }
    // The section of track n: from its "Track n" line to the next track's (the whole log when there is none).
    function section(ls, n) {
        for (let i = 0; i < ls.length; i++) {
            const m = ls[i].match(trackHead);
            if (m && Number(m[1]) === n) {
                let end = ls.length;
                for (let j = i + 1; j < ls.length; j++) if (trackHead.test(ls[j])) { end = j; break; }
                return [i, end];
            }
        }
        return null;
    }
    // The line (from 1) a check's value is on: in its track's section, preferring the line that names the value;
    // 0 when not found.
    function checkLine(ls, track, value, hex) {
        const h = String(hex || "").toLowerCase();
        if (!h) return 0;
        const name = String(value || "").toLowerCase();
        const look = (from, to) => {
            let first = -1;
            for (let i = from; i < to; i++) {
                const l = ls[i].toLowerCase();
                if (!l.includes(h)) continue;
                if (name && l.includes(name)) return i;
                if (first < 0) first = i;
            }
            return first;
        };
        const s = section(ls, track);
        let i = s ? look(s[0], s[1]) : -1;
        if (i < 0) i = look(0, ls.length);
        return i + 1;
    }
    // The line a deduction is about: its track's heading, else the first line with its first words; 0 when not found.
    function deductionLine(ls, text) {
        const msg = String(text || "").replace(/^\[Notice\]\s*/, "").replace(/\s*\(-\d+ points?\)\s*$/, "");
        const m = msg.match(/^Track (\d+)/);
        if (m) {
            const s = section(ls, Number(m[1]));
            return s ? s[0] + 1 : 0;
        }
        const words = msg.split(/[\s:]+/).filter((w) => w);
        for (let n = Math.min(4, words.length); n >= 3; n--) {
            const key = words.slice(0, n).join(" ").toLowerCase();
            const i = ls.findIndex((l) => l.toLowerCase().replace(/\s+/g, " ").includes(key));
            if (i >= 0) return i + 1;
        }
        return 0;
    }
    // Shows line n of a log's text, with the text in view.
    function jump(view, n) {
        if (n < 1) return;
        const r = view.mapToItem(p.contentItem, 0, 0);
        p.contentY = Math.max(0, Math.min(p.contentHeight - p.height, r.y - 12));
        view.showLine(n);
    }

    Msg { text: p.error }

    RowLayout {
        visible: !!p.d
        Layout.fillWidth: true
        spacing: 14
        Heading { text: p.d && p.d.logs.length > 1 ? "Logs" : "Log"; Layout.alignment: Qt.AlignBaseline }
        Link {
            objectName: "log-release"
            text: p.d ? p.d.title + " · " + p.d.artist : ""
            to: p.d ? "/release/" + p.d.record : ""
            elide: Text.ElideRight
            Layout.alignment: Qt.AlignBaseline
            Layout.fillWidth: true
            Layout.maximumWidth: Math.ceil(implicitWidth)
        }
        Item { Layout.fillWidth: true }
    }

    Repeater {
        model: p.d ? p.d.logs : []
        Panel {
            id: lp
            required property var modelData
            readonly property var l: modelData
            readonly property var b: modelData.binding
            readonly property var ls: p.linesOf(modelData.text)
            objectName: "log"
            spacing: Theme.gap

            Heading { level: 2; text: lp.l.path || ""; Layout.fillWidth: true; wrapMode: Text.WrapAnywhere }
            Facts {
                rows: [
                    ["Ripper", [App.rippers[lp.l.ripper] || lp.l.ripper, lp.l.version].filter((x) => x).join(" ")],
                    ["Language", lp.l.language],
                    ["Score", lp.l.score === null || lp.l.score === undefined ? "" : String(lp.l.score)],
                    ["Checksum", lp.l.checksum ? "present" : "none"],
                    ["Matches the audio", lp.b ? (lp.b.ok ? "yes" : "no") : "", lp.b && lp.b.ok ? "ok" : "bad"],
                    ["Problem", lp.l.problem || "", "bad"]
                ]
            }

            Heading { level: 3; text: "Deductions"; visible: !!lp.l.deductions && lp.l.deductions.length > 0 }
            Repeater {
                model: lp.l.deductions || []
                RowLayout {
                    id: ded
                    required property var modelData
                    readonly property int line: p.deductionLine(lp.ls, modelData)
                    Layout.fillWidth: true
                    spacing: 8
                    Muted { text: "•"; Layout.alignment: Qt.AlignTop }
                    Link {
                        objectName: "deduction"
                        active: ded.line > 0
                        text: ded.modelData
                        wrapMode: Text.Wrap
                        Layout.fillWidth: true
                        onClicked: p.jump(view, ded.line)
                    }
                }
            }

            Heading { level: 3; text: "Checks against the audio"; visible: !!lp.b && lp.b.checks.length > 0 }
            Table {
                objectName: "log-checks"
                visible: !!lp.b && lp.b.checks.length > 0
                rowName: "check"
                columns: [
                    { title: "#", fit: true, right: true },
                    { title: "Value", fit: true },
                    { title: "Log", fit: true, mono: true },
                    { title: "Audio", fit: true, mono: true },
                    { title: "" }
                ]
                rows: lp.b ? lp.b.checks.map((x) => {
                    const n = p.checkLine(lp.ls, x.track, x.value, x.log);
                    return [String(x.track), x.value, n > 0 ? { text: x.log, link: true, line: n, name: "check-line" } : x.log, x.audio,
                        x.ok ? { text: "match", tone: "ok" } : { text: "differs", tone: "bad" }];
                }) : []
                onActed: (row, cell) => p.jump(view, cell.line)
            }
            PText {
                visible: !!lp.b && !!lp.b.missing && lp.b.missing.length > 0
                text: lp.b && lp.b.missing ? "Tracks not in the log: " + lp.b.missing.join(", ") : ""
                color: Theme.danger
                wrapMode: Text.Wrap
                Layout.fillWidth: true
            }

            Heading { level: 3; text: "AccurateRip"; visible: !!lp.l.accuraterip }
            Table {
                objectName: "log-accuraterip"
                visible: !!lp.l.accuraterip
                columns: [
                    { title: "#", fit: true, right: true },
                    { title: "v1", fit: true, right: true },
                    { title: "v2", fit: true, right: true },
                    { title: "Total", fit: true, right: true },
                    { title: "" }
                ]
                rows: (lp.l.accuraterip || []).map((x) => [String(x.track), String(x.v1), String(x.v2), String(x.total),
                    x.accurate ? { text: "accurate", tone: "ok" } : { text: "not found", tone: "bad" }])
            }

            Heading { level: 3; text: "Text" }
            TextView {
                id: view
                objectName: "log-text"
                Layout.fillWidth: true
                Layout.preferredHeight: Math.max(240, p.height - 120)
                text: lp.l.text || ""
            }
        }
    }
}
