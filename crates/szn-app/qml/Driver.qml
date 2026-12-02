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

    // The window's top item (above the content and the popups' overlay).
    function root() {
        let r = win.contentItem;
        while (r.parent) r = r.parent;
        return r;
    }
    // Every item of the window, popups included.
    function all(from) {
        const out = [];
        const walk = (it) => {
            if (!it) return;
            out.push(it);
            for (const c of it.children) walk(c);
        };
        walk(from || root());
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
    function click(it) {
        reveal(it);
        ev.mouseClick(it, it.width / 2, it.height / 2, Qt.LeftButton, Qt.NoModifier, -1);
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
            return new Function("d", "App", "Theme", "Backend", c.js)(d, App, Theme, Backend);
        case "frame":
            win.update();
            return frames;
        case "frames":
            return frames;
        case "click": {
            const it = c.name ? find(c.name, c.index) : byText(c.text, c.index);
            if (!it) throw new Error("not shown: " + (c.name || c.text));
            click(it);
            return true;
        }
        case "focus": {
            const it = find(c.name, c.index);
            if (!it) throw new Error("not shown: " + c.name);
            reveal(it);
            it.forceActiveFocus();
            return true;
        }
        case "type":
            // Key events for ASCII; other characters go in as an input method would put them.
            for (const ch of Array.from(c.text)) {
                const f = win.activeFocusItem;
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
        case "grab":
            return Backend.grab(c.path);
        case "plain":
            return notPlain();
        case "texts":
            return texts();
        case "quit":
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
