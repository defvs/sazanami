pragma Singleton
import QtQuick
import QtCore

// Colours (the web page's tokens), sizes and fonts. Light and dark follow the system unless the switch says
// otherwise.
QtObject {
    id: t

    // "" follows the system; "light" or "dark" is the user's choice.
    property string choice: store.theme
    readonly property bool systemDark: Qt.styleHints.colorScheme === Qt.ColorScheme.Dark
    readonly property bool dark: choice === "dark" || (choice === "" && systemDark)

    function setDark(on) {
        const want = on ? "dark" : "light";
        store.theme = (want === (systemDark ? "dark" : "light")) ? "" : want;
    }

    property Settings store: Settings {
        category: "ui"
        property string theme: ""
    }

    readonly property color bg: dark ? "#111315" : "#f6f6f4"
    readonly property color surface: dark ? "#1a1d20" : "#ffffff"
    readonly property color surface2: dark ? "#23272b" : "#eeefed"
    readonly property color text: dark ? "#e4e6e8" : "#1a1c1e"
    readonly property color muted: dark ? "#a3a9af" : "#595f65"
    readonly property color border: dark ? "#353a40" : "#d5d8db"
    readonly property color accent: dark ? "#5aa7dd" : "#1c5d8c"
    readonly property color accentText: dark ? "#0b1620" : "#ffffff"
    readonly property color link: dark ? "#7cbbe8" : "#175a8a"
    readonly property color danger: dark ? "#ff9a8f" : "#a8261c"
    readonly property color dangerBg: dark ? "#3a1a17" : "#fbe9e7"
    readonly property color warn: dark ? "#f2bd62" : "#7d5200"
    readonly property color warnBg: dark ? "#352812" : "#fdf1dc"
    readonly property color ok: dark ? "#86d69c" : "#1d6a33"
    readonly property color okBg: dark ? "#16301e" : "#e4f3e7"
    readonly property color infoBg: dark ? "#182a3a" : "#e7f0f8"
    readonly property color mark: dark ? "#4a4114" : "#fff3b0"
    readonly property color selection: dark ? "#2a4a66" : "#cfe2f3"
    readonly property var placeholders: dark
        ? ["#2b3b48", "#382f48", "#483a2e", "#2c4538", "#482e35", "#3a4530", "#2c4447", "#45412c"]
        : ["#c8d9e6", "#d9cfe6", "#e6d6c8", "#c9e3d4", "#e3c9cf", "#d6e0c4", "#c4dde0", "#e0dcc4"]

    // The system font, and sizes derived from it.
    readonly property font font: Qt.application.font
    readonly property real base: font.pixelSize > 0 ? font.pixelSize : Math.round(font.pointSize * 4 / 3)
    readonly property real small: Math.round(base * 0.88)
    readonly property real tiny: Math.round(base * 0.8)
    readonly property real h1: Math.round(base * 1.6)
    readonly property real h2: Math.round(base * 1.25)
    readonly property real h3: Math.round(base * 1.08)
    readonly property string mono: "monospace"

    // Spacing.
    readonly property real gap: Math.round(base * 0.6)
    readonly property real pad: Math.round(base * 0.9)
    readonly property real radius: 6
}
