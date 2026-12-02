import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import net.sazanami.app

// The side bar: search, the pages, which identity signs, the theme.
Rectangle {
    id: s
    property alias search: search
    color: Theme.surface
    ColumnLayout {
        anchors.fill: parent
        anchors.margins: 12
        spacing: 4

        Row {
            spacing: 8
            Layout.bottomMargin: 8
            Image {
                source: "qrc:/sazanami/icon.png"
                width: 26
                height: 26
                sourceSize.width: 64
                sourceSize.height: 64
                anchors.verticalCenter: parent.verticalCenter
                smooth: true
                mipmap: true
            }
            PText {
                text: "Sazanami"
                font.pixelSize: Theme.h3
                font.weight: Font.DemiBold
                anchors.verticalCenter: parent.verticalCenter
            }
        }

        Field {
            id: search
            objectName: "search"
            Layout.fillWidth: true
            Layout.bottomMargin: 8
            hint: "Search"
            text: App.path === "/search" ? (App.query.q || "") : ""
            onAccepted: if (text.trim()) App.go(App.url("/search", { q: text.trim() }))
        }

        Repeater {
            model: [["library", "Library", "/"], ["files", "Files", "/files"], ["downloads", "Downloads", "/downloads"],
                ["following", "Following", "/following"], ["identity", "Identity", "/identity"]]
            NavItem {
                required property var modelData
                objectName: "nav-" + modelData[0]
                Layout.fillWidth: true
                text: modelData[1]
                to: modelData[2]
                on: App.tabOf(App.path) === modelData[0]
            }
        }

        Item { Layout.fillHeight: true }

        ColumnLayout {
            visible: App.identities.length > 1
            Layout.fillWidth: true
            spacing: 2
            Muted { text: "Sign as"; font.pixelSize: Theme.small }
            Combo {
                objectName: "sign-as"
                Layout.fillWidth: true
                choices: App.identities.map((i) => [i.key, i.name || i.fp])
                onPicked: (v) => App.setAs(v)
                // Kept in step with App.actAs, which the identity page sets too (picking a choice assigns `value`,
                // which would end a plain binding).
                Binding on value { value: App.asKey() }
            }
        }

        ColumnLayout {
            visible: App.remote
            Layout.fillWidth: true
            Layout.topMargin: 6
            spacing: 2
            Muted { text: Backend.remote; font.pixelSize: Theme.small; elide: Text.ElideMiddle; Layout.fillWidth: true }
            Btn {
                objectName: "disconnect"
                text: "Disconnect"
                small: true
                onClicked: Backend.disconnect()
            }
        }

        Switch {
            id: dark
            objectName: "dark"
            Layout.topMargin: 6
            checked: Theme.dark
            focusPolicy: Qt.StrongFocus
            onToggled: Theme.setDark(checked)
            text: "Dark"
            contentItem: PText {
                text: dark.text
                leftPadding: dark.indicator.width + dark.spacing
                verticalAlignment: Text.AlignVCenter
            }
            Accessible.name: "Dark"
        }
    }
    Rectangle {
        anchors.right: parent.right
        width: 1
        height: parent.height
        color: Theme.border
    }
}
