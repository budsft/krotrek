import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Dialogs
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

Kirigami.ScrollablePage {
    id: page
    property var client
    property var settings: ({locations: [], auto_scan_interval_seconds: 60, scans: []})
    property var editingLocation: null
    title: qsTr("Discovery")

    function parse(value, fallback) {
        try { return value && value.length > 0 ? JSON.parse(value) : fallback }
        catch (error) { return fallback }
    }
    function reloadSettings() {
        if (!client) return
        settings = parse(client.discovery_settings_json,
                         {locations: [], auto_scan_interval_seconds: 60, scans: []})
        intervalBox.value = settings.auto_scan_interval_seconds || 60
    }
    function scanFor(locationId) {
        var scans = settings.scans || []
        for (var i = 0; i < scans.length; ++i)
            if (scans[i].location_id === locationId) return scans[i]
        return ({})
    }

    Connections {
        target: page.client
        function onDiscovery_settings_jsonChanged() { page.reloadSettings() }
    }
    Component.onCompleted: reloadSettings()

    FolderDialog {
        id: folderDialog
        title: qsTr("Choose a Wine prefix or a folder containing prefixes")
        onAccepted: {
            var selected = selectedFolder.toString()
            if (selected.startsWith("file://")) selected = decodeURIComponent(selected.slice(7))
            var location = page.editingLocation
                ? JSON.parse(JSON.stringify(page.editingLocation))
                : {"id": "00000000-0000-0000-0000-000000000000",
                   "label": null, "mode": "manual", "ignored_app_ids": []}
            location.path = selected
            page.client.upsert_discovery_location(JSON.stringify(location))
            page.editingLocation = null
        }
        onRejected: page.editingLocation = null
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
        RowLayout {
            Layout.fillWidth: true
            Kirigami.Heading { text: qsTr("Discovery"); level: 2; Layout.fillWidth: true }
            Controls.Button {
                text: qsTr("Add location")
                icon.name: "folder-new"
                onClicked: { page.editingLocation = null; folderDialog.open() }
            }
            Controls.Button {
                text: qsTr("Manual scan")
                icon.name: "view-refresh"
                enabled: (page.settings.locations || []).length > 0
                onClicked: page.client.scan_all_discovery_locations()
            }
        }
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            text: qsTr("New locations are manual by default. Turn on automatic scanning for locations you want checked on the shared interval.")
            color: Kirigami.Theme.neutralTextColor
        }
        RowLayout {
            Controls.Label { text: qsTr("Automatic scan interval") }
            Controls.SpinBox { id: intervalBox; from: 15; to: 86400; value: 60; editable: true }
            Controls.Label { text: qsTr("seconds") }
            Controls.Button {
                text: qsTr("Save interval")
                onClicked: page.client.save_scan_interval(intervalBox.value)
            }
        }
        Controls.Label {
            visible: (page.settings.locations || []).length === 0
            text: qsTr("No discovery locations configured yet.")
            color: Kirigami.Theme.neutralTextColor
        }
        Repeater {
            model: page.settings.locations || []
            delegate: Kirigami.AbstractCard {
                id: locationCard
                required property var modelData
                Layout.fillWidth: true
                property var scan: page.scanFor(modelData.id)
                contentItem: ColumnLayout {
                    RowLayout {
                        Layout.fillWidth: true
                        ColumnLayout {
                            Layout.fillWidth: true
                            Layout.minimumWidth: 0
                            Controls.Label {
                                text: locationCard.modelData.label || locationCard.modelData.path
                                font.bold: true
                                elide: Text.ElideMiddle
                                Layout.fillWidth: true
                                Layout.minimumWidth: 0
                            }
                            Controls.Label {
                                text: locationCard.modelData.path
                                elide: Text.ElideMiddle
                                Layout.fillWidth: true
                                Layout.minimumWidth: 0
                                color: Kirigami.Theme.neutralTextColor
                            }
                            Controls.Label {
                                text: locationCard.scan.completed_at
                                    ? qsTr("Last scan: %1 · %2 result(s) · %3 directories · %4 ms%5")
                                        .arg(locationCard.scan.completed_at)
                                        .arg(locationCard.scan.results_found || 0)
                                        .arg(locationCard.scan.directories_examined || 0)
                                        .arg(locationCard.scan.duration_ms || 0)
                                        .arg(locationCard.scan.truncated ? qsTr(" · truncated") : "")
                                    : qsTr("Not scanned yet")
                                color: Kirigami.Theme.neutralTextColor
                                wrapMode: Text.WordWrap
                                Layout.fillWidth: true
                                Layout.minimumWidth: 0
                            }
                            Controls.Label {
                                visible: !!locationCard.scan.error
                                text: locationCard.scan.error || ""
                                color: Kirigami.Theme.negativeTextColor
                                wrapMode: Text.WordWrap
                                Layout.fillWidth: true
                                Layout.minimumWidth: 0
                            }
                        }
                        Controls.Switch {
                            text: qsTr("Scan automatically")
                            checked: locationCard.modelData.mode === "auto"
                            onClicked: {
                                var copy = JSON.parse(JSON.stringify(locationCard.modelData))
                                copy.mode = checked ? "auto" : "manual"
                                page.client.upsert_discovery_location(JSON.stringify(copy))
                            }
                        }
                        Controls.Button {
                            text: qsTr("Change path")
                            onClicked: { page.editingLocation = locationCard.modelData; folderDialog.open() }
                        }
                        Controls.Button {
                            text: qsTr("Remove")
                            icon.name: "edit-delete"
                            onClicked: page.client.remove_discovery_location(locationCard.modelData.id)
                        }
                    }
                    RowLayout {
                        Layout.fillWidth: true
                        Controls.TextField {
                            id: locationLabelField
                            Layout.fillWidth: true
                            text: locationCard.modelData.label || ""
                            placeholderText: qsTr("Optional label")
                        }
                        Controls.Button {
                            text: qsTr("Save label")
                            onClicked: {
                                var copy = JSON.parse(JSON.stringify(locationCard.modelData))
                                copy.label = locationLabelField.text.trim() || null
                                page.client.upsert_discovery_location(JSON.stringify(copy))
                            }
                        }
                    }
                    Repeater {
                        model: locationCard.modelData.ignored_app_ids || []
                        delegate: Controls.Button {
                            required property var modelData
                            text: qsTr("Restore ignored AppID %1").arg(modelData)
                            icon.name: "edit-undo"
                            onClicked: page.client.restore_ignored_game(locationCard.modelData.id, modelData)
                        }
                    }
                }
            }
        }
    }
}
