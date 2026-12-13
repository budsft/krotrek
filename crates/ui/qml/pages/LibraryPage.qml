pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

Kirigami.ScrollablePage {
    id: page
    property var client
    property var appWindow
    property var library: []
    property string viewMode: "poster"
    property string posterSize: "medium"
    // "title", "lastPlayed", "playtime" or "achievements".
    property string sortOrder: "title"
    readonly property var sortedLibrary: sortGames(library, sortOrder)
    // Each size is about 12% wider than the one before. Cards keep their
    // width rather than stretching to fill a row, so that every size looks
    // different whatever the window's width.
    readonly property var posterWidths: ({xsmall: 120, small: 135, medium: 151, large: 170, xlarge: 190})
    readonly property real posterWidth: posterWidths[posterSize] || 151
    // The badges on a poster grow and shrink with it, from their full size on
    // an extra large poster down to what stays readable on an extra small one.
    function posterBadgeScale(cardWidth) {
        return Math.max(0.65, Math.min(1.2, cardWidth / 190))
    }
    readonly property real posterAspectRatio: 1.5
    signal openGame(string profileId)
    title: qsTr("Library")

    function parse(value, fallback) {
        try { return value && value.length > 0 ? JSON.parse(value) : fallback }
        catch (error) { return fallback }
    }
    // A sorted copy. Ties, and games never played or without achievements,
    // fall back to the title.
    function sortGames(games, order) {
        let byTitle = function(a, b) {
            return gameTitle(a).localeCompare(gameTitle(b), undefined, {sensitivity: "base"})
        }
        let key = function(game) {
            if (order === "lastPlayed") return Date.parse(game.last_played_at || "") || 0
            if (order === "playtime") return Number(game.total_playtime_seconds) || 0
            if (order === "achievements") {
                let total = Number(game.total_achievements) || 0
                return total > 0 ? (Number(game.unlocked_achievements) || 0) / total : -1
            }
            return 0
        }
        return games.slice().sort(function(a, b) {
            if (order !== "title") {
                let difference = key(b) - key(a)
                if (difference !== 0) return difference
            }
            return byTitle(a, b)
        })
    }
    function reloadLibrary() {
        if (client) library = parse(client.library_json, [])
    }
    // Refreshed artwork keeps its path; the version makes Qt load the new file.
    function artworkUrl(path, version) {
        return path ? "file://" + path + "?v=" + (version || 0) : ""
    }
    function playtime(seconds) {
        var minutes = Math.floor((Number(seconds) || 0) / 60)
        if (minutes < 60) return qsTr("%1m").arg(minutes)
        var hours = Math.floor(minutes / 60)
        if (minutes % 60 === 0 || hours >= 100) return qsTr("%1h").arg(hours)
        return qsTr("%1h %2m").arg(hours).arg(minutes % 60)
    }
    function gameTitle(game) {
        return game.title || qsTr("Steam %1").arg(game.app_id)
    }
    // `position` is where the item was clicked.
    function showGameMenu(item, position) {
        gameMenu.game = item.modelData
        gameMenu.popup(item, position)
    }
    // "Today", "Yesterday", "5 days ago", "3 months ago" or "2 years ago".
    function lastPlayed(value) {
        var played = new Date(Date.parse(value || ""))
        if (isNaN(played.getTime())) return qsTr("Not played")
        var now = new Date()
        var days = Math.floor((Date.UTC(now.getFullYear(), now.getMonth(), now.getDate())
            - Date.UTC(played.getFullYear(), played.getMonth(), played.getDate())) / 86400000)
        if (days <= 0) return qsTr("Today")
        if (days === 1) return qsTr("Yesterday")
        if (days < 30) return qsTr("%1 days ago").arg(days)
        var months = (now.getFullYear() - played.getFullYear()) * 12
            + now.getMonth() - played.getMonth() - (played.getDate() > now.getDate() ? 1 : 0)
        if (months < 12) return months <= 1 ? qsTr("1 month ago") : qsTr("%1 months ago").arg(months)
        var years = Math.floor(months / 12)
        return years === 1 ? qsTr("1 year ago") : qsTr("%1 years ago").arg(years)
    }
    function lastPlayedDate(value) {
        var played = new Date(Date.parse(value || ""))
        return isNaN(played.getTime()) ? qsTr("Never played")
            : qsTr("Last played %1").arg(Qt.formatDate(played, "MMM d, yyyy"))
    }

    // A poster card in the style of Kronoir's Progress page. The 2:3 artwork
    // shows in full, with only a faint shade at its foot, where the
    // last-played badge hangs over the edge; a game without artwork shows its
    // initial and title instead. On hover the card lifts and the accent
    // outline glows.
    component PosterCard: Controls.AbstractButton {
        id: card
        required property var modelData
        readonly property bool lit: hovered || visualFocus
        readonly property bool hasPoster: posterImage.status === Image.Ready
        readonly property string health: modelData.source_health || "waiting"
        readonly property bool broken: health === "unreadable" || health === "parse_error"
        property real glow: lit ? 1 : 0
        // Rounder corners would eat into small posters.
        readonly property real corner: Math.round(Math.max(8, Math.min(12, width * 0.07)))
        readonly property real badgeScale: page.posterBadgeScale(width)
        Behavior on glow { NumberAnimation { duration: 350; easing.type: Easing.OutCubic } }
        height: Math.round(width * page.posterAspectRatio)
        Controls.ToolTip.visible: hovered && hasPoster
        Controls.ToolTip.delay: 700
        Controls.ToolTip.text: page.gameTitle(modelData)
        hoverEnabled: true
        focusPolicy: Qt.StrongFocus
        Accessible.name: qsTr("Open %1").arg(page.gameTitle(modelData))
        onClicked: page.openGame(modelData.profile_id)
        TapHandler {
            acceptedButtons: Qt.RightButton
            onTapped: point => page.showGameMenu(card, point.position)
        }
        Keys.onMenuPressed: page.showGameMenu(card, Qt.point(card.width / 2, card.height / 2))
        background: null
        contentItem: null

        Item {
            id: frame
            width: card.width
            height: card.height
            y: -4 * card.glow

            Kirigami.ShadowedRectangle {
                anchors.fill: parent
                radius: card.corner
                color: Kirigami.Theme.alternateBackgroundColor
                shadow.size: 10 + 16 * card.glow
                shadow.yOffset: 4 + 6 * card.glow
                shadow.color: Kirigami.ColorUtils.linearInterpolation(
                    Qt.rgba(0, 0, 0, 0.3),
                    Qt.alpha(Kirigami.Theme.highlightColor, 0.45), card.glow)
            }
            Controls.Label {
                anchors.centerIn: parent
                anchors.verticalCenterOffset: -parent.height * 0.12
                visible: !card.hasPoster
                text: page.gameTitle(card.modelData).slice(0, 1).toUpperCase()
                font.pixelSize: parent.width * 0.38
                font.weight: Font.Light
                opacity: 0.18
            }
            Kirigami.ShadowedTexture {
                anchors.fill: parent
                radius: card.corner
                color: "transparent"
                visible: card.hasPoster
                source: Image {
                    id: posterImage
                    source: page.artworkUrl(card.modelData.poster_path, card.modelData.artwork_version)
                    // Posters are 600 × 900; a smaller decode is soft on HiDPI screens.
                    sourceSize.width: 600
                    asynchronous: true
                    visible: false
                }
            }
            Rectangle {
                visible: !card.hasPoster
                anchors.fill: parent
                radius: card.corner
                gradient: Gradient {
                    GradientStop { position: 0.0; color: "transparent" }
                    GradientStop { position: 0.32; color: Qt.rgba(0.047, 0.051, 0.067, 0.06) }
                    GradientStop { position: 0.56; color: Qt.rgba(0.047, 0.051, 0.067, 0.4) }
                    GradientStop { position: 0.78; color: Qt.rgba(0.047, 0.051, 0.067, 0.85) }
                    GradientStop { position: 1.0; color: Qt.rgba(0.047, 0.051, 0.067, 0.98) }
                }
            }
            // Over artwork, only the foot is shaded, behind the badge.
            Rectangle {
                visible: card.hasPoster
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.bottom: parent.bottom
                height: Math.round(parent.height * 0.2)
                radius: card.corner
                gradient: Gradient {
                    GradientStop { position: 0.0; color: "transparent" }
                    GradientStop { position: 1.0; color: Qt.rgba(0.047, 0.051, 0.067, 0.55) }
                }
            }
            Controls.Label {
                objectName: "posterTitle"
                visible: !card.hasPoster
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.bottom: parent.bottom
                anchors.leftMargin: 12
                anchors.rightMargin: 12
                anchors.bottomMargin: 24
                text: page.gameTitle(card.modelData)
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                maximumLineCount: 3
                elide: Text.ElideRight
                lineHeight: 1.05
                font.pointSize: Math.max(Kirigami.Theme.defaultFont.pointSize, Math.min(Kirigami.Theme.defaultFont.pointSize * 1.3, card.width / 14.5))
                font.weight: Font.DemiBold
                color: Qt.rgba(1, 1, 1, 0.95)
            }

            // Top left: a green pulse while the game runs, otherwise a dot when
            // its achievement source is missing (orange) or broken (red).
            Rectangle {
                objectName: "posterStatusDot"
                anchors.left: parent.left
                anchors.top: parent.top
                anchors.margins: Math.round(10 * card.badgeScale)
                width: Math.round(20 * card.badgeScale)
                height: width
                radius: width / 2
                visible: card.modelData.running || card.broken || card.health === "missing"
                color: Qt.rgba(0.07, 0.08, 0.1, 0.85)
                border.color: Qt.rgba(1, 1, 1, 0.2)
                readonly property color dotColor: card.modelData.running
                    ? Kirigami.Theme.positiveTextColor
                    : (card.broken ? Kirigami.Theme.negativeTextColor : Kirigami.Theme.neutralTextColor)
                HoverHandler { id: statusHover }
                Controls.ToolTip.visible: statusHover.hovered
                Controls.ToolTip.delay: 300
                Controls.ToolTip.text: card.modelData.running ? qsTr("Playing now")
                    : (card.broken ? qsTr("Achievement file can't be read")
                                   : qsTr("Achievement file is missing"))
                Rectangle {
                    anchors.centerIn: parent
                    width: Math.round(14 * card.badgeScale)
                    height: width
                    radius: width / 2
                    color: parent.dotColor
                    visible: card.modelData.running
                    SequentialAnimation on opacity {
                        running: card.modelData.running && card.visible
                        loops: Animation.Infinite
                        NumberAnimation { from: 0.45; to: 0; duration: 1100 }
                        PauseAnimation { duration: 300 }
                    }
                }
                Rectangle {
                    anchors.centerIn: parent
                    width: Math.round(8 * card.badgeScale)
                    height: width
                    radius: width / 2
                    color: parent.dotColor
                }
            }

            Rectangle {
                objectName: "posterPlaytime"
                anchors.right: parent.right
                anchors.top: parent.top
                anchors.margins: Math.round(10 * card.badgeScale)
                visible: Number(card.modelData.total_playtime_seconds) >= 60
                width: playtimeText.implicitWidth + Math.round(20 * card.badgeScale)
                height: Math.max(Math.round(22 * card.badgeScale),
                                 playtimeText.implicitHeight + Math.round(8 * card.badgeScale))
                radius: height / 2
                color: Qt.rgba(0.063, 0.153, 0.118, 0.9)
                border.color: Qt.rgba(0.43, 0.91, 0.72, 0.4)
                Controls.Label {
                    id: playtimeText
                    anchors.centerIn: parent
                    text: page.playtime(card.modelData.total_playtime_seconds)
                    font.family: "monospace"
                    font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.75 * card.badgeScale
                    font.weight: Font.DemiBold
                    font.letterSpacing: card.badgeScale
                    color: "#a7f3d0"
                }
            }

            Rectangle {
                anchors.fill: parent
                anchors.margins: -1
                radius: card.corner + 1
                color: "transparent"
                border.width: 2
                border.color: Kirigami.Theme.highlightColor
                opacity: card.glow
            }

            Rectangle {
                id: lastPlayedBadge
                objectName: "posterLastPlayed"
                anchors.horizontalCenter: parent.horizontalCenter
                // Hangs half below the card, like a chin.
                y: parent.height - height / 2
                width: Math.min(parent.width - 24, lastPlayedRow.implicitWidth + Math.round(20 * card.badgeScale))
                height: Math.max(Math.round(24 * card.badgeScale),
                                 lastPlayedRow.implicitHeight + Math.round(8 * card.badgeScale))
                radius: Math.round(8 * card.badgeScale)
                color: Qt.alpha(Kirigami.Theme.alternateBackgroundColor, 0.96)
                border.color: Qt.alpha(Kirigami.Theme.highlightColor, 0.45)
                HoverHandler { id: lastPlayedHover }
                Controls.ToolTip.visible: lastPlayedHover.hovered
                Controls.ToolTip.delay: 300
                Controls.ToolTip.text: page.lastPlayedDate(card.modelData.last_played_at)
                RowLayout {
                    id: lastPlayedRow
                    anchors.centerIn: parent
                    width: Math.min(implicitWidth, lastPlayedBadge.width - Math.round(20 * card.badgeScale))
                    spacing: Math.round(5 * card.badgeScale)
                    Kirigami.Icon {
                        source: "media-playback-start"
                        Layout.preferredWidth: Math.round(11 * card.badgeScale)
                        Layout.preferredHeight: Math.round(11 * card.badgeScale)
                        color: Kirigami.Theme.highlightColor
                        isMask: true
                    }
                    Controls.Label {
                        Layout.fillWidth: true
                        Layout.minimumWidth: 0
                        text: page.lastPlayed(card.modelData.last_played_at)
                        elide: Text.ElideRight
                        font.family: "monospace"
                        font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.75 * card.badgeScale
                        font.weight: Font.DemiBold
                        color: card.modelData.last_played_at
                            ? Kirigami.Theme.textColor : Kirigami.Theme.disabledTextColor
                    }
                }
            }
        }
    }

    // A small icon and a figure, as in the Minimal view's rows.
    component Fact: RowLayout {
        id: fact
        property string iconName: ""
        property string text: ""
        property color tint: Kirigami.Theme.disabledTextColor
        spacing: 4
        Kirigami.Icon {
            source: fact.iconName
            Layout.preferredWidth: 13
            Layout.preferredHeight: 13
            isMask: true
            color: fact.tint
        }
        Controls.Label {
            text: fact.text
            font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
            color: fact.tint
        }
    }

    // One game in the Minimal view, in the style of Vaemur's compact rows:
    // its icon, title, achievements and last played, and the playtime.
    component MinimalRow: Controls.AbstractButton {
        id: row
        required property var modelData
        readonly property string health: modelData.source_health || "waiting"
        readonly property bool broken: health === "unreadable" || health === "parse_error"
        readonly property bool lit: hovered || visualFocus
        implicitHeight: 66
        hoverEnabled: true
        focusPolicy: Qt.StrongFocus
        Accessible.name: qsTr("Open %1").arg(page.gameTitle(modelData))
        onClicked: page.openGame(modelData.profile_id)
        TapHandler {
            acceptedButtons: Qt.RightButton
            onTapped: point => page.showGameMenu(row, point.position)
        }
        Keys.onMenuPressed: page.showGameMenu(row, Qt.point(row.width / 2, row.height / 2))
        background: Rectangle {
            radius: 14
            color: row.lit ? Qt.lighter(Kirigami.Theme.alternateBackgroundColor, 1.12)
                : Kirigami.Theme.alternateBackgroundColor
            border.width: row.lit ? 1 : 0
            border.color: Qt.alpha(Kirigami.Theme.highlightColor, 0.7)
            Behavior on color { ColorAnimation { duration: 120 } }
        }
        contentItem: RowLayout {
            spacing: 12
            Item {
                Layout.leftMargin: 10
                Layout.preferredWidth: 46
                Layout.preferredHeight: 46
                Kirigami.ShadowedRectangle {
                    anchors.fill: parent
                    radius: 9
                    color: Kirigami.Theme.backgroundColor
                    Kirigami.ShadowedTexture {
                        anchors.fill: parent
                        radius: parent.radius
                        color: "transparent"
                        visible: rowIcon.status === Image.Ready
                        source: Image {
                            id: rowIcon
                            source: page.artworkUrl(row.modelData.icon_path, row.modelData.artwork_version)
                            sourceSize.width: 80
                            asynchronous: true
                            visible: false
                        }
                    }
                    Kirigami.Icon {
                        anchors.centerIn: parent
                        width: 22
                        height: 22
                        source: "input-gaming"
                        visible: rowIcon.status !== Image.Ready
                        isMask: true
                        color: Kirigami.Theme.disabledTextColor
                    }
                }
                // Playing now (green), or a missing (orange) or broken (red) source.
                Rectangle {
                    visible: row.modelData.running || row.broken || row.health === "missing"
                    x: parent.width - width / 2 - 2
                    y: -width / 2 + 2
                    width: 12
                    height: 12
                    radius: 6
                    color: row.modelData.running ? Kirigami.Theme.positiveTextColor
                        : (row.broken ? Kirigami.Theme.negativeTextColor : Kirigami.Theme.neutralTextColor)
                    border.width: 2
                    border.color: Kirigami.Theme.alternateBackgroundColor
                    HoverHandler { id: rowStatusHover }
                    Controls.ToolTip.visible: rowStatusHover.hovered
                    Controls.ToolTip.delay: 300
                    Controls.ToolTip.text: row.modelData.running ? qsTr("Playing now")
                        : (row.broken ? qsTr("Achievement file can't be read")
                                      : qsTr("Achievement file is missing"))
                }
            }
            ColumnLayout {
                Layout.fillWidth: true
                Layout.minimumWidth: 0
                spacing: 3
                Controls.Label {
                    Layout.fillWidth: true
                    text: page.gameTitle(row.modelData)
                    textFormat: Text.PlainText
                    elide: Text.ElideRight
                    font.pointSize: Kirigami.Theme.defaultFont.pointSize * 1.05
                    font.weight: Font.DemiBold
                }
                RowLayout {
                    spacing: 14
                    Fact {
                        visible: (row.modelData.total_achievements || 0) > 0
                            || (row.modelData.unlocked_achievements || 0) > 0
                        iconName: "games-achievements"
                        text: qsTr("%1/%2").arg(row.modelData.unlocked_achievements || 0)
                            .arg(row.modelData.total_achievements || 0)
                    }
                    Fact {
                        iconName: "view-calendar"
                        text: page.lastPlayed(row.modelData.last_played_at)
                    }
                    Fact {
                        visible: row.modelData.running
                        iconName: "media-playback-start"
                        text: qsTr("Playing now")
                        tint: Kirigami.Theme.positiveTextColor
                    }
                }
            }
            RowLayout {
                Layout.rightMargin: 16
                spacing: 6
                Kirigami.Icon {
                    source: "chronometer"
                    Layout.preferredWidth: 16
                    Layout.preferredHeight: 16
                    isMask: true
                    color: Number(row.modelData.total_playtime_seconds) >= 60
                        ? Kirigami.Theme.highlightColor : Kirigami.Theme.disabledTextColor
                }
                Controls.Label {
                    text: page.playtime(row.modelData.total_playtime_seconds)
                    font.pointSize: Kirigami.Theme.defaultFont.pointSize * 1.5
                    font.weight: Font.DemiBold
                    color: Number(row.modelData.total_playtime_seconds) >= 60
                        ? Kirigami.Theme.textColor : Kirigami.Theme.disabledTextColor
                }
            }
        }
    }

    Connections {
        target: page.client
        function onLibrary_jsonChanged() { page.reloadLibrary() }
    }
    Component.onCompleted: reloadLibrary()

    Controls.Menu {
        id: gameMenu
        objectName: "libraryGameMenu"
        property var game: ({})
        Controls.MenuItem {
            text: qsTr("Refresh metadata")
            icon.name: "view-refresh"
            onTriggered: page.client.refresh_game_metadata(gameMenu.game.app_id)
        }
        Controls.MenuItem {
            text: qsTr("Change artwork")
            icon.name: "folder-pictures"
            onTriggered: {
                artworkDialog.appId = gameMenu.game.app_id
                artworkDialog.gameTitle = page.gameTitle(gameMenu.game)
                artworkDialog.open()
            }
        }
        Controls.MenuSeparator {}
        Controls.MenuItem {
            text: qsTr("Remove")
            icon.name: "edit-delete"
            onTriggered: {
                removeDialog.profileId = gameMenu.game.profile_id
                removeDialog.gameTitle = page.gameTitle(gameMenu.game)
                removeDialog.open()
            }
        }
    }

    ArtworkDialog {
        id: artworkDialog
        parent: page.appWindow && page.appWindow.contentItem
                ? page.appWindow.contentItem : page
        client: page.client
    }

    RemoveGameDialog {
        id: removeDialog
        parent: page.appWindow && page.appWindow.contentItem
                ? page.appWindow.contentItem : page
        client: page.client
    }

    ColumnLayout {
        width: page.availableWidth
        spacing: 4

        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: page.client && page.client.error_message.length > 0
            text: page.client ? page.client.error_message : ""
            type: Kirigami.MessageType.Error
        }
        Controls.Label {
            visible: page.library.length === 0
            text: qsTr("No games yet. Add a location in Discovery, then run a manual scan.")
            wrapMode: Text.WordWrap
            Layout.fillWidth: true
            color: Kirigami.Theme.disabledTextColor
        }
        ListView {
            id: minimalList
            objectName: "libraryMinimalList"
            visible: page.viewMode === "minimal" && page.library.length > 0
            Layout.fillWidth: true
            Layout.preferredHeight: contentHeight
            interactive: false
            model: page.sortedLibrary
            spacing: 6
            delegate: MinimalRow {
                width: minimalList.width
            }
        }
        GridView {
            id: posterGrid
            objectName: "libraryPosterGrid"
            visible: page.viewMode === "poster" && page.library.length > 0
            readonly property real gap: Kirigami.Units.gridUnit
            // As many as GridView fits of the chosen width, and at least two.
            readonly property int columns: Math.max(2, Math.floor(width / (page.posterWidth + gap)))
            // Narrower only when two columns would not fit.
            readonly property real cardWidth: Math.min(page.posterWidth, Math.floor(width / columns) - gap)
            Layout.fillWidth: true
            Layout.topMargin: Kirigami.Units.smallSpacing
            Layout.preferredHeight: Math.ceil(count / columns) * cellHeight
            cellWidth: cardWidth + gap
            // Room under each poster for the last-played badge that sits on its edge.
            // Room under each poster for the last-played badge on its edge.
            cellHeight: Math.round(cardWidth * page.posterAspectRatio) + gap
                + Math.round(14 * page.posterBadgeScale(cardWidth))
            interactive: false
            model: page.sortedLibrary
            delegate: Item {
                id: posterCell
                required property var modelData
                width: posterGrid.cellWidth
                height: posterGrid.cellHeight
                PosterCard {
                    modelData: posterCell.modelData
                    width: posterGrid.cardWidth
                    anchors.horizontalCenter: parent.horizontalCenter
                    y: 6
                }
            }
        }
        GridView {
            id: iconGrid
            visible: page.viewMode === "icon" && page.library.length > 0
            readonly property int columns: Math.max(1, Math.floor(width / 112))
            cellWidth: width / columns
            cellHeight: 136
            Layout.fillWidth: true
            Layout.preferredHeight: Math.max(cellHeight, Math.ceil(count / columns) * cellHeight)
            model: page.sortedLibrary
            interactive: false
            delegate: Controls.ItemDelegate {
                id: iconCard
                required property var modelData
                width: iconGrid.cellWidth - 5
                height: iconGrid.cellHeight - 4
                padding: 5
                hoverEnabled: true
                onClicked: page.openGame(modelData.profile_id)
                TapHandler {
                    acceptedButtons: Qt.RightButton
                    onTapped: point => page.showGameMenu(iconCard, point.position)
                }
                Keys.onMenuPressed: page.showGameMenu(iconCard, Qt.point(iconCard.width / 2, iconCard.height / 2))
                Controls.ToolTip {
                    id: iconTip
                    visible: iconCard.hovered
                    delay: 500
                    text: page.gameTitle(iconCard.modelData)
                    contentItem: Controls.Label {
                        text: iconTip.text
                        textFormat: Text.PlainText
                        wrapMode: Text.Wrap
                    }
                }
                background: Rectangle {
                    radius: 9
                    color: iconCard.hovered ? Kirigami.Theme.alternateBackgroundColor : "transparent"
                }
                contentItem: ColumnLayout {
                    spacing: 4
                    Kirigami.ShadowedRectangle {
                        Layout.alignment: Qt.AlignHCenter
                        Layout.preferredWidth: 90
                        Layout.preferredHeight: 90
                        radius: 10
                        color: Kirigami.Theme.alternateBackgroundColor
                        Kirigami.ShadowedTexture {
                            anchors.fill: parent
                            radius: parent.radius
                            color: "transparent"
                            visible: iconImage.status === Image.Ready
                            source: Image {
                                id: iconImage
                                source: page.artworkUrl(iconCard.modelData.icon_path, iconCard.modelData.artwork_version)
                                sourceSize.width: 180
                                asynchronous: true
                                visible: false
                            }
                        }
                        Kirigami.Icon {
                            anchors.centerIn: parent
                            width: 32
                            height: 32
                            source: "input-gaming"
                            visible: iconImage.status !== Image.Ready
                        }
                    }
                    Controls.Label {
                        Layout.fillWidth: true
                        horizontalAlignment: Text.AlignHCenter
                        text: page.playtime(iconCard.modelData.total_playtime_seconds)
                        font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.8
                        color: Kirigami.Theme.disabledTextColor
                    }
                }
            }
        }
    }
}
