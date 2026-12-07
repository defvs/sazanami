import QtQuick
import QtQuick.Controls
import net.sazanami.app

// A text file from the node (log, cue, playlist) shown as plain text, in a fixed-width font, selectable. `showLine(n)`
// scrolls to line n (from 1) and marks it.
ScrollView {
    id: v
    property string text: ""
    property int marked: 0
    readonly property string shown: text.replace(/\r\n?/g, "\n")
    readonly property var starts: {
        const s = [0];
        for (let i = 0; i < shown.length; i++) if (shown.charCodeAt(i) === 10) s.push(i + 1);
        return s;
    }
    clip: true
    contentWidth: edit.implicitWidth

    function showLine(n) {
        if (n < 1 || n > starts.length) return;
        marked = n;
        const r = edit.positionToRectangle(starts[n - 1]);
        const f = v.contentItem;
        f.contentY = Math.max(0, Math.min(f.contentHeight - f.height, r.y - f.height / 3));
    }

    background: Rectangle {
        color: Theme.surface
        border.color: Theme.border
        radius: Theme.radius
    }

    TextEdit {
        id: edit
        text: v.shown
        textFormat: TextEdit.PlainText
        readOnly: true
        selectByMouse: true
        selectByKeyboard: true
        activeFocusOnTab: true
        persistentSelection: true
        color: Theme.text
        selectionColor: Theme.selection
        selectedTextColor: Theme.text
        font.family: Theme.mono
        font.pixelSize: Theme.small
        padding: 10
        wrapMode: TextEdit.NoWrap
        Rectangle {
            visible: v.marked > 0
            z: -1
            x: 0
            width: Math.max(edit.width, v.availableWidth)
            readonly property rect r: v.marked > 0 ? edit.positionToRectangle(v.starts[v.marked - 1]) : Qt.rect(0, 0, 0, 0)
            y: r.y
            height: r.height
            color: Theme.warnBg
        }
    }
}
