pragma Singleton
import QtQuick
import QtCore
import net.sazanami.app

// The play queue on the `Audio` engine: play a release or a list of tracks from one of them, next, previous, seek,
// volume. Tracks not held here are fetched first (`POST /api/preview`) and play while they arrive.
QtObject {
    id: p

    // Track rows (as `/api/browse` gives them) and the one playing.
    property var queue: []
    property int index: -1
    readonly property var current: index >= 0 && index < queue.length ? queue[index] : null
    readonly property bool active: current !== null

    // The engine (absent in a build without it).
    readonly property var audio: typeof Audio !== "undefined" ? Audio : null
    readonly property string state: audio ? audio.state : "stopped"
    readonly property bool playing: state === "playing"
    readonly property bool buffering: state === "buffering" || fetching
    readonly property real position: audio ? audio.position : 0
    readonly property real duration: audio && audio.duration > 0 ? audio.duration : (current ? Number(current.seconds) || 0 : 0)
    readonly property real buffered: audio ? audio.buffered : 0
    readonly property bool hasOutput: audio ? audio.hasOutput : false
    readonly property string outputName: audio ? audio.outputName : ""
    // No audio device plays (the tracks go to a null sink). The engine reads none for a moment as it starts: only
    // a second of it counts.
    property bool noOutput: false
    onHasOutputChanged: if (hasOutput) noOutput = false
    property Timer outputWait: Timer {
        interval: 1000
        running: p.audio !== null && !p.hasOutput
        onTriggered: p.noOutput = true
    }
    property string error: ""
    // Waiting for the node to start fetching the track.
    property bool fetching: false
    // The next track given to the engine to follow this one without a gap.
    property string preloaded: ""
    // The tracks of the last preview asked for: they are here or arriving, and asking for one of them again does not
    // replace that preview (which would throw away what it fetched).
    property var lastRun: []
    // Bumped by every start, stop and release asked for: an answer to an earlier one is dropped.
    property int asks: 0
    property real volume: store.volume
    onVolumeChanged: { store.volume = volume; if (audio) audio.volume = volume; }

    property Settings store: Settings {
        category: "player"
        property real volume: 0.8
    }

    function play(list, i) {
        queue = (list || []).slice();
        index = Math.max(0, Math.min(queue.length - 1, i || 0));
        start();
    }

    // Plays a release from one of its tracks (its pcm id; the first when empty).
    function playRelease(releaseId, pcmId) {
        const n = ++asks;
        App.fetch(App.releaseUrl(releaseId), (r) => {
            if (p.asks !== n) return;
            const list = [];
            for (const d of r.discs || []) for (const t of d.tracks || []) {
                // The release page's tracks lack their release: the queue needs it (cover, preview).
                list.push(t.release ? t : Object.assign({ release: { id: r.id, record: r.record, title: r.title, artist: r.artist, year: r.year } }, t));
            }
            if (!list.length) { p.error = "No tracks."; return; }
            p.play(list, Math.max(0, list.findIndex((t) => t.pcm_id === pcmId)));
        }, (m) => {
            if (p.asks !== n) return;
            p.fetching = false;
            p.error = m;
        });
    }

    function start() {
        const n = ++asks;
        const t = current;
        if (!t || !audio) return;
        error = "";
        if (preloaded) { audio.preload(""); preloaded = ""; }
        if (t.held) {
            fetching = false;
            audio.open(t.pcm_id);
            return;
        }
        // The tracks from this one on that are not here, in order, so that the next ones arrive meanwhile.
        const ids = queue.slice(index).filter((x) => !x.held && x.release && t.release && x.release.id === t.release.id).map((x) => x.pcm_id);
        fetching = true;
        // A track of the last preview is asked for again without replacing it: the node then fetches only the
        // tracks it no longer has.
        const again = lastRun.includes(t.pcm_id);
        lastRun = again ? lastRun.concat(ids.filter((x) => !lastRun.includes(x))) : ids;
        // The record (or version) its release shows; without one the node picks a record holding the track.
        const body = { pcm_ids: ids, replace: !again };
        const rec = t.release ? String(t.release.record || t.release.id || "") : "";
        if (rec !== "" && !rec.startsWith("local-")) body.record = rec;
        App.send("/api/preview", body, () => {
            if (p.asks !== n) return;
            p.fetching = false;
            p.audio.open(t.pcm_id);
        }, (m) => {
            if (p.asks !== n) return;
            p.lastRun = p.lastRun.filter((x) => !ids.includes(x));
            p.fetching = false;
            p.error = m;
        });
    }

    function toggle() {
        if (!audio || !active) return;
        if (state === "playing" || state === "buffering") audio.pause();
        else if (state === "paused") audio.play();
        else start();
    }
    function next() {
        if (index + 1 < queue.length) { index++; start(); }
    }
    function previous() {
        if (position > 3 || index === 0) { seek(0); return; }
        index--;
        start();
    }
    function seek(s) { if (audio) audio.seek(Math.max(0, s)); }
    function stop() {
        asks++;
        lastRun = [];
        if (audio) audio.stop();
        index = -1;
        queue = [];
        fetching = false;
        preloaded = "";
    }

    property Connections engine: Connections {
        target: p.audio
        ignoreUnknownSignals: true
        function onEnded() {
            if (p.index + 1 >= p.queue.length) { p.audio.stop(); return; }
            p.index++;
            // A preloaded track: the engine went on into it.
            const going = p.audio.state === "playing" || p.audio.state === "buffering";
            if (going && p.preloaded === p.queue[p.index].pcm_id) { p.preloaded = ""; return; }
            p.start();
        }
        function onFailed(message) { p.error = message; }
        function onStateChanged() {
            // The next track, when held here, is made ready while this one plays.
            if (p.audio.state !== "playing" || p.index + 1 >= p.queue.length) return;
            const n = p.queue[p.index + 1];
            if (n.held && p.preloaded !== n.pcm_id) {
                p.preloaded = n.pcm_id;
                p.audio.preload(n.pcm_id);
            }
        }
    }
    Component.onCompleted: if (audio) audio.volume = volume
}
