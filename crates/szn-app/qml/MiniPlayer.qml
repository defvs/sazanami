import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import net.sazanami.app

// The player along the bottom of every tab: the track, previous / play / next, the position over what has arrived,
// the volume. A track of the network is fetched first and plays while it arrives ("Buffering" until it can).
Rectangle {
    id: bar
    objectName: "mini-player"
    readonly property var t: Player.current
    readonly property var rel: t ? (t.release || null) : null
    readonly property bool narrow: width < 900
    implicitHeight: 56
    color: Theme.window
    Rectangle { width: parent.width; height: 1; color: Theme.frame }

    RowLayout {
        anchors.fill: parent
        anchors.leftMargin: 8
        anchors.rightMargin: 10
        anchors.topMargin: 1
        spacing: 8

        CoverImg {
            objectName: "player-cover"
            visible: !!bar.t
            Layout.preferredWidth: 42
            Layout.preferredHeight: 42
            thumb: bar.t ? (bar.t.thumb || "") : ""
            cls: bar.t ? (bar.t.class || "") : ""
            seed: bar.rel ? (bar.rel.id || "") : ""
            title: bar.rel ? (bar.rel.title || "") : ""
            marked: false
            MouseArea {
                anchors.fill: parent
                cursorShape: Qt.PointingHandCursor
                onClicked: if (bar.rel) Nav.open("release", bar.rel.id)
            }
        }
        ColumnLayout {
            visible: !!bar.t
            Layout.preferredWidth: bar.narrow ? 150 : 260
            Layout.maximumWidth: bar.narrow ? 150 : 260
            spacing: 0
            Link {
                objectName: "player-title"
                Layout.fillWidth: true
                text: bar.t ? (bar.t.title || "") : ""
                color: Theme.windowText
                active: !!bar.rel
                onClicked: Nav.open("release", bar.rel.id)
            }
            T {
                objectName: "player-artist"
                Layout.fillWidth: true
                muted: true
                text: bar.t ? (bar.t.artist || (bar.rel ? bar.rel.artist : "") || "") : ""
            }
        }
        Row {
            spacing: 0
            TButton {
                objectName: "player-previous"
                text: "Previous"
                iconName: "prev"
                iconOnly: true
                enabled: !!bar.t
                onClicked: Player.previous()
            }
            TButton {
                objectName: "player-play"
                readonly property bool going: Player.playing || Player.buffering
                text: going ? "Pause" : "Play"
                iconName: going ? "pause" : "play"
                iconOnly: true
                enabled: !!bar.t
                onClicked: Player.toggle()
            }
            TButton {
                objectName: "player-next"
                text: "Next"
                iconName: "next"
                iconOnly: true
                enabled: !!bar.t && Player.index + 1 < Player.queue.length
                onClicked: Player.next()
            }
        }
        T {
            objectName: "player-position"
            text: Fmt.length(Player.position)
            muted: !bar.t
            font.features: { "tnum": 1 }
            Layout.preferredWidth: implicitWidth
        }
        Slider {
            id: pos
            objectName: "player-seek"
            Layout.fillWidth: true
            Layout.minimumWidth: 80
            from: 0
            to: Math.max(1, Player.duration)
            enabled: !!bar.t
            focusPolicy: Qt.StrongFocus
            Accessible.name: "Position"
            Binding on value { value: Player.position; when: !pos.pressed }
            onMoved: Player.seek(value)
            // What has arrived, under the position.
            background: Rectangle {
                x: pos.leftPadding
                y: pos.topPadding + pos.availableHeight / 2 - height / 2
                width: pos.availableWidth
                height: 5
                radius: 2
                color: Theme.dark ? "#1e1e1e" : "#d6d6d6"
                border.color: Theme.frame
                Rectangle {
                    width: parent.width * Math.max(0, Math.min(1, Player.buffered))
                    height: parent.height
                    radius: 2
                    color: Theme.dark ? "#555555" : "#b4b4b4"
                }
                Rectangle {
                    width: pos.visualPosition * parent.width
                    height: parent.height
                    radius: 2
                    color: Theme.highlight
                }
            }
        }
        T {
            objectName: "player-duration"
            text: Fmt.length(Player.duration)
            muted: true
            font.features: { "tnum": 1 }
            Layout.preferredWidth: implicitWidth
        }
        Row {
            visible: !!bar.t && Player.buffering
            spacing: 4
            Layout.preferredWidth: visible ? implicitWidth : 0
            BusyIndicator {
                running: parent.visible
                width: 18
                height: 18
                anchors.verticalCenter: parent.verticalCenter
            }
            T {
                objectName: "player-buffering"
                text: "Buffering"
                muted: true
                anchors.verticalCenter: parent.verticalCenter
            }
        }
        T {
            objectName: "player-error"
            visible: !!bar.t && Player.error !== "" && !Player.buffering
            Layout.maximumWidth: 260
            text: Player.error
            color: Theme.bad
        }
        // No audio device: the tracks play to nothing (narrow: the icon alone, its words on hover).
        Row {
            id: noOut
            objectName: "player-no-output"
            visible: Player.audio !== null && !Player.hasOutput
            spacing: 4
            Layout.preferredWidth: visible ? implicitWidth : 0
            Icon { name: "mute"; size: 14; color: Theme.warn; anchors.verticalCenter: parent.verticalCenter }
            T { visible: !bar.narrow; text: "No sound output"; color: Theme.warn; anchors.verticalCenter: parent.verticalCenter }
            HoverHandler { id: noOutHover; enabled: bar.narrow }
            Tip { parent: noOut; text: "No sound output"; shown: noOutHover.hovered }
        }
        Icon {
            visible: !bar.narrow && (Player.audio === null || Player.hasOutput)
            name: "volume"
            size: 14
            color: Theme.muted
        }
        Slider {
            objectName: "player-volume"
            visible: !bar.narrow && (Player.audio === null || Player.hasOutput)
            Layout.preferredWidth: 90
            from: 0
            to: 1
            value: Player.volume
            focusPolicy: Qt.StrongFocus
            onMoved: Player.volume = value
            Accessible.name: "Volume"
        }
    }
}
