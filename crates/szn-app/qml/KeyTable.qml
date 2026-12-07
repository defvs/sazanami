import QtQuick
import QtQuick.Layouts
import net.sazanami.app

// A table of a RowsModel (`list`) that keeps its selected row by key while the rows change: `sel` is that row.
DataTable {
    id: k
    property var list: null
    property string selKey: ""
    property int rev: 0
    readonly property var sel: { void rev; const i = selKey && list ? list.indexOf(selKey) : -1; return i < 0 ? null : list.get(i); }
    Layout.fillWidth: true
    fitRows: true
    model: list

    // Puts the current row on the selected key (after the rows changed).
    function sync() {
        const i = selKey && list ? list.indexOf(selKey) : -1;
        if (current !== i) current = i;
        rev++;
    }
    onSortRequested: (key, desc) => { list.sortKey = key; list.sortDesc = desc; sync(); }
    onPicked: (i) => { selKey = list.keyAt(i); rev++; }
    onLinkClicked: (row, key, target) => Nav.open("user", target)
}
