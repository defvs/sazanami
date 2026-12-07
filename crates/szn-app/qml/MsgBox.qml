import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import net.sazanami.app

// A question in its own window: its title, a line under it when needed, and the buttons. `accept` runs on the
// default button; without one, the window only tells (one OK button).
Win {
    id: m
    objectName: "msgbox"
    property string heading: ""
    property string detail: ""
    property string okText: "OK"
    property var accept: null
    readonly property bool asks: typeof accept === "function"
    width: Math.max(360, Math.min(560, col.implicitWidth + 32))
    height: col.implicitHeight + 32
    minimumWidth: 320
    minimumHeight: col.implicitHeight + 32
    flags: Qt.Dialog
    modality: Qt.ApplicationModal
    title: heading

    function ask(heading_, okText_, accept_, detail_) {
        heading = heading_;
        okText = okText_ || "OK";
        accept = accept_ || null;
        detail = detail_ || "";
        show();
        raise();
        requestActivate();
        okButton.forceActiveFocus();
    }

    ColumnLayout {
        id: col
        anchors.fill: parent
        anchors.margins: 16
        spacing: 12
        PText {
            objectName: "msgbox-heading"
            Layout.fillWidth: true
            Layout.maximumWidth: 520
            text: m.heading
            font.bold: true
            wrapMode: Text.Wrap
        }
        PText {
            objectName: "msgbox-detail"
            Layout.fillWidth: true
            Layout.maximumWidth: 520
            visible: m.detail !== ""
            text: m.detail
            muted: true
            wrapMode: Text.Wrap
        }
        RowLayout {
            Layout.alignment: Qt.AlignRight
            spacing: 6
            PButton {
                objectName: "msgbox-cancel"
                visible: m.asks
                text: "Cancel"
                onClicked: m.close()
            }
            PButton {
                id: okButton
                objectName: "msgbox-ok"
                text: m.okText
                highlighted: true
                onClicked: {
                    const f = m.accept;
                    m.close();
                    if (typeof f === "function") f();
                }
            }
        }
    }
    Shortcut { enabled: m.active; sequences: ["Return", "Enter"]; onActivated: okButton.clicked() }
}
