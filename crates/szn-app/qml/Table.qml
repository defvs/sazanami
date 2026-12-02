import QtQuick
import QtQuick.Layouts

// A table of plain-text cells. `columns`: {title, fit (as wide as its widest cell, up to `fitMax` of the table), w
// (pixels), weight (a share of the width left; the default for columns with neither), right (aligned right), mono}.
// `rows`: arrays of cells, or {head: text} for a heading across the table. A cell is a string, or {text, tone ("ok",
// "bad", "muted"), to (a page it opens), link (a link that calls `acted`), act (a small button's label, calls
// `acted`), name (objectName), and anything `acted` needs}. `details`: {row index: text}, shown under that row in a
// TextView. Every row item is named `rowName` and has `cells`.
Item {
    id: t
    property var columns: []
    property var rows: []
    property var details: ({})
    property string rowName: ""
    property real fitMax: 0.45
    property real fontSize: Theme.base
    property real gap: 14
    property real detailMax: 360
    signal acted(int row, var cell)
    Layout.fillWidth: true

    // Gives keyboard focus to the first link or button of a row (after the rows were made again).
    function focusRow(i) {
        const r = rowsRep.itemAt(i);
        if (r) r.focusAct();
    }
    implicitHeight: col.implicitHeight

    FontMetrics { id: fm; font.family: Theme.font.family; font.pixelSize: t.fontSize }
    FontMetrics { id: fmMono; font.family: Theme.mono; font.pixelSize: t.fontSize }
    FontMetrics { id: fmHead; font.family: Theme.font.family; font.pixelSize: Theme.small; font.weight: Font.DemiBold }
    FontMetrics { id: fmBtn; font.family: Theme.font.family; font.pixelSize: Theme.small }
    // For the width of the small buttons (the style gives them a least width).
    Btn { id: probe; small: true; visible: false }

    function headRow(r) { return !!r && typeof r === "object" && r.head !== undefined; }
    function label(v) {
        if (v === null || v === undefined) return "";
        if (typeof v !== "object") return String(v);
        return String(v.act || v.text || "");
    }
    function measure(v, c) {
        if (v && typeof v === "object" && v.act)
            return Math.max(probe.implicitBackgroundWidth + probe.leftInset + probe.rightInset,
                fmBtn.advanceWidth(v.act) + probe.leftPadding + probe.rightPadding + 2);
        return (c.mono ? fmMono : fm).advanceWidth(label(v));
    }
    readonly property var widths: {
        const n = columns.length;
        const room = Math.max(0, width - gap * Math.max(0, n - 1));
        const out = [];
        let used = 0, shares = 0;
        for (let i = 0; i < n; i++) {
            const c = columns[i];
            let w = 0;
            if (c.w) {
                w = c.w;
            } else if (c.fit) {
                w = fmHead.advanceWidth(c.title || "");
                for (const r of rows) if (!t.headRow(r)) w = Math.max(w, measure(r[i], c));
                w = Math.min(Math.ceil(w) + 2, room * fitMax);
            } else {
                shares += c.weight || 1;
            }
            out.push(w);
            used += w;
        }
        const left = Math.max(0, room - used);
        for (let i = 0; i < n; i++) {
            const c = columns[i];
            if (!c.w && !c.fit) out[i] = Math.floor(left * (c.weight || 1) / shares);
        }
        return out;
    }

    ColumnLayout {
        id: col
        width: t.width
        spacing: 0

        Item {
            Layout.fillWidth: true
            implicitHeight: head.implicitHeight + 8
            Row {
                id: head
                spacing: t.gap
                Repeater {
                    model: t.columns
                    Muted {
                        required property var modelData
                        required property int index
                        width: t.widths[index] || 0
                        text: modelData.title || ""
                        font.pixelSize: Theme.small
                        font.weight: Font.DemiBold
                        horizontalAlignment: modelData.right ? Text.AlignRight : Text.AlignLeft
                        elide: Text.ElideRight
                    }
                }
            }
            Rectangle { anchors.bottom: parent.bottom; width: parent.width; height: 1; color: Theme.border }
        }

        Repeater {
            id: rowsRep
            model: t.rows
            Item {
                id: r
                required property int index
                // The row as given (a delegate's modelData is a copy, and not always an Array).
                readonly property var cells: t.rows[index]
                readonly property bool isHead: t.headRow(cells)
                readonly property bool open: t.details[index] !== undefined && t.details[index] !== null
                // Whether a cell is a button (the text of the other cells is then set level with its label).
                readonly property bool hasAct: {
                    if (isHead || !cells) return false;
                    for (let i = 0; i < t.columns.length; i++) {
                        const v = cells[i];
                        if (v && typeof v === "object" && v.act) return true;
                    }
                    return false;
                }
                objectName: t.rowName
                Layout.fillWidth: true
                implicitHeight: (isHead ? headT.implicitHeight + 14 : cellRow.height + 10) + (open ? detail.height + 8 : 0)
                function focusAct() {
                    for (let i = 0; i < cellsRep.count; i++) if (cellsRep.itemAt(i).take()) return;
                }

                PText {
                    id: headT
                    visible: r.isHead
                    y: 8
                    width: r.width
                    text: r.isHead ? String(r.cells.head || "") : ""
                    font.weight: Font.DemiBold
                    font.pixelSize: t.fontSize
                    wrapMode: Text.Wrap
                }
                Row {
                    id: cellRow
                    visible: !r.isHead
                    y: 5
                    spacing: t.gap
                    Repeater {
                        id: cellsRep
                        model: r.isHead ? 0 : t.columns.length
                        Item {
                            id: cell
                            required property int index
                            readonly property var v: r.cells[index]
                            readonly property var c: t.columns[index] || {}
                            readonly property bool obj: v !== null && v !== undefined && typeof v === "object"
                            readonly property string kind: obj && v.act ? "act" : obj && (v.to || v.link) ? "link" : "plain"
                            readonly property real pad: r.hasAct && kind !== "act"
                                ? Math.max(0, Math.round((probe.implicitHeight - (c.mono ? fmMono : fm).height) / 2)) : 0
                            width: t.widths[index] || 0
                            height: kind === "act" ? btn.implicitHeight : pad + (kind === "link" ? link.implicitHeight : plain.implicitHeight)
                            function take() {
                                if (kind === "act") btn.forceActiveFocus();
                                else if (kind === "link") link.forceActiveFocus();
                                return kind !== "plain";
                            }
                            PText {
                                id: plain
                                visible: cell.kind === "plain"
                                y: cell.pad
                                width: parent.width
                                text: cell.kind === "plain" ? t.label(cell.v) : ""
                                wrapMode: Text.Wrap
                                font.family: cell.c.mono ? Theme.mono : Theme.font.family
                                font.pixelSize: cell.obj && cell.v.tone === "muted" ? Theme.small : t.fontSize
                                color: !cell.obj ? Theme.text : cell.v.tone === "ok" ? Theme.ok : cell.v.tone === "bad" ? Theme.danger
                                    : cell.v.tone === "muted" ? Theme.muted : Theme.text
                                horizontalAlignment: cell.c.right ? Text.AlignRight : Text.AlignLeft
                            }
                            Link {
                                id: link
                                visible: cell.kind === "link"
                                objectName: cell.kind === "link" ? (cell.v.name || "") : ""
                                x: cell.c.right ? parent.width - width : 0
                                y: cell.pad
                                width: Math.min(implicitWidth, parent.width)
                                text: cell.kind === "link" ? t.label(cell.v) : ""
                                to: cell.kind === "link" ? (cell.v.to || "") : ""
                                wrapMode: Text.Wrap
                                font.family: cell.c.mono ? Theme.mono : Theme.font.family
                                font.pixelSize: t.fontSize
                                onClicked: if (!cell.v.to) t.acted(r.index, cell.v)
                            }
                            Btn {
                                id: btn
                                visible: cell.kind === "act"
                                objectName: cell.kind === "act" ? (cell.v.name || "") : ""
                                small: true
                                busy: cell.kind === "act" && !!cell.v.busy
                                x: cell.c.right ? parent.width - width : 0
                                text: cell.kind === "act" ? cell.v.act : ""
                                onClicked: t.acted(r.index, cell.v)
                            }
                        }
                    }
                }
                TextView {
                    id: detail
                    objectName: "detail"
                    visible: r.open
                    y: cellRow.y + cellRow.height + 8
                    width: r.width
                    height: visible ? Math.min(t.detailMax, implicitHeight + 16) : 0
                    text: r.open ? String(t.details[r.index]) : ""
                }
                Rectangle { anchors.bottom: parent.bottom; width: parent.width; height: 1; color: Theme.border }
            }
        }
    }
}
