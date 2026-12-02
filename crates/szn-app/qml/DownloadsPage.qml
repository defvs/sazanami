import QtQuick
import QtQuick.Layouts

// Downloads: those running, with their progress, and those done.
Page {
    id: p
    property var jobs: null
    property string error: ""
    readonly property bool running: !!jobs && jobs.some((j) => j.state === "running" || j.state === "rebuilding")
    title: "Downloads"

    function load() {
        App.get("/api/downloads", (v) => { p.error = ""; p.jobs = v.downloads; }, (m) => { p.error = m; });
    }

    // Every second while one runs (to show its progress), else now and then (for downloads started elsewhere).
    Timer {
        interval: p.running ? 1000 : 5000
        running: p.jobs !== null
        repeat: true
        onTriggered: p.load()
    }

    Heading { text: "Downloads" }
    Msg { text: p.error }
    Muted { visible: !!p.jobs && p.jobs.length === 0; text: "No downloads." }

    Panel {
        visible: !!p.jobs && p.jobs.length > 0
        spacing: 0
        Repeater {
            // By position, so that a new answer updates the rows in place (keeping focus) while the list keeps its length.
            model: p.jobs ? p.jobs.length : 0
            ColumnLayout {
                id: row
                required property int index
                readonly property var job: p.jobs[index] || ({})
                readonly property bool active: job.state === "running"
                readonly property real total: job.bytes_total || 0
                readonly property real done: Math.min(job.bytes_done || 0, total)
                readonly property string name: job.title || job.record || ""
                objectName: "download"
                Layout.fillWidth: true
                spacing: 3

                Rectangle {
                    visible: row.index > 0
                    Layout.fillWidth: true
                    Layout.bottomMargin: 8
                    height: 1
                    color: Theme.border
                }
                RowLayout {
                    Layout.fillWidth: true
                    spacing: 8
                    Link {
                        objectName: "download-title"
                        active: App.isHex(row.job.record || "")
                        text: row.name
                        to: active ? "/release/" + row.job.record : ""
                        font.weight: Font.DemiBold
                        elide: Text.ElideRight
                        Layout.fillWidth: true
                        Layout.maximumWidth: Math.ceil(implicitWidth)
                    }
                    Badge {
                        objectName: "download-state"
                        text: row.job.state || ""
                        kind: row.job.state === "failed" ? "blocked" : ""
                    }
                    Item { Layout.fillWidth: true }
                    Btn {
                        objectName: "download-cancel"
                        visible: row.active
                        small: true
                        text: "Cancel"
                        onClicked: App.confirm("Cancel the download of " + row.name + "?", "Cancel download", () => {
                            busy = true;
                            App.post("/api/downloads/" + row.job.id + "/cancel", {}, () => { busy = false; p.load(); },
                                (m) => { busy = false; p.error = m; });
                        }, true, "Keep downloading")
                    }
                }
                // The share of the bytes received (full while the files are put together).
                Rectangle {
                    objectName: "download-progress"
                    readonly property real value: row.total > 0 ? (row.active ? row.done : row.total) / row.total : 0
                    visible: row.active || row.job.state === "rebuilding"
                    Layout.fillWidth: true
                    Layout.topMargin: 4
                    implicitHeight: 6
                    radius: 3
                    color: Theme.surface2
                    border.color: Theme.border
                    Accessible.role: Accessible.ProgressBar
                    Accessible.name: "Progress"
                    Rectangle {
                        width: parent.width * Math.max(0, Math.min(1, parent.value))
                        height: parent.height
                        radius: parent.radius
                        color: Theme.accent
                    }
                }
                Muted {
                    visible: row.active || row.job.state === "rebuilding"
                    text: [App.size(row.done) + " / " + App.size(row.total),
                        row.job.peers ? (row.job.peers === 1 ? "1 peer" : row.job.peers + " peers") : ""].filter((s) => s).join(" · ")
                    font.pixelSize: Theme.small
                }
                Muted {
                    objectName: "download-output"
                    visible: row.job.state === "done" && text !== ""
                    text: row.job.output || row.job.out_dir || ""
                    font.pixelSize: Theme.small
                    wrapMode: Text.WrapAtWordBoundaryOrAnywhere
                    Layout.fillWidth: true
                }
                PText {
                    visible: !!row.job.error
                    text: row.job.error || ""
                    color: Theme.danger
                    font.pixelSize: Theme.small
                    wrapMode: Text.Wrap
                    Layout.fillWidth: true
                }
                PText {
                    visible: !!row.job.missing && row.job.missing.length > 0
                    text: row.job.missing ? "Missing: " + row.job.missing.join("; ") : ""
                    color: Theme.danger
                    font.pixelSize: Theme.small
                    wrapMode: Text.Wrap
                    Layout.fillWidth: true
                }
                Item { Layout.fillWidth: true; implicitHeight: 8 }
            }
        }
    }
}
