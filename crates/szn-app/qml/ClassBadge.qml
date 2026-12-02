import QtQuick

// The badge for an author's class: you, trusted, unknown, blocked (none for those you follow).
Loader {
    property string cls: ""
    active: cls === "own" || cls === "trusted" || cls === "unknown" || cls === "blocked"
    visible: active
    sourceComponent: cls === "trusted" || cls === "unknown" ? termC : badgeC
    Component {
        id: badgeC
        Badge { text: cls === "own" ? "you" : cls; kind: cls }
    }
    Component {
        id: termC
        Term { word: cls; text: cls; kind: cls }
    }
}
