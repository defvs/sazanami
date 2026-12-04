import QtQuick
import QtQuick.Controls
import net.sazanami.app

// A window in Fusion's palette, light or dark: the main window and every separate one (review, download, questions).
// Escape closes a separate window.
ApplicationWindow {
    id: w
    // A separate window (not the main one): closed by Escape.
    property bool dialog: true
    color: Theme.window
    font: Theme.font

    palette.window: Theme.window
    palette.active.windowText: Theme.windowText
    palette.inactive.windowText: Theme.windowText
    palette.active.base: Theme.base
    palette.inactive.base: Theme.base
    palette.alternateBase: Theme.alternateBase
    palette.active.text: Theme.text
    palette.inactive.text: Theme.text
    palette.button: Theme.button
    palette.active.buttonText: Theme.windowText
    palette.inactive.buttonText: Theme.windowText
    palette.brightText: "#ffffff"
    palette.light: Theme.light
    palette.midlight: Theme.midlight
    palette.mid: Theme.mid
    palette.dark: Theme.darkC
    palette.shadow: Theme.shadow
    palette.active.highlight: Theme.highlight
    palette.inactive.highlight: Theme.highlight
    palette.highlightedText: Theme.highlightedText
    palette.link: Theme.link
    palette.linkVisited: Theme.link
    palette.placeholderText: Theme.placeholder
    palette.toolTipBase: Theme.tipBg
    palette.toolTipText: Theme.windowText
    // Roles with a disabled colour are set per group: one value for all groups would cover the disabled one too.
    palette.disabled.windowText: Theme.disabledText
    palette.disabled.text: Theme.disabledText
    palette.disabled.buttonText: Theme.disabledText
    palette.disabled.base: Theme.window
    palette.disabled.highlight: Theme.dark ? "#4a4a4a" : "#9a9a9a"

    // A separate window opens no larger than the screen's free area (less a title bar): on a small screen its own
    // size could run past the screen's edge.
    onVisibleChanged: {
        if (!visible || !dialog || !screen) return;
        const sw = Math.min(screen.width, screen.desktopAvailableWidth || screen.width) - 16;
        const sh = Math.min(screen.height, screen.desktopAvailableHeight || screen.height) - 48;
        if (width > sw) width = Math.max(minimumWidth, sw);
        if (height > sh) height = Math.max(minimumHeight, sh);
    }

    Shortcut {
        enabled: w.dialog && w.active
        sequence: "Esc"
        onActivated: w.close()
    }
}
