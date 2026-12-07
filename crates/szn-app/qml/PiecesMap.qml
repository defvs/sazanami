import QtQuick
import net.sazanami.app

// The pieces of a download, one square each, from the node's map: `H` held, `A` arriving, `M` missing.
Canvas {
    id: m
    property string map: ""
    property bool done: false
    readonly property real cell: 9
    readonly property int cols: Math.max(1, Math.floor((width + 1) / (cell + 1)))
    readonly property color held: done ? Theme.barDone : Theme.barRun
    readonly property color arriving: Theme.dark ? "#c9a227" : "#e0a400"
    readonly property color missing: Theme.dark ? "#3a3a3a" : "#dedede"
    implicitHeight: Math.max(cell, Math.ceil(map.length / cols) * (cell + 1))
    renderStrategy: Canvas.Immediate
    onMapChanged: requestPaint()
    onHeldChanged: requestPaint()
    onMissingChanged: requestPaint()
    onWidthChanged: requestPaint()
    onHeightChanged: requestPaint()
    onPaint: {
        const c = getContext("2d");
        c.reset();
        const colours = { H: m.held, A: m.arriving, M: m.missing };
        for (let i = 0; i < map.length; i++) {
            c.fillStyle = colours[map[i]] || m.missing;
            c.fillRect((i % cols) * (cell + 1), Math.floor(i / cols) * (cell + 1), cell, cell);
        }
    }
}
