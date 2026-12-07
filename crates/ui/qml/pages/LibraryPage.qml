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
    readonly property real posterMinWidth: 130
    readonly property real posterAspectRatio: 1.5
    signal openGame(string profileId)
    title: qsTr("Library")

    function parse(value, fallback) {
        try { return value && value.length > 0 ? JSON.parse(value) : fallback }
        catch (error) { return fallback }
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

    // A poster card in the style of Kronoir's Progress page: a soft shade carries
    // the title at the bottom; on hover the card lifts, the accent outline glows
    // and the shade and title fade away so the artwork shows in full.
    component PosterCard: Controls.AbstractButton {
        id: card
        required property var modelData
        readonly property bool lit: hovered || visualFocus
        readonly property bool hasPoster: posterImage.status === Image.Ready
        readonly property string health: modelData.source_health || "waiting"
        readonly property bool broken: health === "unreadable" || health === "parse_error"
        property real glow: lit ? 1 : 0
        Behavior on glow { NumberAnimation { duration: 350; easing.type: Easing.OutCubic } }
        height: Math.round(width * page.posterAspectRatio)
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
                radius: 14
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
                radius: 14
                color: "transparent"
                visible: card.hasPoster
                opacity: 0.92 + 0.08 * card.glow
                source: Image {
                    id: posterImage
                    source: page.artworkUrl(card.modelData.poster_path, card.modelData.artwork_version)
                    sourceSize.width: 400
                    asynchronous: true
                    visible: false
                }
            }
            Rectangle {
                anchors.fill: parent
                radius: 14
                opacity: 1 - 0.55 * card.glow
                gradient: Gradient {
                    GradientStop { position: 0.0; color: "transparent" }
                    GradientStop { position: 0.32; color: Qt.rgba(0.047, 0.051, 0.067, 0.06) }
                    GradientStop { position: 0.56; color: Qt.rgba(0.047, 0.051, 0.067, 0.4) }
                    GradientStop { position: 0.78; color: Qt.rgba(0.047, 0.051, 0.067, 0.85) }
                    GradientStop { position: 1.0; color: Qt.rgba(0.047, 0.051, 0.067, 0.98) }
                }
            }
            Controls.Label {
                objectName: "posterTitle"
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
                font.pixelSize: Math.max(13, Math.min(17, card.width / 11))
                font.weight: Font.DemiBold
                color: Qt.rgba(1, 1, 1, 0.95)
                opacity: 1 - card.glow
            }

            // Top left: a green pulse while the game runs, otherwise a dot when
            // its achievement source is missing (orange) or broken (red).
            Rectangle {
                objectName: "posterStatusDot"
                anchors.left: parent.left
                anchors.top: parent.top
                anchors.margins: 10
                width: 20
                height: 20
                radius: 10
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
                    width: 14
                    height: 14
                    radius: 7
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
                    width: 8
                    height: 8
                    radius: 4
                    color: parent.dotColor
                }
            }

            Rectangle {
                objectName: "posterPlaytime"
                anchors.right: parent.right
                anchors.top: parent.top
                anchors.margins: 10
                visible: Number(card.modelData.total_playtime_seconds) >= 60
                width: playtimeText.implicitWidth + 20
                height: 22
                radius: 11
                color: Qt.rgba(0.063, 0.153, 0.118, 0.9)
                border.color: Qt.rgba(0.43, 0.91, 0.72, 0.4)
                Controls.Label {
                    id: playtimeText
                    anchors.centerIn: parent
                    text: page.playtime(card.modelData.total_playtime_seconds)
                    font.family: "monospace"
                    font.pixelSize: 10
                    font.weight: Font.DemiBold
                    font.letterSpacing: 1
                    color: "#a7f3d0"
                }
            }

            Rectangle {
                anchors.fill: parent
                anchors.margins: -1
                radius: 15
                color: "transparent"
                border.width: 2
                border.color: Kirigami.Theme.highlightColor
                opacity: card.glow
            }

            Rectangle {
                id: lastPlayedBadge
                objectName: "posterLastPlayed"
                anchors.horizontalCenter: parent.horizontalCenter
                y: parent.height - height / 2
                width: Math.min(parent.width - 24, lastPlayedRow.implicitWidth + 20)
                height: 24
                radius: 8
                color: Qt.alpha(Kirigami.Theme.alternateBackgroundColor, 0.96)
                border.color: Qt.alpha(Kirigami.Theme.highlightColor, 0.45)
                HoverHandler { id: lastPlayedHover }
                Controls.ToolTip.visible: lastPlayedHover.hovered
                Controls.ToolTip.delay: 300
                Controls.ToolTip.text: page.lastPlayedDate(card.modelData.last_played_at)
                RowLayout {
                    id: lastPlayedRow
                    anchors.centerIn: parent
                    width: Math.min(implicitWidth, lastPlayedBadge.width - 20)
                    spacing: 5
                    Kirigami.Icon {
                        source: "media-playback-start"
                        Layout.preferredWidth: 11
                        Layout.preferredHeight: 11
                        color: Kirigami.Theme.highlightColor
                        isMask: true
                    }
                    Controls.Label {
                        Layout.fillWidth: true
                        Layout.minimumWidth: 0
                        text: page.lastPlayed(card.modelData.last_played_at)
                        elide: Text.ElideRight
                        font.family: "monospace"
                        font.pixelSize: 10
                        font.weight: Font.DemiBold
                        color: card.modelData.last_played_at
                            ? Kirigami.Theme.textColor : Kirigami.Theme.disabledTextColor
                    }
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
            id: detailList
            visible: page.viewMode === "detail" && page.library.length > 0
            Layout.fillWidth: true
            Layout.preferredHeight: Math.min(contentHeight, Math.max(240, page.availableHeight - 8))
            model: page.library
            spacing: Kirigami.Units.smallSpacing
            delegate: Controls.ItemDelegate {
                id: detailRow
                required property var modelData
                width: detailList.width
                padding: Kirigami.Units.smallSpacing
                onClicked: page.openGame(detailRow.modelData.profile_id)
                TapHandler {
                    acceptedButtons: Qt.RightButton
                    onTapped: point => page.showGameMenu(detailRow, point.position)
                }
                Keys.onMenuPressed: page.showGameMenu(detailRow, Qt.point(detailRow.width / 2, detailRow.height / 2))
                background: Kirigami.AbstractCard {}
                contentItem: RowLayout {
                    spacing: Kirigami.Units.largeSpacing
                    Image {
                        Layout.preferredWidth: 110
                        Layout.preferredHeight: 58
                        fillMode: Image.PreserveAspectCrop
                        source: detailRow.modelData.cover_path ? "file://" + detailRow.modelData.cover_path : ""
                        visible: source.toString().length > 0
                    }
                    ColumnLayout {
                        Layout.fillWidth: true
                        Controls.Label {
                            textFormat: Text.PlainText
                            text: page.gameTitle(detailRow.modelData)
                            font.bold: true
                        }
                        Controls.Label {
                            text: qsTr("AppID %1 · %2/%3 achievements · %4")
                                .arg(detailRow.modelData.app_id)
                                .arg(detailRow.modelData.unlocked_achievements || 0)
                                .arg(detailRow.modelData.total_achievements || 0)
                                .arg(detailRow.modelData.source_health || qsTr("waiting"))
                            color: detailRow.modelData.source_health === "unreadable"
                                    || detailRow.modelData.source_health === "parse_error"
                                ? Kirigami.Theme.negativeTextColor
                                : (detailRow.modelData.source_health === "missing" ? Kirigami.Theme.neutralTextColor : Kirigami.Theme.disabledTextColor)
                        }
                    }
                    ColumnLayout {
                        spacing: 0
                        Controls.Label {
                            Layout.alignment: Qt.AlignRight
                            text: page.playtime(detailRow.modelData.total_playtime_seconds)
                        }
                        Controls.Label {
                            Layout.alignment: Qt.AlignRight
                            text: page.lastPlayed(detailRow.modelData.last_played_at)
                            font.pixelSize: 11
                            color: Kirigami.Theme.disabledTextColor
                        }
                    }
                }
            }
        }
        GridView {
            id: posterGrid
            objectName: "libraryPosterGrid"
            visible: page.viewMode === "poster" && page.library.length > 0
            readonly property real gap: Kirigami.Units.gridUnit
            readonly property int columns: Math.max(2,
                Math.floor((width + gap) / (page.posterMinWidth + gap)))
            readonly property real cardWidth: cellWidth - gap
            Layout.fillWidth: true
            Layout.topMargin: Kirigami.Units.smallSpacing
            Layout.preferredHeight: Math.ceil(count / columns) * cellHeight
            cellWidth: Math.floor(width / columns)
            // Room under each poster for the last-played badge that sits on its edge.
            cellHeight: Math.round(cardWidth * page.posterAspectRatio) + gap + 14
            interactive: false
            model: page.library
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
            model: page.library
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
                        font.pixelSize: 11
                        color: Kirigami.Theme.disabledTextColor
                    }
                }
            }
        }
    }
}
