import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

// A page: a scrolling column, as wide as the window up to a limit. A page loads its data in `load()`, called when it
// is shown and again on App.refresh().
Flickable {
    id: page
    default property alias content: col.data
    property alias spacing: col.spacing
    // The window title while the page is shown ("" for the app's name alone).
    property string title: ""
    // Route arguments (from the path) and query.
    property var args: []
    property var query: ({})
    readonly property real margin: width < 700 ? 12 : 20
    // The column's widest.
    property real maxWidth: 1180
    function load() {}

    contentWidth: width
    contentHeight: col.implicitHeight + 2 * margin + 48
    clip: true
    boundsBehavior: Flickable.StopAtBounds
    flickableDirection: Flickable.VerticalFlick
    ScrollBar.vertical: ScrollBar { objectName: "page-scroll"; policy: page.contentHeight > page.height + 1 ? ScrollBar.AlwaysOn : ScrollBar.AlwaysOff }
    onTitleChanged: App.title = title

    ColumnLayout {
        id: col
        x: Math.max(page.margin, (page.width - page.maxWidth) / 2)
        y: page.margin
        width: Math.min(page.maxWidth, page.width - 2 * page.margin - 10)
        spacing: Theme.gap * 1.5
    }

    // Keeps the item with keyboard focus in view.
    function reveal(item) {
        if (!item || !page.contentItem) return;
        let p = item;
        while (p && p !== col) p = p.parent;
        if (!p) return;
        const r = item.mapToItem(page.contentItem, 0, 0);
        if (r.y < contentY + 8) contentY = Math.max(0, r.y - 24);
        else if (r.y + item.height > contentY + height - 8) contentY = Math.min(Math.max(0, contentHeight - height), r.y + item.height - height + 24);
    }
    Connections {
        target: page.Window.window
        function onActiveFocusItemChanged() { page.reveal(page.Window.window.activeFocusItem); }
    }
    Keys.onPressed: (e) => {
        const step = height * 0.9;
        if (e.key === Qt.Key_PageDown) { contentY = Math.min(Math.max(0, contentHeight - height), contentY + step); e.accepted = true; }
        else if (e.key === Qt.Key_PageUp) { contentY = Math.max(0, contentY - step); e.accepted = true; }
    }
    Connections {
        target: App
        function onRefreshed() { page.load(); }
    }
    Component.onCompleted: { App.title = title; load(); }
}
