pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// Picks a game's poster, icon or banner from SteamGridDB. Thumbnails load
// straight from its image servers; the daemon downloads the chosen image.
Controls.Dialog {
    id: dialog
    objectName: "artworkDialog"
    property var client
    property string appId: ""
    property string gameTitle: ""
    readonly property var kinds: ["poster", "icon", "hero"]
    readonly property string kind: kinds[tabs.currentIndex]
    property var images: []
    property string selected: ""
    property string pending: ""
    property bool loading: false

    function load() {
        images = []
        selected = ""
        loading = true
        client.load_artwork(appId, kind)
    }
    function choose(url) {
        pending = url
        client.choose_artwork(appId, kind, url)
    }

    width: Math.min(760, parent.width - 48)
    height: Math.min(620, parent.height - 48)
    x: (parent.width - width) / 2
    y: (parent.height - height) / 2
    modal: true
    padding: Kirigami.Units.gridUnit
    spacing: 0
    closePolicy: Controls.Popup.CloseOnEscape
    onAboutToShow: load()
    onKindChanged: if (visible) load()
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
        implicitHeight: headerRow.implicitHeight + Kirigami.Units.gridUnit
        RowLayout {
            id: headerRow
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.top: parent.top
            anchors.leftMargin: Kirigami.Units.gridUnit
            anchors.rightMargin: Kirigami.Units.gridUnit
            anchors.topMargin: Kirigami.Units.gridUnit
            Kirigami.Heading {
                Layout.fillWidth: true
                text: dialog.gameTitle ? qsTr("Change artwork · %1").arg(dialog.gameTitle)
                                       : qsTr("Change artwork")
                textFormat: Text.PlainText
                level: 2
                elide: Text.ElideRight
            }
            Controls.ToolButton {
                icon.name: "window-close"
                Accessible.name: qsTr("Close")
                onClicked: dialog.close()
            }
        }
    }

    Connections {
        target: dialog.client
        enabled: dialog.visible
        function onArtwork_jsonChanged() {
            let options = JSON.parse(dialog.client.artwork_json)
            // Ignore an answer for a tab that is no longer open.
            if (options.app_id !== dialog.appId || options.kind !== dialog.kind) return
            dialog.images = options.images
            dialog.selected = options.selected
            dialog.loading = false
        }
        function onArtwork_errorChanged() {
            if (dialog.client.artwork_error.length > 0) dialog.loading = false
        }
        function onArtwork_savingChanged() {
            if (!dialog.client.artwork_saving && dialog.client.artwork_error.length === 0)
                dialog.selected = dialog.pending
        }
    }

    contentItem: ColumnLayout {
        spacing: Kirigami.Units.largeSpacing
        Controls.TabBar {
            id: tabs
            objectName: "artworkTabs"
            Layout.fillWidth: true
            // The answer to a save belongs to the tab it was made on.
            enabled: !dialog.client.artwork_saving
            Controls.TabButton { text: qsTr("Poster") }
            Controls.TabButton { text: qsTr("Icon") }
            Controls.TabButton { text: qsTr("Banner") }
        }
        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: text.length > 0
            text: dialog.client.artwork_error
            type: Kirigami.MessageType.Error
        }
        GridView {
            id: grid
            objectName: "artworkGrid"
            readonly property int columns: Math.max(1, Math.floor(width
                / (dialog.kind === "hero" ? 280 : dialog.kind === "icon" ? 110 : 130)))
            readonly property real ratio: dialog.kind === "hero" ? 620 / 1920 : dialog.kind === "icon" ? 1 : 1.5
            Layout.fillWidth: true
            Layout.fillHeight: true
            clip: true
            cellWidth: Math.floor(width / columns)
            cellHeight: Math.round((cellWidth - 10) * ratio) + 10
            Controls.ScrollBar.vertical: Controls.ScrollBar {}
            // The first tile hands the choice back to Krotrek.
            model: dialog.images.length > 0 ? [{ url: "", thumb: "" }].concat(dialog.images) : []
            delegate: Item {
                id: cell
                required property var modelData
                required property int index
                width: grid.cellWidth
                height: grid.cellHeight
                Controls.AbstractButton {
                    id: tile
                    readonly property bool current: dialog.selected === cell.modelData.url
                    readonly property bool saving: dialog.client.artwork_saving
                                                   && dialog.pending === cell.modelData.url
                    anchors.fill: parent
                    anchors.margins: 5
                    padding: 3
                    hoverEnabled: true
                    enabled: !dialog.client.artwork_saving
                    Accessible.role: Accessible.RadioButton
                    Accessible.checkable: true
                    Accessible.checked: current
                    Accessible.name: cell.index === 0 ? qsTr("Automatic")
                        : qsTr("Image %1 of %2, %3 by %4").arg(cell.index).arg(dialog.images.length)
                            .arg(cell.modelData.width).arg(cell.modelData.height)
                    onClicked: dialog.choose(cell.modelData.url)
                    background: Rectangle {
                        radius: 8
                        color: Kirigami.Theme.alternateBackgroundColor
                        border.width: tile.current ? 3 : 1
                        border.color: tile.current || tile.hovered || tile.visualFocus
                            ? Kirigami.Theme.highlightColor : Qt.alpha(Kirigami.Theme.textColor, 0.12)
                    }
                    contentItem: Item {
                        Image {
                            anchors.fill: parent
                            source: cell.modelData.thumb
                            fillMode: Image.PreserveAspectFit
                            asynchronous: true
                            opacity: tile.saving ? 0.4 : 1
                        }
                        ColumnLayout {
                            anchors.centerIn: parent
                            visible: cell.index === 0 && !tile.saving
                            Kirigami.Icon {
                                Layout.alignment: Qt.AlignHCenter
                                Layout.preferredWidth: 24
                                Layout.preferredHeight: 24
                                source: "view-refresh"
                            }
                            Controls.Label {
                                Layout.alignment: Qt.AlignHCenter
                                text: qsTr("Automatic")
                            }
                        }
                        Controls.BusyIndicator {
                            anchors.centerIn: parent
                            running: tile.saving
                        }
                    }
                }
            }
            Controls.BusyIndicator {
                anchors.centerIn: parent
                running: dialog.loading
            }
            Controls.Label {
                anchors.centerIn: parent
                visible: !dialog.loading && dialog.images.length === 0
                         && dialog.client.artwork_error.length === 0
                text: qsTr("SteamGridDB has none for this game.")
                color: Kirigami.Theme.disabledTextColor
            }
        }
        Controls.Label {
            Layout.fillWidth: true
            text: qsTr("Artwork from the SteamGridDB community. Your choice is kept when metadata is refreshed.")
            wrapMode: Text.WordWrap
            font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
            color: Kirigami.Theme.disabledTextColor
        }
    }
}
