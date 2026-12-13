import QtQuick
import net.sazanami.app

// A release's mark: a globe (on the network, not here), a person (signed by you), a padlock (here, signed, in a
// folder not shared); nothing for the other classes. A release with a record of a private group shows two people instead
// (`groups`: the release's groups, [{id, name}]). `onCover`: white on a dark disc over a picture; else drawn in
// `color` (table rows). Hovering it shows its meaning in the filter pane's words, after the groups' names.
Item {
    id: m
    objectName: "mark"
    property string cls: ""
    property var groups: []
    property bool onCover: true
    property real size: 18
    property color color: Theme.windowText
    property bool tip: true
    readonly property bool grouped: !!groups && groups.length > 0
    readonly property bool shows: grouped || cls === "net" || cls === "own" || cls === "unshared"
    readonly property string meaning: [grouped ? App.groupNames(groups).join(", ") : "", Nav.classNames[cls] || ""]
        .filter((x) => x !== "").join(" · ")
    readonly property bool tipShown: tipLoader.item ? tipLoader.item.visible : false
    visible: shows
    implicitWidth: size
    implicitHeight: size
    Accessible.role: Accessible.Graphic
    Accessible.name: meaning

    HoverHandler { id: hover; enabled: m.tip }
    Loader {
        id: tipLoader
        active: m.tip && hover.hovered && m.meaning !== ""
        sourceComponent: Tip {
            parent: m
            text: m.meaning
            shown: true
            delay: 300
        }
    }
    Rectangle {
        anchors.fill: parent
        visible: m.onCover
        radius: width / 2
        color: Theme.markBack
    }
    Icon {
        anchors.centerIn: parent
        size: m.onCover ? Math.round(m.size * 0.7) : m.size
        name: m.grouped ? "group" : m.cls === "own" ? "person" : m.cls === "unshared" ? "lock" : "globe"
        color: m.onCover ? Theme.markFore : m.color
    }
}
