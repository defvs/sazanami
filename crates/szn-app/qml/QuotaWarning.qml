import QtQuick
import QtQuick.Layouts

// The warning of a followed or trusted key near or over its quota, with the button that doubles its limit. Hidden
// while the key is under 80 % of it. `doubled()` after the node took the new limit.
RowLayout {
    id: w
    objectName: "quota-warning"
    property var author: null
    readonly property var quota: author ? author.quota : null
    readonly property bool over: !!quota && quota.level === "over"
    signal doubled()
    visible: !!quota && (quota.level === "near" || quota.level === "over")
    spacing: 8
    Layout.fillWidth: true

    Badge {
        objectName: "quota-badge"
        text: w.over ? "over quota" : "near quota"
        kind: w.over ? "blocking" : "warning"
    }
    PText {
        objectName: "quota-text"
        text: w.quota ? App.quotaText(w.quota) : ""
        font.pixelSize: Theme.small
    }
    Btn {
        id: dbl
        objectName: "quota-double"
        text: "Double the limit"
        small: true
        onClicked: {
            busy = true;
            App.post("/api/limit", { key: w.author.key, limit: "double" },
                () => { dbl.busy = false; w.doubled(); },
                (msg) => { dbl.busy = false; App.failed(msg); });
        }
    }
    Item { Layout.fillWidth: true }
}
