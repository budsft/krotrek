pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// Choose games whose Steam playtime is added to Krotrek. The list is read
// from the Steam client's own files when the dialog opens; only the checked
// games are sent to the daemon, so nothing is stored about the others.
Controls.Dialog {
    id: dialog
    property var client
    property var games: []
    property var checkedIds: ({})
    property bool loaded: false

    width: Math.min(640, parent ? parent.width * 0.92 : 640)
    height: Math.min(560, parent ? parent.height * 0.88 : 560)
    x: parent ? (parent.width - width) / 2 : 0
    y: parent ? (parent.height - height) / 2 : 0
    modal: true
    title: qsTr("Import playtime from Steam")
    standardButtons: Controls.Dialog.Cancel | Controls.Dialog.Ok

    function parse(value, fallback) {
        try { return value && value.length > 0 ? JSON.parse(value) : fallback }
        catch (error) { return fallback }
    }
    function duration(seconds) {
        let minutes = Math.floor((Number(seconds) || 0) / 60)
        if (minutes < 60) return qsTr("%1m").arg(minutes)
        let hours = Math.floor(minutes / 60)
        if (minutes % 60 === 0 || hours >= 100) return qsTr("%1h").arg(hours)
        return qsTr("%1h %2m").arg(hours).arg(minutes % 60)
    }
    function lastPlayed(value) {
        let played = new Date(Date.parse(value || ""))
        return isNaN(played.getTime()) ? "" : qsTr("Last played %1").arg(Qt.formatDate(played, "MMM d, yyyy"))
    }
    function importable(game) { return game.import_seconds > 0 }
    function reload() {
        checkedIds = {}
        loaded = false
        if (client) client.load_steam_playtime()
        games = parse(client ? client.steam_playtime_json : "", [])
        loaded = true
    }
    function setChecked(appId, checked) {
        let next = Object.assign({}, checkedIds)
        if (checked) next[appId] = true
        else delete next[appId]
        checkedIds = next
    }
    function setAll(checked) {
        let next = {}
        if (checked)
            for (let i = 0; i < games.length; ++i)
                if (importable(games[i])) next[games[i].app_id] = true
        checkedIds = next
    }
    function selected() {
        return games.filter(function(game) { return checkedIds[game.app_id] === true })
    }
    function selectedSeconds() {
        return selected().reduce(function(total, game) { return total + game.import_seconds }, 0)
    }
    function importableCount() {
        return games.filter(importable).length
    }
    function updateOk() {
        let ok = standardButton(Controls.Dialog.Ok)
        if (!ok) return
        ok.text = qsTr("Import")
        ok.icon.name = "document-import-symbolic"
        ok.enabled = selected().length > 0
    }

    onAboutToShow: {
        reload()
        updateOk()
    }
    onCheckedIdsChanged: updateOk()
    onAccepted: client.import_steam_playtime(JSON.stringify(selected().map(function(game) {
        return game.app_id
    })))

    ColumnLayout {
        anchors.fill: parent
        spacing: Kirigami.Units.smallSpacing

        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            text: qsTr("Steam keeps each game's total playtime on this computer. Importing adds the part Krotrek has not counted yet, as one session per game that ends when Steam last launched it. Only the games you check are added; nothing is kept about the others.")
            color: Kirigami.Theme.disabledTextColor
        }

        Rectangle {
            Layout.fillWidth: true
            Layout.fillHeight: true
            Layout.topMargin: Kirigami.Units.smallSpacing
            radius: 10
            color: Kirigami.Theme.alternateBackgroundColor
            border.color: Qt.alpha(Kirigami.Theme.textColor, 0.06)

            Controls.Label {
                anchors.fill: parent
                anchors.margins: Kirigami.Units.largeSpacing
                visible: dialog.loaded && dialog.games.length === 0
                wrapMode: Text.WordWrap
                horizontalAlignment: Text.AlignHCenter
                verticalAlignment: Text.AlignVCenter
                text: qsTr("No Steam playtime was found. Krotrek reads userdata/<account>/config/localconfig.vdf of the most recent account, from Steam installed at its standard places.")
                color: Kirigami.Theme.disabledTextColor
            }

            ListView {
                id: gameList
                objectName: "steamImportList"
                anchors.fill: parent
                anchors.margins: 6
                visible: dialog.games.length > 0
                clip: true
                spacing: 2
                model: dialog.games
                Controls.ScrollBar.vertical: Controls.ScrollBar { id: listScrollBar }
                delegate: Controls.ItemDelegate {
                    id: row
                    required property var modelData
                    readonly property bool canImport: dialog.importable(modelData)
                    width: gameList.width - (listScrollBar.visible ? listScrollBar.width + 4 : 0)
                    padding: 6
                    hoverEnabled: true
                    enabled: canImport
                    onClicked: dialog.setChecked(modelData.app_id, !rowCheck.checked)
                    background: Rectangle {
                        radius: 8
                        color: row.hovered ? Qt.alpha(Kirigami.Theme.textColor, 0.05) : "transparent"
                    }
                    contentItem: RowLayout {
                        spacing: Kirigami.Units.largeSpacing
                        Controls.CheckBox {
                            id: rowCheck
                            checked: dialog.checkedIds[row.modelData.app_id] === true
                            Accessible.name: qsTr("Import %1").arg(row.modelData.title)
                            onToggled: dialog.setChecked(row.modelData.app_id, checked)
                        }
                        ColumnLayout {
                            Layout.fillWidth: true
                            Layout.minimumWidth: 0
                            spacing: 0
                            Controls.Label {
                                Layout.fillWidth: true
                                text: row.modelData.title
                                textFormat: Text.PlainText
                                elide: Text.ElideRight
                                font.weight: Font.DemiBold
                            }
                            Controls.Label {
                                Layout.fillWidth: true
                                text: [row.modelData.in_library ? qsTr("In Library") : qsTr("Not in Library"),
                                       dialog.lastPlayed(row.modelData.last_played_at)]
                                    .filter(function(part) { return part.length > 0 }).join(" · ")
                                elide: Text.ElideRight
                                font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
                                color: Kirigami.Theme.disabledTextColor
                            }
                        }
                        ColumnLayout {
                            spacing: 0
                            Controls.Label {
                                Layout.alignment: Qt.AlignRight
                                text: row.canImport ? qsTr("+%1").arg(dialog.duration(row.modelData.import_seconds))
                                                    : qsTr("Already counted")
                                font.weight: row.canImport ? Font.DemiBold : Font.Normal
                                color: row.canImport ? Kirigami.Theme.positiveTextColor : Kirigami.Theme.disabledTextColor
                            }
                            Controls.Label {
                                Layout.alignment: Qt.AlignRight
                                text: qsTr("Steam %1").arg(dialog.duration(row.modelData.steam_seconds))
                                    + (row.modelData.tracked_seconds > 0
                                        ? qsTr(" · Krotrek %1").arg(dialog.duration(row.modelData.tracked_seconds)) : "")
                                font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
                                color: Kirigami.Theme.disabledTextColor
                            }
                        }
                    }
                }
            }
        }

        RowLayout {
            Layout.fillWidth: true
            spacing: Kirigami.Units.smallSpacing
            StatBlock {
                small: true
                label: qsTr("Selected")
                value: qsTr("%n game(s)", "", dialog.selected().length)
                suffix: "+" + dialog.duration(dialog.selectedSeconds())
            }
            Item { Layout.fillWidth: true }
            Controls.Button {
                text: qsTr("Select all")
                flat: true
                enabled: dialog.importableCount() > 0
                onClicked: dialog.setAll(true)
            }
            Controls.Button {
                text: qsTr("None")
                flat: true
                enabled: dialog.selected().length > 0
                onClicked: dialog.setAll(false)
            }
        }
    }
}
