pragma ComponentBehavior: Bound
import QtCore
import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Dialogs
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// Export play history to a file and import files written by another Krotrek.
// Filters choose which sessions are listed and pre-checked; the checkboxes
// then allow any manual adjustment before exporting.
Kirigami.Page {
    id: page
    property var client
    property var appWindow
    property var sessions: []
    property var filtered: []
    property var checkedIds: ({})
    property string gameFilter: ""
    // 0 not yet exported, 1 last 7 days, 2 last 30 days, 3 custom range, 4 all
    property int rangeMode: 0
    property bool includeImported: false
    property bool includeUnlocks: true
    property var importPreview: ({})
    property string importPath: ""
    title: qsTr("Transfer")

    function parse(value, fallback) {
        try { return value && value.length > 0 ? JSON.parse(value) : fallback }
        catch (error) { return fallback }
    }
    function localPath(url) {
        let value = url.toString()
        return value.startsWith("file://") ? decodeURIComponent(value.slice(7)) : value
    }
    function duration(seconds) {
        let minutes = Math.floor((Number(seconds) || 0) / 60)
        if (minutes < 1) return qsTr("%1s").arg(Number(seconds) || 0)
        if (minutes < 60) return qsTr("%1m").arg(minutes)
        let hours = Math.floor(minutes / 60)
        if (minutes % 60 === 0) return qsTr("%1h").arg(hours)
        return qsTr("%1h %2m").arg(hours).arg(minutes % 60)
    }
    function startedText(session) {
        let started = new Date(Date.parse(session.ended_at) - session.duration_seconds * 1000)
        return started.toLocaleString(Qt.locale(), Locale.ShortFormat)
    }
    function badgeText(session) {
        if (session.origin_label !== null && session.origin_label !== undefined)
            return session.origin_label.length
                ? qsTr("from %1").arg(session.origin_label) : qsTr("imported")
        return session.exported_at ? qsTr("exported") : ""
    }
    // Local midnight for YYYY-MM-DD; the end of that day when `endOfDay`.
    function parseDay(text, endOfDay) {
        let match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(text.trim())
        if (!match) return null
        let day = new Date(Number(match[1]), Number(match[2]) - 1, Number(match[3]))
        if (isNaN(day.getTime())) return null
        return endOfDay ? day.getTime() + 86400000 - 1 : day.getTime()
    }

    function prepare(appId) {
        gameFilter = appId || ""
        reload()
    }
    function reload() {
        if (!client) return
        client.load_sessions()
        applySessions()
    }
    function applySessions() {
        sessions = parse(client ? client.sessions_json : "", [])
        applyFilters()
    }
    function gameOptions() {
        let seen = {}
        let options = []
        for (let i = 0; i < sessions.length; ++i) {
            let session = sessions[i]
            if (seen[session.app_id]) continue
            seen[session.app_id] = true
            options.push({text: session.title, value: session.app_id})
        }
        if (gameFilter.length && !seen[gameFilter]) {
            let library = parse(client ? client.library_json : "", [])
            let title = gameFilter
            for (let j = 0; j < library.length; ++j)
                if (library[j].app_id === gameFilter) title = library[j].title
            options.push({text: title, value: gameFilter})
        }
        options.sort(function(a, b) { return a.text.localeCompare(b.text) })
        return [{text: qsTr("All games"), value: ""}].concat(options)
    }
    function applyFilters() {
        let now = Date.now()
        let from = null
        let to = null
        if (rangeMode === 1) from = now - 7 * 86400000
        else if (rangeMode === 2) from = now - 30 * 86400000
        else if (rangeMode === 3) {
            from = parseDay(fromField.text, false)
            to = parseDay(toField.text, true)
        }
        let next = []
        let checks = {}
        for (let i = 0; i < sessions.length; ++i) {
            let session = sessions[i]
            let imported = session.origin_label !== null && session.origin_label !== undefined
            if (gameFilter.length && session.app_id !== gameFilter) continue
            if (imported && !includeImported) continue
            if (rangeMode === 0 && session.exported_at) continue
            let ended = Date.parse(session.ended_at)
            if (from !== null && ended < from) continue
            if (to !== null && ended > to) continue
            next.push(session)
            checks[session.session_id] = true
        }
        filtered = next
        checkedIds = checks
    }
    function setChecked(sessionId, checked) {
        let next = Object.assign({}, checkedIds)
        if (checked) next[sessionId] = true
        else delete next[sessionId]
        checkedIds = next
    }
    function setAll(checked) {
        let next = {}
        if (checked)
            for (let i = 0; i < filtered.length; ++i) next[filtered[i].session_id] = true
        checkedIds = next
    }
    function selectedSessions() {
        return filtered.filter(function(session) { return checkedIds[session.session_id] === true })
    }
    function selectedSeconds() {
        return selectedSessions().reduce(function(total, session) {
            return total + session.duration_seconds
        }, 0)
    }
    function achievementAppIds() {
        if (!includeUnlocks) return []
        if (gameFilter.length) return [gameFilter]
        return parse(client ? client.library_json : "", []).map(function(game) { return game.app_id })
    }
    function exportTo(path) {
        client.transfer_message = ""
        client.export_sessions(path, JSON.stringify({
            session_ids: selectedSessions().map(function(session) { return session.session_id }),
            achievement_app_ids: achievementAppIds()
        }))
    }
    function previewImport(path) {
        client.transfer_message = ""
        importPath = path
        if (client.preview_import(path)) {
            importPreview = parse(client.import_preview_json, ({}))
            importDialog.open()
        }
    }
    function importChanges(report) {
        return (report.sessions_new || 0) + (report.unlocks_new || 0)
            + (report.unlocks_updated || 0) + (report.games_created || 0)
    }
    function gameReportText(game) {
        let parts = [qsTr("%n new session(s)", "", game.sessions_new)]
        if (game.sessions_duplicate > 0)
            parts.push(qsTr("%n already present", "", game.sessions_duplicate))
        if (game.sessions_conflict > 0)
            parts.push(qsTr("%n conflicting, skipped", "", game.sessions_conflict))
        let unlocks = game.unlocks_new + game.unlocks_updated
        if (unlocks > 0) parts.push(qsTr("%n achievement unlock(s)", "", unlocks))
        let text = parts.join(", ")
        if (game.creates_game) text += " · " + qsTr("will be added to the Library (not installed here)")
        return text
    }

    onVisibleChanged: if (visible) reload()
    Connections {
        target: page.client
        function onSessions_jsonChanged() { page.applySessions() }
    }

    FileDialog {
        id: exportDialog
        title: qsTr("Export play history")
        fileMode: FileDialog.SaveFile
        defaultSuffix: "krotrek.json"
        nameFilters: [qsTr("Krotrek history (*.krotrek.json)"), qsTr("All files (*)")]
        currentFolder: StandardPaths.writableLocation(StandardPaths.DocumentsLocation)
        onAccepted: page.exportTo(page.localPath(selectedFile))
    }
    FileDialog {
        id: importFileDialog
        title: qsTr("Import play history")
        fileMode: FileDialog.OpenFile
        nameFilters: [qsTr("Krotrek history (*.krotrek.json *.json)"), qsTr("All files (*)")]
        currentFolder: StandardPaths.writableLocation(StandardPaths.DocumentsLocation)
        onAccepted: page.previewImport(page.localPath(selectedFile))
    }

    ColumnLayout {
        anchors.fill: parent
        spacing: Kirigami.Units.smallSpacing

        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: page.client && page.client.error_message.length > 0
            text: page.client ? page.client.error_message : ""
            type: Kirigami.MessageType.Error
        }
        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: page.client && page.client.transfer_message.length > 0
            text: page.client ? page.client.transfer_message : ""
            type: Kirigami.MessageType.Positive
            showCloseButton: true
            onVisibleChanged: if (!visible && page.client) page.client.transfer_message = ""
        }
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            text: qsTr("Move play sessions and achievement unlocks to Krotrek on another system. Importing never duplicates a session, and games that are not installed there are still added to its Library.")
            color: Kirigami.Theme.disabledTextColor
        }

        // A compact filter bar: each picker is only as wide as its widest
        // entry (long game titles are elided), and the date fields appear
        // only for a custom range.
        Flow {
            Layout.fillWidth: true
            spacing: Kirigami.Units.smallSpacing

            Kirigami.Icon {
                source: "view-filter"
                width: Kirigami.Units.iconSizes.smallMedium
                height: gamePicker.height
                Accessible.ignored: true
            }
            Controls.ComboBox {
                id: gamePicker
                width: Math.min(Math.max(implicitWidth, 160), 300)
                implicitContentWidthPolicy: Controls.ComboBox.WidestText
                model: page.gameOptions()
                textRole: "text"
                valueRole: "value"
                currentIndex: Math.max(0, indexOfValue(page.gameFilter))
                Accessible.name: qsTr("Game")
                onActivated: {
                    page.gameFilter = currentValue
                    page.applyFilters()
                }
            }

            Controls.ComboBox {
                id: rangePicker
                implicitContentWidthPolicy: Controls.ComboBox.WidestText
                model: [qsTr("Not yet exported"), qsTr("Last 7 days"), qsTr("Last 30 days"),
                    qsTr("Date range"), qsTr("All")]
                currentIndex: page.rangeMode
                Accessible.name: qsTr("Sessions to list")
                onActivated: {
                    page.rangeMode = currentIndex
                    page.applyFilters()
                }
            }
            Controls.TextField {
                id: fromField
                visible: page.rangeMode === 3
                width: 140
                placeholderText: qsTr("From YYYY-MM-DD")
                Accessible.name: qsTr("From date")
                validator: RegularExpressionValidator { regularExpression: /^$|^\d{0,4}(-\d{0,2}(-\d{0,2})?)?$/ }
                onTextChanged: page.applyFilters()
            }
            Controls.TextField {
                id: toField
                visible: page.rangeMode === 3
                width: 140
                placeholderText: qsTr("To YYYY-MM-DD")
                Accessible.name: qsTr("To date")
                validator: RegularExpressionValidator { regularExpression: /^$|^\d{0,4}(-\d{0,2}(-\d{0,2})?)?$/ }
                onTextChanged: page.applyFilters()
            }
        }
        Flow {
            Layout.fillWidth: true
            spacing: Kirigami.Units.largeSpacing
            Controls.CheckBox {
                text: qsTr("Include sessions imported from other machines")
                checked: page.includeImported
                onToggled: {
                    page.includeImported = checked
                    page.applyFilters()
                }
            }
            Controls.CheckBox {
                text: qsTr("Include achievement unlocks")
                checked: page.includeUnlocks
                onToggled: page.includeUnlocks = checked
            }
        }

        Kirigami.Separator { Layout.fillWidth: true }

        Controls.Label {
            visible: page.filtered.length === 0
            Layout.fillWidth: true
            Layout.fillHeight: true
            wrapMode: Text.WordWrap
            verticalAlignment: Text.AlignTop
            text: page.sessions.length === 0
                ? qsTr("No finished play sessions yet.")
                : (page.rangeMode === 0
                    ? qsTr("Every session matching these filters has been exported. Choose All or a date range to export again.")
                    : qsTr("No sessions match these filters."))
            color: Kirigami.Theme.disabledTextColor
        }
        ListView {
            id: sessionList
            visible: page.filtered.length > 0
            Layout.fillWidth: true
            Layout.fillHeight: true
            clip: true
            model: page.filtered
            Controls.ScrollBar.vertical: Controls.ScrollBar {}
            delegate: Controls.ItemDelegate {
                id: row
                required property var modelData
                width: sessionList.width
                padding: Kirigami.Units.smallSpacing
                onClicked: page.setChecked(modelData.session_id, !rowCheck.checked)
                contentItem: RowLayout {
                    spacing: Kirigami.Units.largeSpacing
                    Controls.CheckBox {
                        id: rowCheck
                        checked: page.checkedIds[row.modelData.session_id] === true
                        Accessible.name: qsTr("Export %1 session").arg(row.modelData.title)
                        onToggled: page.setChecked(row.modelData.session_id, checked)
                    }
                    Controls.Label {
                        Layout.fillWidth: true
                        text: row.modelData.title
                        elide: Text.ElideRight
                    }
                    Controls.Label {
                        text: page.startedText(row.modelData)
                        color: Kirigami.Theme.disabledTextColor
                    }
                    Controls.Label {
                        Layout.preferredWidth: 64
                        horizontalAlignment: Text.AlignRight
                        text: page.duration(row.modelData.duration_seconds)
                    }
                    Controls.Label {
                        Layout.preferredWidth: 120
                        text: page.badgeText(row.modelData)
                        elide: Text.ElideRight
                        font.pixelSize: 11
                        color: Kirigami.Theme.disabledTextColor
                    }
                }
            }
        }

        Kirigami.Separator { Layout.fillWidth: true }

        RowLayout {
            Layout.fillWidth: true
            spacing: Kirigami.Units.smallSpacing
            Controls.Label {
                Layout.fillWidth: true
                readonly property int count: page.selectedSessions().length
                text: qsTr("%n session(s) selected", "", count) + " · " + page.duration(page.selectedSeconds())
            }
            Controls.Button {
                text: qsTr("Select all")
                enabled: page.filtered.length > 0
                onClicked: page.setAll(true)
            }
            Controls.Button {
                text: qsTr("None")
                enabled: page.selectedSessions().length > 0
                onClicked: page.setAll(false)
            }
        }
        RowLayout {
            Layout.fillWidth: true
            spacing: Kirigami.Units.smallSpacing
            Item { Layout.fillWidth: true }
            Controls.Button {
                text: qsTr("Import file…")
                icon.name: "document-import-symbolic"
                enabled: !!page.client && page.client.connected
                onClicked: importFileDialog.open()
            }
            Controls.Button {
                text: qsTr("Export selected…")
                icon.name: "document-export-symbolic"
                enabled: !!page.client && page.client.connected
                    && (page.selectedSessions().length > 0 || page.achievementAppIds().length > 0)
                onClicked: {
                    let today = new Date().toISOString().slice(0, 10)
                    exportDialog.selectedFile = exportDialog.currentFolder + "/krotrek-history-" + today + ".krotrek.json"
                    exportDialog.open()
                }
            }
        }
    }

    Controls.Dialog {
        id: importDialog
        parent: page.appWindow && page.appWindow.contentItem ? page.appWindow.contentItem : page
        width: Math.min(560, parent.width * 0.9)
        height: Math.min(implicitHeight, parent.height * 0.8)
        x: (parent.width - width) / 2
        y: (parent.height - height) / 2
        modal: true
        title: qsTr("Import play history?")
        standardButtons: Controls.Dialog.Cancel | Controls.Dialog.Ok
        onAboutToShow: {
            let ok = standardButton(Controls.Dialog.Ok)
            ok.text = qsTr("Import")
            ok.enabled = page.importChanges(page.importPreview) > 0
        }
        onAccepted: page.client.import_sessions(page.importPath)

        ColumnLayout {
            width: importDialog.availableWidth
            spacing: Kirigami.Units.smallSpacing
            Controls.Label {
                Layout.fillWidth: true
                wrapMode: Text.WordWrap
                text: page.importPreview.exporter_label
                    ? qsTr("Exported from %1.").arg(page.importPreview.exporter_label)
                    : qsTr("Exported from another Krotrek.")
            }
            Repeater {
                model: page.importPreview.games || []
                delegate: ColumnLayout {
                    id: gameReport
                    required property var modelData
                    Layout.fillWidth: true
                    spacing: 0
                    Controls.Label {
                        Layout.fillWidth: true
                        text: gameReport.modelData.title
                        font.bold: true
                        elide: Text.ElideRight
                    }
                    Controls.Label {
                        Layout.fillWidth: true
                        wrapMode: Text.WordWrap
                        text: page.gameReportText(gameReport.modelData)
                        color: Kirigami.Theme.disabledTextColor
                    }
                }
            }
            Controls.Label {
                Layout.fillWidth: true
                visible: page.importChanges(page.importPreview) === 0
                wrapMode: Text.WordWrap
                text: qsTr("Everything in this file is already here. There is nothing new to import.")
                color: Kirigami.Theme.disabledTextColor
            }
            Controls.Label {
                Layout.fillWidth: true
                visible: (page.importPreview.sessions_conflict || 0) > 0
                wrapMode: Text.WordWrap
                text: qsTr("Conflicting sessions share an ID with a different session already stored here. They are skipped, and the stored session is kept.")
                color: Kirigami.Theme.neutralTextColor
            }
        }
    }
}
