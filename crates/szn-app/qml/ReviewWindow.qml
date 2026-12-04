import QtQuick
import QtQuick.Controls
import net.sazanami.app

// The review of an import (a dropped or chosen folder or ZIP, Sign…, Edit…): for now the import review of the
// first-start setup in a window of its own.
Win {
    id: w
    objectName: "review-window"
    width: 900
    height: 760
    minimumWidth: 560
    minimumHeight: 400
    title: "Review"
    property string importId: ""

    function openFor(id) {
        importId = "";
        importId = String(id);
        App.asker = ask;
        show();
        raise();
        requestActivate();
    }
    onClosing: if (App.asker === ask) App.asker = null

    Page {
        id: page
        anchors.fill: parent
        maxWidth: 1000
        ImportReview {
            page: page
            importId: w.importId
            onSigned: Nav.changed()
            onDiscarded: w.close()
        }
    }
    Ask { id: ask; objectName: "ask" }
}
