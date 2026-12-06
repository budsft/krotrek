pragma ComponentBehavior: Bound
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
    property bool previewLockedFallback: true
    property real rareAchievementThreshold: 10
    signal backToLibrary()
    signal exportSessionsRequested(string appId)
    title: detail.profile ? detail.profile.display_name : qsTr("Game details")

    function parse(value, fallback) {
        try { return value && value.length > 0 ? JSON.parse(value) : fallback }
        catch (error) { return fallback }
    }
    function localUrl(path) {
        if (!path) return ""
        var value = String(path)
        return value.startsWith("file://") ? value : "file://" + value
    }
    function prepare(id) {
        profileId = id
        detail = ({})
        gamePathDraft = ""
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
            if (!gamePathDraft.length) {
                folderInspection = ({})
                inspectedPath = ""
                folderInspectionError = ""
            } else if (gamePathDraft !== inspectedPath) {
                inspectGameFolder(false)
            }
        }
    }
    function inspectGameFolder(force) {
        var path = gamePathDraft.trim()
        if (!path.length) {
            folderInspection = ({})
            folderInspectionError = ""
            inspectedPath = ""
            return
        }
        if (!force && path === inspectedPath) return
        folderInspection = ({})
        folderInspectionError = ""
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
    function playtime(seconds) {
        var minutes = Math.floor((Number(seconds) || 0) / 60)
        if (minutes < 60) return qsTr("%1m").arg(minutes)
        var hours = Math.floor(minutes / 60)
        if (minutes % 60 === 0 || hours >= 100) return qsTr("%1h").arg(hours)
        return qsTr("%1h %2m").arg(hours).arg(minutes % 60)
    }
    function ordinalDay(day) {
        var lastTwo = day % 100
        if (lastTwo >= 11 && lastTwo <= 13) return day + "th"
        switch (day % 10) {
        case 1: return day + "st"
        case 2: return day + "nd"
        case 3: return day + "rd"
        default: return day + "th"
        }
    }
    function exactDate(value) {
        if (!value) return ""
        var date = new Date(Date.parse(value))
        if (isNaN(date.getTime())) return ""
        return Qt.formatDate(date, "MMMM") + " " + ordinalDay(date.getDate()) +
                ", " + date.getFullYear()
    }
    function lastPlayedTooltip() {
        var date = new Date(Date.parse(detail.last_played_at || ""))
        return isNaN(date.getTime()) ? qsTr("Never played")
                : qsTr("Last played:\n%1").arg(Qt.formatDate(date, "MMM d, yyyy"))
    }
    function relativeDate(value) {
        if (!value) return qsTr("Never played")
        var played = new Date(Date.parse(value))
        if (isNaN(played.getTime())) return qsTr("Never played")
        var now = new Date()
        var playedDay = Date.UTC(played.getFullYear(), played.getMonth(), played.getDate())
        var today = Date.UTC(now.getFullYear(), now.getMonth(), now.getDate())
        var days = Math.floor((today - playedDay) / 86400000)
        if (days <= 0) return qsTr("Today")
        if (days === 1) return qsTr("Yesterday")
        var months = (now.getFullYear() - played.getFullYear()) * 12 +
                now.getMonth() - played.getMonth()
        if (played.getDate() > now.getDate()) months--
        if (months >= 12) {
            var years = now.getFullYear() - played.getFullYear()
            if (played.getMonth() > now.getMonth() ||
                    (played.getMonth() === now.getMonth() && played.getDate() > now.getDate()))
                years--
            if (years === 1) return qsTr("1 year ago")
            if (years > 1) return qsTr("%1 years ago").arg(years)
        }
        if (months === 1) return qsTr("1 month ago")
        if (months > 1) return qsTr("%1 months ago").arg(months)
        return qsTr("%1 days ago").arg(days)
    }
    function hasAchievementData() {
        return detail && typeof detail.achievements !== "undefined" &&
                detail.achievements !== null
    }
    function sortedAchievements() {
        var entries = hasAchievementData() && Array.isArray(detail.achievements)
                ? detail.achievements.slice(0) : []
        entries.sort(function(left, right) {
            var leftUnlocked = !!left.unlocked
            var rightUnlocked = !!right.unlocked
            if (leftUnlocked !== rightUnlocked) return leftUnlocked ? -1 : 1
            if (leftUnlocked) {
                var leftTime = left.unlocked_at ? Date.parse(left.unlocked_at) : NaN
                var rightTime = right.unlocked_at ? Date.parse(right.unlocked_at) : NaN
                var leftKnown = !isNaN(leftTime)
                var rightKnown = !isNaN(rightTime)
                if (leftKnown !== rightKnown) return leftKnown ? -1 : 1
                if (leftKnown && leftTime !== rightTime) return rightTime - leftTime
            }
            return String(left.display_name || "").localeCompare(String(right.display_name || ""))
        })
        return entries
    }
    function achievementPercentage() {
        var total = detail.summary ? Number(detail.summary.total_achievements) || 0 : 0
        if (total <= 0) return 0
        var unlocked = detail.summary ? Number(detail.summary.unlocked_achievements) || 0 : 0
        return Math.round(1000 * Math.min(1, Math.max(0, unlocked / total))) / 10
    }
    function unlockedAchievements() {
        return sortedAchievements().filter(function(item) { return !!item.unlocked })
    }
    function lockedAchievements() {
        return sortedAchievements().filter(function(item) { return !item.unlocked })
    }
    function featuredAchievement() {
        var unlocked = unlockedAchievements()
        if (unlocked.length) return unlocked[0]
        var locked = lockedAchievements()
        return previewLockedFallback && locked.length ? locked[0] : null
    }
    function previewAchievements() {
        var unlocked = unlockedAchievements()
        var locked = lockedAchievements()
        if (!unlocked.length)
            return previewLockedFallback ? locked.slice(1, 9) : []
        var preview = unlocked.slice(1, 9)
        if (previewLockedFallback && preview.length < 8) {
            var remaining = 8 - preview.length
            preview = preview.concat(locked.slice(0, remaining))
        }
        return preview
    }
    function achievementDate(item) {
        if (!item || !item.unlocked) return qsTr("Locked")
        var date = new Date(Date.parse(item.unlocked_at || ""))
        if (isNaN(date.getTime())) return qsTr("Unknown")
        return Qt.formatDate(date, "MMM") + " " + ordinalDay(date.getDate()) +
                ", " + date.getFullYear()
    }
    function globalPercentage(item) {
        if (!item || item.rarity_percent === null ||
                typeof item.rarity_percent === "undefined" ||
                !isFinite(Number(item.rarity_percent))) return "—"
        return Math.round(Math.min(100, Math.max(0, Number(item.rarity_percent))) * 10) / 10 + "%"
    }
    function achievementTooltip(item) {
        if (!item) return ""
        var percentage = globalPercentage(item)
        var global = percentage === "—" ? qsTr("Global percentage unavailable")
                     : qsTr("%1 players achieved it").arg(percentage)
        if (!item.unlocked) return qsTr("Locked · %1\n%2")
                .arg(item.display_name || item.achievement_key || qsTr("Achievement")).arg(global)
        return qsTr("Unlocked at:\n%1\n%2")
                .arg(achievementDate(item))
                .arg(global)
    }
    function achievementDetailsTooltip(item) {
        if (!item) return ""
        if (!item.unlocked)
            return [achievementTooltip(item), item.description || ""].filter(Boolean).join("\n")
        return [item.display_name || item.achievement_key || qsTr("Achievement"),
                item.description || "", achievementTooltip(item)].filter(Boolean).join("\n")
    }
    function executableBound() {
        return !!(detail.profile && detail.profile.matchers && detail.profile.matchers.length)
    }
    function runtimeHealthy() {
        return !!detail.summary && detail.summary.source_health === "healthy"
    }
    function installDirectorySet() {
        return !!(detail.profile && String(detail.profile.game_install_path || "").trim().length)
    }
    function installPathTooltip() {
        return installDirectorySet() ? detail.profile.game_install_path : qsTr("Game install folder unset")
    }
    function summariesDiffer(left, right) {
        if (!left || !right) return true
        var fields = ["title", "running", "playtime_configured", "total_playtime_seconds",
                      "unlocked_achievements", "total_achievements", "source_health",
                      "cached_catalog", "metadata_state", "poster_path", "icon_path",
                      "cover_path"]
        for (var i = 0; i < fields.length; ++i) {
            var key = fields[i]
            if ((left[key] || "") !== (right[key] || "")) return true
        }
        return false
    }

    component WideToolTip: Controls.ToolTip {
        id: wideTip
        property real preferredWidth: 280
        readonly property real naturalTextWidth: {
            var measuredFont = tooltipMetrics.font
            var widest = 0
            var lines = text.split("\n")
            for (var i = 0; i < lines.length; ++i)
                widest = Math.max(widest, tooltipMetrics.advanceWidth(lines[i]))
            return widest
        }
        width: Math.min(preferredWidth, naturalTextWidth + leftPadding + rightPadding,
                Math.max(1, (page.appWindow && page.appWindow.contentItem
                             ? page.appWindow.contentItem.width : page.width) - 32))
        leftPadding: 10
        rightPadding: 10
        topPadding: 6
        bottomPadding: 6
        delay: 450
        margins: 12
        FontMetrics { id: tooltipMetrics; font: wideTip.font }
        background: Rectangle {
            radius: 8
            color: wideTip.palette.toolTipBase
            border.color: wideTip.palette.mid
            border.width: 1
        }
        contentItem: Controls.Label {
            text: wideTip.text
            font: wideTip.font
            color: wideTip.palette.toolTipText
            textFormat: Text.PlainText
            wrapMode: Text.WordWrap
        }
    }

    component SectionHeading: RowLayout {
        property string heading: ""
        property string symbol: ""
        Layout.fillWidth: true
        spacing: 8
        Kirigami.Icon {
            source: parent.symbol
            Layout.preferredWidth: 24
            Layout.preferredHeight: 24
            color: Kirigami.Theme.textColor
        }
        Kirigami.Heading {
            text: parent.heading
            level: 3
            Layout.fillWidth: true
        }
    }

    component SectionDivider: Item {
        Layout.fillWidth: true
        Layout.preferredHeight: 25
        Kirigami.Separator {
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter
        }
    }

    component AchievementIcon: Item {
        id: achievementIcon
        property var achievement: null
        readonly property color surfaceColor: page.Kirigami.Theme.alternateBackgroundColor
        readonly property bool rare: !!achievement && !!achievement.unlocked &&
                achievement.rarity_percent !== null &&
                typeof achievement.rarity_percent !== "undefined" &&
                isFinite(Number(achievement.rarity_percent)) &&
                Number(achievement.rarity_percent) >= 0 &&
                Number(achievement.rarity_percent) < page.rareAchievementThreshold
        readonly property bool animating: rareSunshine.running
        implicitWidth: 46
        implicitHeight: 46
        Canvas {
            id: sunshineCanvas
            objectName: "rareAchievementSunshine"
            anchors.fill: parent
            anchors.margins: -14
            visible: achievementIcon.rare
            property real phase: 0
            onPhaseChanged: requestPaint()
            onVisibleChanged: requestPaint()
            onWidthChanged: requestPaint()
            onHeightChanged: requestPaint()
            onPaint: {
                var ctx = getContext("2d")
                ctx.clearRect(0, 0, width, height)
                if (!visible) return
                var halfWidth = achievementIcon.width / 2 + 1
                var halfHeight = achievementIcon.height / 2 + 1
                var radius = 7
                for (var i = 0; i < 16; ++i) {
                    var angle = (i / 16 + phase) * Math.PI * 2
                    var dx = Math.cos(angle)
                    var dy = Math.sin(angle)
                    var distance = Math.min(halfWidth / Math.max(0.001, Math.abs(dx)),
                                            halfHeight / Math.max(0.001, Math.abs(dy)))
                    var cornerX = halfWidth - radius
                    var cornerY = halfHeight - radius
                    if (Math.abs(dx) * distance > cornerX && Math.abs(dy) * distance > cornerY) {
                        var projection = cornerX * Math.abs(dx) + cornerY * Math.abs(dy)
                        distance = projection + Math.sqrt(Math.max(0,
                                projection * projection - cornerX * cornerX - cornerY * cornerY + radius * radius))
                    }
                    var length = 8 + 4 * Math.sin(angle * 3 - phase * Math.PI * 2)
                    var x = width / 2 + dx * (distance - 1)
                    var y = height / 2 + dy * (distance - 1)
                    var tipX = width / 2 + dx * (distance + length)
                    var tipY = height / 2 + dy * (distance + length)
                    var glow = ctx.createLinearGradient(x, y, tipX, tipY)
                    glow.addColorStop(0, "#e6f5c451")
                    glow.addColorStop(1, "#00f5c451")
                    ctx.fillStyle = glow
                    ctx.beginPath()
                    ctx.moveTo(x - dy * 1.8, y + dx * 1.8)
                    ctx.lineTo(tipX, tipY)
                    ctx.lineTo(x + dy * 1.8, y - dx * 1.8)
                    ctx.closePath()
                    ctx.fill()
                }
            }
            NumberAnimation {
                id: rareSunshine
                target: sunshineCanvas
                property: "phase"
                from: 0
                to: 1
                duration: 7200
                running: achievementIcon.rare && achievementIcon.visible && page.visible
                loops: Animation.Infinite
            }
        }
        Rectangle {
            anchors.fill: parent
            radius: 6
            color: achievementIcon.surfaceColor
            clip: true
            Image {
                id: achievementImage
                source: achievementIcon.achievement ? page.localUrl(achievementIcon.achievement.icon_path) : ""
                visible: false
                onStatusChanged: iconCanvas.requestPaint()
            }
            Canvas {
                id: iconCanvas
                objectName: "roundedAchievementImage"
                anchors.fill: parent
                property url imageSource: achievementImage.source
                property url loadedImageSource: ""
                property bool unlocked: !!achievementIcon.achievement && !!achievementIcon.achievement.unlocked
                onImageSourceChanged: {
                    if (loadedImageSource.toString().length) unloadImage(loadedImageSource)
                    loadedImageSource = imageSource
                    if (loadedImageSource.toString().length) loadImage(loadedImageSource)
                    requestPaint()
                }
                onImageLoaded: requestPaint()
                onUnlockedChanged: requestPaint()
                onWidthChanged: requestPaint()
                onHeightChanged: requestPaint()
                onPaint: {
                    var ctx = getContext("2d")
                    ctx.clearRect(0, 0, width, height)
                    if (!isImageLoaded(imageSource) || achievementImage.status !== Image.Ready) return
                    var r = Math.min(6, width / 2, height / 2)
                    ctx.save()
                    ctx.beginPath()
                    ctx.moveTo(r, 0)
                    ctx.lineTo(width - r, 0)
                    ctx.arc(width - r, r, r, -Math.PI / 2, 0)
                    ctx.lineTo(width, height - r)
                    ctx.arc(width - r, height - r, r, 0, Math.PI / 2)
                    ctx.lineTo(r, height)
                    ctx.arc(r, height - r, r, Math.PI / 2, Math.PI)
                    ctx.lineTo(0, r)
                    ctx.arc(r, r, r, Math.PI, 3 * Math.PI / 2)
                    ctx.closePath()
                    ctx.clip()
                    ctx.globalAlpha = unlocked ? 1 : 0.36
                    var scale = Math.max(width / achievementImage.implicitWidth,
                                         height / achievementImage.implicitHeight)
                    var imageWidth = achievementImage.implicitWidth * scale
                    var imageHeight = achievementImage.implicitHeight * scale
                    ctx.drawImage(imageSource, (width - imageWidth) / 2,
                                  (height - imageHeight) / 2, imageWidth, imageHeight)
                    ctx.restore()
                }
            }
            Kirigami.Icon {
                anchors.centerIn: parent
                width: Math.min(24, parent.width / 2)
                height: width
                source: achievementIcon.achievement && !achievementIcon.achievement.unlocked ? "object-locked" : "reward"
                visible: achievementImage.source.toString().length === 0
                opacity: achievementIcon.achievement && !achievementIcon.achievement.unlocked ? 0.42 : 1
            }
        }
        Rectangle {
            objectName: "rareAchievementOutline"
            anchors.fill: parent
            anchors.margins: -2
            radius: 8
            color: "transparent"
            border.color: "#f5c451"
            border.width: 2
            visible: achievementIcon.rare

        }
    }

    component AchievementRow: Controls.ItemDelegate {
        id: achievementRow
        property var achievement: ({})
        Layout.fillWidth: true
        Layout.preferredHeight: 58
        Layout.minimumWidth: 0
        padding: 4
        hoverEnabled: true
        background: Rectangle {
            radius: 7
            color: achievementRow.hovered ? Kirigami.Theme.alternateBackgroundColor : "transparent"
        }
        contentItem: Item {
            implicitWidth: 360
            implicitHeight: 46
            AchievementIcon {
                id: dialogIcon
                objectName: "dialogAchievementIcon"
                anchors.left: parent.left
                anchors.verticalCenter: parent.verticalCenter
                width: 46
                height: 46
                achievement: achievementRow.achievement
                HoverHandler { id: dialogIconHover }
                WideToolTip {
                    objectName: "dialogAchievementTooltip"
                    text: page.achievementDetailsTooltip(achievementRow.achievement)
                    visible: dialogIconHover.hovered
                    preferredWidth: 360
                }
            }
            ColumnLayout {
                anchors.left: dialogIcon.right
                anchors.leftMargin: 8
                anchors.right: unlockDate.left
                anchors.rightMargin: 12
                anchors.verticalCenter: parent.verticalCenter
                spacing: 2
                Controls.Label {
                    Layout.fillWidth: true
                    Layout.minimumWidth: 0
                    text: achievementRow.achievement.display_name || achievementRow.achievement.achievement_key || qsTr("Achievement")
                    textFormat: Text.PlainText
                    elide: Text.ElideRight
                    maximumLineCount: 1
                    font.bold: true
                }
                Controls.Label {
                    objectName: "dialogAchievementDescription"
                    Layout.fillWidth: true
                    Layout.minimumWidth: 0
                    text: achievementRow.achievement.description || ""
                    textFormat: Text.PlainText
                    elide: Text.ElideRight
                    maximumLineCount: 1
                    font.pixelSize: 11
                    color: Kirigami.Theme.disabledTextColor
                }
            }
            ColumnLayout {
                id: unlockDate
                objectName: "achievementUnlockDate"
                anchors.right: globalPercentageColumn.left
                anchors.rightMargin: 12
                anchors.verticalCenter: parent.verticalCenter
                width: 96
                spacing: 2
                Controls.Label {
                    visible: !!achievementRow.achievement.unlocked
                    text: qsTr("Unlocked at:")
                    font.pixelSize: 10
                    color: Kirigami.Theme.disabledTextColor
                }
                Controls.Label {
                    text: page.achievementDate(achievementRow.achievement)
                    font.pixelSize: 10
                    elide: Text.ElideRight
                    Layout.fillWidth: true
                }
            }
            Item {
                id: globalPercentageColumn
                objectName: "globalAchievementPercentageColumn"
                anchors.right: parent.right
                anchors.verticalCenter: parent.verticalCenter
                width: 64
                height: 22
                Rectangle {
                    objectName: "globalAchievementPercentageBadge"
                    anchors.right: parent.right
                    width: percentageText.implicitWidth + 14
                    height: 22
                    radius: height / 2
                    color: "#315a45"
                    Controls.Label {
                        id: percentageText
                        anchors.centerIn: parent
                        text: page.globalPercentage(achievementRow.achievement)
                        font.pixelSize: 11
                        color: "#f1faf2"
                    }
                }
            }
        }
    }

    component HealthChip: Item {
        id: healthChip
        property string label: ""
        property string details: ""
        property bool healthy: false
        // Not healthy but not broken either, such as a step still to do.
        property bool attention: false
        implicitWidth: chipRow.implicitWidth + 8
        implicitHeight: 23
        HoverHandler { id: chipHover }
        RowLayout {
            id: chipRow
            anchors.centerIn: parent
            spacing: 4
            Rectangle {
                Layout.preferredWidth: 7
                Layout.preferredHeight: 7
                radius: width / 2
                color: healthChip.healthy ? Kirigami.Theme.positiveTextColor
                    : (healthChip.attention ? Kirigami.Theme.neutralTextColor
                                            : Kirigami.Theme.negativeTextColor)
            }
            Controls.Label {
                text: healthChip.label
                font.pixelSize: 11
                color: Kirigami.Theme.textColor
            }
        }
        WideToolTip {
            objectName: "healthTooltip"
            text: healthChip.details
            visible: chipHover.hovered
            preferredWidth: 160
        }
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
                        page.summariesDiffer(games[i], page.detail.summary)) {
                    page.client.load_library_game(page.profileId)
                    break
                }
            }
        }
    }

    FolderDialog {
        id: gameFolderDialog
        title: qsTr("Choose the installed game folder")
        currentFolder: page.detail.profile && page.detail.profile.game_install_path
                ? page.localUrl(page.detail.profile.game_install_path) : ""
        onAccepted: {
            var selected = selectedFolder.toString()
            if (selected.startsWith("file://")) selected = decodeURIComponent(selected.slice(7))
            var previouslyInspectedPath = page.inspectedPath
            page.client.save_game_install_path(page.profileId, selected)
            var saveFailed = page.client.error_message.length > 0
            page.reloadDetail()
            if (!saveFailed && page.gamePathDraft === previouslyInspectedPath)
                page.inspectGameFolder(true)
        }
    }

    FileDialog {
        id: executableDialog
        title: qsTr("Choose the game's executable")
        nameFilters: [qsTr("Windows executables (*.exe *.EXE)")]
        currentFolder: page.detail.profile && page.detail.profile.game_install_path
            ? page.localUrl(page.detail.profile.game_install_path) : ""
        onAccepted: {
            var selected = selectedFile.toString()
            if (selected.startsWith("file://")) selected = decodeURIComponent(selected.slice(7))
            page.client.bind_profile_executable(page.profileId, selected)
        }
    }

    ColumnLayout {
        width: page.availableWidth
        spacing: Kirigami.Units.largeSpacing

        GridLayout {
            id: heroGrid
            readonly property bool sideBySide: page.availableWidth >= 620
            readonly property real heroHeight: Math.max(256, detailsColumn.implicitHeight + 36)
            Layout.fillWidth: true
            columns: sideBySide ? 2 : 1
            columnSpacing: 8
            rowSpacing: 8

            RowLayout {
                id: heroInfo
                Layout.fillWidth: !heroGrid.sideBySide
                Layout.preferredWidth: 376
                Layout.minimumWidth: 0
                Layout.preferredHeight: heroGrid.heroHeight
                spacing: 8
                ColumnLayout {
                    objectName: "posterSection"
                    Layout.preferredWidth: 132
                    Layout.preferredHeight: heroGrid.heroHeight
                    spacing: 0
                    Item {
                        id: posterFrame
                        objectName: "gamePosterFrame"
                        Layout.preferredWidth: 132
                        Layout.preferredHeight: 198
                        Layout.alignment: Qt.AlignTop
                        Rectangle {
                            id: posterBackground
                            anchors.fill: parent
                            radius: 8
                            clip: true
                            color: Kirigami.Theme.alternateBackgroundColor
                            Image {
                                id: posterImage
                                anchors.fill: parent
                                source: page.detail.summary
                                        ? page.localUrl(page.detail.summary.poster_path) : ""
                                fillMode: Image.PreserveAspectCrop
                                visible: source.toString().length > 0
                            }
                            Canvas {
                                anchors.fill: parent
                                visible: posterImage.source.toString().length > 0
                                property color cornerColor: Kirigami.Theme.backgroundColor
                                onCornerColorChanged: requestPaint()
                                onWidthChanged: requestPaint()
                                onHeightChanged: requestPaint()
                                onPaint: {
                                    var ctx = getContext("2d")
                                    var r = posterBackground.radius
                                    var w = width
                                    var h = height
                                    ctx.clearRect(0, 0, w, h)
                                    ctx.fillStyle = cornerColor.toString()
                                    ctx.beginPath()
                                    ctx.moveTo(0, 0)
                                    ctx.lineTo(r, 0)
                                    ctx.arc(r, r, r, -Math.PI / 2, -Math.PI, true)
                                    ctx.closePath()
                                    ctx.fill()
                                    ctx.beginPath()
                                    ctx.moveTo(w, 0)
                                    ctx.lineTo(w - r, 0)
                                    ctx.arc(w - r, r, r, -Math.PI / 2, 0)
                                    ctx.closePath()
                                    ctx.fill()
                                    ctx.beginPath()
                                    ctx.moveTo(w, h)
                                    ctx.lineTo(w, h - r)
                                    ctx.arc(w - r, h - r, r, 0, Math.PI / 2)
                                    ctx.closePath()
                                    ctx.fill()
                                    ctx.beginPath()
                                    ctx.moveTo(0, h)
                                    ctx.lineTo(r, h)
                                    ctx.arc(r, h - r, r, Math.PI / 2, Math.PI)
                                    ctx.closePath()
                                    ctx.fill()
                                }
                            }
                            Kirigami.Icon {
                                anchors.centerIn: parent
                                width: 36
                                height: 36
                                source: "input-gaming"
                                visible: !posterImage.visible
                            }
                        }
                    }

                    Item { Layout.preferredHeight: 3 }
                    Rectangle {
                        id: gamePlaytimePill
                        objectName: "gamePlaytimePill"
                        Layout.alignment: Qt.AlignHCenter
                        Layout.preferredWidth: playtimeRow.implicitWidth + 14
                        Layout.preferredHeight: 23
                        radius: height / 2
                        color: "#315a45"
                        RowLayout {
                            id: playtimeRow
                            anchors.centerIn: parent
                            spacing: 4
                            Kirigami.Icon {
                                source: "clock"
                                Layout.preferredWidth: 14
                                Layout.preferredHeight: 14
                                color: "#e8f6eb"
                            }
                            Controls.Label {
                                text: page.detail.summary
                                        ? page.playtime(page.detail.summary.total_playtime_seconds) : page.playtime(0)
                                font.pixelSize: 11
                                color: "#f1faf2"
                            }
                        }
                    }
                    Item { Layout.preferredHeight: 5 }
                    Rectangle {
                        id: lastPlayedPill
                        objectName: "lastPlayedPill"
                        Layout.alignment: Qt.AlignHCenter
                        Layout.preferredWidth: Math.min(132, lastPlayedRow.implicitWidth + 14)
                        Layout.preferredHeight: 23
                        radius: height / 2
                        color: "#705b24"
                        HoverHandler { id: lastPlayedHover }
                        WideToolTip {
                            objectName: "lastPlayedTooltip"
                            text: page.lastPlayedTooltip()
                            visible: lastPlayedHover.hovered
                        }
                        RowLayout {
                            id: lastPlayedRow
                            anchors.centerIn: parent
                            width: Math.min(118, implicitWidth)
                            spacing: 4
                            Kirigami.Icon {
                                source: "media-playback-start"
                                Layout.preferredWidth: 14
                                Layout.preferredHeight: 14
                                color: "#ffe29a"
                            }
                            Controls.Label {
                                objectName: "lastPlayedLabel"
                                Layout.fillWidth: true
                                Layout.minimumWidth: 0
                                text: isNaN(Date.parse(page.detail.last_played_at || ""))
                                        ? qsTr("n/a") : page.relativeDate(page.detail.last_played_at)
                                elide: Text.ElideRight
                                maximumLineCount: 1
                                font.pixelSize: 11
                                color: "#ffe29a"
                            }
                        }
                    }
                    Item { Layout.fillHeight: true }
                }
                Rectangle {
                    id: gameDetailsBox
                    objectName: "gameDetailsBox"
                    Layout.fillWidth: true
                    Layout.preferredWidth: 236
                    Layout.minimumWidth: 0
                    Layout.preferredHeight: heroGrid.heroHeight
                    radius: 11
                    color: Kirigami.Theme.alternateBackgroundColor
                    border.width: 0
                    ColumnLayout {
                        id: detailsColumn
                        anchors.fill: parent
                        anchors.margins: 18
                        spacing: 8
                        RowLayout {
                            Layout.fillWidth: true
                            spacing: 8
                        Kirigami.Heading {
                            textFormat: Text.PlainText
                            objectName: "gameTitle"
                            Layout.fillWidth: true
                            Layout.minimumWidth: 0
                            text: page.detail.summary ? page.detail.summary.title || qsTr("Game details") : qsTr("Loading game…")
                            level: 2
                            elide: Text.ElideRight
                            maximumLineCount: 1
                        }
                        Controls.Switch {
                            id: trackingSwitch
                            objectName: "trackingSwitch"
                            text: ""
                            Accessible.name: qsTr("Game tracking")
                            Layout.alignment: Qt.AlignRight | Qt.AlignVCenter
                            WideToolTip {
                                text: trackingSwitch.checked ? qsTr("Tracking enabled") : qsTr("Tracking disabled")
                                visible: trackingSwitch.hovered
                            }
                            checked: page.detail.profile ? page.detail.profile.enabled !== false : true
                            onClicked: {
                                if (!page.detail.profile || !page.detail.profile.id) return
                                var copy = JSON.parse(JSON.stringify(page.detail.profile))
                                copy.enabled = checked
                                page.client.update_profile(JSON.stringify(copy))
                                page.client.load_library_game(page.profileId)
                            }
                        }                        }
                        RowLayout {
                            Layout.fillWidth: true
                            spacing: 6
                            Rectangle {
                                objectName: "gameAppIdBadge"
                                Layout.preferredWidth: appIdText.implicitWidth + 16
                                Layout.preferredHeight: 23
                                radius: height / 2
                                color: "#315a45"
                                Controls.Label {
                                    id: appIdText
                                    anchors.centerIn: parent
                                    text: qsTr("AppID")
                                    font.pixelSize: 11
                                    color: "#f1faf2"
                                }
                            }
                            Controls.Label {
                                objectName: "gameAppIdValue"
                                text: page.detail.summary ? page.detail.summary.app_id : ""
                                font.pixelSize: 12
                                font.bold: true
                            }
                            Item { Layout.fillWidth: true }
                        }
                        SectionDivider {
                            objectName: "appIdDivider"
                            Layout.preferredHeight: 9
                        }
                        Rectangle {
                            objectName: "gameStatusBadge"
                            Layout.preferredWidth: statusBadgeText.implicitWidth + 16
                            Layout.preferredHeight: 22
                            radius: height / 2
                            color: Qt.rgba(0.13, 0.48, 0.95, 0.22)
                            border.color: "#3b82f6"
                            Controls.Label {
                                id: statusBadgeText
                                anchors.centerIn: parent
                                text: qsTr("Status")
                                font.pixelSize: 10
                                font.bold: true
                                color: "#7eb4ff"
                            }
                        }
                        RowLayout {
                            objectName: "gameStatusItems"
                            Layout.fillWidth: true
                            spacing: 4
                            HealthChip {
                                objectName: "executableStatus"
                                label: "exe"
                                healthy: page.executableBound()
                                attention: true
                                details: healthy ? qsTr("bind complete") : qsTr("bind incomplete")
                            }
                            Controls.Label { text: "|"; font.pixelSize: 11; color: Kirigami.Theme.disabledTextColor }
                            HealthChip {
                                objectName: "runtimeStatus"
                                label: "runtime"
                                healthy: page.runtimeHealthy()
                                details: healthy ? qsTr("healthy") : qsTr("unhealthy")
                            }
                            Controls.Label { text: "|"; font.pixelSize: 11; color: Kirigami.Theme.disabledTextColor }
                            HealthChip {
                                objectName: "installDirectoryStatus"
                                label: "data_dir"
                                healthy: page.installDirectorySet()
                                attention: true
                                details: healthy ? qsTr("set") : qsTr("unset")
                            }
                            Item { Layout.fillWidth: true }
                        }
                        RowLayout {
                            Layout.fillWidth: true
                            spacing: 5
                            Controls.Label { text: qsTr("Catalog"); font.pixelSize: 11; color: Kirigami.Theme.disabledTextColor }
                            Controls.Label {
                                objectName: "catalogStatus"
                                text: page.detail.summary && page.detail.summary.cached_catalog ? qsTr("Cached") : qsTr("Pending")
                                font.pixelSize: 11
                                color: page.detail.summary && page.detail.summary.cached_catalog ? Kirigami.Theme.positiveTextColor : Kirigami.Theme.neutralTextColor
                            }
                            Item { Layout.fillWidth: true }
                        }
                        Item { Layout.fillHeight: true }
        Kirigami.InlineMessage {
            objectName: "importedOnlyMessage"
            Layout.fillWidth: true
            type: Kirigami.MessageType.Information
            visible: !!page.detail.profile
                && (!page.detail.profile.sources || page.detail.profile.sources.length === 0)
                && !page.detail.profile.runtime_state_path
            text: qsTr("Not found on this system — history was imported. Discovery attaches it automatically if the game is installed later.")
        }

        RowLayout {
            objectName: "gameActions"
            Layout.fillWidth: true
            spacing: Kirigami.Units.smallSpacing
            Controls.Button {
                id: refreshMetadataButton
                objectName: "refreshMetadataButton"
                text: qsTr("Metadata")
                icon.name: "view-refresh"
                enabled: !!page.detail.summary
                WideToolTip {
                    text: qsTr("Refresh metadata and artwork")
                    visible: refreshMetadataButton.hovered
                    preferredWidth: 240
                }
                onClicked: page.client.refresh_game_metadata(page.detail.summary.app_id)
            }
            Item { Layout.fillWidth: true }
            Controls.ToolButton {
                id: removeGameButton
                objectName: "removeGameButton"
                text: ""
                Accessible.name: qsTr("Remove game")
                icon.name: "edit-delete"
                WideToolTip {
                    text: qsTr("Remove and ignore this game")
                    visible: removeGameButton.hovered
                    preferredWidth: 240
                }
                onClicked: removeDialog.open()
            }
        }


                    }
                }
            }
            Controls.ItemDelegate {
                id: achievementPanel
                objectName: "achievementPreviewPanel"
                Layout.fillWidth: true
                Layout.preferredWidth: heroGrid.sideBySide ? page.availableWidth - 384 : page.availableWidth
                Layout.minimumWidth: 0
                Layout.preferredHeight: heroGrid.heroHeight
                Layout.minimumHeight: heroGrid.heroHeight
                Layout.maximumHeight: heroGrid.heroHeight
                leftPadding: 18
                rightPadding: 18
                topPadding: 18
                bottomPadding: 18
                hoverEnabled: true
                Accessible.name: page.detail.summary
                        ? (Number(page.detail.summary.total_achievements) > 0
                           ? qsTr("%1 of %2 achievements unlocked. Open achievement details.")
                             .arg(page.detail.summary.unlocked_achievements || 0)
                             .arg(page.detail.summary.total_achievements)
                           : qsTr("%1 achievements unlocked; total unavailable. Open achievement details.")
                             .arg(page.detail.summary.unlocked_achievements || 0))
                        : qsTr("Open achievement details")
                onClicked: achievementsDialog.open()
                background: Rectangle {
                    radius: 11
                    color: achievementPanel.hovered || achievementPanel.activeFocus
                            ? Qt.rgba(0.13, 0.48, 0.95, 0.15)
                            : Kirigami.Theme.alternateBackgroundColor
                    border.color: achievementPanel.hovered || achievementPanel.activeFocus
                            ? "#3b82f6"
                            : Kirigami.ColorUtils.linearInterpolation(
                                  Kirigami.Theme.backgroundColor,
                                  Kirigami.Theme.textColor,
                                  Kirigami.Theme.frameContrast)
                    border.width: 1
                }
                contentItem: ColumnLayout {
                    spacing: 6
                    Rectangle {
                        id: previewProgressTrack
                        objectName: "achievementPreviewProgress"
                        Layout.fillWidth: true
                        Layout.preferredHeight: 24
                        radius: height / 2
                        clip: true
                        color: Kirigami.Theme.backgroundColor
                        property int unlockedCount: page.detail.summary
                                ? Number(page.detail.summary.unlocked_achievements) || 0 : 0
                        property int totalCount: page.detail.summary
                                ? Number(page.detail.summary.total_achievements) || 0 : 0
                        Rectangle {
                            anchors.left: parent.left
                            anchors.top: parent.top
                            anchors.bottom: parent.bottom
                            width: previewProgressTrack.totalCount > 0
                                    ? previewProgressTrack.width *
                                      Math.min(1, previewProgressTrack.unlockedCount /
                                               previewProgressTrack.totalCount) : 0
                            radius: height / 2
                            color: "#3b82f6"
                        }
                        Controls.Label {
                            anchors.centerIn: parent
                            text: previewProgressTrack.totalCount > 0
                                    ? qsTr("%1 / %2 unlocked")
                                      .arg(previewProgressTrack.unlockedCount)
                                      .arg(previewProgressTrack.totalCount)
                                    : qsTr("%1 unlocked · total unavailable")
                                      .arg(previewProgressTrack.unlockedCount)
                            font.pixelSize: 10
                            color: Kirigami.Theme.textColor
                        }
                    }

                    RowLayout {
                        Layout.fillWidth: true
                        Layout.minimumHeight: 84
                        spacing: 16
                        AchievementIcon {
                            objectName: "featuredAchievementIcon"
                            Layout.preferredWidth: 56
                            Layout.preferredHeight: 56
                            achievement: page.featuredAchievement()
                            HoverHandler { id: featuredAchievementHover }
                            WideToolTip {
                                objectName: "featuredAchievementTooltip"
                                text: page.achievementTooltip(page.featuredAchievement())
                                visible: featuredAchievementHover.hovered && !!page.featuredAchievement()
                            }
                        }
                        ColumnLayout {
                            Layout.fillWidth: true
                            Layout.minimumWidth: 0
                            spacing: 1
                            Controls.Label {
                                Layout.fillWidth: true
                                text: page.featuredAchievement()
                                        ? (page.featuredAchievement().unlocked
                                           ? page.featuredAchievement().display_name ||
                                             page.featuredAchievement().achievement_key
                                           : qsTr("Locked · %1")
                                             .arg(page.featuredAchievement().display_name ||
                                                  page.featuredAchievement().achievement_key ||
                                             qsTr("Achievement")))
                                        : (page.hasAchievementData()
                                           ? qsTr("No achievements unlocked yet")
                                           : qsTr("Achievement details unavailable"))
                                font.bold: true
                                font.pixelSize: 12
                                elide: Text.ElideRight
                                maximumLineCount: 1
                            }
                            Controls.Label {
                                Layout.fillWidth: true
                                text: page.featuredAchievement()
                                        ? page.featuredAchievement().description || ""
                                        : (page.hasAchievementData()
                                           ? qsTr("Locked achievements appear below")
                                           : qsTr("Restart the service after updating to load them"))
                                font.pixelSize: 10
                                color: page.featuredAchievement() || page.hasAchievementData()
                                    ? Kirigami.Theme.disabledTextColor : Kirigami.Theme.neutralTextColor
                                elide: Text.ElideRight
                                maximumLineCount: 2
                            }
                        }
                    }

                    GridLayout {
                        id: achievementPreviewGrid
                        Layout.fillWidth: true
                        Layout.fillHeight: true
                        columns: 4
                        rowSpacing: 2
                        columnSpacing: 3
                        Repeater {
                            model: page.previewAchievements()
                            delegate: Controls.Button {
                                id: previewIconDelegate
                                required property var modelData
                                required property int index
                                objectName: "achievementPreviewIcon" + index
                                Layout.fillWidth: true
                                Layout.preferredHeight: 50
                                padding: 2
                                hoverEnabled: true
                                Accessible.name: page.achievementTooltip(previewIconDelegate.modelData)
                                onClicked: achievementsDialog.open()
                                background: Rectangle {
                                    radius: 6
                                    color: previewIconDelegate.modelData.unlocked && previewIconDelegate.hovered
                                            ? Qt.rgba(0.13, 0.48, 0.95, 0.2)
                                            : "transparent"
                                }
                                contentItem: Item {
                                    AchievementIcon {
                                        objectName: "previewAchievementIconImage"
                                        anchors.centerIn: parent
                                        width: Math.min(48, parent.width, parent.height)
                                        height: width
                                        achievement: previewIconDelegate.modelData
                                    }
                                }
                                WideToolTip {
                                    objectName: "previewAchievementTooltip"
                                    text: page.achievementTooltip(previewIconDelegate.modelData)
                                    visible: previewIconDelegate.hovered
                                }
                            }
                        }
                    }
                }
            }
        }
        Kirigami.InlineMessage {
            objectName: "gameDetailError"
            Layout.fillWidth: true
            visible: page.client && page.client.error_message.length > 0
            text: page.client ? page.client.error_message : ""
            type: Kirigami.MessageType.Error
        }

        SectionDivider { objectName: "heroDivider" }
        SectionHeading { heading: qsTr("Sessions and sync"); symbol: "view-history" }
        Controls.Label {
            objectName: "sessionsSyncSummary"
            Layout.fillWidth: true
            text: page.detail
                    ? qsTr("%1 sessions · %2 pending sessions · %3 pending achievements · sync %4")
                      .arg(page.detail.session_count || 0)
                      .arg(page.detail.pending_sessions || 0)
                      .arg(page.detail.pending_achievements || 0)
                      .arg(page.detail.sync_state || "idle")
                    : ""
            wrapMode: Text.WordWrap
            color: Kirigami.Theme.disabledTextColor
        }
        Controls.Label {
            textFormat: Text.PlainText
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
                color: modelData.synced ? Kirigami.Theme.disabledTextColor : Kirigami.Theme.neutralTextColor
                Layout.fillWidth: true
                elide: Text.ElideRight
            }
        }
        Controls.Button {
            id: exportSessionsButton
            objectName: "exportSessionsButton"
            text: qsTr("Export sessions…")
            icon.name: "document-export-symbolic"
            enabled: !!page.detail.summary
            WideToolTip {
                text: qsTr("Export this game's play sessions and achievement unlocks to a file for another Krotrek")
                visible: exportSessionsButton.hovered
                preferredWidth: 280
            }
            onClicked: page.exportSessionsRequested(page.detail.summary.app_id)
        }

        SectionDivider { objectName: "sessionsDivider" }
        SectionHeading { heading: qsTr("Executable binding"); symbol: "application-x-executable" }
        Controls.Label {
            textFormat: Text.PlainText
            objectName: "executableBindingSummary"
            Layout.fillWidth: true
            wrapMode: Text.WrapAnywhere
            text: page.detail.profile && page.detail.profile.matchers &&
                    page.detail.profile.matchers.length > 0
                    ? qsTr("Bound to %1").arg(page.detail.profile.matchers[0].executable)
                    : qsTr("No executable bound yet. Choose one below or bind a running process.")
            color: page.detail.profile && page.detail.profile.matchers &&
                    page.detail.profile.matchers.length > 0 ? Kirigami.Theme.disabledTextColor : Kirigami.Theme.neutralTextColor
        }
        Controls.Label {
            objectName: "bindingMethodSummary"
            visible: page.executableBound()
            Layout.fillWidth: true
            text: qsTr("Binding completed using %1").arg(page.bindingMethodText(page.detail.binding_method))
            wrapMode: Text.WordWrap
            color: Kirigami.Theme.positiveTextColor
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
                objectName: "processPicker"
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

        SectionDivider { objectName: "bindingDivider" }
        SectionHeading { heading: qsTr("Runtime sources"); symbol: "utilities-system-monitor" }
        Controls.Label {
            objectName: "runtimeInspectionSummary"
            visible: page.gamePathDraft.length > 0 || page.folderInspectionError.length > 0
            Layout.fillWidth: true
            text: qsTr("Install inspection · %1").arg(page.inspectionSummary())
            wrapMode: Text.WordWrap
            color: page.folderInspectionError.length
                    ? Kirigami.Theme.negativeTextColor : Kirigami.Theme.disabledTextColor
            font.pixelSize: 11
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
                color: Kirigami.Theme.disabledTextColor
                font.pixelSize: 11
            }
        }
        Repeater {
            model: page.detail.sources || []
            delegate: ColumnLayout {
                id: runtimeSource
                objectName: "runtimeSource"
                required property var modelData
                Layout.fillWidth: true
                spacing: 6
                Controls.Label {
                    text: (runtimeSource.modelData.kind || "?") + " · " +
                            (runtimeSource.modelData.health || "?")
                    font.bold: true
                }
                RowLayout {
                    Layout.fillWidth: true
                    spacing: Kirigami.Units.smallSpacing
                    Rectangle {
                        objectName: "runtimeSourceDirBadge"
                        Layout.preferredWidth: runtimeDirText.implicitWidth + 16
                        Layout.preferredHeight: 22
                        radius: height / 2
                        color: "#315a45"
                        Controls.Label {
                            id: runtimeDirText
                            anchors.centerIn: parent
                            text: qsTr("DIR")
                            font.pixelSize: 10
                            font.bold: true
                            color: "#f1faf2"
                        }
                    }
                    Controls.Label {
                        textFormat: Text.PlainText
                        objectName: "runtimeSourcePath"
                        Layout.fillWidth: true
                        Layout.minimumWidth: 0
                        text: runtimeSource.modelData.state_path || qsTr("Not set")
                        wrapMode: Text.WrapAnywhere
                        color: Kirigami.Theme.disabledTextColor
                    }
                }
                Controls.Label {
                    textFormat: Text.PlainText
                    visible: !!runtimeSource.modelData.last_error
                    Layout.fillWidth: true
                    text: runtimeSource.modelData.last_error || ""
                    wrapMode: Text.WordWrap
                    color: Kirigami.Theme.negativeTextColor
                }
            }
        }

        SectionDivider { objectName: "runtimeDivider" }
        SectionHeading {
            objectName: "gameInstallFolderHeading"
            heading: qsTr("Game install folder")
            symbol: "folder"
        }
        RowLayout {
            Layout.fillWidth: true
            spacing: Kirigami.Units.smallSpacing
            Rectangle {
                Layout.preferredWidth: dirBadgeText.implicitWidth + 16
                Layout.preferredHeight: 22
                radius: height / 2
                color: "#315a45"
                Controls.Label {
                    id: dirBadgeText
                    anchors.centerIn: parent
                    text: qsTr("DIR")
                    font.pixelSize: 10
                    font.bold: true
                    color: "#f1faf2"
                }
            }
            Controls.Label {
                id: installPathLabel
                objectName: "gameInstallFolderPath"
                Layout.fillWidth: true
                Layout.minimumWidth: 0
                text: page.gamePathDraft.length ? page.gamePathDraft : qsTr("Not set")
                elide: Text.ElideMiddle
                color: page.gamePathDraft.length
                        ? Kirigami.Theme.textColor : Kirigami.Theme.disabledTextColor
                HoverHandler { id: installPathHover }
                Controls.ToolTip.text: page.installPathTooltip()
                Controls.ToolTip.visible: installPathHover.hovered
            }
            Controls.Button {
                id: browseGameFolderButton
                objectName: "browseGameFolderButton"
                text: qsTr("Browse")
                icon.name: "folder-open"
                onClicked: gameFolderDialog.open()
            }
        }

    }

    Controls.Dialog {
        id: achievementsDialog
        objectName: "achievementsDialog"
        parent: page.appWindow && page.appWindow.contentItem
                ? page.appWindow.contentItem : page
        width: Math.max(1, 0.7 * Math.min(820, (parent ? parent.width : 820) - 32))
        height: Math.max(1, 0.75 * Math.min(620, (parent ? parent.height : 620) - 32))
        x: (parent.width - width) / 2
        y: (parent.height - height) / 2
        modal: true
        padding: Kirigami.Units.gridUnit
        spacing: 0
        closePolicy: Controls.Popup.CloseOnEscape
        onRejected: close()
        background: Rectangle {
            id: achievementsDialogBackground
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
            implicitHeight: achievementsHeaderRow.implicitHeight + Kirigami.Units.gridUnit
            RowLayout {
                id: achievementsHeaderRow
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.top: parent.top
                anchors.leftMargin: Kirigami.Units.gridUnit
                anchors.rightMargin: Kirigami.Units.gridUnit
                anchors.topMargin: Kirigami.Units.gridUnit
                spacing: Kirigami.Units.smallSpacing
                Kirigami.Heading {
                    textFormat: Text.PlainText
                    Layout.fillWidth: true
                    Layout.minimumWidth: 0
                    text: page.detail.summary
                            ? page.detail.summary.title || qsTr("Achievements")
                            : qsTr("Achievements")
                    level: 2
                    elide: Text.ElideRight
                }
                Controls.ToolButton {
                    objectName: "closeAchievementsDialog"
                    icon.name: "window-close"
                    Accessible.name: qsTr("Close")
                    onClicked: achievementsDialog.close()
                }
            }
        }
        onOpened: achievementsScroll.contentItem.contentY = 0
        contentItem: Controls.ScrollView {
            id: achievementsScroll
            objectName: "achievementsDialogScrollView"
            clip: true
            contentWidth: availableWidth
            Controls.ScrollBar.vertical.policy: Controls.ScrollBar.AsNeeded
            ColumnLayout {
                width: parent.width
                spacing: Kirigami.Units.largeSpacing
                Controls.Label {
                    objectName: "achievementListEmpty"
                    visible: page.hasAchievementData() &&
                            page.sortedAchievements().length === 0
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    text: page.detail.summary && page.detail.summary.cached_catalog
                            ? qsTr("No achievements are listed in the cached catalog.")
                            : qsTr("No achievement catalog is available yet.")
                    color: Kirigami.Theme.disabledTextColor
                }

                RowLayout {
                    Layout.fillWidth: true
                    spacing: Kirigami.Units.smallSpacing
                    Controls.Label {
                        Layout.fillWidth: true
                        text: page.detail.summary
                                ? (Number(page.detail.summary.total_achievements) > 0
                                   ? qsTr("%1 of %2 achievements unlocked")
                                     .arg(page.detail.summary.unlocked_achievements || 0)
                                     .arg(page.detail.summary.total_achievements)
                                   : qsTr("%1 unlocked · total unavailable")
                                     .arg(page.detail.summary.unlocked_achievements || 0))
                                : qsTr("Achievements")
                        font.bold: true
                    }
                    Controls.Label {
                        visible: !!(page.detail.summary &&
                                    Number(page.detail.summary.total_achievements) > 0)
                        text: page.detail.summary
                                ? qsTr("%1%").arg(page.achievementPercentage())
                                : ""
                        font.bold: true
                    }
                }
                Rectangle {
                    id: dialogProgressTrack
                    Layout.fillWidth: true
                    Layout.preferredHeight: 14
                    radius: height / 2
                    clip: true
                    color: Kirigami.Theme.alternateBackgroundColor
                    visible: !!(page.detail.summary &&
                                Number(page.detail.summary.total_achievements) > 0)
                    Rectangle {
                        anchors.left: parent.left
                        anchors.top: parent.top
                        anchors.bottom: parent.bottom
                        width: dialogProgressTrack.visible
                                ? dialogProgressTrack.width *
                                  Math.min(1, (Number(page.detail.summary.unlocked_achievements) || 0) /
                                           Number(page.detail.summary.total_achievements))
                                : 0
                        radius: height / 2
                        color: "#3b82f6"
                    }
                }

                Controls.Label {
                    objectName: "achievementDetailsUnavailable"
                    visible: !page.hasAchievementData()
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    text: qsTr("Achievement details are unavailable. Restart the service after updating to load the catalog.")
                    color: Kirigami.Theme.neutralTextColor
                }

                Kirigami.Heading {
                    text: qsTr("Achieved")
                    level: 3
                    visible: page.hasAchievementData() &&
                            page.sortedAchievements().length > 0
                }
                Controls.Label {
                    visible: page.hasAchievementData() &&
                            page.sortedAchievements().length > 0 &&
                            page.unlockedAchievements().length === 0
                    text: qsTr("No achievements unlocked yet.")
                    Layout.fillWidth: true
                    color: Kirigami.Theme.disabledTextColor
                }
                Repeater {
                    model: page.unlockedAchievements()
                    delegate: AchievementRow {
                        required property var modelData
                        objectName: "unlockedAchievementRow"
                        achievement: modelData
                    }
                }

                Kirigami.Heading {
                    text: qsTr("Locked")
                    level: 3
                    visible: page.hasAchievementData() &&
                            page.sortedAchievements().length > 0
                }
                Controls.Label {
                    visible: page.hasAchievementData() &&
                            page.sortedAchievements().length > 0 &&
                            page.lockedAchievements().length === 0
                    text: qsTr("No locked achievements.")
                    Layout.fillWidth: true
                    color: Kirigami.Theme.disabledTextColor
                }
                Repeater {
                    model: page.lockedAchievements()
                    delegate: AchievementRow {
                        required property var modelData
                        objectName: "lockedAchievementRow"
                        achievement: modelData
                    }
                }

            }
        }
    }

    Controls.Dialog {
        id: removeDialog
        objectName: "removeGameDialog"
        parent: page.appWindow && page.appWindow.contentItem
                ? page.appWindow.contentItem : page
        width: Math.min(480, parent.width * 0.8)
        height: Math.min(implicitHeight, parent.height * 0.8)
        x: (parent.width - width) / 2
        y: (parent.height - height) / 2
        title: qsTr("Remove from Library?")
        modal: true
        standardButtons: Controls.Dialog.Cancel | Controls.Dialog.Ok
        onAccepted: {
            if (page.client.remove_profile(page.profileId))
                page.backToLibrary()
        }
        Controls.Label {
            width: removeDialog.availableWidth
            wrapMode: Text.WordWrap
            text: qsTr("Local playtime, achievement history, metadata, artwork, and cached catalogs will be deleted. The game installation, prefix, runtime saves, and emulator files will not be changed.")
        }
    }
}
