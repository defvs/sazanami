import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import net.sazanami.app

// A number setting of the node in a unit of its own (`factor` node units in one; `decimals` after the point), changed
// at once. `zeroText` is shown for 0 when 0 means something else ("No limit").
RowLayout {
    id: n
    property var settings: null
    property string key: ""
    property string unit: ""
    property real from: 0
    property real to: 100000
    property real step: 1
    property real factor: 1
    property int decimals: 0
    property string zeroText: ""
    readonly property real scale: Math.pow(10, decimals)
    readonly property int want: {
        const v = settings ? settings.value(key) : undefined;
        return v === undefined || v === null ? 0 : Math.round(Number(v) / factor * scale);
    }
    Layout.fillWidth: true
    spacing: 6
    onWantChanged: spin.value = want

    SpinBox {
        id: spin
        objectName: "set-" + n.key
        from: Math.round(n.from * n.scale)
        to: Math.round(n.to * n.scale)
        stepSize: Math.max(1, Math.round(n.step * n.scale))
        editable: true
        enabled: !!n.settings && n.settings.loaded
        value: n.want
        font: Theme.font
        validator: RegularExpressionValidator { regularExpression: /[0-9 .,]*|[A-Za-z ]*/ }
        textFromValue: (v) => v === 0 && n.zeroText !== "" ? n.zeroText : (v / n.scale).toFixed(n.decimals)
        valueFromText: (t) => {
            const s = String(t).trim();
            if (n.zeroText !== "" && s.toLowerCase() === n.zeroText.toLowerCase()) return 0;
            const x = parseFloat(s.replace(/ /g, "").replace(",", "."));
            return isNaN(x) ? spin.value : Math.round(x * n.scale);
        }
        onValueModified: n.settings.set(n.key, Math.round(value / n.scale * n.factor))
        Accessible.name: n.key
    }
    Connections {
        target: n.settings
        function onConfChanged() { spin.value = n.want; }
    }
    // Not after `zeroText` ("Never min"); its room is kept, so that the row does not move.
    T { text: n.unit; visible: n.unit !== ""; opacity: spin.value === 0 && n.zeroText !== "" ? 0 : 1 }
    RestartNote { settings: n.settings; key: n.key }
    // Takes the rest of the row, so that the name column keeps its width.
    Item { Layout.fillWidth: true }
}
