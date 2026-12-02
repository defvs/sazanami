import QtQuick
import QtQuick.Controls

// A word with a short explanation, shown on click (version, record, trusted, unknown). As a badge when `kind` is set.
Item {
    id: t
    property string word: "version"
    property string text: word
    property string kind: ""
    // The word's look, not as a badge (a section heading can be a term).
    property alias font: label.font
    property alias color: label.color
    implicitWidth: kind ? badge.implicitWidth : label.implicitWidth
    implicitHeight: kind ? badge.implicitHeight : label.implicitHeight
    activeFocusOnTab: true
    Accessible.role: Accessible.Button
    Accessible.name: text
    Accessible.description: App.terms[word] ? App.terms[word][1] : ""
    Keys.onReturnPressed: pop.toggle()
    Keys.onSpacePressed: pop.toggle()

    PText {
        id: label
        visible: !t.kind
        text: t.text
        font.pixelSize: Theme.base
        color: Theme.text
        Rectangle {
            // A dotted underline.
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.top: parent.baseline
            anchors.topMargin: 3
            height: 1
            color: "transparent"
            Row {
                spacing: 2
                Repeater {
                    model: Math.max(1, Math.floor(label.width / 4))
                    Rectangle { width: 2; height: 1; color: Theme.muted }
                }
            }
        }
    }
    Badge {
        id: badge
        visible: !!t.kind
        text: t.text
        kind: t.kind
    }
    MouseArea {
        anchors.fill: parent
        cursorShape: Qt.WhatsThisCursor
        onClicked: pop.toggle()
    }
    FocusRing { target: t }

    Popup {
        id: pop
        function toggle() { if (opened) close(); else open(); }
        y: t.height + 6
        x: {
            // Keep it inside the window.
            const w = t.Window.window ? t.Window.window.width : 800;
            const at = t.mapToItem(null, 0, 0).x;
            return Math.max(12 - at, Math.min(0, w - 12 - at - width));
        }
        width: Math.min(360, (t.Window.window ? t.Window.window.width : 400) - 24)
        padding: 12
        // Takes the focus, so that Escape closes it.
        focus: true
        closePolicy: Popup.CloseOnEscape | Popup.CloseOnPressOutside
        background: Rectangle {
            color: Theme.surface
            border.color: Theme.border
            radius: 8
        }
        contentItem: Column {
            spacing: 4
            PText {
                width: parent.width
                text: App.terms[t.word] ? App.terms[t.word][0] : ""
                font.weight: Font.DemiBold
            }
            PText {
                width: parent.width
                text: App.terms[t.word] ? App.terms[t.word][1] : ""
                wrapMode: Text.Wrap
            }
        }
    }
}
