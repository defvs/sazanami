import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import net.sazanami.app

// The search's filters: classes (with their marks) and what trusted users alone bring, where releases come from (the
// public network, the unsigned releases here and each private group the node is in), type, format, years.
ScrollView {
    id: f
    objectName: "filter-pane"
    contentWidth: availableWidth
    clip: true

    // A class's swatch: a cover square for the classes the cover itself shows, the mark alone, full size, for the
    // others; a shield for what trusted users alone bring.
    component Swatch: Item {
        id: sw
        property string cls: ""
        implicitWidth: 18
        implicitHeight: 18
        readonly property bool cover: cls === "local" || cls === "shared"
        readonly property string icon: ({ trusted: "trusted", group: "group", "public": "globe" })[cls] || ""
        Rectangle {
            visible: sw.cover
            anchors.fill: parent
            color: Theme.placeholders[2]
            opacity: sw.cls === "local" ? Theme.dimmed : 1
            border.color: Theme.frame
        }
        Mark {
            visible: !sw.cover && !sw.icon
            cls: sw.cls
            tip: false
            onCover: false
            size: 18
            anchors.centerIn: parent
        }
        Icon {
            visible: sw.icon !== ""
            name: sw.icon
            size: 18
            anchors.centerIn: parent
        }
    }
    // A check box of a group of Nav ("classes", "sources", "kinds"), or a format.
    component Flag: CheckBox {
        id: cb
        property string group: ""
        property string key: ""
        property string cls: ""
        objectName: "filter-" + key
        Binding on checked { value: cb.group === "formats" ? !Nav.formatsOff[cb.key] : Nav[cb.group][cb.key] !== false }
        onToggled: {
            if (group === "formats") Nav.setFormat(key, checked);
            else Nav.setFlag(group, key, checked);
        }
        padding: 2
        focusPolicy: Qt.StrongFocus
        Accessible.name: text
        contentItem: Row {
            leftPadding: cb.indicator.width + cb.spacing
            spacing: 6
            Swatch {
                visible: cb.cls !== ""
                cls: cb.cls
                anchors.verticalCenter: parent.verticalCenter
            }
            T {
                text: cb.text
                anchors.verticalCenter: parent.verticalCenter
            }
        }
    }
    component Year: Field {
        id: y
        property string which: "yearFrom"
        objectName: "filter-" + which
        Layout.fillWidth: true
        Layout.minimumWidth: 56
        hint: "Year"
        validator: IntValidator { bottom: 0; top: 2100 }
        Binding on text { value: Nav[y.which] > 0 ? String(Nav[y.which]) : "" }
        onEditingFinished: Nav[which] = Number(text) >= 1000 ? Number(text) : 0
        onTextEdited: if (text.length === 4 || text.length === 0) Nav[which] = Number(text) || 0
    }

    ColumnLayout {
        width: f.availableWidth
        spacing: 8

        Group {
            title: "Show"
            Layout.fillWidth: true
            ColumnLayout {
                spacing: 0
                Repeater {
                    model: Nav.showOrder
                    delegate: Flag {
                        required property string modelData
                        group: "classes"
                        key: modelData
                        cls: modelData
                        text: Nav.classNames[modelData]
                    }
                }
            }
        }
        Group {
            objectName: "filter-from"
            title: "From"
            Layout.fillWidth: true
            ColumnLayout {
                spacing: 0
                Flag {
                    group: "sources"
                    key: "public"
                    cls: "public"
                    text: "Public"
                }
                Flag {
                    group: "sources"
                    key: "unsigned"
                    cls: "local"
                    text: Nav.classNames.local
                }
                Repeater {
                    model: App.sourceGroups
                    delegate: Flag {
                        required property var modelData
                        objectName: "filter-group-" + modelData.id
                        group: "sources"
                        key: modelData.id
                        cls: "group"
                        text: modelData.name
                    }
                }
            }
        }
        Group {
            title: "Type"
            Layout.fillWidth: true
            ColumnLayout {
                spacing: 0
                Repeater {
                    model: Nav.kindOrder
                    delegate: Flag {
                        required property string modelData
                        group: "kinds"
                        key: modelData
                        text: Fmt.kind(modelData)
                    }
                }
            }
        }
        Group {
            title: "Format"
            visible: Nav.formats.length > 0
            Layout.fillWidth: true
            ColumnLayout {
                spacing: 0
                Repeater {
                    model: Nav.formats
                    delegate: Flag {
                        required property string modelData
                        group: "formats"
                        key: modelData
                        text: "FLAC " + modelData
                    }
                }
            }
        }
        Group {
            title: "Released"
            Layout.fillWidth: true
            GridLayout {
                columns: 2
                columnSpacing: 6
                rowSpacing: 4
                anchors.left: parent.left
                anchors.right: parent.right
                T { text: "From" }
                Year { which: "yearFrom" }
                T { text: "To" }
                Year { which: "yearTo" }
            }
        }
        PButton {
            objectName: "filter-reset"
            text: "Reset"
            enabled: Nav.filtered
            onClicked: Nav.resetFilters()
        }
        Item { Layout.fillHeight: true }
    }
}
