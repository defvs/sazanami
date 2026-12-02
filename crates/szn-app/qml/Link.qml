import QtQuick

// Plain text that opens one of the app's pages (`to`) or runs `clicked`. Never a URL: links in peer data stay text.
// With `active` false it is plain text.
PText {
    id: l
    property string to: ""
    property bool active: true
    signal clicked()
    color: active ? Theme.link : Theme.text
    font.underline: active && (area.containsMouse || l.activeFocus)
    activeFocusOnTab: active
    Accessible.role: active ? Accessible.Link : Accessible.StaticText
    Accessible.name: text
    function activate() {
        if (!active) return;
        if (to) App.go(to);
        clicked();
    }
    Keys.onReturnPressed: activate()
    Keys.onEnterPressed: activate()
    Keys.onSpacePressed: activate()
    MouseArea {
        id: area
        anchors.fill: parent
        enabled: l.active
        hoverEnabled: true
        cursorShape: Qt.PointingHandCursor
        onClicked: l.activate()
    }
    FocusRing { target: l }
}
