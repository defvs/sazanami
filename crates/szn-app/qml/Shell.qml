import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

// The app once connected: the side bar and the page shown.
Item {
    id: shell
    property alias page: pages.item
    property alias ask: ask

    // Pages by path; the groups in the pattern are the page's `args`.
    readonly property var routes: [
        [/^\/$/, "LibraryPage.qml"],
        [/^\/search$/, "SearchPage.qml"],
        [/^\/release\/([0-9a-f]{8,64})$/, "ReleasePage.qml"],
        [/^\/log\/([0-9a-f]{8,64})$/, "LogPage.qml"],
        [/^\/files$/, "FilesPage.qml"],
        [/^\/import\/(\d+)$/, "ImportPage.qml"],
        [/^\/downloads$/, "DownloadsPage.qml"],
        [/^\/following$/, "FollowingPage.qml"],
        [/^\/key\/(szn1[0-9a-z]+)$/, "KeyPage.qml"],
        [/^\/identity$/, "IdentityPage.qml"],
        [/^\/identity\/add$/, "AddIdentityPage.qml"]
    ]

    function showPage() {
        error.text = "";
        for (const [re, file] of routes) {
            const m = App.path.match(re);
            if (m) {
                pages.source = "";
                pages.setSource(Qt.resolvedUrl(file), { args: m.slice(1), query: App.query });
                pages.forceActiveFocus();
                return;
            }
        }
        pages.source = "";
        pages.setSource(Qt.resolvedUrl("NoPage.qml"), {});
    }
    Connections {
        target: App
        function onGenChanged() { shell.showPage(); }
        function onFailed(message) { error.text = message; }
    }
    Component.onCompleted: { App.asker = ask; showPage(); }
    Component.onDestruction: if (App.asker === ask) App.asker = null

    RowLayout {
        anchors.fill: parent
        spacing: 0
        Sidebar {
            id: side
            Layout.fillHeight: true
            Layout.preferredWidth: shell.width < 1000 ? 184 : 216
        }
        ColumnLayout {
            Layout.fillWidth: true
            Layout.fillHeight: true
            spacing: 0
            Msg {
                id: error
                objectName: "app-error"
                Layout.margins: 12
                Layout.bottomMargin: 0
            }
            Loader {
                id: pages
                objectName: "page"
                Layout.fillWidth: true
                Layout.fillHeight: true
                focus: true
            }
        }
    }

    Ask { id: ask; objectName: "ask" }

    // The platform's keys and the usual ones; where they are the same key, Qt calls it ambiguous.
    Shortcut {
        sequences: [StandardKey.Find, "Ctrl+L"]
        onActivated: { side.search.forceActiveFocus(); side.search.selectAll(); }
        onActivatedAmbiguously: activated()
    }
    Shortcut { sequences: [StandardKey.Back, "Alt+Left"]; onActivated: App.goBack(); onActivatedAmbiguously: activated() }
    Shortcut { sequences: [StandardKey.Forward, "Alt+Right"]; onActivated: App.goForward(); onActivatedAmbiguously: activated() }
    Shortcut { sequences: [StandardKey.Refresh, "Ctrl+R"]; onActivated: App.refresh(); onActivatedAmbiguously: activated() }
    Shortcut { sequence: "Ctrl+1"; onActivated: App.go("/") }
    Shortcut { sequence: "Ctrl+2"; onActivated: App.go("/files") }
    Shortcut { sequence: "Ctrl+3"; onActivated: App.go("/downloads") }
    Shortcut { sequence: "Ctrl+4"; onActivated: App.go("/following") }
    Shortcut { sequence: "Ctrl+5"; onActivated: App.go("/identity") }
    MouseArea {
        // Mouse back and forward buttons.
        anchors.fill: parent
        acceptedButtons: Qt.BackButton | Qt.ForwardButton
        onClicked: (m) => { if (m.button === Qt.BackButton) App.goBack(); else App.goForward(); }
    }
}
