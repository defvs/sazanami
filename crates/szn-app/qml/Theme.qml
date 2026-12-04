pragma Singleton
import QtQuick
import QtCore
import net.sazanami.app

// Fusion's light and dark palettes, sizes, and the colours of marks and bars. Light and dark follow the system unless
// View chooses one.
QtObject {
    id: t

    // "system", "light" or "dark" (kept by the app).
    readonly property string choice: store.theme === "light" || store.theme === "dark" ? store.theme : "system"
    function choose(c) { store.theme = c === "light" || c === "dark" ? c : ""; }
    readonly property bool systemDark: Qt.styleHints.colorScheme === Qt.ColorScheme.Dark
    readonly property bool dark: choice === "dark" || (choice === "system" && systemDark)

    property Settings store: Settings {
        category: "ui"
        property string theme: ""
    }

    // Fusion's palette roles.
    readonly property color window: dark ? "#323232" : "#efefef"
    readonly property color windowText: dark ? "#f0f0f0" : "#000000"
    readonly property color base: dark ? "#242424" : "#ffffff"
    readonly property color alternateBase: dark ? "#2b2b2b" : "#f5f5f5"
    readonly property color text: dark ? "#f0f0f0" : "#000000"
    readonly property color button: dark ? "#323232" : "#efefef"
    readonly property color light: dark ? "#4b4b4b" : "#ffffff"
    readonly property color midlight: dark ? "#2a2a2a" : "#cacaca"
    readonly property color mid: dark ? "#262626" : "#b8b8b8"
    readonly property color darkC: dark ? "#212121" : "#9f9f9f"
    readonly property color shadow: dark ? "#181818" : "#767676"
    readonly property color highlight: "#308cc6"
    readonly property color highlightedText: dark ? "#f0f0f0" : "#ffffff"
    readonly property color disabledText: dark ? "#828282" : "#bebebe"
    readonly property color placeholder: dark ? "#80f0f0f0" : "#80000000"
    readonly property color link: dark ? "#6cb2f0" : "#1d5fae"
    readonly property color muted: dark ? "#a8a8a8" : "#5c5c5c"
    // Lines between rows and sections, frames of panes, table headers, selected rows.
    readonly property color line: dark ? "#3d3d3d" : "#c9c9c9"
    readonly property color frame: dark ? "#1c1c1c" : "#a9a9a9"
    readonly property color headerBg: dark ? "#3a3a3a" : "#e6e6e6"
    readonly property color selection: dark ? "#2d5878" : "#cde3f3"
    readonly property color tipBg: dark ? "#3c3c3c" : "#ffffdc"

    readonly property color ok: dark ? "#7ccf8e" : "#1e7a35"
    readonly property color warn: dark ? "#e8b35a" : "#8a5a00"
    readonly property color bad: dark ? "#ff8a80" : "#b3261e"
    readonly property color okBg: dark ? "#1f3324" : "#e3f2e6"
    readonly property color warnBg: dark ? "#3d3220" : "#fff4d6"
    readonly property color badBg: dark ? "#3f2321" : "#fde7e5"
    readonly property color infoBg: dark ? "#1f2f3d" : "#e6f0f8"

    // Marks on covers and in track rows; a local unsigned release's cover is drawn see-through.
    readonly property color markBack: "#cc1b1b1b"
    readonly property color markFore: "#ffffff"
    readonly property real dimmed: 0.45

    // Bars: running, done, paused, failed downloads; uploads.
    readonly property color barRun: dark ? "#3d9be0" : "#308cc6"
    readonly property color barDone: dark ? "#4fae63" : "#3a9a4f"
    readonly property color barPaused: dark ? "#8a8a8a" : "#9a9a9a"
    readonly property color barFail: dark ? "#d0574f" : "#c4453c"
    readonly property color barUp: dark ? "#b07fd6" : "#8a55b8"

    // Squares and circles without a picture.
    readonly property var placeholders: dark
        ? ["#3b4f5e", "#4b3f5e", "#5e4b3b", "#3b5e4b", "#5e3b46", "#4f5e3b", "#3b5a5e", "#5e583b"]
        : ["#b9cddb", "#cfc3de", "#e0cbb8", "#bcdcc9", "#e0bcc4", "#cdd9b5", "#b6d6da", "#dcd6b4"]
    readonly property color placeholderText: dark ? "#d8d8d8" : "#3a3a3a"
    function placeholderFor(seed) {
        let h = 0;
        const s = String(seed || "");
        for (let i = 0; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) >>> 0;
        return placeholders[h % placeholders.length];
    }

    // The system font and sizes from it.
    readonly property font font: Qt.application.font
    readonly property real px: font.pixelSize > 0 ? font.pixelSize : Math.round(font.pointSize * 4 / 3)
    readonly property real small: Math.round(px * 0.9)
    readonly property real tiny: Math.round(px * 0.8)
    readonly property real big: Math.round(px * 1.25)
    readonly property real huge: Math.round(px * 1.9)
    readonly property real rowH: Math.round(px * 1.75)
    readonly property string mono: "monospace"

    // The first-start setup's sizes and names (kept from the first app).
    readonly property real h1: huge
    readonly property real h2: big
    readonly property real h3: Math.round(px * 1.08)
    readonly property real gap: Math.round(px * 0.6)
    readonly property real pad: Math.round(px * 0.9)
    readonly property real radius: 2
    readonly property color surface: base
    readonly property color surface2: button
    readonly property color border: line
    readonly property color accent: highlight
    readonly property color accentText: highlightedText
    readonly property color danger: bad
    readonly property color dangerBg: badBg
}
