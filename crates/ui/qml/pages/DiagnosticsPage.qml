import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

Kirigami.ScrollablePage {
    id: page
    property var client
    title: qsTr("Status & Diagnostics")

    function parsedStatus() {
        try { return client && client.status_json.length > 0 ? JSON.parse(client.status_json) : {} }
        catch (error) { return {} }
    }

    ColumnLayout {
        width: page.availableWidth
        spacing: Kirigami.Units.largeSpacing

        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: page.client && page.client.error_message.length > 0
            text: page.client ? page.client.error_message : ""
            type: Kirigami.MessageType.Error
        }

        Kirigami.Heading { text: qsTr("Daemon status"); level: 2 }
        Kirigami.FormLayout {
            Layout.fillWidth: true
            Controls.Label {
                Kirigami.FormData.label: qsTr("Control bus:")
                text: page.client && page.client.connected
                    ? qsTr("Connected") : qsTr("Unavailable")
            }
            Controls.Label {
                Kirigami.FormData.label: qsTr("Daemon:")
                text: page.client && page.client.paused
                    ? qsTr("Paused") : qsTr("Running")
            }
            Controls.Label {
                Kirigami.FormData.label: qsTr("Process scanning:")
                text: page.client && page.client.process_scanning
                    ? qsTr("On") : qsTr("Off")
            }
            Controls.Label {
                Kirigami.FormData.label: qsTr("Auto sync:")
                text: page.client && page.client.auto_sync
                    ? qsTr("On") : qsTr("Off")
            }
            Controls.Label {
                Kirigami.FormData.label: qsTr("Queued sessions:")
                text: page.client ? page.client.pending_sessions : 0
            }
            Controls.Label {
                Kirigami.FormData.label: qsTr("Queued achievements:")
                text: page.client ? page.client.pending_achievements : 0
            }
            Controls.Label {
                Kirigami.FormData.label: qsTr("Queued catalogs:")
                text: page.client ? page.client.pending_catalogs : 0
            }
            Controls.Label {
                Kirigami.FormData.label: qsTr("Queued images:")
                text: page.client ? page.client.pending_assets : 0
            }
            Controls.Label {
                Kirigami.FormData.label: qsTr("Last sync error:")
                text: page.client ? (page.client.last_sync_error || qsTr("None")) : qsTr("None")
                elide: Text.ElideMiddle
                Layout.fillWidth: true
            }
        }

        RowLayout {
            Layout.fillWidth: true
            Controls.Button {
                text: page.client && page.client.paused
                    ? qsTr("Resume daemon") : qsTr("Pause daemon")
                Controls.ToolTip.visible: hovered
                Controls.ToolTip.text: qsTr("Pausing stops process, folder, and achievement scans, artwork fetches, and automatic sync. Buttons such as Sync now still work.")
                icon.name: page.client && page.client.paused
                    ? "media-playback-start" : "media-playback-pause"
                onClicked: page.client.change_paused(!page.client.paused)
            }
            Controls.Button {
                text: qsTr("Sync now")
                icon.name: "view-refresh"
                enabled: page.client && page.client.connected
                onClicked: page.client.sync_now()
            }
            Controls.Button {
                text: qsTr("Rescan achievements")
                icon.name: "document-reload"
                enabled: page.client && page.client.connected
                onClicked: page.client.rescan("")
            }
            Item { Layout.fillWidth: true }
            Controls.Button {
                text: qsTr("Refresh")
                icon.name: "view-refresh"
                onClicked: page.client.refresh()
            }
        }

        Kirigami.Heading { text: qsTr("Raw daemon response"); level: 2 }
        Controls.TextArea {
            Layout.fillWidth: true
            Layout.preferredHeight: 220
            readOnly: true
            selectByMouse: true
            wrapMode: TextEdit.WrapAnywhere
            text: page.client ? page.client.status_json : ""
            font.family: "monospace"
            Accessible.name: qsTr("Raw daemon status JSON")
        }
        Kirigami.Heading { text: qsTr("Discovery diagnostics"); level: 2 }
        Controls.TextArea {
            Layout.fillWidth: true
            Layout.preferredHeight: 220
            readOnly: true
            selectByMouse: true
            wrapMode: TextEdit.WrapAnywhere
            text: page.client ? page.client.discovery_settings_json : ""
            font.family: "monospace"
            Accessible.name: qsTr("Discovery settings and scan diagnostics JSON")
        }
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            text: qsTr("Diagnostics never include the bearer token. Include this status JSON and the daemon journal when reporting a problem; paths may reveal your local game layout.")
            color: Kirigami.Theme.disabledTextColor
        }
    }
}
