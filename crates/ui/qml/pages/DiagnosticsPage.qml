pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

Kirigami.ScrollablePage {
    id: page
    property var client
    title: qsTr("Status & Diagnostics")
    leftPadding: Kirigami.Units.gridUnit * 1.5
    rightPadding: Kirigami.Units.gridUnit * 1.5
    topPadding: Kirigami.Units.gridUnit * 1.5
    bottomPadding: Kirigami.Units.gridUnit * 1.5

    function parsedStatus() {
        try { return client && client.status_json.length > 0 ? JSON.parse(client.status_json) : {} }
        catch (error) { return {} }
    }

    ColumnLayout {
        id: content
        readonly property bool wide: width >= 860
        readonly property bool connected: !!page.client && page.client.connected
        readonly property bool paused: !!page.client && page.client.paused
        readonly property bool krollect: !!page.client && page.client.krollect_configured
        width: page.availableWidth
        spacing: Kirigami.Units.gridUnit

        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: page.client && page.client.error_message.length > 0
            text: page.client ? page.client.error_message : ""
            type: Kirigami.MessageType.Error
        }

        PageHeader {
            eyebrow: qsTr("Daemon")
            title: qsTr("Status")
            description: content.krollect
                ? qsTr("What krotrekd is doing right now, and what is waiting to reach Krollect.")
                : qsTr("What krotrekd is doing right now.")
            Controls.ToolButton {
                id: refreshButton
                icon.name: "view-refresh"
                text: qsTr("Refresh")
                display: Controls.AbstractButton.IconOnly
                Controls.ToolTip.visible: hovered
                Controls.ToolTip.text: text
                onClicked: page.client.refresh()
            }
        }

        GridLayout {
            Layout.fillWidth: true
            columns: content.wide ? 2 : 1
            columnSpacing: Kirigami.Units.gridUnit
            rowSpacing: Kirigami.Units.gridUnit

            SectionCard {
                objectName: "daemonSection"
                heading: qsTr("Daemon")
                symbol: "system-run"
                actions: [
                    StatusPill {
                        text: !content.connected ? qsTr("Unavailable")
                            : (content.paused ? qsTr("Paused") : qsTr("Running"))
                        tone: !content.connected ? Kirigami.Theme.negativeTextColor
                            : (content.paused ? Kirigami.Theme.neutralTextColor : Kirigami.Theme.positiveTextColor)
                    }
                ]
                Flow {
                    Layout.fillWidth: true
                    spacing: Kirigami.Units.gridUnit * 1.5
                    StatBlock {
                        label: qsTr("Control bus")
                        value: content.connected ? qsTr("Connected") : qsTr("Unavailable")
                        valueColor: content.connected ? Kirigami.Theme.textColor : Kirigami.Theme.negativeTextColor
                    }
                    StatBlock {
                        label: qsTr("Process scanning")
                        value: page.client && page.client.process_scanning ? qsTr("On") : qsTr("Off")
                        valueColor: page.client && page.client.process_scanning
                            ? Kirigami.Theme.textColor : Kirigami.Theme.neutralTextColor
                    }
                    StatBlock {
                        visible: content.krollect
                        label: qsTr("Auto sync")
                        value: page.client && page.client.auto_sync ? qsTr("On") : qsTr("Off")
                    }
                }
                Flow {
                    Layout.fillWidth: true
                    Layout.topMargin: 4
                    spacing: Kirigami.Units.smallSpacing
                    Controls.Button {
                        text: content.paused ? qsTr("Resume daemon") : qsTr("Pause daemon")
                        Controls.ToolTip.visible: hovered
                        Controls.ToolTip.text: qsTr("Pausing stops process, folder, and achievement scans, artwork fetches, and automatic sync. Buttons such as Sync now still work.")
                        icon.name: content.paused ? "media-playback-start" : "media-playback-pause"
                        onClicked: page.client.change_paused(!page.client.paused)
                    }
                    Controls.Button {
                        text: qsTr("Rescan achievements")
                        icon.name: "document-reload"
                        enabled: content.connected
                        onClicked: page.client.rescan("")
                    }
                }
            }

            SectionCard {
                objectName: "syncQueueSection"
                visible: content.krollect
                heading: qsTr("Sync queue")
                symbol: "folder-sync"
                actions: [
                    Controls.Button {
                        text: qsTr("Sync now")
                        icon.name: "view-refresh"
                        enabled: content.connected
                        onClicked: page.client.sync_now()
                    }
                ]
                Flow {
                    Layout.fillWidth: true
                    spacing: Kirigami.Units.gridUnit * 1.5
                    Repeater {
                        model: [
                            {label: qsTr("Sessions"), value: page.client ? page.client.pending_sessions : 0},
                            {label: qsTr("Achievements"), value: page.client ? page.client.pending_achievements : 0},
                            {label: qsTr("Catalogs"), value: page.client ? page.client.pending_catalogs : 0}
                        ]
                        delegate: StatBlock {
                            required property var modelData
                            label: modelData.label
                            value: String(modelData.value || 0)
                            valueColor: modelData.value > 0 && page.client.auto_sync ? Kirigami.Theme.neutralTextColor : Kirigami.Theme.textColor
                        }
                    }
                }
                Controls.Label {
                    objectName: "lastSyncError"
                    Layout.fillWidth: true
                    textFormat: Text.PlainText
                    text: page.client && page.client.last_sync_error
                        ? qsTr("Last sync error: %1").arg(page.client.last_sync_error)
                        : qsTr("No sync errors.")
                    wrapMode: Text.WordWrap
                    color: page.client && page.client.last_sync_error
                        ? Kirigami.Theme.negativeTextColor : Kirigami.Theme.disabledTextColor
                }
            }
        }

        SectionCard {
            id: diagnosticsCard
            objectName: "diagnosticsSection"
            property bool expanded: false
            heading: qsTr("Diagnostics")
            symbol: "code-context"
            description: qsTr("Diagnostics never include the bearer token. Include the status JSON and the daemon journal when reporting a problem; paths may reveal your local game layout.")
            actions: [
                Controls.Button {
                    text: diagnosticsCard.expanded ? qsTr("Hide raw data") : qsTr("Show raw data")
                    icon.name: diagnosticsCard.expanded ? "arrow-up" : "arrow-down"
                    flat: true
                    onClicked: diagnosticsCard.expanded = !diagnosticsCard.expanded
                }
            ]
            ColumnLayout {
                Layout.fillWidth: true
                visible: diagnosticsCard.expanded
                spacing: 6
                Controls.Label {
                    text: qsTr("Daemon status")
                    font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.85
                    font.weight: Font.DemiBold
                    font.letterSpacing: 1.3
                    font.capitalization: Font.AllUppercase
                    color: Kirigami.Theme.disabledTextColor
                }
                Controls.TextArea {
                    Layout.fillWidth: true
                    Layout.preferredHeight: 180
                    readOnly: true
                    selectByMouse: true
                    wrapMode: TextEdit.WrapAnywhere
                    text: page.client ? page.client.status_json : ""
                    font.family: "monospace"
                    font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
                    Accessible.name: qsTr("Raw daemon status JSON")
                }
                Controls.Label {
                    Layout.topMargin: 6
                    text: qsTr("Discovery")
                    font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.85
                    font.weight: Font.DemiBold
                    font.letterSpacing: 1.3
                    font.capitalization: Font.AllUppercase
                    color: Kirigami.Theme.disabledTextColor
                }
                Controls.TextArea {
                    Layout.fillWidth: true
                    Layout.preferredHeight: 180
                    readOnly: true
                    selectByMouse: true
                    wrapMode: TextEdit.WrapAnywhere
                    text: page.client ? page.client.discovery_settings_json : ""
                    font.family: "monospace"
                    font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
                    Accessible.name: qsTr("Discovery settings and scan diagnostics JSON")
                }
            }
        }
    }
}
