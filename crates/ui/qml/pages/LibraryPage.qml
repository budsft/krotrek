import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

Kirigami.ScrollablePage {
    id: page
    property var client
    property var library: []
    property string viewMode: "poster"
    signal openGame(string profileId)
    title: qsTr("Library")

    function parse(value, fallback) {
        try { return value && value.length > 0 ? JSON.parse(value) : fallback }
        catch (error) { return fallback }
    }
    function reloadLibrary() {
        if (client) library = parse(client.library_json, [])
    }
    function playtime(seconds) {
        var minutes = Math.floor((Number(seconds) || 0) / 60)
        if (minutes < 60) return qsTr("%1m").arg(minutes)
        var hours = Math.floor(minutes / 60)
        if (minutes % 60 === 0 || hours >= 100) return qsTr("%1h").arg(hours)
        return qsTr("%1h %2m").arg(hours).arg(minutes % 60)
    }

    Connections {
        target: page.client
        function onLibrary_jsonChanged() { page.reloadLibrary() }
    }
    Component.onCompleted: reloadLibrary()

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
            color: Kirigami.Theme.neutralTextColor
        }
        ListView {
            id: detailList
            visible: page.viewMode === "detail" && page.library.length > 0
            Layout.fillWidth: true
            Layout.preferredHeight: Math.min(contentHeight, Math.max(240, page.availableHeight - 8))
            model: page.library
            spacing: Kirigami.Units.smallSpacing
            delegate: Controls.ItemDelegate {
                required property var modelData
                width: detailList.width
                padding: Kirigami.Units.smallSpacing
                onClicked: page.openGame(modelData.profile_id)
                background: Kirigami.AbstractCard {}
                contentItem: RowLayout {
                    spacing: Kirigami.Units.largeSpacing
                    Image {
                        Layout.preferredWidth: 110
                        Layout.preferredHeight: 58
                        fillMode: Image.PreserveAspectCrop
                        source: modelData.cover_path ? "file://" + modelData.cover_path : ""
                        visible: source.toString().length > 0
                    }
                    ColumnLayout {
                        Layout.fillWidth: true
                        Controls.Label {
                            text: modelData.title || qsTr("Steam %1").arg(modelData.app_id)
                            font.bold: true
                        }
                        Controls.Label {
                            text: qsTr("AppID %1 · %2/%3 achievements · %4")
                                .arg(modelData.app_id)
                                .arg(modelData.unlocked_achievements || 0)
                                .arg(modelData.total_achievements || 0)
                                .arg(modelData.source_health || qsTr("waiting"))
                            color: Kirigami.Theme.neutralTextColor
                        }
                    }
                    Controls.Label {
                        text: page.playtime(modelData.total_playtime_seconds)
                        color: Kirigami.Theme.neutralTextColor
                    }
                }
            }
        }
        GridView {
            id: artworkGrid
            visible: (page.viewMode === "poster" || page.viewMode === "icon") && page.library.length > 0
            property bool iconMode: page.viewMode === "icon"
            property int columns: iconMode ? Math.max(1, Math.floor(width / 112)) : 4
            cellWidth: width / columns
            cellHeight: iconMode ? 136 : 218
            Layout.fillWidth: true
            Layout.preferredHeight: Math.max(cellHeight, Math.ceil(count / columns) * cellHeight)
            model: page.library
            interactive: false
            delegate: Controls.ItemDelegate {
                id: artworkCard
                required property var modelData
                width: artworkGrid.cellWidth - 5
                height: artworkGrid.cellHeight - 4
                padding: artworkGrid.iconMode ? 5 : 3
                hoverEnabled: true
                clip: true
                onClicked: page.openGame(modelData.profile_id)
                Controls.ToolTip.text: modelData.title || qsTr("Steam %1").arg(modelData.app_id)
                Controls.ToolTip.visible: hovered
                Controls.ToolTip.delay: 500
                background: Rectangle {
                    radius: 9
                    color: artworkCard.hovered
                        ? Kirigami.Theme.alternateBackgroundColor : Kirigami.Theme.backgroundColor
                    border.width: artworkCard.hovered ? 2 : 1
                    border.color: artworkCard.hovered
                        ? Kirigami.Theme.highlightColor : Kirigami.Theme.alternateBackgroundColor
                }
                contentItem: ColumnLayout {
                    spacing: 2
                    Item {
                        Layout.fillWidth: true
                        Layout.fillHeight: true
                        Rectangle {
                            id: artworkFrame
                            anchors.centerIn: parent
                            width: artworkGrid.iconMode ? Math.min(parent.width, parent.height, 90)
                                : Math.min(parent.width, parent.height / 1.5, 132)
                            height: artworkGrid.iconMode ? width : width * 1.5
                            radius: 7
                            clip: true
                            color: Kirigami.Theme.alternateBackgroundColor
                            Image {
                                anchors.fill: parent
                                source: artworkGrid.iconMode && modelData.icon_path
                                    ? "file://" + modelData.icon_path
                                    : (modelData.poster_path ? "file://" + modelData.poster_path : "")
                                fillMode: Image.PreserveAspectCrop
                                visible: source.toString().length > 0
                            }
                            Kirigami.Icon {
                                anchors.centerIn: parent
                                width: 32
                                height: 32
                                source: "input-gaming"
                                visible: !modelData.poster_path && !modelData.icon_path
                            }
                        }
                    }
                    RowLayout {
                        Layout.alignment: Qt.AlignHCenter
                        Layout.preferredHeight: 20
                        spacing: 3
                        Kirigami.Icon {
                            source: "clock"
                            Layout.preferredWidth: 14
                            Layout.preferredHeight: 14
                            color: Kirigami.Theme.neutralTextColor
                        }
                        Controls.Label {
                            text: page.playtime(modelData.total_playtime_seconds)
                            font.pixelSize: 11
                            color: Kirigami.Theme.neutralTextColor
                        }
                    }
                }
            }
        }
    }
}
