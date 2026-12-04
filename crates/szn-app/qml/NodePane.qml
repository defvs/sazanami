pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Layouts
import net.sazanami.app

// The node's settings (every key of `GET /api/settings`, changed at once) and the app's own.
ColumnLayout {
    id: np
    objectName: "node-pane"
    property var settings: null
    readonly property real nameW: 130
    property alias template: template
    spacing: 10

    component Name: T {
        Layout.preferredWidth: np.nameW
        Layout.maximumWidth: np.nameW
        elide: Text.ElideRight
    }
    component Gap: Item {
        implicitWidth: 1
        Layout.preferredWidth: np.nameW
        Layout.maximumWidth: np.nameW
    }
    component Rows: GridLayout {
        anchors.left: parent.left
        anchors.right: parent.right
        columns: 2
        columnSpacing: 10
        rowSpacing: 6
    }

    function text(key) {
        const v = settings ? settings.value(key) : undefined;
        return v === undefined || v === null ? "" : String(v);
    }
    // The extras setting as the list shows it: a list of kinds gets a choice of its own.
    readonly property var extrasChoices: {
        const c = [["auto", "Auto"], ["all", "All"], ["none", "None"]];
        const v = text("download_extras");
        if (v !== "" && !["auto", "all", "none"].includes(v)) c.push([v, v.split(",").map((k) => App.roles[k.trim()] || k.trim()).join(", ")]);
        return c;
    }

    Group {
        title: "Downloads"
        Layout.fillWidth: true
        Rows {
            Name { text: "Folder" }
            SettingText { settings: np.settings; key: "download_dir"; folder: true }
            Gap {}
            SettingCheck { settings: np.settings; key: "download_dir_shared"; text: "Share what is downloaded" }
            Name { text: "Name template"; Layout.alignment: Qt.AlignTop; Layout.topMargin: 6 }
            TemplateField {
                id: template
                readonly property string want: np.text("download_name")
                onWantChanged: if (!field.activeFocus) text = want
                onEdited: {
                    error = "";
                    if (!np.settings || text === want) return;
                    np.settings.set("download_name", text, (m) => template.error = template.reason(m));
                }
                Component.onCompleted: text = want
            }
            Name { text: "Extras" }
            RowLayout {
                spacing: 6
                Combo {
                    objectName: "set-download_extras"
                    Layout.preferredWidth: 160
                    choices: np.extrasChoices
                    value: np.text("download_extras")
                    enabled: !!np.settings && np.settings.loaded
                    onPicked: (v) => np.settings.set("download_extras", v)
                }
                Item { Layout.fillWidth: true }
            }
            Gap {}
            SettingCheck { settings: np.settings; key: "download_embed_cover"; text: "Embed cover" }
            Gap {}
            SettingCheck { settings: np.settings; key: "download_apply_corrections"; text: "Apply suggested corrections" }
            Name { text: "Keep free" }
            SettingNum { settings: np.settings; key: "download_keep_free"; unit: "GB"; to: 100000; factor: 1e9 }
        }
    }

    Group {
        title: "Network"
        Layout.fillWidth: true
        Rows {
            Name { text: "Port" }
            SettingNum {
                visible: !!np.settings && np.settings.value("p2p_port") !== null
                settings: np.settings
                key: "p2p_port"
                to: 65535
                zeroText: "Any"
            }
            T {
                objectName: "port-custom"
                visible: !!np.settings && np.settings.loaded && np.settings.value("p2p_port") === null
                muted: true
                text: "From the listen addresses"
            }
            Gap {}
            SettingCheck { settings: np.settings; key: "mdns"; text: "Find peers on the local network (mDNS)" }
            Gap {}
            SettingCheck { settings: np.settings; key: "upnp"; text: "Map the port on the router (UPnP)" }
            Gap {}
            SettingCheck { settings: np.settings; key: "hole_punching"; text: "Hole punching" }
            Gap {}
            SettingCheck { settings: np.settings; key: "relay_server"; text: "Relay for other peers when reachable" }
            Gap {}
            SettingCheck { settings: np.settings; key: "data_relay"; text: "Relay downloads too" }
            Name { text: "Upload slots" }
            SettingNum { settings: np.settings; key: "upload_slots"; from: 1; to: 64 }
            Name { text: "Upload limit" }
            SettingNum { settings: np.settings; key: "upload_rate"; unit: "kB/s"; zeroText: "No limit"; to: 1000000; step: 100; factor: 1000 }
            Gap {}
            Check {
                objectName: "keep-sharing"
                text: "Keep sharing when the window is closed"
                checked: App.keepSharing
                onToggled: App.setKeepSharing(checked)
            }
            Name { text: "API address" }
            SettingText { settings: np.settings; key: "api_listen"; mono: true; fieldWidth: 200 }
        }
    }

    Group {
        title: "Feeds and caches"
        Layout.fillWidth: true
        Rows {
            Name { text: "Sync every" }
            SettingNum { settings: np.settings; key: "sync_interval_secs"; unit: "min"; from: 1; to: 1440; factor: 60 }
            Name { text: "Announces" }
            SettingNum { settings: np.settings; key: "announce_per_hour"; unit: "an hour"; from: 1; to: 100000; step: 10 }
            Name { text: "Announce every" }
            SettingNum { settings: np.settings; key: "announce_tick_secs"; unit: "s"; from: 1; to: 3600; step: 10 }
            Name { text: "DHT records" }
            SettingNum { settings: np.settings; key: "record_budget"; unit: "GB"; to: 10000; step: 0.1; factor: 1e9; decimals: 1 }
            Name { text: "Track cache" }
            SettingNum { settings: np.settings; key: "track_cache_bytes"; unit: "GiB"; to: 10000; step: 0.5; factor: 1073741824; decimals: 1 }
            Name { text: "Outboard cache" }
            SettingNum { settings: np.settings; key: "outboard_cache_bytes"; unit: "GiB"; to: 10000; step: 0.5; factor: 1073741824; decimals: 1 }
            Name { text: "Entry cache" }
            SettingNum { settings: np.settings; key: "entry_cache_bytes"; unit: "MiB"; to: 100000; step: 16; factor: 1048576 }
            Gap {}
            SettingCheck { settings: np.settings; key: "accuraterip"; text: "Check logs against AccurateRip" }
        }
    }

    Group {
        title: "Addresses"
        Layout.fillWidth: true
        Rows {
            Name { text: "Listen" }
            SettingText { settings: np.settings; key: "p2p_listen"; list: true; mono: true; hint: "Every interface" }
            Name { text: "External" }
            SettingText { settings: np.settings; key: "p2p_external"; list: true; mono: true; hint: "None" }
            Name { text: "Bootstrap peers" }
            SettingText { settings: np.settings; key: "bootstrap"; list: true; mono: true; hint: "None" }
            Name { text: "API host names" }
            SettingText { settings: np.settings; key: "api_host_names"; list: true; mono: true; hint: "None" }
            Gap {}
            SettingCheck { settings: np.settings; key: "assume_reachable"; text: "Serve the DHT before reachability is confirmed" }
        }
    }

    Group {
        title: "Import"
        Layout.fillWidth: true
        Rows {
            Gap {}
            SettingCheck { settings: np.settings; key: "write_tag_fixes"; text: "Write tag fixes into my files" }
            Name { text: "ffmpeg" }
            SettingText { settings: np.settings; key: "ffmpeg"; mono: true }
            Name { text: "ffprobe" }
            SettingText { settings: np.settings; key: "ffprobe"; mono: true }
        }
    }

    Group {
        title: "Appearance"
        Layout.fillWidth: true
        Rows {
            Name { text: "Colours" }
            RowLayout {
                spacing: 6
                Combo {
                    objectName: "colours"
                    Layout.preferredWidth: 160
                    choices: [["system", "System"], ["light", "Light"], ["dark", "Dark"]]
                    value: Theme.choice
                    onPicked: (v) => Theme.choose(v)
                }
                Item { Layout.fillWidth: true }
            }
        }
    }
}
