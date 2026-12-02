import QtQuick

// Keys as names, each opening the key's page. `keys` are szn1… keys (named from the answers seen so far, App.names) or
// author objects; `lead` (an author) and `label` come first, when set.
Flow {
    id: l
    property var keys: []
    property var lead: null
    property string label: ""
    property real fontSize: Theme.base
    readonly property var authors: (keys || []).map((k) => typeof k === "string"
        ? (App.names[k] || { key: k, fp: k.slice(0, 12) + "…" }) : k)
    spacing: 6
    Author {
        visible: !!l.lead
        author: l.lead
        badge: false
        font.pixelSize: l.fontSize
        maxWidth: l.width
    }
    Muted {
        visible: l.label !== ""
        text: l.label
        font.pixelSize: l.fontSize
    }
    Repeater {
        model: l.authors
        Row {
            required property var modelData
            required property int index
            Author {
                author: modelData
                badge: false
                font.pixelSize: l.fontSize
                // Exactly the room left by the comma: a row never wider than the list, so that a list not laid out
                // yet (its width following its contents) does not shrink step by step.
                maxWidth: l.width - (comma.visible ? comma.implicitWidth : 0)
            }
            PText {
                id: comma
                visible: index < l.authors.length - 1
                text: ","
                font.pixelSize: l.fontSize
            }
        }
    }
}
