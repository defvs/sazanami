import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import net.sazanami.app

// The app once connected: the menu bar, the tabs (Library, Downloads, Settings), the player and the status bar; the
// context menus and the separate windows (review, download, import, text, questions, Add an identity), opened through
// Nav's signals.
Item {
    id: shell
    objectName: "shell"
    // The main window (the separate windows stay above it).
    property Window main: null
    property alias library: libraryTab
    property alias downloads: downloadsTab
    property alias settings: settingsTab
    property alias tabs: tabBar
    property alias review: reviewWin
    property alias download: downloadWin
    property alias importer: importWin
    property alias msgBox: msgBox
    property alias text: textWin
    property alias addIdentity: addIdentityWin
    property alias releaseMenu: releaseMenu
    property alias trackMenu: trackMenu
    // A feed sync asked from the menu is running (the node also syncs on its own, every few minutes and after a
    // follow).
    property bool syncing: false

    // Syncs the followed feeds with the connected peers now; the status line shows what came of it.
    function syncNow() {
        if (syncing || !App.connected) return;
        syncing = true;
        App.send("/api/sync", {}, (v) => {
            syncing = false;
            const peers = (v && v.peers) ? v.peers.length : 0;
            const stored = (v && v.stored) || 0;
            if (peers === 0) {
                App.say("No peers to sync with");
                return;
            }
            App.say("Synced with " + Fmt.count(peers) + (peers === 1 ? " peer, " : " peers, ")
                    + (stored ? Fmt.count(stored) + (stored === 1 ? " new entry" : " new entries") : "nothing new"));
            if (stored) Nav.changed();
        }, (m) => { syncing = false; App.fail(m); });
    }

    ColumnLayout {
        anchors.fill: parent
        spacing: 0

        MenuBar {
            id: menuBar
            objectName: "menu-bar"
            Layout.fillWidth: true
            delegate: MenuBarItem {
                id: mbi
                objectName: "menu-" + text.replace(/&/g, "").toLowerCase()
                contentItem: PText {
                    id: mbt
                    // The letter after "&" is underlined, as Qt's own menu bar shows it.
                    readonly property int key: mbi.text.replace(/&&/g, "\u0001").indexOf("&")
                    text: mbi.text.replace(/&(?!&)/g, "").replace(/&&/g, "&")
                    horizontalAlignment: Text.AlignHCenter
                    verticalAlignment: Text.AlignVCenter
                    color: mbi.highlighted ? Theme.highlightedText : Theme.windowText
                    TextMetrics { id: before; font: mbt.font; text: mbt.text.substring(0, Math.max(0, mbt.key)) }
                    TextMetrics { id: letter; font: mbt.font; text: mbt.text.charAt(Math.max(0, mbt.key)) }
                    Rectangle {
                        visible: mbt.key >= 0
                        x: Math.round((mbt.width - mbt.contentWidth) / 2 + before.advanceWidth)
                        y: Math.round(mbt.baselineOffset + 2)
                        width: Math.round(letter.advanceWidth)
                        height: 1
                        color: mbt.color
                    }
                }
            }
            Menu {
                title: "&File"
                MItem { objectName: "menu-import"; text: "&Import…"; shortcutText: "Ctrl+O"; onTriggered: Nav.importRequested() }
                MItem {
                    objectName: "menu-sync"
                    text: "&Sync Now"
                    shortcutText: "F5"
                    enabled: App.connected && !shell.syncing
                    onTriggered: shell.syncNow()
                }
                MenuSeparator {}
                MItem { objectName: "menu-new-group"; text: "&New Group…"; onTriggered: Nav.newGroupRequested() }
                MItem { objectName: "menu-join-group"; text: "&Join Group…"; onTriggered: Nav.joinGroupRequested("") }
                // macOS: links the app's szn onto the PATH (the menu bar is the system's there).
                MItem {
                    objectName: "menu-install-tool"
                    text: "Install Command Line Tool…"
                    visible: ["osx", "macos"].indexOf(Qt.platform.os) >= 0
                    height: visible ? implicitHeight : 0
                    onTriggered: Backend.installCommandLineTool()
                }
                MenuSeparator {}
                MItem { objectName: "menu-quit"; text: "&Quit"; shortcutText: "Ctrl+Q"; onTriggered: shell.quit() }
            }
            Menu {
                title: "&View"
                MItem { objectName: "menu-library"; text: "&Library"; shortcutText: "Ctrl+1"; onTriggered: Nav.tab = 0 }
                MItem { objectName: "menu-downloads"; text: "&Downloads"; shortcutText: "Ctrl+2"; onTriggered: Nav.tab = 1 }
                MItem { objectName: "menu-settings"; text: "&Settings"; shortcutText: "Ctrl+3"; onTriggered: Nav.tab = 2 }
                MenuSeparator {}
                MItem {
                    objectName: "menu-filters"
                    text: "&Filters"
                    checkable: true
                    checked: Nav.filtersShown
                    onTriggered: Nav.filtersShown = checked
                }
                MenuSeparator {}
                MItem { objectName: "menu-system"; text: "System colours"; checkable: true; checked: Theme.choice === "system"; onTriggered: Theme.choose("system") }
                MItem { objectName: "menu-light"; text: "Light"; checkable: true; checked: Theme.choice === "light"; onTriggered: Theme.choose("light") }
                MItem { objectName: "menu-dark"; text: "Dark"; checkable: true; checked: Theme.choice === "dark"; onTriggered: Theme.choose("dark") }
            }
        }

        TabBar {
            id: tabBar
            objectName: "tabs"
            Layout.fillWidth: true
            currentIndex: Nav.tab
            onCurrentIndexChanged: Nav.tab = currentIndex
            Tab { objectName: "tab-library"; text: "Library" }
            Tab { objectName: "tab-downloads"; text: "Downloads" }
            Tab { objectName: "tab-settings"; text: "Settings" }
        }

        StackLayout {
            Layout.fillWidth: true
            Layout.fillHeight: true
            currentIndex: Nav.tab
            LibraryTab { id: libraryTab }
            DownloadsTab { id: downloadsTab }
            SettingsTab { id: settingsTab }
        }

        MiniPlayer { Layout.fillWidth: true }
        StatusLine { Layout.fillWidth: true; asked: shell.syncing }
    }

    function quit() {
        if (shell.main && typeof shell.main.quit === "function") shell.main.quit();
        else Qt.quit();
    }

    // A folder or a ZIP dropped anywhere on the window is imported, and its review opens.
    DropArea {
        id: drop
        objectName: "drop"
        anchors.fill: parent
        keys: ["text/uri-list"]
        onDropped: (d) => {
            if (!d.hasUrls || d.urls.length === 0) return;
            const path = Backend.localPath(String(d.urls[0]));
            if (!path) return;
            Nav.importPath(path);
            d.accept(Qt.CopyAction);
        }
        Rectangle {
            anchors.fill: parent
            anchors.margins: 6
            visible: drop.containsDrag
            color: Qt.rgba(Theme.highlight.r, Theme.highlight.g, Theme.highlight.b, 0.12)
            border.color: Theme.highlight
            border.width: 3
            T {
                anchors.centerIn: parent
                text: "Import"
                font.pixelSize: Theme.huge
                font.bold: true
                color: Theme.highlight
            }
        }
    }

    Connections {
        target: Nav
        function onReviewRequested(id) { reviewWin.openFor(id); }
        function onDownloadRequested(id, tracks) { downloadWin.openFor(id, tracks || []); }
        function onImportRequested() { importWin.open(); }
        function onConfirm(heading, okText, accept, detail) { msgBox.ask(heading, okText, accept, detail); }
        function onTextRequested(id, path) { textWin.openFor(id, path); }
        function onAddIdentityRequested() { addIdentityWin.open(); }
        function onJobShown(id) { Nav.tab = 1; downloadsTab.show(id); }
        function onSettingsSection(section) { Nav.tab = 2; settingsTab.show(section); }
        function onNewGroupRequested() { settingsTab.groups.create(); }
        function onJoinGroupRequested(link) { settingsTab.groups.join(link); }
        function onReleaseMenu(r, at, x, y) {
            releaseMenu.r = r;
            if (at) releaseMenu.popup(at, x, y); else releaseMenu.popup();
        }
        function onTrackMenu(t, list, at, x, y) {
            trackMenu.t = t;
            trackMenu.list = list || [t];
            if (at) trackMenu.popup(at, x, y); else trackMenu.popup();
        }
        function onCloseAll() {
            for (const w of [reviewWin, downloadWin, importWin, textWin, msgBox, addIdentityWin]) w.close();
        }
    }

    // The platform's keys and the usual ones; where they are the same key, Qt calls it ambiguous.
    Shortcut {
        sequences: [StandardKey.Find, "Ctrl+L"]
        onActivated: { Nav.tab = 0; Nav.focusSearch(); }
        onActivatedAmbiguously: activated()
    }
    Shortcut { sequence: "Ctrl+O"; onActivated: Nav.importRequested() }
    Shortcut { sequence: "F5"; onActivated: shell.syncNow() }
    Shortcut { sequences: [StandardKey.Quit, "Ctrl+Q"]; onActivated: shell.quit(); onActivatedAmbiguously: activated() }
    Shortcut { sequence: "Ctrl+1"; onActivated: Nav.tab = 0 }
    Shortcut { sequence: "Ctrl+2"; onActivated: Nav.tab = 1 }
    Shortcut { sequence: "Ctrl+3"; onActivated: Nav.tab = 2 }
    Shortcut { sequences: [StandardKey.Back, "Alt+Left"]; onActivated: Nav.goBack(); onActivatedAmbiguously: activated() }
    Shortcut { sequences: [StandardKey.Forward, "Alt+Right"]; onActivated: Nav.goForward(); onActivatedAmbiguously: activated() }
    Shortcut { sequences: ["Media Play", "Media Pause", "Toggle Media Play/Pause"]; onActivated: Player.toggle() }
    Shortcut { sequence: "Media Next"; onActivated: Player.next() }
    Shortcut { sequence: "Media Previous"; onActivated: Player.previous() }
    MouseArea {
        // The mouse's back and forward buttons.
        anchors.fill: parent
        acceptedButtons: Qt.BackButton | Qt.ForwardButton
        onClicked: (m) => { if (m.button === Qt.BackButton) Nav.goBack(); else Nav.goForward(); }
    }

    // ---- Context menus ----

    Menu {
        id: releaseMenu
        objectName: "release-menu"
        property var r: null
        readonly property string cls: r ? (r.class || "") : ""
        readonly property var artists: r ? Fmt.credits(r.artist) : []
        MItem { objectName: "menu-open"; text: "Open"; onTriggered: Nav.open("release", releaseMenu.r.id) }
        MItem { objectName: "menu-play"; text: "Play"; onTriggered: Player.playRelease(releaseMenu.r.id, "") }
        MenuSeparator {}
        MItem {
            objectName: "menu-act"
            text: releaseMenu.cls === "local" ? "Sign…" : releaseMenu.cls === "own" ? "Edit…" : "Download…"
            enabled: releaseMenu.cls === "local" ? !!releaseMenu.r.path : releaseMenu.cls === "own" ? !!releaseMenu.r.record
                : releaseMenu.cls === "net"
            onTriggered: {
                const r = releaseMenu.r;
                if (releaseMenu.cls === "local") Nav.signRelease(r);
                else if (releaseMenu.cls === "own") Nav.editRelease(r);
                else Nav.downloadRequested(r.id, []);
            }
        }
        MItem {
            objectName: "menu-artist"
            text: "Open artist"
            enabled: releaseMenu.artists.length > 0
            onTriggered: Nav.open("artist", releaseMenu.artists[0])
        }
        MItem {
            objectName: "menu-signer"
            text: "Open signer"
            enabled: !!releaseMenu.r && !!releaseMenu.r.signer
            onTriggered: Nav.open("user", releaseMenu.r.signer.key)
        }
    }
    Menu {
        id: trackMenu
        objectName: "track-menu"
        property var t: null
        property var list: []
        readonly property var rel: t ? (t.release || null) : null
        readonly property var artists: t ? Fmt.credits(t.artist || (rel ? rel.artist : "")) : []
        MItem {
            objectName: "menu-play"
            text: "Play"
            onTriggered: Player.play(trackMenu.list, Math.max(0, trackMenu.list.findIndex((x) => x.pcm_id === trackMenu.t.pcm_id)))
        }
        MItem {
            objectName: "menu-play-release"
            text: "Play release"
            enabled: !!trackMenu.rel
            onTriggered: Player.playRelease(trackMenu.rel.id, trackMenu.t.pcm_id)
        }
        MenuSeparator {}
        MItem {
            objectName: "menu-download-track"
            text: "Download track…"
            enabled: !!trackMenu.t && !!trackMenu.rel && !trackMenu.t.held
            onTriggered: Nav.downloadRequested(trackMenu.rel.id, [trackMenu.t.pcm_id])
        }
        MItem {
            objectName: "menu-open-release"
            text: "Open release"
            enabled: !!trackMenu.rel
            onTriggered: Nav.open("release", trackMenu.rel.id)
        }
        MItem {
            objectName: "menu-artist"
            text: "Open artist"
            enabled: trackMenu.artists.length > 0
            onTriggered: Nav.open("artist", trackMenu.artists[0])
        }
    }

    // ---- Windows ----

    ReviewWindow { id: reviewWin; transientParent: shell.main }
    DownloadWindow { id: downloadWin; transientParent: shell.main }
    ImportWindow { id: importWin; transientParent: shell.main }
    TextWindow { id: textWin; transientParent: shell.main }
    MsgBox { id: msgBox; transientParent: shell.main }

    Connections {
        target: Backend
        function onToolInstalled(error, message) {
            if (error === "" && message === "")
                return;
            msgBox.ask(error ? "The command was not installed" : "Command line tool installed", "OK", null, error || message);
        }
    }
    AddIdentityWindow { id: addIdentityWin; transientParent: shell.main }
}
