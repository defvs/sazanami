import QtQuick
import QtQuick.Controls
import net.sazanami.app

// A table: a header whose sections sort and resize, alternating rows, one current row, optional ticks.
//
// `model` is a PagedModel (rows arrive a page at a time; sorting asks the node again through `sortRequested`) or an
// array of row objects (sorted here). `cell(row, key)` gives a cell's value; by default the row's field `key`. Each
// column: {key, title, w, kind, stretch, min, sortable, align, desc, tip, component}; the kinds are Cell's.
FocusScope {
    id: t
    property var columns: []
    property var model: []
    // A row's key in an array (dotted fields, "release.id"); a PagedModel has its own.
    property string keyField: "id"
    property var cell: function (row, key) { return t.field(row, key); }
    // A value to sort an array by; defaults to the cell's text or number.
    property var sortValue: null
    property string sortKey: ""
    property bool sortDesc: false
    // Arrays are sorted here; a PagedModel is sorted by the node (`sortRequested`).
    readonly property bool paged: !!model && typeof model.keyAt === "function"
    property int current: -1
    property bool checkable: false
    // Ticked rows by key.
    property var checked: ({})
    // Which rows can be ticked (all when not set): function (row).
    property var canCheck: null
    // Grows with its rows instead of scrolling (inside a page that scrolls), up to `maxRows` when set.
    property bool fitRows: false
    property int maxRows: 0
    property real rowHeight: Theme.rowH
    readonly property real headerHeight: Theme.rowH + 2
    property bool header: true
    // Shown when there are no rows (and they are loaded).
    property string empty: ""
    readonly property int count: paged ? model.count : rows.length
    readonly property bool loading: paged ? model.loading : false
    property alias view: lv

    signal activated(var row, int index)
    signal linkClicked(var row, string key, var target)
    // Right click or the Menu key on a row: where to open the menu, in `at`'s coordinates.
    signal menuRequested(var row, int index, Item at, real x, real y)
    signal toggled(string key, bool on)
    signal sortRequested(string key, bool desc)
    // The user made a row current (a click, a key): for lists whose rows move, to follow the row by its key.
    signal picked(int index)

    activeFocusOnTab: true
    implicitWidth: 400
    implicitHeight: fitRows ? (header ? headerHeight : 0) + Math.max(1, maxRows > 0 ? Math.min(maxRows, count) : count) * rowHeight + 2
        + (totalWidth > lv.width + 1 ? hbar.height : 0) : 240

    function field(row, key) {
        let v = row;
        for (const k of String(key).split(".")) {
            if (v === null || v === undefined) return undefined;
            v = v[k];
        }
        return v;
    }
    function rowAt(i) {
        if (i < 0 || i >= count) return null;
        return paged ? model.get(i) : rows[i];
    }
    function keyOf(row, i) {
        if (paged) return model.keyAt(i);
        const v = field(row, keyField);
        return v === undefined || v === null ? String(i) : String(v);
    }
    function indexOfKey(k) {
        if (paged) return model.indexOf(k);
        for (let i = 0; i < rows.length; i++) if (keyOf(rows[i], i) === k) return i;
        return -1;
    }

    // ---- Columns ----

    // Widths dragged by the user, by column key.
    property var dragged: ({})
    onColumnsChanged: dragged = ({})
    function baseWidth(c) { return dragged[c.key] !== undefined ? dragged[c.key] : (c.w || 100); }
    // Wide columns give up to a third of their width when the table is narrow; the stretching one takes what is left.
    readonly property real wideWidth: { let s = 0; for (const c of columns) if (!c.stretch && baseWidth(c) >= 100) s += baseWidth(c); return s; }
    readonly property real rawFixed: { let s = checkable ? 28 : 0; for (const c of columns) if (!c.stretch) s += baseWidth(c); return s; }
    readonly property real stretchMin: { for (const c of columns) if (c.stretch) return c.min || 120; return 0; }
    readonly property real squeeze: wideWidth <= 0 ? 1 : Math.max(0.67, Math.min(1, 1 - (rawFixed + stretchMin - lv.width) / wideWidth))
    readonly property real fixedWidth: rawFixed - wideWidth * (1 - squeeze)
    function widthOf(c) {
        if (!c) return 0;
        if (c.stretch) return Math.max(c.min || 120, lv.width - fixedWidth);
        const w = baseWidth(c);
        return w >= 100 ? Math.round(w * squeeze) : w;
    }
    readonly property var widths: { void dragged; void lv.width; return columns.map((c) => widthOf(c)); }
    readonly property real totalWidth: { let s = checkable ? 28 : 0; for (const w of widths) s += w; return s; }

    // ---- Rows of an array, sorted ----

    readonly property var rows: {
        if (paged) return [];
        const list = (model || []).slice();
        if (!sortKey) return list;
        const val = (row) => {
            if (t.sortValue) { const v = t.sortValue(row, sortKey); if (v !== undefined) return v; }
            const v = t.cell(row, sortKey);
            if (v === null || v === undefined) return "";
            if (Array.isArray(v)) return v.map((p) => p[0]).join("").toLowerCase();
            if (typeof v === "object") return v.sort !== undefined ? v.sort : String(v.text || "").toLowerCase();
            return typeof v === "number" ? v : String(v).toLowerCase();
        };
        const keyed = list.map((row, i) => ({ row: row, v: val(row), i: i }));
        keyed.sort((a, b) => {
            const c = a.v < b.v ? -1 : a.v > b.v ? 1 : 0;
            return c === 0 ? a.i - b.i : (sortDesc ? -c : c);
        });
        return keyed.map((x) => x.row);
    }

    function sortBy(c) {
        if (!c.sortable) return;
        if (sortKey === c.key) sortDesc = !sortDesc;
        else { sortKey = c.key; sortDesc = !!c.desc; }
        sortRequested(sortKey, sortDesc);
    }

    // ---- Ticks ----

    function checkableRow(row) { return !canCheck || canCheck(row); }
    readonly property int checkedCount: { let n = 0; for (const k in checked) if (checked[k]) n++; return n; }
    readonly property int checkableCount: {
        if (!checkable) return 0;
        void checked;
        let n = 0;
        for (let i = 0; i < count; i++) if (checkableRow(rowAt(i))) n++;
        return n;
    }
    function setChecked(k, on) {
        const m = Object.assign({}, checked);
        if (on) m[k] = true; else delete m[k];
        checked = m;
        toggled(k, on);
    }
    function checkAll(on) {
        const m = {};
        if (on) for (let i = 0; i < count; i++) { const r = rowAt(i); if (checkableRow(r)) m[keyOf(r, i)] = true; }
        checked = m;
    }
    // The ticked rows, in the table's order.
    function checkedRows() {
        const out = [];
        for (let i = 0; i < count; i++) { const r = rowAt(i); if (checked[keyOf(r, i)]) out.push(r); }
        return out;
    }
    function checkedKeys() { return Object.keys(checked).filter((k) => checked[k]); }

    // ---- Keys ----

    function select(i) {
        if (count === 0) { current = -1; return; }
        current = Math.max(0, Math.min(count - 1, i));
        lv.positionViewAtIndex(current, ListView.Contain);
        picked(current);
    }
    function pageRows() { return Math.max(1, Math.floor(lv.height / rowHeight) - 1); }
    Keys.onUpPressed: select(current < 0 ? 0 : current - 1)
    Keys.onDownPressed: select(current + 1)
    Keys.onPressed: (e) => {
        if (e.key === Qt.Key_Home) select(0);
        else if (e.key === Qt.Key_End) select(count - 1);
        else if (e.key === Qt.Key_PageUp) select(current - pageRows());
        else if (e.key === Qt.Key_PageDown) select(current + pageRows());
        else if ((e.key === Qt.Key_Return || e.key === Qt.Key_Enter) && current >= 0) activated(rowAt(current), current);
        else if (e.key === Qt.Key_Space && checkable && current >= 0) {
            const r = rowAt(current);
            if (checkableRow(r)) { const k = keyOf(r, current); setChecked(k, !checked[k]); }
        } else if (e.key === Qt.Key_Menu && current >= 0) {
            const it = lv.itemAtIndex(current);
            if (it) menuRequested(rowAt(current), current, it, 24, it.height);
        } else return;
        e.accepted = true;
    }

    Rectangle {
        anchors.fill: parent
        color: Theme.base
        border.color: t.activeFocus ? Theme.highlight : Theme.frame
    }

    // The header (it scrolls sideways with the rows).
    Item {
        id: head
        visible: t.header
        x: 1
        y: 1
        width: parent.width - 2
        height: t.header ? t.headerHeight : 0
        clip: true
        Rectangle {
            width: Math.max(parent.width, t.totalWidth)
            height: parent.height
            x: -lv.contentX
            color: Theme.headerBg
            Rectangle { anchors.bottom: parent.bottom; width: parent.width; height: 1; color: Theme.line }
            Row {
                height: parent.height
                Item {
                    visible: t.checkable
                    width: 28
                    height: parent.height
                    Check {
                        objectName: "check-all"
                        anchors.centerIn: parent
                        tristate: true
                        enabled: t.checkableCount > 0
                        checkState: t.checkedCount === 0 ? Qt.Unchecked : t.checkedCount >= t.checkableCount ? Qt.Checked : Qt.PartiallyChecked
                        nextCheckState: () => t.checkedCount >= t.checkableCount ? Qt.Unchecked : Qt.Checked
                        onClicked: t.checkAll(checkState === Qt.Checked)
                        Accessible.name: "All"
                    }
                }
                Repeater {
                    model: t.columns
                    delegate: Item {
                        id: hc
                        required property var modelData
                        required property int index
                        readonly property bool sorted: t.sortKey !== "" && t.sortKey === modelData.key
                        width: t.widths[index] || 0
                        height: parent.height
                        objectName: "header-" + modelData.key
                        Rectangle {
                            anchors.fill: parent
                            visible: hm.containsMouse && !!hc.modelData.sortable
                            color: Theme.midlight
                            opacity: 0.6
                        }
                        T {
                            anchors.left: parent.left
                            anchors.right: arrow.visible ? arrow.left : parent.right
                            anchors.leftMargin: 6
                            anchors.rightMargin: 6
                            anchors.verticalCenter: parent.verticalCenter
                            // Aligned as the column's cells are (Cell.hAlign).
                            horizontalAlignment: hc.modelData.align === "right" || (hc.modelData.kind === "num" && !hc.modelData.align)
                                ? Text.AlignRight : hc.modelData.align === "center" ? Text.AlignHCenter : Text.AlignLeft
                            text: hc.modelData.title || ""
                        }
                        Icon {
                            id: arrow
                            visible: hc.sorted
                            anchors.right: parent.right
                            anchors.rightMargin: 6
                            anchors.verticalCenter: parent.verticalCenter
                            name: t.sortDesc ? "expand" : "collapse"
                            size: 10
                            color: Theme.muted
                        }
                        Rectangle {
                            anchors.right: parent.right
                            anchors.top: parent.top
                            anchors.bottom: parent.bottom
                            anchors.margins: 4
                            width: 1
                            color: Theme.line
                        }
                        MouseArea {
                            id: hm
                            anchors.fill: parent
                            hoverEnabled: true
                            enabled: !!hc.modelData.sortable
                            onClicked: { t.forceActiveFocus(); t.sortBy(hc.modelData); }
                        }
                        Tip {
                            text: hc.modelData.tip || ""
                            shown: hm.containsMouse && text !== ""
                        }
                        // Drag the right edge to change the width.
                        MouseArea {
                            visible: !hc.modelData.stretch
                            anchors.right: parent.right
                            anchors.rightMargin: -3
                            width: 7
                            height: parent.height
                            cursorShape: Qt.SplitHCursor
                            property real startX: 0
                            property real startW: 0
                            onPressed: (m) => { startX = mapToItem(head, m.x, 0).x; startW = hc.width; }
                            onPositionChanged: (m) => {
                                if (!pressed) return;
                                const d = Object.assign({}, t.dragged);
                                d[hc.modelData.key] = Math.max(24, Math.round(startW + mapToItem(head, m.x, 0).x - startX));
                                t.dragged = d;
                            }
                        }
                    }
                }
            }
        }
    }

    ListView {
        id: lv
        objectName: "table-rows"
        anchors.fill: parent
        anchors.margins: 1
        anchors.topMargin: 1 + head.height
        clip: true
        model: t.paged ? t.model : t.rows
        boundsBehavior: Flickable.StopAtBounds
        flickableDirection: Flickable.AutoFlickIfNeeded
        contentWidth: Math.max(width, t.totalWidth)
        interactive: !t.fitRows || (t.maxRows > 0 && t.count > t.maxRows)
        reuseItems: true
        cacheBuffer: 400
        currentIndex: t.current
        highlightFollowsCurrentItem: false
        ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded; visible: size < 1 }
        ScrollBar.horizontal: ScrollBar { id: hbar; policy: ScrollBar.AsNeeded; visible: size < 1 }
        // Loads the next page before the end is reached.
        onContentYChanged: if (t.paged && contentHeight - contentY - height < 6 * t.rowHeight) t.model.fetchNext()
        onCountChanged: if (t.current >= count) t.current = count - 1

        delegate: Rectangle {
            id: r
            required property int index
            required property var model
            readonly property var row: t.paged ? model.row : model.modelData
            readonly property string key: t.keyOf(row, index)
            readonly property bool isCurrent: index === t.current
            readonly property bool focused: t.activeFocus
            readonly property color fg: isCurrent && focused ? Theme.highlightedText : Theme.windowText
            objectName: "row"
            width: Math.max(lv.width, t.totalWidth)
            height: t.rowHeight
            color: isCurrent ? (focused ? Theme.highlight : Theme.selection) : (index % 2 ? Theme.alternateBase : Theme.base)

            MouseArea {
                anchors.fill: parent
                acceptedButtons: Qt.LeftButton | Qt.RightButton
                onPressed: (m) => { t.forceActiveFocus(); t.current = r.index; t.picked(r.index); }
                onDoubleClicked: (m) => { if (m.button === Qt.LeftButton) t.activated(r.row, r.index); }
                onClicked: (m) => { if (m.button === Qt.RightButton) t.menuRequested(r.row, r.index, r, m.x, m.y); }
            }
            Row {
                height: parent.height
                Item {
                    visible: t.checkable
                    width: 28
                    height: parent.height
                    Check {
                        objectName: "row-check"
                        anchors.centerIn: parent
                        visible: t.checkableRow(r.row)
                        checked: !!t.checked[r.key]
                        onClicked: t.setChecked(r.key, checked)
                        Accessible.name: "Tick"
                    }
                }
                Repeater {
                    model: t.columns
                    delegate: Cell {
                        required property var modelData
                        required property int index
                        width: t.widths[index] || 0
                        height: r.height
                        kind: modelData.kind || "text"
                        align: modelData.align || ""
                        component: modelData.component || null
                        row: r.row
                        value: { void r.row; return t.cell(r.row, modelData.key); }
                        fg: r.fg
                        selected: r.isCurrent && r.focused
                        objectName: "cell-" + modelData.key
                        onLink: (target) => t.linkClicked(r.row, modelData.key, target)
                    }
                }
            }
        }
    }

    T {
        objectName: "table-empty"
        visible: t.count === 0 && !t.loading && t.empty !== ""
        anchors.centerIn: lv
        width: Math.min(implicitWidth, lv.width - 24)
        text: t.empty
        muted: true
    }
}
