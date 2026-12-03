import QtQuick
import Qt.labs.platform as P
import net.sazanami.app

// macOS only (Main.qml loads it there): the system's menu bar, with "Install Command Line Tool…" in the app menu.
// The item's role moves it into the app menu; the menu that declares it stays hidden.
Item {
    P.MenuBar {
        P.Menu {
            title: "Sazanami"
            visible: false
            P.MenuItem {
                objectName: "installTool"
                text: "Install Command Line Tool…"
                role: P.MenuItem.ApplicationSpecificRole
                onTriggered: Backend.installCommandLineTool()
            }
        }
    }

    P.MessageDialog {
        id: answer
        buttons: P.MessageDialog.Ok
    }

    Connections {
        target: Backend
        function onToolInstalled(error, message) {
            if (error === "" && message === "")
                return;
            answer.text = error ? "The command was not installed" : "Command line tool installed";
            answer.informativeText = error || message;
            answer.open();
        }
    }
}
