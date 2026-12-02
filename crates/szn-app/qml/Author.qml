import QtQuick

// An author's name (opening their page when it is a key) and the badge for their class.
Row {
    id: a
    property var author: null
    property bool badge: true
    property alias font: name.font
    // Elides the name to fit (when above 0).
    property real maxWidth: 0
    spacing: 6
    onAuthorChanged: App.remember(author)
    Link {
        id: name
        active: App.isKey(a.author ? a.author.key : "")
        text: App.authorName(a.author)
        to: active ? "/key/" + a.author.key : ""
        width: a.maxWidth > 0 ? Math.max(0, Math.min(implicitWidth, a.maxWidth - (cb.visible ? cb.width + a.spacing : 0))) : implicitWidth
        elide: Text.ElideRight
    }
    ClassBadge {
        id: cb
        cls: a.badge && a.author && a.author.class ? a.author.class : ""
        y: (name.height - height) / 2
    }
}
