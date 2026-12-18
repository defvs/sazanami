pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import net.sazanami.app

// Tab 3: library folders, following and trusts, groups (only once the node has one), identity, backup, node and app
// settings.
// The node's settings (`GET /api/settings`) are held here for the panes: `value(key)`, `set(key, value, fail)` (sent
// at once), `pending(key)` (changed, used from the next start).
Item {
    id: st
    objectName: "settings-tab"
    property int section: 0
    readonly property var sections: ["folders", "follow", "groups", "identity", "backup", "node"]
    readonly property var names: ["Library folders", "Following and trusts", "Groups", "Identity", "Backup", "Node and app"]
    // The sections in the list: Groups only for a node with a group (or the section shown).
    readonly property var listed: sections.filter((s, i) => s !== "groups" || App.hasGroups || i === section)
    property alias folders: foldersPane
    property alias follow: followPane
    property alias groups: groupsPane
    property alias identity: identityPane
    property alias backup: backupPane
    property alias node: nodePane
    property alias prompt: promptWin
    property alias revoke: revokeWin
    property alias restore: restoreWin

    // The answer of `GET /api/settings`.
    property var conf: null
    readonly property bool loaded: !!conf && !!conf.settings
    function value(key) { return loaded ? conf.settings[key] : undefined; }
    function pending(key) { return loaded && (conf.pending || []).indexOf(key) >= 0; }
    function load() { App.fetch("/api/settings", (v) => st.conf = v, (m) => App.fail(m)); }
    // `fail(message)`, when given, takes a refusal instead of the status line.
    // `done()` runs once the node took it.
    function set(key, v, fail, done) {
        const b = {};
        b[key] = v;
        App.send("/api/settings", b, (a) => { st.conf = a; if (done) done(); }, (m) => { if (fail) fail(m); else App.fail(m); st.load(); });
    }

    // Shows a section: "folders", "follow", "groups", "identity", "backup" or "node".
    function show(name) {
        const i = sections.indexOf(name);
        section = i < 0 ? 0 : i;
        if (section === 1) followPane.focusLink();
    }

    // Each section shows from its top.
    onSectionChanged: if (sv.contentItem && sv.contentItem.contentY !== undefined) sv.contentItem.contentY = 0
    onVisibleChanged: if (visible) load()
    Component.onCompleted: if (visible) load()

    SplitView {
        anchors.fill: parent
        orientation: Qt.Horizontal

        Rectangle {
            SplitView.preferredWidth: 190
            SplitView.minimumWidth: 140
            color: Theme.base
            ListView {
                id: list
                objectName: "settings-sections"
                anchors.fill: parent
                anchors.margins: 1
                clip: true
                activeFocusOnTab: true
                model: st.listed
                readonly property int at: st.listed.indexOf(st.sections[st.section])
                currentIndex: at
                function go(i) { if (i >= 0 && i < st.listed.length) st.section = st.sections.indexOf(st.listed[i]); }
                Keys.onUpPressed: go(at - 1)
                Keys.onDownPressed: go(at + 1)
                delegate: Rectangle {
                    id: it
                    required property string modelData
                    required property int index
                    readonly property bool on: st.sections[st.section] === modelData
                    objectName: "settings-section-" + modelData
                    width: ListView.view.width
                    height: Theme.rowH + 6
                    color: on ? (list.activeFocus ? Theme.highlight : Theme.selection) : "transparent"
                    T {
                        anchors.fill: parent
                        anchors.leftMargin: 10
                        anchors.rightMargin: 8
                        verticalAlignment: Text.AlignVCenter
                        text: st.names[st.sections.indexOf(it.modelData)]
                        color: it.on && list.activeFocus ? Theme.highlightedText : Theme.windowText
                    }
                    MouseArea { anchors.fill: parent; onClicked: { list.go(it.index); list.forceActiveFocus(); } }
                }
            }
            Rectangle { anchors.fill: parent; color: "transparent"; border.color: Theme.frame }
        }

        ScrollView {
            id: sv
            objectName: "settings-scroll"
            SplitView.fillWidth: true
            clip: true
            contentWidth: availableWidth
            // The shown pane's height (a StackLayout's own is its tallest pane's).
            contentHeight: stack.y + stack.height
            // Scrolls an item of the shown pane into view (the one with keyboard focus); one taller than the view only
            // when none of it shows.
            function reveal(item) {
                const f = sv.contentItem;
                if (!item || !item.visible || !f || f.contentY === undefined) return;
                let p = item;
                while (p && p.parent !== stack) p = p.parent;
                if (!p || p !== stack.children[stack.currentIndex]) return;
                const y = item.mapToItem(stack, 0, 0).y + stack.y;
                const h = f.height;
                const top = f.contentY;
                if (item.height > h - 16 && y < top + h && y + item.height > top) return;
                if (y < top + 8) f.contentY = Math.max(0, y - 24);
                else if (y + item.height > top + h - 8) f.contentY = Math.min(Math.max(0, f.contentHeight - h), y + item.height - h + 24);
            }
            StackLayout {
                id: stack
                x: 14
                y: 12
                width: sv.availableWidth - 28
                height: children[currentIndex] ? children[currentIndex].implicitHeight + 24 : 0
                currentIndex: st.section
                FoldersPane { id: foldersPane; settings: st; prompt: promptWin }
                FollowPane { id: followPane }
                GroupsPane { id: groupsPane; prompt: promptWin }
                IdentityPane { id: identityPane; revoke: revokeWin }
                BackupPane { id: backupPane; settings: st; restore: restoreWin }
                NodePane { id: nodePane; settings: st }
            }
        }
    }

    Connections {
        target: st.Window.window
        function onActiveFocusItemChanged() { if (st.visible) sv.reveal(st.Window.window.activeFocusItem); }
    }

    PromptWindow { id: promptWin; transientParent: st.Window.window }
    RevokeWindow { id: revokeWin; transientParent: st.Window.window }
    RestoreWindow {
        id: restoreWin
        transientParent: st.Window.window
        // What the node holds now: its identities, groups, follows, settings and folders, in every view.
        onRestored: {
            App.reloadIdentities();
            App.reloadGroups();
            st.load();
            backupPane.load();
            Nav.changed();
        }
    }
}
