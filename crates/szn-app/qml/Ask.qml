import QtQuick
import net.sazanami.app

// A question: a title and buttons. `ask(title, buttons, done)`: `buttons` are {label, value, primary, danger}, the
// first one is focused; `done(value)` gets the value of the button pressed, or null on Escape.
Dlg {
    id: a
    property var choices: []
    property var done: null
    property var answer: null
    function ask(title, buttons, cb) {
        heading = title;
        choices = buttons;
        done = cb;
        answer = null;
        open();
    }
    buttons: Repeater {
        model: a.choices
        Btn {
            required property var modelData
            required property int index
            objectName: "ask-" + index
            text: modelData.label
            primary: !!modelData.primary
            danger: !!modelData.danger
            focus: index === 0
            onClicked: { a.answer = { v: modelData.value }; a.close(); }
        }
    }
    onOpened: {
        for (const c of buttonRow.children) if (c.objectName === "ask-0") c.forceActiveFocus();
    }
    onClosed: {
        const cb = done;
        done = null;
        if (cb) cb(answer ? answer.v : null);
    }
}
