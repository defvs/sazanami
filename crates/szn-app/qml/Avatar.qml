import QtQuick
import net.sazanami.app

// A user as a circle: their picture (`avatar`, a blob), else two letters from their name, else from their key.
// `user` sets all of it from a user row.
Item {
    id: a
    property var user: null
    property string avatar: user ? (user.avatar || "") : ""
    property string name: user ? (user.name || "") : ""
    property string key: user ? (user.key || "") : ""
    readonly property bool shown: pic.status === "ready"
    readonly property real dpr: Screen.devicePixelRatio > 0 ? Screen.devicePixelRatio : 1
    implicitWidth: 48
    implicitHeight: 48

    Rectangle {
        anchors.fill: parent
        radius: width / 2
        visible: !a.shown
        color: Theme.placeholderFor(a.key || a.name)
        border.color: Theme.dark ? "#30ffffff" : "#26000000"
        PText {
            anchors.centerIn: parent
            text: Fmt.initials(a.name, a.key)
            font.pixelSize: Math.max(8, Math.round(a.height * 0.36))
            font.weight: Font.DemiBold
            color: Theme.placeholderText
        }
    }
    Picture {
        id: pic
        anchors.fill: parent
        blob: /^[0-9a-f]{64}$/.test(a.avatar) ? a.avatar : ""
        fill: true
        round: true
        pw: Math.ceil(a.width * a.dpr / 16) * 16
        ph: Math.ceil(a.height * a.dpr / 16) * 16
    }
    Rectangle {
        anchors.fill: parent
        radius: width / 2
        visible: a.shown
        color: "transparent"
        border.color: Theme.dark ? "#30ffffff" : "#26000000"
    }
}
