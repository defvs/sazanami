import QtQuick
import net.sazanami.app

// Beside a setting changed that the node uses only from its next start.
T {
    property var settings: null
    property string key: ""
    objectName: "restart-" + key
    visible: !!settings && settings.pending(key)
    text: "Takes effect after a restart."
    muted: true
}
