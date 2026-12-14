import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Dialogs
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

Kirigami.ScrollablePage {
    id: page
    property var client
    property var appWindow
    property var settings: ({locations: [], auto_scan_interval_seconds: 60, scans: []})
    readonly property bool processScanEnabled: settings.process_scan_enabled !== false
    readonly property bool steamLaunchDetection: settings.steam_launch_detection !== false
    readonly property int processScanInterval: settings.process_scan_interval_seconds || 10
    // Shorter play sessions are discarded; 0 keeps them all.
    readonly property int minSessionSeconds: settings.min_session_seconds || 0
    readonly property var ignoredLaunchedGames: settings.ignored_launched_games || ({})
    // Steam games found but not imported, most recently played first.
    readonly property var availableGames: settings.available_games || []
    // The page shows this many; the rest are in the "Show all" dialog.
    readonly property int availablePreviewCount: 5
    property string availableSearch: ""
    // 0: last played, 1: name, 2: achievement progress.
    property int availableSort: 0
    property var selectedAvailable: ({})
    property bool confirmingAddAll: false
    readonly property var shownAvailableGames: sortedAvailableGames(
        availableGames, availableSearch, availableSort)
    readonly property int selectedAvailableCount: availableGames.filter(function(game) {
        return selectedAvailable[game.app_id] === true
    }).length
    property var editingLocation: null
    property string selectedLocationId: ""
    property var selectedLocation: null
    property string labelEditLocationId: ""
    property string labelEditDraft: ""
    property int intervalDraft: 60
    // "folder" for discovery locations, "process" for playtime scanning,
    // "minimum" for the shortest play session that counts.
    property string intervalTarget: "folder"
    // Seconds per unit the dialog shows the draft in: 1 or 60.
    property int intervalUnit: 1
    property int relativeTimeTick: 0
    title: qsTr("Discovery")
    leftPadding: Kirigami.Units.gridUnit * 1.5
    rightPadding: Kirigami.Units.gridUnit * 1.5
    topPadding: Kirigami.Units.gridUnit * 1.5
    bottomPadding: Kirigami.Units.gridUnit * 1.5

    function parse(value, fallback) {
        try { return value && value.length > 0 ? JSON.parse(value) : fallback }
        catch (error) { return fallback }
    }
    function findLocation(id) {
        var locations = settings.locations || []
        for (var i = 0; i < locations.length; ++i)
            if (locations[i].id === id) return locations[i]
        return null
    }
    // Steam's stats only show new activity when scanned, so a detected
    // Steam client is added with Auto scan.
    function addSteamInstall(install) {
        page.client.upsert_discovery_location(JSON.stringify({
            "id": "00000000-0000-0000-0000-000000000000",
            "label": install.label,
            "path": install.stats_path,
            "mode": "auto",
            "ignored_app_ids": []
        }))
    }

    function reloadSettings() {
        if (!client) return
        settings = parse(client.discovery_settings_json,
                         {locations: [], auto_scan_interval_seconds: 60, scans: []})
        if (selectedLocationId) {
            var refreshed = findLocation(selectedLocationId)
            if (refreshed) {
                selectedLocation = refreshed
            } else {
                selectedLocation = null
                selectedLocationId = ""
                if (locationDialog.visible) locationDialog.close()
            }
        }
        if (labelEditLocationId && !findLocation(labelEditLocationId))
            labelEditorDialog.close()
    }
    function scanFor(locationId) {
        var scans = settings.scans || []
        for (var i = 0; i < scans.length; ++i)
            if (scans[i].location_id === locationId) return scans[i]
        return ({})
    }
    function openLocationDetails(location) {
        selectedLocationId = location.id
        selectedLocation = location
        locationDialog.open()
    }
    function openLabelEditor(location) {
        labelEditLocationId = location.id
        labelEditDraft = location.label || ""
        labelEditorDialog.open()
    }
    function confirmLabelEdit() {
        if (!client || !labelEditLocationId) return false
        var latest = findLocation(labelEditLocationId)
        if (!latest) return false
        var copy = JSON.parse(JSON.stringify(latest))
        copy.label = labelEditDraft.trim() || null
        if (client.upsert_discovery_location(JSON.stringify(copy)) !== true) return false
        labelEditorDialog.close()
        return true
    }
    function openIntervalEditor(target) {
        intervalTarget = target
        intervalDraft = target === "process" ? processScanInterval
            : target === "minimum" ? minSessionSeconds
            : settings.auto_scan_interval_seconds || 60
        intervalUnit = target === "minimum" && intervalDraft > 0 && intervalDraft % 60 === 0
            ? 60 : 1
        intervalEditorDialog.open()
    }
    function confirmIntervalEdit() {
        if (!client) return false
        var saved = intervalTarget === "process"
            ? saveProcessScanning(processScanEnabled, steamLaunchDetection, intervalDraft)
            : intervalTarget === "minimum"
            ? client.save_min_session_seconds(intervalDraft) === true
            : client.save_scan_interval(intervalDraft) === true
        if (!saved) return false
        intervalEditorDialog.close()
        return true
    }
    function saveProcessScanning(enabled, steamDetection, seconds) {
        return !!client && client.save_process_scanning(enabled, steamDetection, seconds) === true
    }
    function durationText(seconds) {
        if (seconds <= 0) return qsTr("Off")
        if (seconds % 60 === 0) {
            var minutes = seconds / 60
            return minutes === 1 ? qsTr("1 minute") : qsTr("%1 minutes").arg(minutes)
        }
        return seconds === 1 ? qsTr("1 second") : qsTr("%1 seconds").arg(seconds)
    }
    function relativeTime(value) {
        var timestamp = Date.parse(value)
        if (isNaN(timestamp)) return value
        var minutes = Math.max(0, Math.floor((Date.now() - timestamp) / 60000))
        if (minutes < 1) return qsTr("Just now")
        if (minutes < 60) return qsTr("%1m ago").arg(minutes)
        var hours = Math.floor(minutes / 60)
        if (hours < 24) return qsTr("%1h ago").arg(hours)

        var scanned = new Date(timestamp)
        var now = new Date()
        var scannedDay = new Date(scanned.getFullYear(), scanned.getMonth(), scanned.getDate())
        var today = new Date(now.getFullYear(), now.getMonth(), now.getDate())
        var daysAgo = Math.floor((today.getTime() - scannedDay.getTime()) / 86400000)
        if (daysAgo === 1) return qsTr("Yesterday")
        return scanned.getDate() + "/" + (scanned.getMonth() + 1)
    }
    function addAvailableGames(games) {
        if (!client) return
        var byLocation = {}
        for (var i = 0; i < games.length; ++i) {
            var game = games[i]
            if (!byLocation[game.location_id]) byLocation[game.location_id] = []
            byLocation[game.location_id].push(String(game.app_id))
        }
        for (var locationId in byLocation)
            client.add_available_games(locationId, JSON.stringify(byLocation[locationId]))
    }
    function availableTitle(game) {
        return game.title || qsTr("Steam %1").arg(game.app_id)
    }
    function sortedAvailableGames(games, search, sort) {
        var filter = search.trim().toLowerCase()
        var shown = games.filter(function(game) {
            return filter.length === 0
                || availableTitle(game).toLowerCase().indexOf(filter) >= 0
                || String(game.app_id).indexOf(filter) >= 0
        })
        var progress = function(game) {
            return game.total_achievements > 0
                ? game.unlocked_achievements / game.total_achievements : 0
        }
        if (sort === 1)
            shown.sort(function(left, right) {
                return availableTitle(left).localeCompare(availableTitle(right))
            })
        else if (sort === 2)
            shown.sort(function(left, right) { return progress(right) - progress(left) })
        // Otherwise keep the daemon's order, most recently played first.
        return shown
    }
    function setAvailableSelected(games, selected) {
        var next = Object.assign({}, selectedAvailable)
        for (var i = 0; i < games.length; ++i) {
            if (selected) next[games[i].app_id] = true
            else delete next[games[i].app_id]
        }
        selectedAvailable = next
    }
    function addSelectedAvailableGames() {
        var games = availableGames.filter(function(game) {
            return selectedAvailable[game.app_id] === true
        })
        addAvailableGames(games)
        setAvailableSelected(games, false)
    }
    function openAvailableGamesDialog() {
        availableSearch = ""
        availableSort = 0
        selectedAvailable = ({})
        confirmingAddAll = false
        availableGamesDialog.open()
    }
    function lastPlayedText(value) {
        var timestamp = Date.parse(value)
        if (isNaN(timestamp)) return qsTr("never played")
        var days = Math.floor((Date.now() - timestamp) / 86400000)
        if (days < 1) return qsTr("played today")
        if (days === 1) return qsTr("played yesterday")
        if (days < 60) return qsTr("played %1 days ago").arg(days)
        if (days < 730) return qsTr("played %1 months ago").arg(Math.floor(days / 30.4))
        return qsTr("played %1 years ago").arg(Math.floor(days / 365.25))
    }
    function formatScanTime(value) {
        var timestamp = Date.parse(value)
        if (isNaN(timestamp)) return value
        return Qt.formatDateTime(new Date(timestamp), "yyyy-MM-dd hh:mm:ss AP")
    }

    component AvailableGameRow: RowLayout {
        id: availableGameRow
        property var game: ({})
        property bool selectable: false
        property bool selected: false
        signal selectionToggled(bool selected)
        spacing: Kirigami.Units.smallSpacing
        Controls.CheckBox {
            visible: availableGameRow.selectable
            checked: availableGameRow.selected
            Accessible.name: qsTr("Select %1").arg(page.availableTitle(availableGameRow.game))
            onToggled: availableGameRow.selectionToggled(checked)
        }
        ColumnLayout {
            Layout.fillWidth: true
            Layout.minimumWidth: 0
            spacing: 0
            Controls.Label {
                Layout.fillWidth: true
                textFormat: Text.PlainText
                elide: Text.ElideRight
                text: page.availableTitle(availableGameRow.game)
            }
            Controls.Label {
                Layout.fillWidth: true
                elide: Text.ElideRight
                text: qsTr("%1 / %2 achievements · %3")
                    .arg(availableGameRow.game.unlocked_achievements)
                    .arg(availableGameRow.game.total_achievements)
                    .arg(page.lastPlayedText(availableGameRow.game.last_played))
                color: Kirigami.Theme.disabledTextColor
                font: Kirigami.Theme.smallFont
            }
        }
        Controls.Button {
            objectName: "addAvailableGameButton"
            text: qsTr("Add")
            icon.name: "list-add"
            onClicked: page.addAvailableGames([availableGameRow.game])
        }
    }

    component CompactDialog: Controls.Dialog {
        id: compactDialog
        property string headingText: ""
        property bool locationHeading: false
        property string locationHeadingText: ""
        property string closeButtonObjectName: ""
        title: headingText
        modal: true
        padding: Kirigami.Units.gridUnit
        spacing: 0
        closePolicy: Controls.Popup.CloseOnEscape
        onRejected: close()
        background: Rectangle {
            radius: 12
            Kirigami.Theme.colorSet: Kirigami.Theme.View
            Kirigami.Theme.inherit: false
            color: Kirigami.Theme.backgroundColor
            border.color: Kirigami.ColorUtils.linearInterpolation(
                              Kirigami.Theme.backgroundColor,
                              Kirigami.Theme.textColor,
                              Kirigami.Theme.frameContrast)
            border.width: 1
        }
        header: Item {
            implicitHeight: compactDialogHeaderRow.implicitHeight + Kirigami.Units.gridUnit
            RowLayout {
                id: compactDialogHeaderRow
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.top: parent.top
                anchors.leftMargin: Kirigami.Units.gridUnit
                anchors.rightMargin: Kirigami.Units.gridUnit
                anchors.topMargin: Kirigami.Units.gridUnit
                spacing: Kirigami.Units.smallSpacing
                Kirigami.Heading {
                    visible: !compactDialog.locationHeading
                    Layout.fillWidth: true
                    Layout.minimumWidth: 0
                    text: compactDialog.headingText
                    level: 2
                    elide: Text.ElideRight
                }
                Rectangle {
                    visible: compactDialog.locationHeading
                    radius: height / 2
                    color: Qt.rgba(0.13, 0.48, 0.95, 0.22)
                    border.color: "#3b82f6"
                    implicitWidth: headerLabelBadgeText.implicitWidth + 14
                    implicitHeight: Math.max(22, headerLabelBadgeText.implicitHeight + 8)
                    Layout.alignment: Qt.AlignVCenter
                    Text {
                        id: headerLabelBadgeText
                        anchors.centerIn: parent
                        text: qsTr("LABEL")
                        color: "#7eb4ff"
                        font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.75
                        font.bold: true
                    }
                }
                Kirigami.Heading {
                    visible: compactDialog.locationHeading
                    Layout.fillWidth: true
                    Layout.minimumWidth: 0
                    text: compactDialog.locationHeadingText
                    level: 2
                    elide: Text.ElideRight
                }
                Controls.ToolButton {
                    objectName: compactDialog.closeButtonObjectName
                    icon.name: "window-close"
                    Accessible.name: qsTr("Close")
                    onClicked: compactDialog.close()
                }
            }
        }
    }

    Connections {
        target: page.client
        function onDiscovery_settings_jsonChanged() { page.reloadSettings() }
    }
    Component.onCompleted: reloadSettings()

    Timer {
        interval: 60000
        running: true
        repeat: true
        onTriggered: page.relativeTimeTick++
    }

    FolderDialog {
        id: folderDialog
        title: qsTr("Choose a Wine prefix, a folder containing prefixes, or Steam's appcache/stats folder")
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

    CompactDialog {
        id: availableGamesDialog
        objectName: "availableGamesDialog"
        closeButtonObjectName: "availableGamesCloseButton"
        parent: page.appWindow ? page.appWindow.contentItem : page
        headingText: qsTr("Steam Games Not in the Library (%1)").arg(page.availableGames.length)
        width: Math.max(1, Math.min(560, parent.width - 32))
        height: Math.max(1, parent.height - 48)
        x: Math.round((parent.width - width) / 2)
        y: Math.round((parent.height - height) / 2)
        focus: true
        onOpened: availableSearchField.forceActiveFocus()
        contentItem: ColumnLayout {
            spacing: Kirigami.Units.smallSpacing
            RowLayout {
                Layout.fillWidth: true
                Kirigami.SearchField {
                    id: availableSearchField
                    objectName: "availableGamesSearchField"
                    Layout.fillWidth: true
                    text: page.availableSearch
                    onTextChanged: page.availableSearch = text
                }
                Controls.ComboBox {
                    objectName: "availableGamesSortBox"
                    Accessible.name: qsTr("Sort games")
                    model: [qsTr("Last played"), qsTr("Name"), qsTr("Progress")]
                    currentIndex: page.availableSort
                    onActivated: function(index) { page.availableSort = index }
                }
            }
            RowLayout {
                Layout.fillWidth: true
                Controls.CheckBox {
                    objectName: "selectAllShownAvailableGamesBox"
                    text: qsTr("Select all shown")
                    enabled: page.shownAvailableGames.length > 0
                    checked: page.shownAvailableGames.length > 0
                        && page.shownAvailableGames.every(function(game) {
                            return page.selectedAvailable[game.app_id] === true
                        })
                    onToggled: page.setAvailableSelected(page.shownAvailableGames, checked)
                }
                Item { Layout.fillWidth: true }
                Controls.Label {
                    text: page.availableSearch.trim().length > 0
                        ? qsTr("%1 of %2 shown").arg(page.shownAvailableGames.length)
                              .arg(page.availableGames.length)
                        : ""
                    color: Kirigami.Theme.disabledTextColor
                }
            }
            Kirigami.Separator { Layout.fillWidth: true }
            ListView {
                id: availableGamesList
                objectName: "availableGamesList"
                Layout.fillWidth: true
                Layout.fillHeight: true
                clip: true
                spacing: Kirigami.Units.smallSpacing
                model: page.shownAvailableGames
                Controls.ScrollBar.vertical: Controls.ScrollBar { id: availableScrollBar }
                delegate: AvailableGameRow {
                    required property var modelData
                    width: availableGamesList.width
                        - (availableScrollBar.visible ? availableScrollBar.width : 0)
                    game: modelData
                    selectable: true
                    selected: page.selectedAvailable[modelData.app_id] === true
                    onSelectionToggled: function(selected) {
                        page.setAvailableSelected([modelData], selected)
                    }
                }
                Kirigami.PlaceholderMessage {
                    anchors.centerIn: parent
                    width: parent.width - Kirigami.Units.gridUnit * 2
                    visible: availableGamesList.count === 0
                    text: page.availableGames.length === 0
                        ? qsTr("Every game is in the Library")
                        : qsTr("No game matches “%1”").arg(page.availableSearch.trim())
                }
            }
            Kirigami.Separator { Layout.fillWidth: true }
            RowLayout {
                Layout.fillWidth: true
                visible: !page.confirmingAddAll
                Controls.Button {
                    objectName: "addAllAvailableGamesDialogButton"
                    text: qsTr("Add all…")
                    enabled: page.availableGames.length > 0
                    onClicked: page.confirmingAddAll = true
                }
                Item { Layout.fillWidth: true }
                Controls.Button {
                    objectName: "addSelectedAvailableGamesButton"
                    text: qsTr("Add selected (%1)").arg(page.selectedAvailableCount)
                    icon.name: "list-add"
                    highlighted: true
                    enabled: page.selectedAvailableCount > 0
                    onClicked: page.addSelectedAvailableGames()
                }
            }
            RowLayout {
                Layout.fillWidth: true
                visible: page.confirmingAddAll
                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    text: qsTr("Add all %1 games to the Library? Each gets its title, artwork, and achievements fetched.")
                        .arg(page.availableGames.length)
                }
                Controls.Button {
                    text: qsTr("Cancel")
                    onClicked: page.confirmingAddAll = false
                }
                Controls.Button {
                    objectName: "confirmAddAllAvailableGamesButton"
                    text: qsTr("Add all")
                    highlighted: true
                    onClicked: {
                        page.confirmingAddAll = false
                        page.addAvailableGames(page.availableGames)
                    }
                }
            }
        }
    }

    CompactDialog {
        id: labelEditorDialog
        objectName: "locationLabelDialog"
        closeButtonObjectName: "locationLabelCloseButton"
        parent: page.appWindow ? page.appWindow.contentItem : page
        headingText: qsTr("Edit label")
        width: Math.max(1, Math.min(247, parent.width - 32))
        height: Math.min(parent.height * 0.8,
                         Math.max(140, labelEditorContent.implicitHeight
                                  + 2 * padding + header.implicitHeight + 2 * spacing))
        x: Math.round((parent.width - width) / 2)
        y: Math.round((parent.height - height) / 2)
        focus: true
        onOpened: labelEditorField.forceActiveFocus()
        onClosed: {
            page.labelEditLocationId = ""
            page.labelEditDraft = ""
        }
        contentItem: ColumnLayout {
            id: labelEditorContent
            spacing: Kirigami.Units.gridUnit
            Kirigami.InlineMessage {
                objectName: "locationLabelError"
                Layout.fillWidth: true
                visible: page.client && page.client.error_message.length > 0
                text: page.client ? page.client.error_message : ""
                type: Kirigami.MessageType.Error
            }
            Controls.TextField {
                id: labelEditorField
                objectName: "locationLabelField"
                Layout.fillWidth: true
                text: page.labelEditDraft
                placeholderText: qsTr("Optional label")
                onTextEdited: page.labelEditDraft = text
                onAccepted: page.confirmLabelEdit()
            }
            RowLayout {
                Layout.fillWidth: true
                Item { Layout.fillWidth: true }
                Controls.Button {
                    objectName: "locationLabelConfirmButton"
                    text: qsTr("Confirm")
                    onClicked: page.confirmLabelEdit()
                }
            }
        }
    }

    CompactDialog {
        id: intervalEditorDialog
        objectName: "scanIntervalDialog"
        closeButtonObjectName: "scanIntervalCloseButton"
        parent: page.appWindow ? page.appWindow.contentItem : page
        headingText: page.intervalTarget === "process" ? qsTr("Process scan interval")
            : page.intervalTarget === "minimum" ? qsTr("Minimum session")
            : qsTr("Folder scan interval")
        width: Math.max(1, Math.min(247, parent.width - 32))
        height: Math.min(parent.height * 0.8,
                         Math.max(150, intervalEditorContent.implicitHeight
                                  + 2 * padding + header.implicitHeight + 2 * spacing))
        x: Math.round((parent.width - width) / 2)
        y: Math.round((parent.height - height) / 2)
        focus: true
        onOpened: intervalEditBox.forceActiveFocus()
        contentItem: ColumnLayout {
            id: intervalEditorContent
            spacing: Kirigami.Units.gridUnit
            Kirigami.InlineMessage {
                objectName: "scanIntervalError"
                Layout.fillWidth: true
                visible: page.client && page.client.error_message.length > 0
                text: page.client ? page.client.error_message : ""
                type: Kirigami.MessageType.Error
            }
            Controls.Label {
                Layout.fillWidth: true
                visible: page.intervalTarget === "minimum"
                wrapMode: Text.WordWrap
                text: qsTr("Shorter sessions are not recorded, such as a game opened by mistake or one that crashed at launch. 0 keeps every session.")
                color: Kirigami.Theme.disabledTextColor
            }
            RowLayout {
                Layout.fillWidth: true
                Controls.SpinBox {
                    id: intervalEditBox
                    objectName: "scanIntervalBox"
                    from: page.intervalTarget === "process" ? 3
                        : page.intervalTarget === "minimum" ? 0 : 15
                    to: page.intervalTarget === "process" ? 300
                        : page.intervalTarget === "minimum" ? 3600 / page.intervalUnit : 86400
                    value: Math.floor(page.intervalDraft / page.intervalUnit)
                    editable: true
                    onValueModified: page.intervalDraft = value * page.intervalUnit
                }
                Controls.Label {
                    visible: page.intervalTarget !== "minimum"
                    text: qsTr("seconds")
                }
                Controls.ComboBox {
                    objectName: "minSessionUnitBox"
                    visible: page.intervalTarget === "minimum"
                    model: [qsTr("seconds"), qsTr("minutes")]
                    currentIndex: page.intervalUnit === 60 ? 1 : 0
                    onActivated: function(index) {
                        page.intervalUnit = index === 1 ? 60 : 1
                        page.intervalDraft = Math.min(3600,
                            intervalEditBox.value * page.intervalUnit)
                    }
                }
            }
            RowLayout {
                Layout.fillWidth: true
                Item { Layout.fillWidth: true }
                Controls.Button {
                    objectName: "scanIntervalConfirmButton"
                    text: qsTr("Confirm")
                    onClicked: page.confirmIntervalEdit()
                }
            }
        }
    }

    CompactDialog {
        id: locationDialog
        objectName: "locationDetailsDialog"
        closeButtonObjectName: "locationDetailsCloseButton"
        parent: page.appWindow ? page.appWindow.contentItem : page
        title: page.selectedLocation
            ? page.selectedLocation.label || qsTr("Unlabeled location") : qsTr("Unlabeled location")
        headingText: page.selectedLocation
            ? page.selectedLocation.label || qsTr("Unlabeled location") : qsTr("Unlabeled location")
        locationHeading: true
        locationHeadingText: page.selectedLocation
            ? page.selectedLocation.label || qsTr("Unlabeled location") : qsTr("Unlabeled location")
        width: Math.max(1, Math.min(430, parent.width - 32))
        height: Math.min(parent.height * 0.8,
                         Math.max(190, detailsColumn.implicitHeight
                                  + 2 * padding + header.implicitHeight
                                  + detailsFooter.implicitHeight + 2 * spacing))
        x: Math.round((parent.width - width) / 2)
        y: Math.round((parent.height - height) / 2)
        focus: true
        onClosed: {
            page.selectedLocationId = ""
            page.selectedLocation = null
        }
        footer: Item {
            id: detailsFooter
            implicitHeight: detailsFooterRow.implicitHeight + Kirigami.Units.gridUnit
            RowLayout {
                id: detailsFooterRow
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.bottom: parent.bottom
                anchors.leftMargin: Kirigami.Units.gridUnit
                anchors.rightMargin: Kirigami.Units.gridUnit
                anchors.bottomMargin: Kirigami.Units.gridUnit
                Item { Layout.fillWidth: true }
                Controls.Button {
                    objectName: "locationDetailsRemoveButton"
                    text: qsTr("Remove")
                    icon.name: "edit-delete"
                    onClicked: {
                        var id = page.selectedLocation.id
                        page.client.remove_discovery_location(id)
                        locationDialog.close()
                    }
                }
            }
        }
        contentItem: Controls.ScrollView {
            id: detailsScroll
            clip: true
            ColumnLayout {
                id: detailsColumn
                width: detailsScroll.availableWidth
                spacing: Kirigami.Units.mediumSpacing

                RowLayout {
                    Layout.fillWidth: true
                    Rectangle {
                        radius: height / 2
                        color: Qt.rgba(0.10, 0.56, 0.28, 0.22)
                        border.color: "#35a66a"
                        implicitWidth: detailsDirBadgeText.implicitWidth + 14
                        implicitHeight: Math.max(22, detailsDirBadgeText.implicitHeight + 8)
                        Layout.alignment: Qt.AlignVCenter
                        Text {
                            id: detailsDirBadgeText
                            anchors.centerIn: parent
                            text: qsTr("DIR")
                            color: "#76d69b"
                            font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.75
                            font.bold: true
                        }
                    }
                    Controls.Label {
                        Layout.fillWidth: true
                        Layout.minimumWidth: 0
                        text: page.selectedLocation ? page.selectedLocation.path : ""
                        color: Kirigami.Theme.disabledTextColor
                        wrapMode: Text.WrapAnywhere
                    }
                }
                Controls.Label {
                    id: lastScanLabel
                    objectName: "lastScanLabel"
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    color: "#7eb4ff"
                    text: {
                        var scan = page.selectedLocation
                            ? page.scanFor(page.selectedLocation.id) : ({})
                        if (!scan.completed_at) return qsTr("Not scanned yet")
                        return qsTr("Last scan: %1").arg(page.formatScanTime(scan.completed_at))
                    }
                }
                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    visible: {
                        var scan = page.selectedLocation
                            ? page.scanFor(page.selectedLocation.id) : ({})
                        return !!scan.completed_at
                    }
                    text: {
                        var scan = page.selectedLocation
                            ? page.scanFor(page.selectedLocation.id) : ({})
                        return qsTr("%1 result(s) · %2 directories · %3 ms%4")
                            .arg(scan.results_found || 0)
                            .arg(scan.directories_examined || 0)
                            .arg(scan.duration_ms || 0)
                            .arg(scan.truncated ? qsTr(" · truncated") : "")
                    }
                    color: page.selectedLocation && page.scanFor(page.selectedLocation.id).truncated
                        ? Kirigami.Theme.neutralTextColor : Kirigami.Theme.disabledTextColor
                }
                Controls.Label {
                    Layout.fillWidth: true
                    visible: {
                        var scan = page.selectedLocation
                            ? page.scanFor(page.selectedLocation.id) : ({})
                        return !!scan.error
                    }
                    text: {
                        var scan = page.selectedLocation
                            ? page.scanFor(page.selectedLocation.id) : ({})
                        return scan.error || ""
                    }
                    color: Kirigami.Theme.negativeTextColor
                    wrapMode: Text.WordWrap
                }
                Controls.Label {
                    text: qsTr("Ignored games")
                    font.bold: true
                }
                Rectangle {
                    id: ignoredGamesBox
                    objectName: "ignoredGamesBox"
                    Layout.fillWidth: true
                    Layout.preferredHeight: 124
                    Layout.minimumHeight: 124
                    Layout.maximumHeight: 124
                    radius: 10
                    Kirigami.Theme.colorSet: Kirigami.Theme.View
                    Kirigami.Theme.inherit: false
                    color: Kirigami.Theme.backgroundColor
                    border.color: Kirigami.ColorUtils.linearInterpolation(
                                      Kirigami.Theme.backgroundColor,
                                      Kirigami.Theme.textColor,
                                      Kirigami.Theme.frameContrast)
                    border.width: 1
                    Controls.ScrollView {
                        id: ignoredGamesScroll
                        objectName: "ignoredGamesScroll"
                        anchors.fill: parent
                        anchors.margins: 6
                        clip: true
                        ColumnLayout {
                            width: ignoredGamesScroll.availableWidth
                            spacing: Kirigami.Units.smallSpacing
                            Controls.Label {
                                Layout.fillWidth: true
                                visible: !page.selectedLocation
                                    || (page.selectedLocation.ignored_app_ids || []).length === 0
                                text: qsTr("No ignored games.")
                                color: Kirigami.Theme.disabledTextColor
                            }
                            Repeater {
                                model: page.selectedLocation
                                    ? page.selectedLocation.ignored_app_ids || [] : []
                                delegate: RowLayout {
                                    required property var modelData
                                    Layout.fillWidth: true
                                    Controls.Label {
                                        textFormat: Text.PlainText
                                        Layout.fillWidth: true
                                        Layout.minimumWidth: 0
                                        wrapMode: Text.Wrap
                                        text: {
                                            var titles = page.selectedLocation
                                                ? page.selectedLocation.ignored_game_titles : null
                                            var name = titles ? titles[String(modelData)] : ""
                                            if (!name) name = qsTr("Unknown game")
                                            return qsTr("%1 · AppID %2").arg(name).arg(modelData)
                                        }
                                    }
                                    Controls.Button {
                                        objectName: "restoreIgnoredGameButton"
                                        text: qsTr("Restore")
                                        icon.name: "edit-undo"
                                        onClicked: page.client.restore_ignored_game(
                                            page.selectedLocation.id, modelData)
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    ColumnLayout {
        id: content
        width: page.availableWidth
        spacing: Kirigami.Units.gridUnit

        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: page.client && page.client.error_message.length > 0
            text: page.client ? page.client.error_message : ""
            type: Kirigami.MessageType.Error
        }

        PageHeader {
            eyebrow: qsTr("Find games")
            title: qsTr("Discovery")
            description: qsTr("Krotrek looks in these folders for games and their achievement files. New locations are manual by default; turn on Auto for the ones to check every interval.")
            Controls.Button {
                objectName: "scanNowButton"
                text: qsTr("Scan Now")
                icon.name: "view-refresh"
                highlighted: true
                enabled: (page.settings.locations || []).length > 0
                onClicked: page.client.scan_all_discovery_locations()
            }
        }

        SectionCard {
            objectName: "locationsSection"
            heading: qsTr("Locations")
            symbol: "folder-open"
            actions: [
                Controls.Label {
                    text: qsTr("Auto scan every")
                    font.pointSize: Kirigami.Theme.defaultFont.pointSize
                    color: Kirigami.Theme.disabledTextColor
                },
                Controls.Label {
                    objectName: "currentScanIntervalLabel"
                    text: qsTr("%1 seconds").arg(page.settings.auto_scan_interval_seconds || 60)
                    font.pointSize: Kirigami.Theme.defaultFont.pointSize
                    font.weight: Font.DemiBold
                },
                Controls.ToolButton {
                    objectName: "editScanIntervalButton"
                    icon.name: "document-edit"
                    text: qsTr("Edit Interval")
                    display: Controls.AbstractButton.IconOnly
                    Controls.ToolTip.visible: hovered
                    Controls.ToolTip.text: text
                    onClicked: page.openIntervalEditor("folder")
                }
            ]

            Repeater {
                model: page.settings.steam_installs || []
                delegate: Kirigami.InlineMessage {
                    required property var modelData
                    objectName: "steamInstallSuggestion"
                    Layout.fillWidth: true
                    visible: true
                    type: Kirigami.MessageType.Information
                    text: qsTr("%1 is installed but not a location yet. Add its achievement stats folder, %2?")
                        .arg(modelData.label).arg(modelData.stats_path)
                    actions: [
                        Kirigami.Action {
                            text: qsTr("Add")
                            icon.name: "list-add"
                            onTriggered: page.addSteamInstall(modelData)
                        }
                    ]
                }
            }

            GridLayout {
                id: locationGrid
                Layout.fillWidth: true
                // Otherwise the grid is limited to the Add button's maximum width,
                // which depends on the grid's: with no locations both become 0.
                Layout.maximumWidth: Number.POSITIVE_INFINITY
                columns: width >= 520 ? 2 : 1
                columnSpacing: Kirigami.Units.largeSpacing
                rowSpacing: Kirigami.Units.largeSpacing

                Repeater {
                    model: page.settings.locations || []
                    delegate: Controls.Button {
                        id: locationCard
                        required property var modelData
                        property var scan: page.scanFor(modelData.id)
                        readonly property bool auto: modelData.mode === "auto"
                        Layout.fillWidth: true
                        Layout.minimumWidth: 0
                        Layout.preferredWidth: 1
                        Layout.preferredHeight: 140
                        Layout.minimumHeight: 140
                        padding: 14
                        hoverEnabled: true
                        focusPolicy: Qt.StrongFocus
                        Accessible.name: qsTr("%1, %2")
                            .arg(modelData.label || qsTr("Unlabeled location"))
                            .arg(modelData.path)
                        onClicked: page.openLocationDetails(modelData)

                        background: Rectangle {
                            radius: 12
                            color: locationCard.hovered
                                ? Qt.alpha(Kirigami.Theme.highlightColor, 0.1)
                                : Kirigami.Theme.backgroundColor
                            border.color: locationCard.hovered || locationCard.visualFocus
                                ? Kirigami.Theme.highlightColor
                                : Qt.alpha(Kirigami.Theme.textColor, 0.1)
                            border.width: locationCard.hovered || locationCard.visualFocus ? 2 : 1
                        }
                        contentItem: ColumnLayout {
                            spacing: 4
                            RowLayout {
                                Layout.fillWidth: true
                                spacing: 8
                                Kirigami.Icon {
                                    source: "folder"
                                    Layout.preferredWidth: 20
                                    Layout.preferredHeight: 20
                                    color: Kirigami.Theme.highlightColor
                                }
                                Controls.Label {
                                    Layout.fillWidth: true
                                    Layout.minimumWidth: 0
                                    text: locationCard.modelData.label || qsTr("Unlabeled location")
                                    textFormat: Text.PlainText
                                    font.pointSize: Kirigami.Theme.defaultFont.pointSize * 1.15
                                    font.weight: Font.DemiBold
                                    elide: Text.ElideRight
                                }
                                Controls.ToolButton {
                                    objectName: "editLocationLabelButton"
                                    icon.name: "document-edit"
                                    Accessible.name: qsTr("Edit label")
                                    Controls.ToolTip.visible: hovered
                                    Controls.ToolTip.text: qsTr("Edit label")
                                    onClicked: page.openLabelEditor(locationCard.modelData)
                                }
                            }
                            RowLayout {
                                Layout.fillWidth: true
                                spacing: 4
                                Controls.Label {
                                    textFormat: Text.PlainText
                                    Layout.fillWidth: true
                                    Layout.minimumWidth: 0
                                    Layout.leftMargin: 28
                                    text: locationCard.modelData.path
                                    elide: Text.ElideMiddle
                                    font.family: "monospace"
                                    font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
                                    color: Kirigami.Theme.disabledTextColor
                                }
                                Controls.ToolButton {
                                    objectName: "changeLocationPathButton"
                                    icon.name: "folder-open"
                                    Accessible.name: qsTr("Change path")
                                    Controls.ToolTip.visible: hovered
                                    Controls.ToolTip.text: qsTr("Change path")
                                    onClicked: {
                                        page.editingLocation = page.findLocation(
                                            locationCard.modelData.id) || locationCard.modelData
                                        folderDialog.open()
                                    }
                                }
                            }
                            Item { Layout.fillHeight: true }
                            RowLayout {
                                Layout.fillWidth: true
                                Controls.Label {
                                    Layout.fillWidth: true
                                    Layout.minimumWidth: 0
                                    elide: Text.ElideRight
                                    font.pointSize: Kirigami.Theme.defaultFont.pointSize
                                    color: Kirigami.Theme.disabledTextColor
                                    text: {
                                        var tick = page.relativeTimeTick
                                        return locationCard.scan.completed_at
                                            ? qsTr("Last scan: %1").arg(
                                                page.relativeTime(locationCard.scan.completed_at))
                                            : qsTr("Not scanned yet")
                                    }
                                }
                                Controls.Label {
                                    text: qsTr("Auto")
                                    font.pointSize: Kirigami.Theme.defaultFont.pointSize
                                    color: locationCard.auto ? Kirigami.Theme.textColor : Kirigami.Theme.disabledTextColor
                                }
                                Controls.Switch {
                                    id: automaticSwitch
                                    objectName: "automaticScanSwitch"
                                    text: ""
                                    Accessible.name: qsTr("Scan automatically")
                                    checked: locationCard.modelData.mode === "auto"
                                    hoverEnabled: true
                                    focusPolicy: Qt.StrongFocus
                                    Controls.ToolTip {
                                        id: autoScanTooltip
                                        objectName: "automaticScanTooltip"
                                        parent: automaticSwitch
                                        visible: automaticSwitch.hovered
                                        text: qsTr("Auto Scan")
                                        contentItem: Controls.Label {
                                            id: autoSwitchTooltipLabel
                                            text: autoScanTooltip.text
                                            wrapMode: Text.NoWrap
                                        }
                                        contentWidth: Math.ceil(autoSwitchTooltipLabel.implicitWidth)
                                        width: contentWidth + leftPadding + rightPadding
                                    }
                                    onClicked: {
                                        var copy = JSON.parse(JSON.stringify(locationCard.modelData))
                                        copy.mode = checked ? "auto" : "manual"
                                        page.client.upsert_discovery_location(JSON.stringify(copy))
                                    }
                                }
                            }
                        }
                    }
                }

                Controls.Button {
                    id: addLocationButton
                    objectName: "addLocationButton"
                    Layout.fillWidth: true
                    Layout.minimumWidth: 0
                    Layout.preferredWidth: 1
                    Layout.maximumWidth: locationGrid.columns > 1
                        ? (locationGrid.width - locationGrid.columnSpacing) / 2 : locationGrid.width
                    Layout.preferredHeight: 140
                    Layout.minimumHeight: 140
                    text: qsTr("Add location")
                    Accessible.name: qsTr("Add location")
                    hoverEnabled: true
                    focusPolicy: Qt.StrongFocus
                    background: Rectangle {
                        radius: 12
                        color: addLocationButton.hovered
                            ? Qt.alpha(Kirigami.Theme.highlightColor, 0.1) : "transparent"
                        border.color: addLocationButton.hovered || addLocationButton.visualFocus
                            ? Kirigami.Theme.highlightColor : Qt.alpha(Kirigami.Theme.textColor, 0.18)
                        border.width: addLocationButton.hovered || addLocationButton.visualFocus ? 2 : 1
                    }
                    contentItem: ColumnLayout {
                        spacing: 6
                        Item { Layout.fillHeight: true }
                        Kirigami.Icon {
                            Layout.alignment: Qt.AlignHCenter
                            source: "list-add"
                            Layout.preferredWidth: 26
                            Layout.preferredHeight: 26
                            color: addLocationButton.hovered
                                ? Kirigami.Theme.highlightColor : Kirigami.Theme.disabledTextColor
                        }
                        Controls.Label {
                            Layout.alignment: Qt.AlignHCenter
                            text: addLocationButton.text
                            color: addLocationButton.hovered
                                ? Kirigami.Theme.highlightColor : Kirigami.Theme.disabledTextColor
                        }
                        Item { Layout.fillHeight: true }
                    }
                    onClicked: { page.editingLocation = null; folderDialog.open() }
                }
            }
        }

        SectionCard {
            objectName: "availableGamesSection"
            visible: page.availableGames.length > 0
            heading: qsTr("Steam Games Not in the Library (%1)").arg(page.availableGames.length)
            symbol: "input-gaming"
            description: qsTr("Found in Steam's stats folder but not imported. A game joins the Library on its own when it unlocks a new achievement or starts from Steam; add any other here.")
            actions: [
                Controls.Button {
                    objectName: "showAllAvailableGamesButton"
                    visible: page.availableGames.length > page.availablePreviewCount
                    text: qsTr("Show all %1…").arg(page.availableGames.length)
                    icon.name: "view-list-details"
                    onClicked: page.openAvailableGamesDialog()
                },
                Controls.Button {
                    objectName: "addAllAvailableGamesButton"
                    visible: page.availableGames.length <= page.availablePreviewCount
                    text: qsTr("Add all")
                    icon.name: "list-add"
                    onClicked: page.addAvailableGames(page.availableGames)
                }
            ]
            Repeater {
                model: page.availableGames.slice(0, page.availablePreviewCount)
                delegate: AvailableGameRow {
                    required property var modelData
                    Layout.fillWidth: true
                    game: modelData
                }
            }
        }

        SectionCard {
            objectName: "processScanningSection"
            heading: qsTr("Process Scanning")
            symbol: "utilities-system-monitor"
            description: qsTr("Tracks playtime by checking running processes. Turning it off stops playtime tracking for every game until you turn it back on; to stop everything for a while, pause the daemon on the Status page instead.")
            actions: [
                Controls.Switch {
                    id: processScanSwitch
                    objectName: "processScanSwitch"
                    Accessible.name: qsTr("Process scanning")
                    checked: page.processScanEnabled
                    onClicked: {
                        page.saveProcessScanning(checked, page.steamLaunchDetection,
                                                 page.processScanInterval)
                        checked = Qt.binding(function() { return page.processScanEnabled })
                    }
                }
            ]
            RowLayout {
                Layout.fillWidth: true
                enabled: page.processScanEnabled
                spacing: Kirigami.Units.gridUnit * 1.5
                StatBlock {
                    small: true
                    label: qsTr("Status")
                    value: page.processScanEnabled ? qsTr("On") : qsTr("Off")
                    valueColor: page.processScanEnabled
                        ? Kirigami.Theme.positiveTextColor : Kirigami.Theme.neutralTextColor
                }
                ColumnLayout {
                    spacing: 0
                    Controls.Label {
                        text: qsTr("Interval")
                        font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.85
                        font.weight: Font.DemiBold
                        font.letterSpacing: 1.3
                        font.capitalization: Font.AllUppercase
                        color: Kirigami.Theme.disabledTextColor
                    }
                    RowLayout {
                        spacing: 2
                        Controls.Label {
                            objectName: "currentProcessScanIntervalLabel"
                            text: qsTr("%1 seconds").arg(page.processScanInterval)
                            font.pointSize: Kirigami.Theme.defaultFont.pointSize * 1.3
                            font.weight: Font.DemiBold
                        }
                        Controls.ToolButton {
                            objectName: "editProcessScanIntervalButton"
                            icon.name: "document-edit"
                            text: qsTr("Edit Interval")
                            display: Controls.AbstractButton.IconOnly
                            Controls.ToolTip.visible: hovered
                            Controls.ToolTip.text: text
                            onClicked: page.openIntervalEditor("process")
                        }
                    }
                }
                ColumnLayout {
                    spacing: 0
                    Controls.Label {
                        text: qsTr("Minimum session")
                        font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.85
                        font.weight: Font.DemiBold
                        font.letterSpacing: 1.3
                        font.capitalization: Font.AllUppercase
                        color: Kirigami.Theme.disabledTextColor
                    }
                    RowLayout {
                        spacing: 2
                        Controls.Label {
                            objectName: "currentMinSessionLabel"
                            text: page.durationText(page.minSessionSeconds)
                            font.pointSize: Kirigami.Theme.defaultFont.pointSize * 1.3
                            font.weight: Font.DemiBold
                        }
                        Controls.ToolButton {
                            objectName: "editMinSessionButton"
                            icon.name: "document-edit"
                            text: qsTr("Edit Minimum Session Length")
                            display: Controls.AbstractButton.IconOnly
                            Controls.ToolTip.visible: hovered
                            Controls.ToolTip.text: qsTr("Sessions shorter than this are not recorded")
                            onClicked: page.openIntervalEditor("minimum")
                        }
                    }
                }
                Item { Layout.fillWidth: true }
            }
            Rectangle {
                Layout.fillWidth: true
                Layout.preferredHeight: 1
                color: Qt.alpha(Kirigami.Theme.textColor, 0.08)
            }
            RowLayout {
                Layout.fillWidth: true
                enabled: page.processScanEnabled
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 2
                    Controls.Label { text: qsTr("Steam game detection"); font.weight: Font.DemiBold }
                    Controls.Label {
                        Layout.fillWidth: true
                        wrapMode: Text.WordWrap
                        text: qsTr("Tracks games started by Steam by their AppID, without binding an executable, and adds them to the Library when they are not there yet.")
                        font.pointSize: Kirigami.Theme.defaultFont.pointSize
                        color: Kirigami.Theme.disabledTextColor
                    }
                }
                Controls.Switch {
                    id: steamDetectionSwitch
                    objectName: "steamLaunchDetectionSwitch"
                    Accessible.name: qsTr("Steam game detection")
                    checked: page.steamLaunchDetection
                    onClicked: {
                        page.saveProcessScanning(page.processScanEnabled, checked,
                                                 page.processScanInterval)
                        checked = Qt.binding(function() { return page.steamLaunchDetection })
                    }
                }
            }
            ColumnLayout {
                Layout.fillWidth: true
                visible: Object.keys(page.ignoredLaunchedGames).length > 0
                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    text: qsTr("Removed and ignored games that Steam game detection will not add back:")
                    color: Kirigami.Theme.disabledTextColor
                }
                Repeater {
                    model: Object.keys(page.ignoredLaunchedGames)
                    delegate: RowLayout {
                        id: ignoredLaunchedGame
                        required property string modelData
                        Layout.fillWidth: true
                        Controls.Label {
                            textFormat: Text.PlainText
                            Layout.fillWidth: true
                            Layout.minimumWidth: 0
                            wrapMode: Text.Wrap
                            text: qsTr("%1 · AppID %2")
                                .arg(page.ignoredLaunchedGames[ignoredLaunchedGame.modelData]
                                     || qsTr("Unknown game"))
                                .arg(ignoredLaunchedGame.modelData)
                        }
                        Controls.Button {
                            objectName: "restoreIgnoredLaunchedGameButton"
                            text: qsTr("Restore")
                            icon.name: "edit-undo"
                            onClicked: page.client.restore_ignored_launched_game(
                                ignoredLaunchedGame.modelData)
                        }
                    }
                }
            }
        }
    }
}
