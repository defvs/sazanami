import QtQuick
import QtQuick.Controls
import net.sazanami.app

// A hover tip: plain text in a small box under the item it describes (its `parent`), shown while `shown` holds,
// after a short wait. The app's own, since Qt's tool tips show rich text.
Popup {
    id: tip
    property string text: ""
    property bool shown: false
    property int delay: 500
    x: parent ? Math.round((parent.width - width) / 2) : 0
    y: parent ? parent.height + 3 : 0
    margins: 4
    padding: 0
    closePolicy: Popup.NoAutoClose
    focus: false
    modal: false
    dim: false
    background: Rectangle {
        color: Theme.tipBg
        border.color: Theme.frame
    }
    contentItem: PText {
        objectName: "tip"
        leftPadding: 6
        rightPadding: 6
        topPadding: 3
        bottomPadding: 3
        text: tip.text
        color: Theme.windowText
    }
    Timer {
        id: wait
        interval: tip.delay
        onTriggered: tip.open()
    }
    onShownChanged: {
        if (shown && text !== "") wait.restart();
        else { wait.stop(); close(); }
    }
    Component.onCompleted: if (shown && text !== "") wait.restart()
}
