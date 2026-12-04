import QtQuick
import net.sazanami.app

// Text that opens something in the app: link colour, underlined on hover and focus; Enter and Space work. Never a URL:
// links in peer data stay text. With `active` false it is plain text.
T {
    id: l
    property bool active: true
    signal clicked()
    color: active ? Theme.link : (muted ? Theme.muted : Theme.windowText)
    font.underline: active && (area.containsMouse || activeFocus)
    activeFocusOnTab: active
    Accessible.role: active ? Accessible.Link : Accessible.StaticText
    Accessible.name: text
    Keys.onReturnPressed: if (active) clicked()
    Keys.onEnterPressed: if (active) clicked()
    Keys.onSpacePressed: if (active) clicked()
    MouseArea {
        id: area
        anchors.fill: parent
        enabled: l.active
        hoverEnabled: true
        cursorShape: Qt.PointingHandCursor
        onClicked: l.clicked()
    }
}
