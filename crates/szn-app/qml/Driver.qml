import QtQuick
import QtQuick.Controls
import QtTest
import net.sazanami.app

// Test mode (--control): runs commands read from stdin, one JSON object per line, and answers each on stdout. Used by
// tools/apptest only.
Item {
    id: d
    readonly property var win: Window.window
    readonly property Item overlay: Overlay.overlay

    TestEvent { id: ev }

    // Frames rendered so far: a click waits for one more, so that layouts have been polished and an item that has
    // just appeared is where it will be drawn (before that, items of a row can still sit at x = 0, one over another).
    property int frames: 0
    Connections {
        target: d.win
        function onFrameSwapped() { d.frames++; }
    }

    // A window's top item (above the content and the popups' overlay).
    function root(w) {
        let r = (w || win).contentItem;
        while (r.parent) r = r.parent;
        return r;
    }
    // The shell (once connected), whose aliases hold the separate windows.
    function shell() {
        const walk = (it) => {
            if (!it) return null;
            if (it.objectName === "shell") return it;
            for (const c of it.children) { const f = walk(c); if (f) return f; }
            return null;
        };
        return walk(root());
    }
    // The shell's separate windows, and the Settings tab's (a folder to add, a device to revoke).
    function separate(s) {
        const list = [s.review, s.download, s.importer, s.text, s.msgBox, s.addIdentity];
        if (s.settings) list.push(s.settings.prompt, s.settings.revoke, s.settings.restore);
        return list.filter((w) => !!w);
    }
    // The app's windows that are shown: the main one, then the others (review, download, import, questions …).
    function windows() {
        const out = [win];
        const s = shell();
        if (s) for (const w of separate(s)) if (w.visible) out.push(w);
        return out;
    }
    // The window an item is in.
    function windowOf(it) {
        let r = it;
        while (r.parent) r = r.parent;
        for (const w of windows()) if (root(w) === r) return w;
        return win;
    }
    // The window keys go to: the last shown one with an item that has the focus. (A window of the app reads `active`
    // whenever any of them is: windows with a parent window answer for it.)
    function focusWin() {
        const ws = windows().filter((w) => w.active && !!w.activeFocusItem && w.activeFocusItem.activeFocus);
        return ws.length ? ws[ws.length - 1] : win;
    }
    // Every item of every shown window (or below `from`), popups included.
    function all(from) {
        const out = [];
        const walk = (it) => {
            if (!it) return;
            out.push(it);
            for (const c of it.children) walk(c);
        };
        if (from) walk(from);
        else for (const w of windows()) walk(root(w));
        return out;
    }
    function shown(it) {
        for (let p = it; p; p = p.parent) if (!p.visible || p.opacity === 0) return false;
        return it.width > 0 && it.height > 0;
    }
    function find(name, index) {
        const list = all().filter((it) => it.objectName === name && shown(it));
        return list[index || 0] || null;
    }
    function findAll(name) { return all().filter((it) => it.objectName === name && shown(it)); }
    // A shown button, link or other item whose text is exactly `text`.
    function byText(text, index) {
        const list = all().filter((it) => it.text === text && shown(it));
        const acting = list.filter((it) => typeof it.clicked === "function");
        return (acting.length ? acting : list)[index || 0] || null;
    }
    // The shown item named `name` inside `it`.
    function within(it, name, index) {
        return all(it).filter((x) => x.objectName === name && shown(x))[index || 0] || null;
    }
    // Closes every open popup and dialog (Escape, as the user would).
    function closePopups() {
        for (let i = 0; i < 6 && openPopups() > 0; i++) ev.keyClick(Qt.Key_Escape, Qt.NoModifier, -1);
        const s = shell();
        if (s) for (const w of separate(s)) if (w.visible) w.close();
        return openPopups();
    }
    function openPopups() {
        let n = 0;
        if (overlay) for (const c of overlay.children) if (c.visible) n++;
        return n;
    }
    function reveal(it) {
        for (let p = it.parent; p; p = p.parent) if (typeof p.reveal === "function") { p.reveal(it); break; }
    }
    function click(it, button) {
        reveal(it);
        ev.mouseClick(it, it.width / 2, it.height / 2, button || Qt.LeftButton, Qt.NoModifier, -1);
    }
    // A left click at a point of `it` given as fractions of its size (0.5, 0.5: the centre).
    function clickAt(it, fx, fy) {
        reveal(it);
        ev.mouseClick(it, it.width * fx, it.height * fy, Qt.LeftButton, Qt.NoModifier, -1);
        return true;
    }
    function item(c) {
        const it = c.name ? find(c.name, c.index) : byText(c.text, c.index);
        if (!it) throw new Error("not shown: " + (c.name || c.text));
        return it;
    }
    // Text elements that can show text in another format than plain text.
    function notPlain() {
        const bad = [];
        for (const it of all()) {
            if (it.textFormat === undefined || it.text === undefined) continue;
            if (it.textFormat !== Text.PlainText && String(it.text) !== "")
                bad.push({ item: String(it), name: it.objectName, format: it.textFormat, text: String(it.text).slice(0, 80) });
        }
        return bad;
    }
    function texts() {
        return all().filter((it) => it.text !== undefined && typeof it.text === "string" && it.text !== "" && shown(it)).map((it) => it.text);
    }

    function run(c) {
        switch (c.cmd) {
        case "eval":
            return new Function("d", "App", "Theme", "Backend", "Nav", "Player", "Fmt", c.js)(d, App, Theme, Backend, Nav, Player, Fmt);
        case "frame":
            win.update();
            return frames;
        case "frames":
            return frames;
        case "click":
            click(item(c), c.right ? Qt.RightButton : Qt.LeftButton);
            return true;
        case "dclick": {
            const it = item(c);
            reveal(it);
            ev.mouseDoubleClickSequence(it, it.width / 2, it.height / 2, Qt.LeftButton, Qt.NoModifier, -1);
            return true;
        }
        case "hover": {
            const it = item(c);
            reveal(it);
            ev.mouseMove(it, it.width / 2, it.height / 2, -1, Qt.NoButton, Qt.NoModifier);
            return true;
        }
        case "focus": {
            const it = find(c.name, c.index);
            if (!it) throw new Error("not shown: " + c.name);
            reveal(it);
            const w = windowOf(it);
            if (!w.active) w.requestActivate();
            it.forceActiveFocus();
            return true;
        }
        case "type":
            // Key events for ASCII; other characters go in as an input method would put them.
            for (const ch of Array.from(c.text)) {
                const f = focusWin().activeFocusItem;
                if (/^[ -~]$/.test(ch) || !f || typeof f.insert !== "function") ev.keyClickChar(ch, Qt.NoModifier, -1);
                else f.insert(f.cursorPosition, ch);
            }
            return true;
        case "key":
            ev.keyClick(Qt["Key_" + c.key], c.mods || Qt.NoModifier, -1);
            return true;
        case "size":
            win.width = c.w;
            win.height = c.h;
            return true;
        case "park":
            // The pointer out of every window, so that nothing shows as hovered.
            for (const w of windows()) ev.mouseMove(w.contentItem, -20, -20, -1, Qt.NoButton, Qt.NoModifier);
            return true;
        case "grab":
            return Backend.grab(c.path, c.window || "");
        case "plain":
            return notPlain();
        case "texts":
            return texts();
        case "close":
            // The window's close button.
            win.close();
            return true;
        case "quit":
            // Ends the app as a closed window would, without the first close's question.
            win.askKeep = false;
            Qt.quit();
            return true;
        }
        throw new Error("unknown command " + c.cmd);
    }

    Connections {
        target: Backend
        function onControlCommand(text) {
            let c = null;
            try { c = JSON.parse(text); } catch (e) { Backend.controlReply(JSON.stringify({ ok: false, error: "bad JSON" })); return; }
            let answer;
            try {
                const v = d.run(c);
                answer = { id: c.id, ok: true, value: v === undefined ? null : v };
            } catch (e) {
                answer = { id: c.id, ok: false, error: String(e && e.message ? e.message : e) };
            }
            let out;
            try { out = JSON.stringify(answer); } catch (e) { out = JSON.stringify({ id: c.id, ok: false, error: "answer not JSON" }); }
            Backend.controlReply(out);
        }
    }
    Component.onCompleted: Backend.controlReply(JSON.stringify({ ready: true }))
}
