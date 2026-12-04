import QtQuick
import net.sazanami.app

// A credit ("A feat. B & C") with each artist's name opening their page.
Flow {
    id: c
    property string credit: ""
    property real pixelSize: Theme.px
    property bool bold: false
    readonly property var parts: Fmt.creditParts(credit)
    Repeater {
        model: c.parts
        delegate: Link {
            required property var modelData
            objectName: "credit"
            text: modelData[0]
            active: modelData[1] !== null
            color: active ? Theme.link : Theme.windowText
            font.pixelSize: c.pixelSize
            font.bold: c.bold
            elide: Text.ElideNone
            wrapMode: Text.NoWrap
            onClicked: Nav.open("artist", modelData[1])
        }
    }
}
