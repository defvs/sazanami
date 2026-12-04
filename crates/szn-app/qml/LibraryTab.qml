import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import net.sazanami.app

// The Library tab: one search over users, releases, tracks and artists; chips narrow it to one; pages (a release, an
// artist, a user) open over the results.
Item {
    id: lib
    objectName: "library-tab"
    property alias searchField: search
    property alias pageItem: pageLoader.item
    property alias results: resultsView

    function focusSearch() { search.forceActiveFocus(); search.selectAll(); }
    function show(x) {}

    Connections {
        target: Nav
        function onFocusSearch() { lib.focusSearch(); }
    }

    readonly property var sorts: {
        const s = [["relevance", "Relevance"], ["date", "Release date"], ["title", "Title"], ["artist", "Artist"]];
        if (Nav.category === "tracks") s.push(["release", "Release"], ["length", "Length"]);
        return s;
    }

    ColumnLayout {
        anchors.fill: parent
        spacing: 0

        ToolBar {
            objectName: "library-toolbar"
            Layout.fillWidth: true
            RowLayout {
                anchors.fill: parent
                spacing: 4
                TButton {
                    objectName: "nav-back"
                    text: "Back"
                    iconName: "back"
                    iconOnly: true
                    enabled: Nav.back.length > 0
                    onClicked: Nav.goBack()
                }
                TButton {
                    objectName: "nav-forward"
                    text: "Forward"
                    iconName: "forward"
                    iconOnly: true
                    enabled: Nav.forward.length > 0
                    onClicked: Nav.goForward()
                }
                TButton {
                    objectName: "nav-home"
                    text: "Home"
                    iconName: "home"
                    iconOnly: true
                    enabled: !Nav.atHome
                    onClicked: Nav.home()
                }
                Field {
                    id: search
                    objectName: "search"
                    Layout.fillWidth: true
                    Layout.minimumWidth: 120
                    Layout.maximumWidth: 640
                    hint: "Search"
                    leftPadding: 26
                    text: Nav.query
                    Accessible.name: "Search"
                    Icon {
                        name: "search"
                        size: 14
                        color: Theme.muted
                        anchors.left: parent.left
                        anchors.leftMargin: 7
                        anchors.verticalCenter: parent.verticalCenter
                    }
                    // The results follow the typing; Enter shows them at once.
                    onTextEdited: typing.restart()
                    onAccepted: { typing.stop(); Nav.search(text); }
                    Keys.onEscapePressed: (e) => {
                        if (text !== "") { text = ""; typing.stop(); Nav.search(""); }
                        else e.accepted = false;
                    }
                    Keys.onDownPressed: if (resultsView.visible) resultsView.forceActiveFocus()
                    Timer {
                        id: typing
                        interval: 250
                        onTriggered: Nav.search(search.text)
                    }
                    Connections {
                        target: Nav
                        function onQueryChanged() { if (search.text !== Nav.query) search.text = Nav.query; }
                    }
                }
                TButton {
                    objectName: "filters"
                    text: "Filters"
                    iconName: "filter"
                    checkable: true
                    checked: Nav.filtersShown
                    onToggled: Nav.filtersShown = checked
                    iconColor: Nav.filtered ? Theme.highlight : Theme.windowText
                }
                ToolSeparator {}
                T { text: "Sort" }
                Combo {
                    objectName: "sort"
                    choices: lib.sorts
                    value: Nav.sort
                    onPicked: (k) => Nav.sort = k
                    implicitContentWidthPolicy: ComboBox.WidestText
                    Layout.preferredWidth: 120
                }
                TButton {
                    objectName: "sort-direction"
                    text: Nav.desc ? "Descending" : "Ascending"
                    iconName: Nav.desc ? "down" : "up"
                    iconOnly: true
                    enabled: Nav.sort !== "relevance"
                    onClicked: Nav.desc = !Nav.desc
                }
                Item { Layout.fillWidth: true }
                TButton {
                    id: more
                    objectName: "library-more"
                    text: "More"
                    iconName: "dots"
                    iconOnly: true
                    onClicked: moreMenu.popup(more, 0, more.height)
                    Menu {
                        id: moreMenu
                        MItem { objectName: "menu-import"; text: "Import…"; onTriggered: Nav.importRequested() }
                        MItem {
                            objectName: "menu-rescan"
                            text: "Rescan library folders"
                            onTriggered: App.send("/api/library/scan", {}, () => Nav.changed(), (m) => App.fail(m))
                        }
                        MItem { objectName: "menu-follow-link"; text: "Follow by link…"; onTriggered: Nav.settingsSection("follow") }
                    }
                }
            }
        }

        // Chips: one category at a time; none is everything.
        RowLayout {
            Layout.fillWidth: true
            Layout.leftMargin: 8
            Layout.rightMargin: 8
            Layout.topMargin: 6
            Layout.bottomMargin: 6
            spacing: 6
            Repeater {
                model: [["users", "Users"], ["releases", "Releases"], ["tracks", "Tracks"], ["artists", "Artists"]]
                delegate: PButton {
                    required property var modelData
                    objectName: "chip-" + modelData[0]
                    text: modelData[1]
                    checkable: true
                    checked: Nav.category === modelData[0] && Nav.page === null
                    Layout.preferredWidth: Math.max(implicitWidth, 80)
                    onClicked: {
                        Nav.category = Nav.category === modelData[0] && Nav.page === null ? "all" : modelData[0];
                        Nav.results();
                        Nav.moved();
                        checked = Qt.binding(() => Nav.category === modelData[0] && Nav.page === null);
                    }
                }
            }
            Item { Layout.fillWidth: true }
        }
        Rectangle { Layout.fillWidth: true; implicitHeight: 1; color: Theme.line }

        SplitView {
            Layout.fillWidth: true
            Layout.fillHeight: true
            orientation: Qt.Horizontal

            FilterPane {
                visible: Nav.filtersShown && Nav.page === null
                SplitView.preferredWidth: 200
                SplitView.minimumWidth: 160
                SplitView.maximumWidth: 320
                topPadding: 8
                leftPadding: 8
                rightPadding: 8
                bottomPadding: 8
            }
            Item {
                SplitView.fillWidth: true
                clip: true
                ResultsView {
                    id: resultsView
                    anchors.fill: parent
                    visible: Nav.page === null
                }
                Loader {
                    id: pageLoader
                    anchors.fill: parent
                    active: Nav.page !== null
                    sourceComponent: !Nav.page ? null : Nav.page.kind === "release" ? releaseC
                        : Nav.page.kind === "artist" ? artistC : userC
                }
            }
        }
    }

    Component { id: releaseC; ReleasePage { rid: Nav.page ? Nav.page.id : "" } }
    Component { id: artistC; ArtistPage { name: Nav.page ? Nav.page.id : "" } }
    Component { id: userC; UserPage { key: Nav.page ? Nav.page.id : "" } }
}
