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
    readonly property bool krollectConfigured: !!client && client.krollect_configured
    readonly property bool syncShown: krollectConfigured && client.auto_sync
    signal backToLibrary()
    signal exportSessionsRequested(string appId)
    title: detail.profile ? detail.profile.display_name : qsTr("Game details")
    leftPadding: 0
    rightPadding: 0
    topPadding: 0
    bottomPadding: 0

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
    function sessionDate(value) {
        var date = new Date(Date.parse(value || ""))
        return isNaN(date.getTime()) ? String(value || "")
            : Qt.formatDateTime(date, "MMM d, yyyy · hh:mm")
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
    // Up to `limit` (8 by default) achievements after the featured one:
    // unlocked first, then locked ones when that is allowed.
    function previewAchievements(limit) {
        var count = limit || 8
        var unlocked = unlockedAchievements()
        var locked = lockedAchievements()
        if (!unlocked.length)
            return previewLockedFallback ? locked.slice(1, 1 + count) : []
        var preview = unlocked.slice(1, 1 + count)
        if (previewLockedFallback && preview.length < count)
            preview = preview.concat(locked.slice(0, count - preview.length))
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
                      "cover_path", "hero_path", "artwork_version", "catalog_refreshed_at"]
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
                    font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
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
                    font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
                    color: Kirigami.Theme.disabledTextColor
                }
                Controls.Label {
                    text: page.achievementDate(achievementRow.achievement)
                    font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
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
                height: Math.max(22, percentageText.implicitHeight + 6)
                Rectangle {
                    objectName: "globalAchievementPercentageBadge"
                    anchors.right: parent.right
                    width: percentageText.implicitWidth + 14
                    height: parent.height
                    radius: height / 2
                    color: "#315a45"
                    Controls.Label {
                        id: percentageText
                        anchors.centerIn: parent
                        text: page.globalPercentage(achievementRow.achievement)
                        font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.8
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
        implicitWidth: chipRow.implicitWidth
        implicitHeight: Math.max(20, chipRow.implicitHeight)
        HoverHandler { id: chipHover }
        RowLayout {
            id: chipRow
            anchors.centerIn: parent
            spacing: 4
            Rectangle {
                Layout.preferredWidth: 8
                Layout.preferredHeight: 8
                radius: width / 2
                color: healthChip.healthy ? Kirigami.Theme.positiveTextColor
                    : (healthChip.attention ? Kirigami.Theme.neutralTextColor
                                            : Kirigami.Theme.negativeTextColor)
            }
            Controls.Label {
                text: healthChip.label
                font.pointSize: Kirigami.Theme.defaultFont.pointSize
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

    Item {
        id: pageContent
        width: page.availableWidth
        implicitHeight: content.implicitHeight + 2 * content.anchors.margins

        // The game's hero, or else its poster, as a faded backdrop behind the
        // header: it fades out toward the title on the left and into the page
        // below.
        Item {
            id: backdrop
            objectName: "gameBackdrop"
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.top: parent.top
            readonly property real headerHeight: content.anchors.margins + headerColumn.y + headerColumn.height
                                                 + Kirigami.Units.gridUnit * 5
            // Heroes are about 3:1; a taller backdrop would show only a thin slice.
            height: backdropImage.hero ? Math.min(headerHeight, width / 2) : headerHeight
            visible: backdropImage.status === Image.Ready
            clip: true
            Image {
                id: backdropImage
                readonly property var summary: page.detail.summary || ({})
                readonly property bool hero: !!summary.hero_path
                readonly property string path: summary.hero_path || summary.poster_path
                                               || summary.cover_path || ""
                anchors.top: parent.top
                anchors.right: parent.right
                width: hero ? parent.width : Math.max(parent.width * 0.72, height / 1.5)
                height: parent.height
                // Refreshed artwork keeps its path; the version makes Qt load the new file.
                source: path ? page.localUrl(path) + "?v=" + (summary.artwork_version || 0) : ""
                // A hero is wider than the header, so its height limits the detail.
                sourceSize: hero ? Qt.size(0, 800) : Qt.size(1000, 0)
                fillMode: Image.PreserveAspectCrop
                verticalAlignment: Image.AlignTop
                asynchronous: true
                opacity: 0.85
            }
            Rectangle {
                anchors.fill: backdropImage
                gradient: Gradient {
                    orientation: Gradient.Horizontal
                    GradientStop { position: 0.0; color: Kirigami.Theme.backgroundColor }
                    // A hero also lies behind the title and stats, so it fades more.
                    GradientStop { position: 0.3; color: Qt.alpha(Kirigami.Theme.backgroundColor, backdropImage.hero ? 0.85 : 0.7) }
                    GradientStop { position: 0.65; color: Qt.alpha(Kirigami.Theme.backgroundColor, backdropImage.hero ? 0.45 : 0.2) }
                    GradientStop { position: 1.0; color: "transparent" }
                }
            }
            Rectangle {
                anchors.fill: parent
                gradient: Gradient {
                    GradientStop { position: 0.0; color: Qt.alpha(Kirigami.Theme.backgroundColor, 0.1) }
                    GradientStop { position: 0.55; color: Qt.alpha(Kirigami.Theme.backgroundColor, 0.3) }
                    GradientStop { position: 0.85; color: Qt.alpha(Kirigami.Theme.backgroundColor, 0.85) }
                    GradientStop { position: 1.0; color: Kirigami.Theme.backgroundColor }
                }
            }
            // The window frame leaves a strip above and to the right of the page,
            // where the artwork would end in a hard line.  Fade it out there;
            // the top fade stays at the visible edge while the page scrolls.
            Rectangle {
                objectName: "backdropTopFade"
                anchors.left: parent.left
                anchors.right: parent.right
                y: Math.max(0, page.flickable.contentY)
                height: Kirigami.Units.gridUnit * 4
                gradient: Gradient {
                    GradientStop { position: 0.0; color: Kirigami.Theme.backgroundColor }
                    GradientStop { position: 0.25; color: Qt.alpha(Kirigami.Theme.backgroundColor, 0.7) }
                    GradientStop { position: 0.6; color: Qt.alpha(Kirigami.Theme.backgroundColor, 0.2) }
                    GradientStop { position: 1.0; color: Qt.alpha(Kirigami.Theme.backgroundColor, 0) }
                }
            }
            Rectangle {
                objectName: "backdropRightFade"
                anchors.top: parent.top
                anchors.bottom: parent.bottom
                anchors.right: parent.right
                width: Kirigami.Units.gridUnit * 3
                gradient: Gradient {
                    orientation: Gradient.Horizontal
                    GradientStop { position: 0.0; color: Qt.alpha(Kirigami.Theme.backgroundColor, 0) }
                    GradientStop { position: 0.4; color: Qt.alpha(Kirigami.Theme.backgroundColor, 0.2) }
                    GradientStop { position: 0.75; color: Qt.alpha(Kirigami.Theme.backgroundColor, 0.7) }
                    GradientStop { position: 1.0; color: Kirigami.Theme.backgroundColor }
                }
            }
        }

        ColumnLayout {
            id: content
            readonly property bool wide: width >= 860
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.top: parent.top
            anchors.margins: Kirigami.Units.gridUnit * 1.5
            spacing: Kirigami.Units.gridUnit

            // The achievement panel stays below the header at every window
            // width, so resizing never moves it to another place.
            ColumnLayout {
                id: headerColumn
                Layout.fillWidth: true
                spacing: Kirigami.Units.gridUnit

                ColumnLayout {
                    objectName: "gameDetailsBox"
                    Layout.fillWidth: true
                    Layout.minimumWidth: 0
                    spacing: 14

                    // Rows here wrap rather than widen the page in a narrow window.
                    Flow {
                        Layout.fillWidth: true
                        spacing: 10
                        Controls.Label {
                            objectName: "gameAppIdValue"
                            height: trackingSwitch.height
                            verticalAlignment: Text.AlignVCenter
                            text: page.detail.summary ? qsTr("Steam · AppID %1").arg(page.detail.summary.app_id) : ""
                            font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.85
                            font.weight: Font.DemiBold
                            font.letterSpacing: 1.4
                            font.capitalization: Font.AllUppercase
                            color: Kirigami.Theme.disabledTextColor
                        }
                        RowLayout {
                            visible: !!page.detail.summary && page.detail.summary.running
                            height: trackingSwitch.height
                            spacing: 5
                            Rectangle {
                                Layout.preferredWidth: 7
                                Layout.preferredHeight: 7
                                radius: 4
                                color: Kirigami.Theme.positiveTextColor
                            }
                            Controls.Label {
                                text: qsTr("Playing now")
                                font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
                                font.weight: Font.DemiBold
                                color: Kirigami.Theme.positiveTextColor
                            }
                        }
                        Controls.Switch {
                            id: trackingSwitch
                            objectName: "trackingSwitch"
                            text: checked ? qsTr("Tracking") : qsTr("Not tracking")
                            Accessible.name: qsTr("Game tracking")
                            font.pointSize: Kirigami.Theme.defaultFont.pointSize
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
                        }
                    }
                    Controls.Label {
                        objectName: "gameTitle"
                        Layout.fillWidth: true
                        Layout.minimumWidth: 0
                        textFormat: Text.PlainText
                        text: page.detail.summary ? page.detail.summary.title || qsTr("Game details") : qsTr("Loading game…")
                        font.pointSize: Kirigami.Theme.defaultFont.pointSize * (content.width < 480 ? 1.95 : 2.55)
                        font.weight: Font.Bold
                        wrapMode: Text.Wrap
                        maximumLineCount: 2
                        elide: Text.ElideRight
                        lineHeight: 1.05
                    }

                    Flow {
                        objectName: "gameStats"
                        Layout.fillWidth: true
                        Layout.topMargin: 4
                        spacing: Kirigami.Units.gridUnit * 2
                        StatBlock {
                            objectName: "gamePlaytimePill"
                            label: qsTr("Playtime")
                            value: page.detail.summary
                                ? page.playtime(page.detail.summary.total_playtime_seconds) : page.playtime(0)
                        }
                        StatBlock {
                            objectName: "lastPlayedPill"
                            label: qsTr("Last played")
                            value: page.relativeDate(page.detail.last_played_at)
                            tip: page.lastPlayedTooltip()
                            muted: isNaN(Date.parse(page.detail.last_played_at || ""))
                        }
                        StatBlock {
                            objectName: "achievementStat"
                            label: qsTr("Achievements")
                            value: page.detail.summary && Number(page.detail.summary.total_achievements) > 0
                                ? qsTr("%1 / %2").arg(page.detail.summary.unlocked_achievements || 0)
                                    .arg(page.detail.summary.total_achievements)
                                : qsTr("%1").arg(page.detail.summary ? page.detail.summary.unlocked_achievements || 0 : 0)
                            suffix: page.detail.summary && Number(page.detail.summary.total_achievements) > 0
                                ? qsTr("%1%").arg(page.achievementPercentage()) : ""
                        }
                    }

                    Flow {
                        objectName: "gameStatusItems"
                        Layout.fillWidth: true
                        spacing: 14
                        HealthChip {
                            objectName: "executableStatus"
                            label: qsTr("Executable")
                            healthy: page.executableBound()
                            attention: true
                            details: healthy ? qsTr("Bound") : qsTr("Not bound yet")
                        }
                        HealthChip {
                            objectName: "runtimeStatus"
                            label: qsTr("Achievement file")
                            healthy: page.runtimeHealthy()
                            details: healthy ? qsTr("Healthy")
                                : qsTr("State: %1").arg(page.detail.summary ? page.detail.summary.source_health : "?")
                        }
                        HealthChip {
                            objectName: "installDirectoryStatus"
                            label: qsTr("Install folder")
                            healthy: page.installDirectorySet()
                            attention: true
                            details: page.installPathTooltip()
                        }
                        HealthChip {
                            objectName: "catalogStatus"
                            label: qsTr("Catalog")
                            healthy: !!page.detail.summary && page.detail.summary.cached_catalog
                            attention: true
                            details: healthy ? qsTr("Achievement list cached") : qsTr("Achievement list pending")
                        }
                    }
                }

                Controls.ItemDelegate {
                    id: achievementPanel
                    objectName: "achievementPreviewPanel"
                    Layout.fillWidth: true
                    leftPadding: 18
                    rightPadding: 18
                    topPadding: 16
                    bottomPadding: 18
                    leftInset: 0
                    rightInset: 0
                    topInset: 0
                    bottomInset: 0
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
                    background: Kirigami.ShadowedRectangle {
                        radius: 16
                        color: Qt.alpha(Kirigami.Theme.backgroundColor,
                                        achievementPanel.hovered || achievementPanel.visualFocus ? 0.9 : 0.78)
                        border.width: 1
                        border.color: achievementPanel.hovered || achievementPanel.visualFocus
                            ? Kirigami.Theme.highlightColor : Qt.alpha(Kirigami.Theme.textColor, 0.12)
                        shadow.size: 24
                        shadow.yOffset: 6
                        shadow.color: Qt.rgba(0, 0, 0, 0.25)
                    }
                    contentItem: ColumnLayout {
                        spacing: 12
                        RowLayout {
                            Layout.fillWidth: true
                            Controls.Label {
                                Layout.fillWidth: true
                                text: qsTr("Achievements")
                                font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.85
                                font.weight: Font.DemiBold
                                font.letterSpacing: 1.4
                                font.capitalization: Font.AllUppercase
                                color: Kirigami.Theme.disabledTextColor
                            }
                            Controls.Label {
                                text: qsTr("View all")
                                font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
                                color: Kirigami.Theme.highlightColor
                            }
                            Kirigami.Icon {
                                source: "go-next"
                                Layout.preferredWidth: 12
                                Layout.preferredHeight: 12
                                color: Kirigami.Theme.highlightColor
                            }
                        }
                        Rectangle {
                            id: previewProgressTrack
                            objectName: "achievementPreviewProgress"
                            Layout.fillWidth: true
                            Layout.preferredHeight: 6
                            radius: 3
                            color: Qt.alpha(Kirigami.Theme.textColor, 0.1)
                            property int unlockedCount: page.detail.summary
                                    ? Number(page.detail.summary.unlocked_achievements) || 0 : 0
                            property int totalCount: page.detail.summary
                                    ? Number(page.detail.summary.total_achievements) || 0 : 0
                            Rectangle {
                                anchors.left: parent.left
                                anchors.top: parent.top
                                anchors.bottom: parent.bottom
                                width: previewProgressTrack.totalCount > 0
                                        ? Math.max(parent.height, previewProgressTrack.width *
                                          Math.min(1, previewProgressTrack.unlockedCount /
                                                   previewProgressTrack.totalCount)) : 0
                                visible: previewProgressTrack.unlockedCount > 0
                                radius: 3
                                color: Kirigami.Theme.highlightColor
                            }
                        }

                        // A wide panel gives the latest unlock its left half and
                        // fills the right half with two rows of icons; a narrow one
                        // stacks them.  Only the Minimal layout gets that narrow:
                        // the smallest Classic and Modern windows leave 480.
                        GridLayout {
                            id: achievementBody
                            objectName: "achievementPanelBody"
                            readonly property bool split: achievementPanel.availableWidth >= 460
                            readonly property real half: (achievementPanel.availableWidth - columnSpacing) / 2
                            Layout.fillWidth: true
                            columns: split ? 2 : 1
                            columnSpacing: 18
                            rowSpacing: 12

                            Rectangle {
                                id: featuredTile
                                objectName: "featuredAchievementTile"
                                Layout.preferredWidth: achievementBody.split ? achievementBody.half : -1
                                Layout.fillWidth: !achievementBody.split
                                Layout.fillHeight: true
                                Layout.minimumHeight: featuredRow.implicitHeight + 2 * featuredRow.anchors.margins
                                radius: 12
                                color: Qt.alpha(Kirigami.Theme.textColor, 0.04)
                                border.color: Qt.alpha(Kirigami.Theme.textColor, 0.07)

                                RowLayout {
                                    id: featuredRow
                                    anchors.fill: parent
                                    anchors.margins: 10
                                    spacing: 12
                                    AchievementIcon {
                                        id: featuredIcon
                                        objectName: "featuredAchievementIcon"
                                        // As tall as the icon grid beside it, within reason,
                                        // and leaving most of the tile to the text.
                                        readonly property real side: achievementBody.split && achievementGrid.visible
                                            ? Math.max(58, Math.min(86, achievementBody.half * 0.24,
                                                                    achievementGrid.height - 2 * featuredRow.anchors.margins))
                                            : 58
                                        Layout.preferredWidth: side
                                        Layout.preferredHeight: side
                                        Layout.alignment: Qt.AlignVCenter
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
                                        Layout.alignment: Qt.AlignVCenter
                                        spacing: 2
                                        Controls.Label {
                                            Layout.fillWidth: true
                                            visible: !!page.featuredAchievement()
                                            text: page.featuredAchievement() && page.featuredAchievement().unlocked
                                                ? qsTr("Latest unlock") : qsTr("Up next")
                                            font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.78
                                            font.weight: Font.DemiBold
                                            font.letterSpacing: 1.2
                                            font.capitalization: Font.AllUppercase
                                            color: Kirigami.Theme.highlightColor
                                        }
                                        Controls.Label {
                                            Layout.fillWidth: true
                                            textFormat: Text.PlainText
                                            text: page.featuredAchievement()
                                                    ? page.featuredAchievement().display_name ||
                                                      page.featuredAchievement().achievement_key ||
                                                      qsTr("Achievement")
                                                    : (page.hasAchievementData()
                                                       ? qsTr("No achievements unlocked yet")
                                                       : qsTr("Achievement details unavailable"))
                                            font.pointSize: Kirigami.Theme.defaultFont.pointSize * 1.05
                                            font.bold: true
                                            wrapMode: Text.Wrap
                                            elide: Text.ElideRight
                                            maximumLineCount: 2
                                        }
                                        Controls.Label {
                                            Layout.fillWidth: true
                                            textFormat: Text.PlainText
                                            text: page.featuredAchievement()
                                                    ? page.featuredAchievement().description || ""
                                                    : (page.hasAchievementData()
                                                       ? qsTr("Your first unlock will show here")
                                                       : qsTr("Restart the service after updating to load them"))
                                            visible: text.length > 0
                                            font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.92
                                            color: page.featuredAchievement() || page.hasAchievementData()
                                                ? Kirigami.Theme.disabledTextColor : Kirigami.Theme.neutralTextColor
                                            wrapMode: Text.Wrap
                                            elide: Text.ElideRight
                                            maximumLineCount: 3
                                        }
                                        // When it was unlocked and how many players have it,
                                        // shortened where the tile is narrow.
                                        Controls.Label {
                                            id: featuredMeta
                                            objectName: "featuredAchievementMeta"
                                            Layout.fillWidth: true
                                            Layout.topMargin: 1
                                            readonly property var item: page.featuredAchievement()
                                            readonly property string date: page.achievementDate(item)
                                            readonly property string rate: page.globalPercentage(item)
                                            readonly property string full: rate === "—" ? date
                                                : qsTr("%1 · %2 of players").arg(date).arg(rate)
                                            readonly property real room:
                                                (achievementBody.split ? achievementBody.half : achievementPanel.availableWidth)
                                                - 2 * featuredRow.anchors.margins - featuredRow.spacing - featuredIcon.side
                                            visible: !!item && !!item.unlocked
                                            text: rate === "—" || featuredMetaMetrics.advanceWidth(full) <= room
                                                ? full : qsTr("%1 · %2").arg(date).arg(rate)
                                            elide: Text.ElideRight
                                            font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.82
                                            color: Kirigami.Theme.disabledTextColor
                                            FontMetrics { id: featuredMetaMetrics; font: featuredMeta.font }
                                        }
                                    }
                                }
                            }

                            Grid {
                                id: achievementGrid
                                objectName: "achievementPreviewGrid"
                                // Split, icons stay between 44 and 61 px: a wider
                                // half gets more of them (at least four a row)
                                // rather than bigger ones.  The gaps between columns
                                // take up what is left so each row spans its space.
                                readonly property real space: achievementBody.split
                                    ? achievementBody.half : achievementPanel.availableWidth
                                readonly property int perRow: achievementBody.split
                                    ? Math.max(4, Math.floor((space + 8) / (52 + 8)))
                                    : Math.max(2, Math.floor((space + 8) / (44 + 8)))
                                readonly property int iconSize: achievementBody.split
                                    ? Math.min(61, Math.floor((space - (perRow - 1) * 8) / perRow * 0.9))
                                    : 40
                                readonly property var items: page.previewAchievements(perRow * 2)
                                Layout.preferredWidth: achievementBody.split ? achievementBody.half : -1
                                Layout.alignment: achievementBody.split ? (Qt.AlignVCenter | Qt.AlignRight) : Qt.AlignLeft
                                visible: items.length > 0
                                columns: perRow
                                rowSpacing: 8
                                columnSpacing: (space - perRow * iconSize) / (perRow - 1)
                                Repeater {
                                    model: achievementGrid.items
                                    delegate: Controls.Button {
                                        id: previewIconDelegate
                                        required property var modelData
                                        required property int index
                                        objectName: "achievementPreviewIcon" + index
                                        width: achievementGrid.iconSize
                                        height: achievementGrid.iconSize
                                        padding: 0
                                        hoverEnabled: true
                                        Accessible.name: page.achievementTooltip(previewIconDelegate.modelData)
                                        onClicked: achievementsDialog.open()
                                        background: null
                                        contentItem: Item {
                                            AchievementIcon {
                                                objectName: "previewAchievementIconImage"
                                                anchors.centerIn: parent
                                                // Room for the hover zoom inside the cell.
                                                width: Math.round(Math.min(parent.width, parent.height) * 0.92)
                                                height: width
                                                achievement: previewIconDelegate.modelData
                                                scale: previewIconDelegate.hovered ? 1.08 : 1
                                                Behavior on scale { NumberAnimation { duration: 150 } }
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
            }

            Kirigami.InlineMessage {
                objectName: "importedOnlyMessage"
                Layout.fillWidth: true
                type: Kirigami.MessageType.Information
                visible: !!page.detail.profile
                    && (!page.detail.profile.sources || page.detail.profile.sources.length === 0)
                    && !page.detail.profile.runtime_state_path
                    && !!page.detail.imported_only
                text: qsTr("Not found on this system — history was imported. Discovery attaches it automatically if the game is installed later.")
            }
            Kirigami.InlineMessage {
                objectName: "gameDetailError"
                Layout.fillWidth: true
                visible: page.client && page.client.error_message.length > 0
                text: page.client ? page.client.error_message : ""
                type: Kirigami.MessageType.Error
            }
            Kirigami.InlineMessage {
                objectName: "metadataError"
                Layout.fillWidth: true
                visible: !!page.detail.metadata_error
                text: qsTr("Metadata could not be fetched: %1").arg(page.detail.metadata_error || "")
                type: Kirigami.MessageType.Error
            }

            GridLayout {
                objectName: "gameSections"
                Layout.fillWidth: true
                Layout.topMargin: Kirigami.Units.largeSpacing
                columns: content.wide ? 2 : 1
                columnSpacing: Kirigami.Units.gridUnit
                rowSpacing: Kirigami.Units.gridUnit

                SectionCard {
                    objectName: "sessionsSection"
                    heading: page.syncShown ? qsTr("Sessions and sync") : qsTr("Sessions")
                    symbol: "view-history"
                    RowLayout {
                        objectName: "sessionsSyncSummary"
                        Layout.fillWidth: true
                        spacing: Kirigami.Units.gridUnit * 1.5
                        StatBlock {
                            small: true
                            label: qsTr("Sessions")
                            value: String(page.detail.session_count || 0)
                        }
                        StatBlock {
                            visible: page.syncShown
                            small: true
                            label: qsTr("Waiting to sync")
                            value: String((page.detail.pending_sessions || 0) + (page.detail.pending_achievements || 0))
                            valueColor: (page.detail.pending_sessions || 0) + (page.detail.pending_achievements || 0) > 0
                                ? Kirigami.Theme.neutralTextColor : Kirigami.Theme.textColor
                            tip: qsTr("%1 sessions · %2 achievements")
                                .arg(page.detail.pending_sessions || 0).arg(page.detail.pending_achievements || 0)
                        }
                        StatBlock {
                            visible: page.syncShown
                            small: true
                            label: qsTr("Sync")
                            value: page.detail.sync_state || qsTr("idle")
                            valueColor: page.detail.sync_error ? Kirigami.Theme.negativeTextColor : Kirigami.Theme.textColor
                        }
                    }
                    Controls.Label {
                        textFormat: Text.PlainText
                        visible: page.krollectConfigured && !!page.detail.sync_error
                        text: page.detail.sync_error || ""
                        Layout.fillWidth: true
                        wrapMode: Text.WordWrap
                        color: Kirigami.Theme.negativeTextColor
                    }
                    Controls.Label {
                        visible: !(page.detail.recent_sessions && page.detail.recent_sessions.length)
                        text: qsTr("No play sessions recorded yet.")
                        color: Kirigami.Theme.disabledTextColor
                    }
                    Repeater {
                        model: page.detail.recent_sessions || []
                        delegate: RowLayout {
                            id: sessionRow
                            required property var modelData
                            Layout.fillWidth: true
                            spacing: 10
                            Kirigami.Icon {
                                source: "media-playback-start"
                                Layout.preferredWidth: 12
                                Layout.preferredHeight: 12
                                color: Kirigami.Theme.disabledTextColor
                            }
                            Controls.Label {
                                Layout.fillWidth: true
                                text: page.sessionDate(sessionRow.modelData.ended_at)
                                elide: Text.ElideRight
                            }
                            Controls.Label {
                                text: page.playtime(sessionRow.modelData.duration_seconds)
                                font.weight: Font.DemiBold
                            }
                            Controls.Label {
                                visible: page.syncShown
                                Layout.preferredWidth: 56
                                horizontalAlignment: Text.AlignRight
                                text: sessionRow.modelData.synced ? qsTr("synced") : qsTr("pending")
                                font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
                                color: sessionRow.modelData.synced
                                    ? Kirigami.Theme.disabledTextColor : Kirigami.Theme.neutralTextColor
                            }
                            Controls.ToolButton {
                                id: deleteSessionButton
                                objectName: "deleteSessionButton"
                                icon.name: "edit-delete"
                                opacity: hovered || visualFocus ? 1 : 0.45
                                text: qsTr("Delete session")
                                display: Controls.AbstractButton.IconOnly
                                Controls.ToolTip.visible: hovered
                                Controls.ToolTip.text: text
                                onClicked: {
                                    deleteSessionsDialog.sessions = [sessionRow.modelData]
                                    deleteSessionsDialog.maybeSynced = sessionRow.modelData.synced === true
                                    deleteSessionsDialog.sessionText =
                                        page.sessionDate(sessionRow.modelData.ended_at)
                                    deleteSessionsDialog.open()
                                }
                            }
                        }
                    }
                    Controls.Label {
                        objectName: "olderSessionsHint"
                        visible: (page.detail.session_count || 0)
                            > (page.detail.recent_sessions ? page.detail.recent_sessions.length : 0)
                        Layout.fillWidth: true
                        wrapMode: Text.WordWrap
                        text: qsTr("Showing the latest %1. Older sessions are listed, and can be deleted, on the Transfer page.")
                            .arg(page.detail.recent_sessions ? page.detail.recent_sessions.length : 0)
                        font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
                        color: Kirigami.Theme.disabledTextColor
                    }
                    Controls.Button {
                        id: exportSessionsButton
                        objectName: "exportSessionsButton"
                        Layout.topMargin: 4
                        text: qsTr("Export sessions…")
                        icon.name: "document-export-symbolic"
                        flat: true
                        enabled: !!page.detail.summary
                        WideToolTip {
                            text: qsTr("Export this game's play sessions and achievement unlocks to a file for another Krotrek")
                            visible: exportSessionsButton.hovered
                            preferredWidth: 280
                        }
                        onClicked: page.exportSessionsRequested(page.detail.summary.app_id)
                    }
                }

                SectionCard {
                    objectName: "runtimeSection"
                    heading: qsTr("Achievement sources")
                    symbol: "utilities-system-monitor"
                    Controls.Label {
                        objectName: "runtimeInspectionSummary"
                        visible: page.gamePathDraft.length > 0 || page.folderInspectionError.length > 0
                        Layout.fillWidth: true
                        text: qsTr("Install inspection · %1").arg(page.inspectionSummary())
                        wrapMode: Text.WordWrap
                        color: page.folderInspectionError.length
                                ? Kirigami.Theme.negativeTextColor : Kirigami.Theme.disabledTextColor
                        font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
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
                            font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
                        }
                    }
                    Controls.Label {
                        visible: !(page.detail.sources && page.detail.sources.length)
                        text: qsTr("No achievement source found yet.")
                        color: Kirigami.Theme.disabledTextColor
                    }
                    Repeater {
                        model: page.detail.sources || []
                        delegate: ColumnLayout {
                            id: runtimeSource
                            objectName: "runtimeSource"
                            required property var modelData
                            readonly property string health: modelData.health || "waiting"
                            Layout.fillWidth: true
                            spacing: 3
                            RowLayout {
                                spacing: 8
                                Rectangle {
                                    Layout.preferredWidth: 8
                                    Layout.preferredHeight: 8
                                    radius: 4
                                    color: runtimeSource.health === "healthy" ? Kirigami.Theme.positiveTextColor
                                        : (runtimeSource.health === "unreadable" || runtimeSource.health === "parse_error"
                                           ? Kirigami.Theme.negativeTextColor
                                           : (runtimeSource.health === "missing"
                                              ? Kirigami.Theme.neutralTextColor : Kirigami.Theme.disabledTextColor))
                                }
                                Controls.Label {
                                    text: runtimeSource.modelData.kind || "?"
                                    font.weight: Font.DemiBold
                                }
                                Controls.Label {
                                    Layout.fillWidth: true
                                    text: runtimeSource.health.replace("_", " ")
                                    color: Kirigami.Theme.disabledTextColor
                                }
                                Controls.ToolButton {
                                    id: removeSourceButton
                                    objectName: "removeSourceButton"
                                    // A source a location still finds would
                                    // come back with the next scan.
                                    visible: runtimeSource.health !== "healthy"
                                        && (runtimeSource.health === "missing"
                                            || !runtimeSource.modelData.location_id)
                                    text: qsTr("Remove source")
                                    icon.name: "edit-delete-remove"
                                    display: Controls.AbstractButton.IconOnly
                                    WideToolTip {
                                        text: qsTr("Stop reading this file. Recorded achievements and playtime stay.")
                                        visible: removeSourceButton.hovered
                                        preferredWidth: 240
                                    }
                                    onClicked: page.client.remove_achievement_source(
                                        page.profileId, runtimeSource.modelData.state_path)
                                }
                            }
                            Controls.Label {
                                textFormat: Text.PlainText
                                objectName: "runtimeSourcePath"
                                Layout.fillWidth: true
                                Layout.minimumWidth: 0
                                Layout.leftMargin: 16
                                text: runtimeSource.modelData.state_path || qsTr("Not set")
                                elide: Text.ElideMiddle
                                font.family: "monospace"
                                font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
                                color: Kirigami.Theme.disabledTextColor
                                HoverHandler { id: sourcePathHover }
                                Controls.ToolTip.visible: sourcePathHover.hovered && truncated
                                Controls.ToolTip.text: text
                            }
                            Controls.Label {
                                textFormat: Text.PlainText
                                visible: !!runtimeSource.modelData.last_error
                                Layout.fillWidth: true
                                Layout.leftMargin: 16
                                text: runtimeSource.modelData.last_error || ""
                                wrapMode: Text.WordWrap
                                font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
                                color: Kirigami.Theme.negativeTextColor
                            }
                        }
                    }
                }

                SectionCard {
                    objectName: "bindingSection"
                    heading: qsTr("Executable binding")
                    symbol: "application-x-executable"
                    Controls.Label {
                        textFormat: Text.PlainText
                        objectName: "executableBindingSummary"
                        Layout.fillWidth: true
                        wrapMode: Text.Wrap
                        text: page.executableBound()
                                ? qsTr("Bound to %1").arg(page.detail.profile.matchers[0].executable)
                                : qsTr("No executable bound yet, so playtime isn't tracked. Choose one below or bind a running process.")
                        color: page.executableBound() ? Kirigami.Theme.textColor : Kirigami.Theme.neutralTextColor
                    }
                    Controls.Label {
                        objectName: "bindingMethodSummary"
                        visible: page.executableBound()
                        Layout.fillWidth: true
                        text: qsTr("Found by %1").arg(page.bindingMethodText(page.detail.binding_method))
                        wrapMode: Text.WordWrap
                        font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
                        color: Kirigami.Theme.disabledTextColor
                    }
                    RowLayout {
                        Layout.fillWidth: true
                        Controls.ComboBox {
                            id: processPicker
                            objectName: "processPicker"
                            Layout.fillWidth: true
                            Layout.minimumWidth: 0
                            model: page.candidates
                            textRole: "executable_name"
                            displayText: currentIndex >= 0 && page.candidates[currentIndex]
                                    ? (page.candidates[currentIndex].executable_name || "?") + " — " +
                                      (page.candidates[currentIndex].executable_path || "")
                                    : qsTr("Start the game, then refresh the process list")
                        }
                        Controls.ToolButton {
                            id: refreshProcessesButton
                            icon.name: "view-refresh"
                            Accessible.name: qsTr("Refresh processes")
                            WideToolTip {
                                text: qsTr("Refresh processes")
                                visible: refreshProcessesButton.hovered
                            }
                            onClicked: page.client.refresh_candidates()
                        }
                        Controls.Button {
                            text: qsTr("Bind")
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
                    Controls.Button {
                        id: chooseExecutableButton
                        text: qsTr("Choose executable…")
                        icon.name: "document-open"
                        flat: true
                        enabled: page.installDirectorySet()
                        WideToolTip {
                            text: qsTr("Set the game install folder first")
                            visible: chooseExecutableButton.hovered && !chooseExecutableButton.enabled
                        }
                        onClicked: executableDialog.open()
                    }
                }

                SectionCard {
                    objectName: "gameInstallFolderHeading"
                    heading: qsTr("Game install folder")
                    symbol: "folder"
                    Controls.Label {
                        Layout.fillWidth: true
                        visible: !page.gamePathDraft.length
                        text: qsTr("Optional. Lets Krotrek find the executable and emulator achievement files.")
                        wrapMode: Text.WordWrap
                        font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
                        color: Kirigami.Theme.disabledTextColor
                    }
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: Kirigami.Units.smallSpacing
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

                SectionCard {
                    objectName: "manageSection"
                    Layout.columnSpan: content.wide ? 2 : 1
                    heading: qsTr("Manage game")
                    symbol: "configure"
                    Flow {
                        objectName: "gameActions"
                        Layout.fillWidth: true
                        spacing: Kirigami.Units.smallSpacing
                        Controls.Button {
                            id: refreshMetadataButton
                            objectName: "refreshMetadataButton"
                            text: qsTr("Refresh metadata")
                            icon.name: "view-refresh"
                            enabled: !!page.detail.summary
                            WideToolTip {
                                text: qsTr("Fetch the title, artwork and achievement list again")
                                visible: refreshMetadataButton.hovered
                                preferredWidth: 240
                            }
                            onClicked: page.client.refresh_game_metadata(page.detail.summary.app_id)
                        }
                        Controls.Button {
                            id: changeArtworkButton
                            objectName: "changeArtworkButton"
                            text: qsTr("Change artwork")
                            icon.name: "folder-pictures"
                            enabled: !!page.detail.summary
                            WideToolTip {
                                text: qsTr("Pick a poster, icon or banner from SteamGridDB")
                                visible: changeArtworkButton.hovered
                                preferredWidth: 240
                            }
                            onClicked: artworkDialog.open()
                        }
                        Controls.Button {
                            id: removeGameButton
                            objectName: "removeGameButton"
                            text: qsTr("Remove")
                            icon.name: "edit-delete"
                            Accessible.name: qsTr("Remove game")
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
                        color: Kirigami.Theme.highlightColor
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

    ArtworkDialog {
        id: artworkDialog
        parent: page.appWindow && page.appWindow.contentItem
                ? page.appWindow.contentItem : page
        client: page.client
        appId: page.detail.summary ? page.detail.summary.app_id : ""
        gameTitle: page.detail.summary ? page.detail.summary.title || "" : ""
    }

    DeleteSessionsDialog {
        id: deleteSessionsDialog
        parent: page.appWindow && page.appWindow.contentItem
                ? page.appWindow.contentItem : page
        client: page.client
        onDeleted: page.client.load_library_game(page.profileId)
    }

    RemoveGameDialog {
        id: removeDialog
        parent: page.appWindow && page.appWindow.contentItem
                ? page.appWindow.contentItem : page
        client: page.client
        profileId: page.profileId
        gameTitle: page.detail.summary ? page.detail.summary.title || "" : ""
        onRemoved: page.backToLibrary()
    }
}
