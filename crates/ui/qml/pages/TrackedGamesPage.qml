import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import QtQuick.Dialogs
import org.kde.kirigami as Kirigami

Kirigami.ScrollablePage {
    id: page
    property var client
    property var profiles: []
    property var candidates: []
    property var discovery: []
    property var discoveryIssues: []
    property var discoveryRoots: []
    property bool discoveryScanned: false
    property string discoveryRoot: ""
    title: qsTr("Tracked Games")

    function parse(value, fallback) {
        try { return value && value.length > 0 ? JSON.parse(value) : fallback }
        catch (error) { return fallback }
    }

    function reloadModels() {
        if (!page.client) return
        page.profiles = parse(page.client.profiles_json, [])
        page.candidates = parse(page.client.candidates_json, [])
        var report = parse(page.client.discovery_json, {"sources": [], "issues": []})
        page.discovery = report.sources || report
        page.discoveryIssues = report.issues || []
        page.discoveryRoots = report.searched_roots || report.searchedRoots || []
    }

    Connections {
        target: page.client
        function onProfiles_jsonChanged() { page.reloadModels() }
        function onCandidates_jsonChanged() { page.reloadModels() }
        function onDiscovery_jsonChanged() { page.reloadModels() }
    }

    Component.onCompleted: reloadModels()

    actions: [
        Kirigami.Action {
            text: qsTr("Scan selected folder")
            icon.name: "folder-open"
            onTriggered: folderDialog.open()
        },
        Kirigami.Action {
            text: qsTr("Refresh")
            icon.name: "view-refresh"
            onTriggered: {
                page.client.refresh_candidates()
                page.client.refresh()
            }
        }
    ]

    FolderDialog {
        id: folderDialog
        title: qsTr("Choose a folder to scan")
        onAccepted: {
            // FileDialog returns a URL.  The Rust daemon accepts an absolute
            // host path and performs the bounded, selected-root scan.
            var selected = selectedFolder.toString()
            if (selected.startsWith("file://")) selected = decodeURIComponent(selected.slice(7))
            page.discoveryRoot = selected
            page.discoveryScanned = true
            page.client.discover(selected)
        }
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

        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            text: qsTr("Choose a game installation, Wine/Proton prefix, or emulator save folder. Krotrek resolves known launcher metadata and running-game prefixes, then scans only the related locations for runtime achievement state.")
            color: Kirigami.Theme.neutralTextColor
        }

        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: page.discoveryScanned && page.discovery.length === 0 &&
                     page.discoveryIssues.length === 0
            text: qsTr("No runtime achievement state files were found. Krotrek checked: %1. Launch the game once if the emulator has not created its unlock-state file yet. A game folder’s steam_settings/achievements.json contains definitions and is not runtime state.")
                .arg(page.discoveryRoots.length > 0
                     ? page.discoveryRoots.join(", ") : page.discoveryRoot)
            type: Kirigami.MessageType.Information
        }

        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: page.discoveryScanned && page.discoveryIssues.length > 0
            text: page.discoveryIssues.map(function(issue) {
                var root = issue.root || page.discoveryRoot
                return qsTr("Could not scan %1: %2").arg(root).arg(issue.error || qsTr("unknown error"))
            }).join("\n")
            type: Kirigami.MessageType.Error
        }

        Kirigami.Heading { text: qsTr("Configured profiles"); level: 2 }

        Controls.Label {
            Layout.fillWidth: true
            visible: page.profiles.length === 0
            text: qsTr("No games are being tracked yet.")
            color: Kirigami.Theme.neutralTextColor
        }

        ListView {
            id: profileList
            Layout.fillWidth: true
            Layout.preferredHeight: Math.min(contentHeight, 360)
            visible: page.profiles.length > 0
            model: page.profiles
            spacing: Kirigami.Units.smallSpacing
            delegate: Kirigami.AbstractCard {
                required property var modelData
                width: profileList.width
                contentItem: RowLayout {
                    spacing: Kirigami.Units.largeSpacing
                    ColumnLayout {
                        Layout.fillWidth: true
                        Controls.Label {
                            text: modelData.display_name || modelData.displayName || qsTr("Unnamed game")
                            font.bold: true
                        }
                        Controls.Label {
                            text: qsTr("Steam app %1 · %2")
                                .arg(modelData.app_id || modelData.appId || "?")
                                .arg(modelData.parser || qsTr("unknown format"))
                            color: Kirigami.Theme.neutralTextColor
                            elide: Text.ElideMiddle
                            Layout.fillWidth: true
                        }
                    }
                    Controls.Switch {
                        checked: modelData.enabled !== false
                        text: qsTr("Enabled")
                        onToggled: {
                            var copy = JSON.parse(JSON.stringify(modelData))
                            copy.enabled = checked
                            page.client.update_profile(JSON.stringify(copy))
                        }
                    }
                    Controls.Button {
                        text: qsTr("Rescan")
                        icon.name: "view-refresh"
                        onClicked: page.client.rescan(
                            modelData.app_id || modelData.appId || "")
                    }
                    Controls.Button {
                        text: qsTr("Remove")
                        icon.name: "edit-delete"
                        onClicked: removeDialog.openFor(
                            modelData.id || modelData.profile_id || modelData.profileId || "",
                            modelData.display_name || modelData.displayName || "")
                    }
                }
            }
        }

        Kirigami.Heading {
            text: qsTr("Detected sources")
            level: 2
            visible: page.discovery.length > 0
        }

        ListView {
            id: discoveryList
            Layout.fillWidth: true
            Layout.preferredHeight: Math.min(contentHeight, 320)
            visible: page.discovery.length > 0
            model: page.discovery
            spacing: Kirigami.Units.smallSpacing
            delegate: Kirigami.AbstractCard {
                required property var modelData
                width: discoveryList.width
                contentItem: RowLayout {
                    ColumnLayout {
                        Layout.fillWidth: true
                        property var sourceData: modelData.source || modelData
                        Controls.Label {
                            text: qsTr("Steam app %1").arg(modelData.app_id || modelData.appId || "?")
                            font.bold: true
                        }
                        Controls.Label {
                            text: parent.sourceData.runtime_path || parent.sourceData.runtimePath || parent.sourceData.state_path || ""
                            color: Kirigami.Theme.neutralTextColor
                            elide: Text.ElideMiddle
                            Layout.fillWidth: true
                        }
                        Controls.Label {
                            text: qsTr("Detected as %1").arg(modelData.detection || "known emulator layout")
                            color: Kirigami.Theme.neutralTextColor
                        }
                        Controls.Label {
                            visible: modelData.runtime_exists === false
                            text: qsTr("Runtime state has not been created yet; Krotrek will watch for it.")
                            color: Kirigami.Theme.neutralTextColor
                            wrapMode: Text.WordWrap
                            Layout.fillWidth: true
                        }
                        Controls.TextField {
                            id: displayName
                            Layout.fillWidth: true
                            placeholderText: qsTr("Game display name")
                            text: qsTr("Steam %1").arg(modelData.app_id || modelData.appId || "")
                        }
                        Controls.TextField {
                            id: definitionPath
                            Layout.fillWidth: true
                            placeholderText: qsTr("Optional Goldberg-compatible achievement definition JSON path")
                        }
                        Controls.ComboBox {
                            id: processPicker
                            Layout.fillWidth: true
                            model: page.candidates
                            currentIndex: -1
                            displayText: currentIndex >= 0 && page.candidates[currentIndex]
                                ? (page.candidates[currentIndex].executable_name || "?") + " — " +
                                  (page.candidates[currentIndex].executable_path || "")
                                : qsTr("Start the game, then select its process")
                            delegate: Controls.ItemDelegate {
                                required property var modelData
                                width: processPicker.width
                                text: (modelData.executable_name || "?") + " — " +
                                      (modelData.executable_path || "")
                            }
                        }
                    }
                    Controls.Button {
                        text: qsTr("Use source")
                        icon.name: "list-add"
                        enabled: (modelData.app_id || modelData.appId || "").length > 0 &&
                                 displayName.text.trim().length > 0 &&
                                 processPicker.currentIndex >= 0
                        onClicked: {
                            var source = modelData.source || modelData
                            var candidate = page.candidates[processPicker.currentIndex]
                            var definition = definitionPath.text.trim()
                            var matcher = {"executable": candidate.executable_name}
                            var executablePath = (candidate.executable_path || "").toString()
                            var separator = Math.max(executablePath.lastIndexOf("/"), executablePath.lastIndexOf("\\"))
                            if (separator > 0) matcher.path_prefix = executablePath.slice(0, separator)
                            if (candidate.wine_prefix) matcher.wine_prefix = candidate.wine_prefix
                            if (candidate.command_line_suffix)
                                matcher.command_line_suffix = candidate.command_line_suffix
                            var configuredSource = {
                                "kind": source.parser || source.kind,
                                "state_path": source.runtime_path || source.runtimePath || source.state_path
                            }
                            if (definition.length > 0) configuredSource.definition_path = definition
                            var profile = {
                                "id": "00000000-0000-0000-0000-000000000000",
                                "app_id": modelData.app_id || modelData.appId,
                                "display_name": displayName.text.trim(),
                                "enabled": true,
                                "notifications_enabled": true,
                                "parser": configuredSource.kind,
                                "definition_path": definition.length > 0 ? definition : null,
                                "runtime_state_path": configuredSource.state_path,
                                "matchers": [matcher],
                                "sources": [configuredSource],
                                "discovery_roots": []
                            }
                            page.client.update_profile(JSON.stringify(profile))
                        }
                    }
                }
            }
        }

        Kirigami.Heading {
            text: qsTr("Running-game candidates")
            level: 2
            visible: page.candidates.length > 0
        }
        ListView {
            Layout.fillWidth: true
            Layout.preferredHeight: Math.min(contentHeight, 240)
            visible: page.candidates.length > 0
            model: page.candidates
            delegate: Controls.Label {
                required property var modelData
                width: ListView.view ? ListView.view.width : 0
                text: "• " + (modelData.executable || modelData.name || "?") +
                    " — " + (modelData.path || modelData.executable_path || "")
                elide: Text.ElideMiddle
                color: Kirigami.Theme.neutralTextColor
            }
        }
    }

    Kirigami.OverlaySheet {
        id: removeDialog
        property string appId: ""
        property string displayName: ""
        function openFor(id, name) {
            appId = id
            displayName = name
            open()
        }
        contentItem: ColumnLayout {
            Controls.Label {
                text: qsTr("Remove %1 from Krotrek? Existing local history is kept and can still sync.").arg(removeDialog.displayName)
                wrapMode: Text.WordWrap
                Layout.fillWidth: true
            }
            RowLayout {
                Layout.alignment: Qt.AlignRight
                Controls.Button {
                    text: qsTr("Cancel")
                    onClicked: removeDialog.close()
                }
                Controls.Button {
                    text: qsTr("Remove profile")
                    icon.name: "edit-delete"
                    onClicked: {
                        page.client.remove_profile(removeDialog.appId)
                        removeDialog.close()
                    }
                }
            }
        }
    }
}
