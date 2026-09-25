import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Dialogs
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

Kirigami.ScrollablePage {
    id: page
    property var client
    property var appWindow
    property string profileId: ""
    property var detail: ({})
    property string gamePathDraft: ""
    property string inspectedPath: ""
    property var folderInspection: ({})
    property var candidates: []
    property string folderInspectionError: ""
    signal backToLibrary()
    title: detail.profile ? detail.profile.display_name : qsTr("Game details")

    function parse(value, fallback) {
        try { return value && value.length > 0 ? JSON.parse(value) : fallback }
        catch (error) { return fallback }
    }
    function prepare(id) {
        profileId = id
        detail = ({})
        folderInspection = ({})
        inspectedPath = ""
        folderInspectionError = ""
        if (client) {
            client.load_library_game(id)
            candidates = parse(client.candidates_json, [])
            reloadDetail()
        }
    }
    function reloadDetail() {
        if (!client) return
        var next = parse(client.selected_game_json, {})
        if (next.profile && next.profile.id === profileId) {
            detail = next
            gamePathDraft = next.profile.game_install_path || ""
            if (gamePathDraft.length > 0) inspectGameFolder()
        }
    }
    function inspectGameFolder() {
        var path = gamePathDraft.trim()
        folderInspection = ({})
        folderInspectionError = ""
        if (!path.length) { inspectedPath = ""; return }
        inspectedPath = path
        client.inspect_game_folder(path)
        folderInspectionError = client.error_message
        if (!folderInspectionError.length)
            folderInspection = parse(client.emulator_inspection_json, ({}))
    }
    function bindingMethodText(method) {
        switch (method) {
        case "running_process": return qsTr("process scan during the discovery watch")
        case "install_folder": return qsTr("one-time game install folder search")
        case "faugus_launcher": return qsTr("Faugus Launcher games.json scan")
        case "chosen_executable": return qsTr("manual executable selection")
        case "chosen_process": return qsTr("manual process selection")
        case "profile_editor": return qsTr("profile editor")
        default: return qsTr("method not recorded for this earlier binding")
        }
    }
    function inspectionSummary() {
        if (!gamePathDraft.trim().length) return qsTr("Game folder not set")
        if (inspectedPath !== gamePathDraft.trim()) return qsTr("Game folder has not been checked")
        if (folderInspectionError.length) return folderInspectionError
        if (folderInspection.candidates && folderInspection.candidates.length > 0) {
            return folderInspection.candidates.map(function(candidate) {
                var dll = candidate.dll_path ? qsTr("DLL evidence found") : qsTr("DLL not detected")
                var schema = candidate.config_path ? qsTr("schema present") : qsTr("schema not found")
                return String(candidate.family || qsTr("Emulator")) + " · " + dll + " · " + schema
            }).join("\n")
        }
        return qsTr("No compatible emulator files detected in this folder")
    }

    Connections {
        target: page.client
        function onSelected_game_jsonChanged() { page.reloadDetail() }
        function onEmulator_inspection_jsonChanged() {
            if (page.inspectedPath.length > 0 && page.client.emulator_inspection_json !== "{}")
                page.folderInspection = page.parse(page.client.emulator_inspection_json, ({}))
        }
        function onCandidates_jsonChanged() { page.candidates = page.parse(page.client.candidates_json, []) }
        function onLibrary_jsonChanged() {
            if (!page.profileId || !page.detail.summary) return
            var games = page.parse(page.client.library_json, [])
            for (var i = 0; i < games.length; ++i) {
                if (games[i].profile_id === page.profileId &&
                    games[i].playtime_configured !== page.detail.summary.playtime_configured) {
                    page.client.load_library_game(page.profileId)
                    break
                }
            }
        }
    }

    FolderDialog {
        id: gameFolderDialog
        title: qsTr("Choose the installed game folder")
        onAccepted: {
            var selected = selectedFolder.toString()
            if (selected.startsWith("file://")) selected = decodeURIComponent(selected.slice(7))
            page.gamePathDraft = selected
            page.client.save_game_install_path(page.profileId, selected)
            page.inspectGameFolder()
        }
    }

    FileDialog {
        id: executableDialog
        title: qsTr("Choose the game's executable")
        nameFilters: [qsTr("Windows executables (*.exe *.EXE)")]
        currentFolder: page.detail.profile && page.detail.profile.game_install_path
            ? "file://" + encodeURIComponent(page.detail.profile.game_install_path).replace(/%2F/g, "/") : ""
        onAccepted: {
            var selected = selectedFile.toString()
            if (selected.startsWith("file://")) selected = decodeURIComponent(selected.slice(7))
            page.client.bind_profile_executable(page.profileId, selected)
        }
    }

    ColumnLayout {
        width: page.availableWidth
        spacing: Kirigami.Units.largeSpacing
        RowLayout {
            Layout.fillWidth: true
            Controls.Button {
                text: qsTr("Back to Library")
                icon.name: "go-previous"
                onClicked: page.backToLibrary()
            }
            Item { Layout.fillWidth: true }
            Controls.Button {
                text: qsTr("Refresh metadata & artwork")
                icon.name: "view-refresh"
                enabled: !!page.detail.summary
                onClicked: page.client.refresh_game_metadata(page.detail.summary.app_id)
            }
        }
        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: page.client && page.client.error_message.length > 0
            text: page.client ? page.client.error_message : ""
            type: Kirigami.MessageType.Error
        }
        RowLayout {
            Layout.fillWidth: true
            Image {
                Layout.preferredWidth: Math.min(200, page.availableWidth * 0.35)
                Layout.preferredHeight: 112
                fillMode: Image.PreserveAspectCrop
                source: page.detail.summary && page.detail.summary.cover_path
                    ? "file://" + page.detail.summary.cover_path : ""
                visible: source.toString().length > 0
            }
            ColumnLayout {
                Layout.fillWidth: true
                Kirigami.Heading {
                    text: page.detail.summary ? page.detail.summary.title : qsTr("Loading game…")
                    level: 2
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                }
                Controls.Label {
                    text: page.detail.summary
                        ? qsTr("AppID %1 · %2 · %3/%4 achievements")
                            .arg(page.detail.summary.app_id)
                            .arg(page.detail.summary.source_health || qsTr("waiting"))
                            .arg(page.detail.summary.unlocked_achievements || 0)
                            .arg(page.detail.summary.total_achievements || 0)
                        : ""
                    color: Kirigami.Theme.neutralTextColor
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                }
                Controls.Label {
                    text: page.detail.summary
                        ? qsTr("Catalog: %1")
                            .arg(page.detail.summary.cached_catalog ? qsTr("cached") : qsTr("pending"))
                        : ""
                    color: Kirigami.Theme.neutralTextColor
                    wrapMode: Text.WordWrap
                }
            }
        }
        RowLayout {
            Layout.fillWidth: true
            Controls.Switch {
                text: qsTr("Tracking enabled")
                checked: page.detail.profile ? page.detail.profile.enabled !== false : true
                onClicked: {
                    if (!page.detail.profile || !page.detail.profile.id) return
                    var copy = JSON.parse(JSON.stringify(page.detail.profile))
                    copy.enabled = checked
                    page.client.update_profile(JSON.stringify(copy))
                    page.client.load_library_game(page.profileId)
                }
            }
            Item { Layout.fillWidth: true }
            Controls.Button {
                text: qsTr("Remove and ignore")
                icon.name: "edit-delete"
                onClicked: removeDialog.open()
            }
        }
        Controls.Label {
            Layout.fillWidth: true
            text: page.detail.summary && page.detail.summary.playtime_configured
                ? qsTr("%1 seconds played").arg(page.detail.summary.total_playtime_seconds || 0)
                : qsTr("Executable binding needed for playtime")
            color: Kirigami.Theme.neutralTextColor
            wrapMode: Text.WordWrap
        }
        Kirigami.Heading { text: qsTr("Game install folder"); level: 3 }
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            text: qsTr("Select the installed game directory to inspect emulator files, schema presence, and DLL evidence. This folder is only read during inspection.")
            color: Kirigami.Theme.neutralTextColor
        }
        RowLayout {
            Layout.fillWidth: true
            Controls.TextField {
                id: gamePathField
                Layout.fillWidth: true
                text: page.gamePathDraft
                placeholderText: qsTr("Select the installed game directory")
                selectByMouse: true
                onTextEdited: page.gamePathDraft = text
            }
            Controls.Button {
                text: qsTr("Browse")
                icon.name: "folder-open"
                onClicked: gameFolderDialog.open()
            }
            Controls.Button {
                text: qsTr("Save folder")
                enabled: !!page.detail.profile && page.gamePathDraft.trim().length > 0
                onClicked: {
                    page.client.save_game_install_path(page.profileId, page.gamePathDraft.trim())
                    page.inspectGameFolder()
                }
            }
            Controls.Button {
                text: qsTr("Clear")
                enabled: !!page.detail.profile && !!page.detail.profile.game_install_path
                onClicked: {
                    page.gamePathDraft = ""
                    page.folderInspection = ({})
                    page.inspectedPath = ""
                    page.client.save_game_install_path(page.profileId, "")
                }
            }
        }
        RowLayout {
            Layout.fillWidth: true
            Controls.Label {
                Layout.fillWidth: true
                text: qsTr("Install health: %1").arg(page.inspectionSummary())
                wrapMode: Text.WordWrap
            }
            Controls.Button {
                text: qsTr("Check now")
                icon.name: "system-search"
                enabled: !!page.client && page.gamePathDraft.trim().length > 0
                onClicked: page.inspectGameFolder()
            }
        }
        Repeater {
            model: page.folderInspection.candidates || []
            delegate: Controls.Label {
                required property var modelData
                Layout.fillWidth: true
                wrapMode: Text.WrapAnywhere
                text: qsTr("%1 · config %2 · DLL %3")
                    .arg(modelData.family || qsTr("Emulator"))
                    .arg(modelData.config_path || qsTr("not found"))
                    .arg(modelData.dll_path || qsTr("not detected"))
                color: Kirigami.Theme.neutralTextColor
            }
        }
        Kirigami.Heading { text: qsTr("Runtime sources"); level: 3 }
        Repeater {
            model: page.detail.sources || []
            delegate: Kirigami.AbstractCard {
                required property var modelData
                Layout.fillWidth: true
                contentItem: ColumnLayout {
                    Controls.Label {
                        text: (modelData.kind || "?") + " · " + (modelData.health || "?")
                        font.bold: true
                    }
                    Controls.Label {
                        Layout.fillWidth: true
                        text: modelData.state_path || ""
                        wrapMode: Text.WrapAnywhere
                        color: Kirigami.Theme.neutralTextColor
                    }
                    Controls.Label {
                        visible: !!modelData.last_error
                        text: modelData.last_error || ""
                        wrapMode: Text.WordWrap
                        color: Kirigami.Theme.negativeTextColor
                    }
                }
            }
        }
        Kirigami.Heading { text: qsTr("Executable binding"); level: 3 }
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.WrapAnywhere
            text: page.detail.profile && page.detail.profile.matchers &&
                  page.detail.profile.matchers.length > 0
                ? qsTr("Bound to %1\nBinding completed using %2")
                    .arg(page.detail.profile.matchers[0].executable)
                    .arg(page.bindingMethodText(page.detail.binding_method))
                : qsTr("No executable bound yet. You can choose one from the saved game folder.")
            color: Kirigami.Theme.neutralTextColor
        }
        Controls.Button {
            text: qsTr("Choose executable")
            icon.name: "document-open"
            enabled: !!page.detail.profile && !!page.detail.profile.game_install_path
            onClicked: executableDialog.open()
        }
        RowLayout {
            Layout.fillWidth: true
            Controls.ComboBox {
                id: processPicker
                Layout.fillWidth: true
                model: page.candidates
                textRole: "executable_name"
                displayText: currentIndex >= 0 && page.candidates[currentIndex]
                    ? (page.candidates[currentIndex].executable_name || "?") + " — " +
                      (page.candidates[currentIndex].executable_path || "")
                    : qsTr("Start the game, then refresh the process list")
            }
            Controls.Button {
                text: qsTr("Refresh processes")
                icon.name: "view-refresh"
                onClicked: page.client.refresh_candidates()
            }
            Controls.Button {
                text: qsTr("Bind process")
                enabled: processPicker.currentIndex >= 0 && !!page.detail.profile
                onClicked: {
                    var candidate = page.candidates[processPicker.currentIndex]
                    var matcher = {executable: candidate.executable_name}
                    if (candidate.wine_prefix) matcher.wine_prefix = candidate.wine_prefix
                    var executablePath = candidate.executable_path || ""
                    var split = Math.max(executablePath.lastIndexOf("/"), executablePath.lastIndexOf("\\"))
                    if (split > 0) matcher.path_prefix = executablePath.slice(0, split)
                    page.client.bind_profile_process(page.profileId, JSON.stringify(matcher))
                    page.client.load_library_game(page.profileId)
                }
            }
        }
        Kirigami.Heading { text: qsTr("Sessions and sync"); level: 3 }
        Controls.Label {
            Layout.fillWidth: true
            text: page.detail
                ? qsTr("%1 sessions · %2 pending sessions · %3 pending achievements · sync %4")
                    .arg(page.detail.session_count || 0)
                    .arg(page.detail.pending_sessions || 0)
                    .arg(page.detail.pending_achievements || 0)
                    .arg(page.detail.sync_state || "idle")
                : ""
            wrapMode: Text.WordWrap
            color: Kirigami.Theme.neutralTextColor
        }
        Controls.Label {
            visible: !!page.detail.sync_error || !!page.detail.metadata_error
            text: [page.detail.sync_error, page.detail.metadata_error].filter(Boolean).join("\n")
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            color: Kirigami.Theme.negativeTextColor
        }
        Repeater {
            model: page.detail.recent_sessions || []
            delegate: Controls.Label {
                required property var modelData
                text: qsTr("%1 · %2 seconds · %3")
                    .arg(modelData.ended_at).arg(modelData.duration_seconds)
                    .arg(modelData.synced ? qsTr("synced") : qsTr("pending"))
                color: Kirigami.Theme.neutralTextColor
            }
        }
    }

    Controls.Dialog {
        id: removeDialog
        parent: page.appWindow.contentItem
        width: Math.min(480, parent.width * 0.8)
        height: Math.min(implicitHeight, parent.height * 0.8)
        x: (parent.width - width) / 2
        y: (parent.height - height) / 2
        title: qsTr("Remove from Library?")
        modal: true
        standardButtons: Controls.Dialog.Cancel | Controls.Dialog.Ok
        onAccepted: {
            page.client.remove_profile(page.profileId)
            page.backToLibrary()
        }
        Controls.Label {
            width: removeDialog.availableWidth
            wrapMode: Text.WordWrap
            text: qsTr("Local playtime, achievement history, metadata, artwork, and cached catalogs will be deleted. The game installation, prefix, runtime saves, and emulator files will not be changed.")
        }
    }
}
