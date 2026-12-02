import QtQuick
import QtQuick.Layouts

// Follow someone by their follow link or key.
Panel {
    id: f
    property string error: ""
    RowLayout {
        Layout.fillWidth: true
        spacing: 8
        Field {
            id: key
            objectName: "follow-key"
            Layout.fillWidth: true
            hint: "Follow link or szn1… key"
            onAccepted: go.clicked()
        }
        Btn {
            id: go
            objectName: "follow"
            text: "Follow"
            primary: true
            onClicked: {
                f.error = "";
                busy = true;
                App.post("/api/follow", { key: key.text.trim() }, (r) => {
                    busy = false;
                    key.text = "";
                    App.post("/api/sync", {}, () => App.go("/key/" + r.following), () => App.go("/key/" + r.following));
                }, (m) => { busy = false; f.error = m; });
            }
        }
    }
    Msg { text: f.error }
}
