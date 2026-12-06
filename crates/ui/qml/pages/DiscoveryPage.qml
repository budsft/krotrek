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
    // "folder" for discovery locations, "process" for playtime scanning.
    property string intervalTarget: "folder"
    property int relativeTimeTick: 0
    title: qsTr("Discovery")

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
        intervalDraft = target === "process"
            ? processScanInterval : settings.auto_scan_interval_seconds || 60
        intervalEditorDialog.open()
    }
    function confirmIntervalEdit() {
        if (!client) return false
        var saved = intervalTarget === "process"
            ? saveProcessScanning(processScanEnabled, steamLaunchDetection, intervalDraft)
            : client.save_scan_interval(intervalDraft) === true
        if (!saved) return false
        intervalEditorDialog.close()
        return true
    }
    function saveProcessScanning(enabled, steamDetection, seconds) {
        return !!client && client.save_process_scanning(enabled, steamDetection, seconds) === true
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
                    implicitHeight: 22
                    Layout.alignment: Qt.AlignVCenter
                    Text {
                        id: headerLabelBadgeText
                        anchors.centerIn: parent
                        text: qsTr("LABEL")
                        color: "#7eb4ff"
                        font.pixelSize: 10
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
        headingText: page.intervalTarget === "process"
            ? qsTr("Process scan interval") : qsTr("Folder scan interval")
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
            RowLayout {
                Layout.fillWidth: true
                Controls.SpinBox {
                    id: intervalEditBox
                    objectName: "scanIntervalBox"
                    from: page.intervalTarget === "process" ? 3 : 15
                    to: page.intervalTarget === "process" ? 300 : 86400
                    value: page.intervalDraft
                    editable: true
                    onValueModified: page.intervalDraft = value
                }
                Controls.Label { text: qsTr("seconds") }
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
                        implicitHeight: 22
                        Layout.alignment: Qt.AlignVCenter
                        Text {
                            id: detailsDirBadgeText
                            anchors.centerIn: parent
                            text: qsTr("DIR")
                            color: "#76d69b"
                            font.pixelSize: 10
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
                objectName: "scanNowButton"
                text: qsTr("Scan Now")
                icon.name: "view-refresh"
                enabled: (page.settings.locations || []).length > 0
                onClicked: page.client.scan_all_discovery_locations()
            }
        }
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            text: qsTr("New locations are manual by default. Turn on automatic scanning for locations you want checked on the shared interval.")
            color: Kirigami.Theme.disabledTextColor
        }
        RowLayout {
            Layout.fillWidth: true
            Controls.Label { text: qsTr("Folder Scan Interval: ") }
            Controls.Label {
                objectName: "currentScanIntervalLabel"
                text: qsTr("%1 seconds").arg(page.settings.auto_scan_interval_seconds || 60)
            }
            Controls.Button {
                objectName: "editScanIntervalButton"
                text: qsTr("Edit Interval")
                onClicked: page.openIntervalEditor("folder")
            }
            Item { Layout.fillWidth: true }
        }

        GridLayout {
            Layout.fillWidth: true
            columns: 2
            columnSpacing: Kirigami.Units.largeSpacing
            rowSpacing: Kirigami.Units.largeSpacing

            Repeater {
                model: page.settings.locations || []
                delegate: Controls.Button {
                    id: locationCard
                    required property var modelData
                    property var scan: page.scanFor(modelData.id)
                    Layout.fillWidth: true
                    Layout.minimumWidth: 0
                    Layout.preferredWidth: 1
                    Layout.preferredHeight: 148
                    Layout.minimumHeight: 148
                    padding: 12
                    hoverEnabled: true
                    focusPolicy: Qt.StrongFocus
                    Accessible.name: qsTr("%1, %2")
                        .arg(modelData.label || qsTr("Unlabeled location"))
                        .arg(modelData.path)
                    onClicked: page.openLocationDetails(modelData)

                    background: Rectangle {
                        radius: 14
                        color: locationCard.hovered
                            ? Qt.rgba(Kirigami.Theme.highlightColor.r,
                                      Kirigami.Theme.highlightColor.g,
                                      Kirigami.Theme.highlightColor.b, 0.14)
                            : Kirigami.Theme.backgroundColor
                        border.color: locationCard.hovered || locationCard.visualFocus
                            ? Kirigami.Theme.highlightColor
                            : Qt.rgba(Kirigami.Theme.textColor.r,
                                      Kirigami.Theme.textColor.g,
                                      Kirigami.Theme.textColor.b, 0.25)
                        border.width: locationCard.hovered || locationCard.visualFocus ? 3 : 2
                    }
                    contentItem: ColumnLayout {
                        spacing: 7
                        RowLayout {
                            Layout.fillWidth: true
                            Rectangle {
                                radius: height / 2
                                color: Qt.rgba(0.13, 0.48, 0.95, 0.22)
                                border.color: "#3b82f6"
                                implicitWidth: labelBadgeText.implicitWidth + 14
                                implicitHeight: 22
                                Layout.alignment: Qt.AlignVCenter
                                Text {
                                    id: labelBadgeText
                                    anchors.centerIn: parent
                                    text: qsTr("LABEL")
                                    color: "#7eb4ff"
                                    font.pixelSize: 10
                                    font.bold: true
                                }
                            }
                            Controls.Label {
                                Layout.fillWidth: true
                                Layout.minimumWidth: 0
                                text: locationCard.modelData.label || qsTr("Unlabeled location")
                                font.bold: true
                                elide: Text.ElideRight
                                horizontalAlignment: Text.AlignLeft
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
                            Rectangle {
                                radius: height / 2
                                color: Qt.rgba(0.10, 0.56, 0.28, 0.22)
                                border.color: "#35a66a"
                                implicitWidth: dirBadgeText.implicitWidth + 14
                                implicitHeight: 22
                                Layout.alignment: Qt.AlignVCenter
                                Text {
                                    id: dirBadgeText
                                    anchors.centerIn: parent
                                    text: qsTr("DIR")
                                    color: "#76d69b"
                                    font.pixelSize: 10
                                    font.bold: true
                                }
                            }
                            Controls.Label {
                                textFormat: Text.PlainText
                                Layout.fillWidth: true
                                Layout.minimumWidth: 0
                                text: locationCard.modelData.path
                                elide: Text.ElideMiddle
                                color: Kirigami.Theme.disabledTextColor
                            }
                            Controls.ToolButton {
                                objectName: "changeLocationPathButton"
                                icon.name: "folder"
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
                                color: Kirigami.Theme.disabledTextColor
                                text: {
                                    var tick = page.relativeTimeTick
                                    return locationCard.scan.completed_at
                                        ? qsTr("Last scan: %1").arg(
                                            page.relativeTime(locationCard.scan.completed_at))
                                        : qsTr("Not scanned yet")
                                }
                            }
                            Controls.Label { text: qsTr("Auto") }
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
                Layout.maximumWidth: (page.availableWidth - Kirigami.Units.largeSpacing) / 2
                text: "+"
                font.pixelSize: 38
                Layout.fillWidth: true
                Layout.minimumWidth: 0
                Layout.preferredWidth: 1
                Layout.preferredHeight: 148
                Layout.minimumHeight: 148
                Accessible.name: qsTr("Add location")
                hoverEnabled: true
                focusPolicy: Qt.StrongFocus
                Controls.ToolTip.visible: hovered
                Controls.ToolTip.text: qsTr("Add location")
                background: Rectangle {
                    radius: 14
                    color: addLocationButton.hovered
                        ? Qt.rgba(Kirigami.Theme.highlightColor.r,
                                  Kirigami.Theme.highlightColor.g,
                                  Kirigami.Theme.highlightColor.b, 0.14)
                        : "transparent"
                    border.color: addLocationButton.hovered
                        ? Kirigami.Theme.highlightColor
                        : Qt.rgba(Kirigami.Theme.textColor.r,
                                  Kirigami.Theme.textColor.g,
                                  Kirigami.Theme.textColor.b, 0.25)
                    border.width: addLocationButton.hovered ? 3 : 2
                }
                onClicked: { page.editingLocation = null; folderDialog.open() }
            }
        }

        Kirigami.Separator {
            Layout.fillWidth: true
            visible: page.availableGames.length > 0
        }
        RowLayout {
            Layout.fillWidth: true
            visible: page.availableGames.length > 0
            Kirigami.Heading {
                text: qsTr("Steam Games Not in the Library (%1)").arg(page.availableGames.length)
                level: 2
                Layout.fillWidth: true
            }
            Controls.Button {
                objectName: "showAllAvailableGamesButton"
                visible: page.availableGames.length > page.availablePreviewCount
                text: qsTr("Show all %1…").arg(page.availableGames.length)
                icon.name: "view-list-details"
                onClicked: page.openAvailableGamesDialog()
            }
            Controls.Button {
                objectName: "addAllAvailableGamesButton"
                visible: page.availableGames.length <= page.availablePreviewCount
                text: qsTr("Add all")
                icon.name: "list-add"
                onClicked: page.addAvailableGames(page.availableGames)
            }
        }
        Controls.Label {
            Layout.fillWidth: true
            visible: page.availableGames.length > 0
            wrapMode: Text.WordWrap
            text: qsTr("Found in Steam's stats folder but not imported. A game joins the Library on its own when it unlocks a new achievement or starts from Steam; add any other here.")
            color: Kirigami.Theme.disabledTextColor
        }
        Repeater {
            model: page.availableGames.slice(0, page.availablePreviewCount)
            delegate: AvailableGameRow {
                required property var modelData
                Layout.fillWidth: true
                game: modelData
            }
        }

        Kirigami.Separator { Layout.fillWidth: true }
        RowLayout {
            Layout.fillWidth: true
            Kirigami.Heading { text: qsTr("Process Scanning"); level: 2; Layout.fillWidth: true }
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
        }
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            text: qsTr("Tracks playtime by checking running processes. Turning it off stops playtime tracking for every game until you turn it back on; to stop everything for a while, pause the daemon on the Status page instead.")
            color: Kirigami.Theme.disabledTextColor
        }
        RowLayout {
            Layout.fillWidth: true
            enabled: page.processScanEnabled
            Controls.Label { text: qsTr("Process Scan Interval: ") }
            Controls.Label {
                objectName: "currentProcessScanIntervalLabel"
                text: qsTr("%1 seconds").arg(page.processScanInterval)
            }
            Controls.Button {
                objectName: "editProcessScanIntervalButton"
                text: qsTr("Edit Interval")
                onClicked: page.openIntervalEditor("process")
            }
            Item { Layout.fillWidth: true }
        }
        RowLayout {
            Layout.fillWidth: true
            Layout.leftMargin: Kirigami.Units.gridUnit
            enabled: page.processScanEnabled
            ColumnLayout {
                Layout.fillWidth: true
                spacing: 0
                Controls.Label { text: qsTr("Steam game detection"); font.bold: true }
                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    text: qsTr("Tracks games started by Steam by their AppID, without binding an executable, and adds them to the Library when they are not there yet.")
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
            Layout.leftMargin: Kirigami.Units.gridUnit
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
