import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import QtCore
import Qt.labs.folderlistmodel
import net.sazanami.app

// File → Import…: a folder or ZIP to review and sign. The folders and ZIPs of a folder of this computer, the path,
// Open.
Win {
    id: w
    objectName: "import-window"
    width: 640
    height: 420
    minimumWidth: 420
    minimumHeight: 300
    flags: Qt.Dialog
    title: "Import"
    readonly property string here: Backend.localPath(String(folders.folder))
    property alias view: list

    property Settings store: Settings {
        category: "import"
        property string folder: ""
    }

    function open() {
        path.text = "";
        list.currentIndex = -1;
        // StandardPaths gives URLs.
        const start = String(store.folder || StandardPaths.writableLocation(StandardPaths.MusicLocation)
            || StandardPaths.writableLocation(StandardPaths.HomeLocation));
        folders.folder = start.indexOf("file:") === 0 ? start : Backend.fileUrl(start);
        show();
        raise();
        requestActivate();
        list.forceActiveFocus();
    }
    function enter(url) {
        folders.folder = url;
        list.currentIndex = -1;
        path.text = "";
        store.folder = String(url);
    }
    function accept() {
        const p = path.text.trim();
        if (!p) return;
        store.folder = String(folders.folder);
        close();
        Nav.importPath(p);
    }

    FolderListModel {
        id: folders
        showDirs: true
        showDirsFirst: true
        showDotAndDotDot: false
        showHidden: false
        nameFilters: ["*.zip", "*.ZIP", "*.Zip"]
        sortCaseSensitive: false
    }

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: 12
        spacing: 8
        T {
            text: "Import"
            font.pixelSize: Theme.big
            font.bold: true
        }
        RowLayout {
            Layout.fillWidth: true
            spacing: 4
            TButton {
                objectName: "import-up"
                text: "Up"
                iconName: "collapse"
                iconOnly: true
                enabled: String(folders.parentFolder) !== ""
                onClicked: w.enter(folders.parentFolder)
            }
            T {
                objectName: "import-folder"
                Layout.fillWidth: true
                muted: true
                elide: Text.ElideMiddle
                text: w.here
            }
        }
        Rectangle {
            Layout.fillWidth: true
            Layout.fillHeight: true
            color: Theme.base
            border.color: list.activeFocus ? Theme.highlight : Theme.frame
            ListView {
                id: list
                objectName: "import-list"
                anchors.fill: parent
                anchors.margins: 1
                clip: true
                model: folders
                currentIndex: -1
                keyNavigationEnabled: true
                boundsBehavior: Flickable.StopAtBounds
                ScrollBar.vertical: ScrollBar { visible: size < 1 }
                onCurrentIndexChanged: if (currentIndex >= 0) path.text = folders.get(currentIndex, "filePath")
                Keys.onReturnPressed: w.accept()
                Keys.onEnterPressed: w.accept()
                Keys.onPressed: (e) => {
                    if (e.key === Qt.Key_Backspace || (e.key === Qt.Key_Up && (e.modifiers & Qt.AltModifier))) {
                        if (String(folders.parentFolder) !== "") w.enter(folders.parentFolder);
                        e.accepted = true;
                    } else if (e.key === Qt.Key_Right && currentIndex >= 0 && folders.isFolder(currentIndex)) {
                        w.enter(folders.get(currentIndex, "fileUrl"));
                        e.accepted = true;
                    }
                }
                delegate: Rectangle {
                    id: row
                    required property int index
                    required property string fileName
                    required property url fileUrl
                    required property bool fileIsDir
                    readonly property bool sel: ListView.isCurrentItem
                    readonly property bool lit: sel && list.activeFocus
                    objectName: "import-entry"
                    width: ListView.view.width
                    height: Theme.rowH
                    color: sel ? (list.activeFocus ? Theme.highlight : Theme.selection) : index % 2 ? Theme.alternateBase : Theme.base
                    Row {
                        anchors.fill: parent
                        anchors.leftMargin: 6
                        spacing: 6
                        Icon {
                            anchors.verticalCenter: parent.verticalCenter
                            name: row.fileIsDir ? "folder" : "zip"
                            size: 14
                            color: row.lit ? Theme.highlightedText : Theme.muted
                            color2: row.lit ? Theme.highlight : row.color
                        }
                        T {
                            anchors.verticalCenter: parent.verticalCenter
                            width: parent.width - 30
                            text: row.fileName
                            color: row.lit ? Theme.highlightedText : Theme.windowText
                        }
                    }
                    MouseArea {
                        anchors.fill: parent
                        onClicked: { list.currentIndex = row.index; list.forceActiveFocus(); }
                        // A folder opens (to reach the release folders inside it); a ZIP is imported.
                        onDoubleClicked: {
                            if (row.fileIsDir) w.enter(row.fileUrl);
                            else { list.currentIndex = row.index; w.accept(); }
                        }
                    }
                }
            }
        }
        RowLayout {
            Layout.fillWidth: true
            spacing: 6
            Field {
                id: path
                objectName: "import-path"
                Layout.fillWidth: true
                hint: "Folder or ZIP"
                onAccepted: w.accept()
            }
            PButton {
                objectName: "import-cancel"
                text: "Cancel"
                onClicked: w.close()
            }
            PButton {
                objectName: "import-open"
                text: "Open"
                highlighted: true
                enabled: path.text.trim() !== ""
                onClicked: w.accept()
            }
        }
    }
}
