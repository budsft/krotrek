pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

Kirigami.ScrollablePage {
    id: page
    property var client
    property string libraryViewMode: "poster"
    signal libraryViewModeRequested(string mode)
    title: qsTr("Settings")
    leftPadding: Kirigami.Units.gridUnit * 1.5
    rightPadding: Kirigami.Units.gridUnit * 1.5
    topPadding: Kirigami.Units.gridUnit * 1.5
    bottomPadding: Kirigami.Units.gridUnit * 1.5

    // One selectable tile for the Library view picker.
    component ViewChoice: Controls.AbstractButton {
        id: choice
        property string mode: ""
        property string symbol: ""
        property string caption: ""
        readonly property bool selected: page.libraryViewMode === mode
        Layout.fillWidth: true
        Layout.preferredWidth: 1
        hoverEnabled: true
        focusPolicy: Qt.StrongFocus
        Accessible.role: Accessible.RadioButton
        Accessible.name: text
        Accessible.checkable: true
        Accessible.checked: selected
        onClicked: page.libraryViewModeRequested(mode)
        padding: 14
        background: Rectangle {
            radius: 12
            color: choice.selected ? Qt.alpha(Kirigami.Theme.highlightColor, 0.14)
                : (choice.hovered ? Qt.alpha(Kirigami.Theme.textColor, 0.05) : Kirigami.Theme.backgroundColor)
            border.width: choice.selected || choice.visualFocus ? 2 : 1
            border.color: choice.selected || choice.visualFocus
                ? Kirigami.Theme.highlightColor : Qt.alpha(Kirigami.Theme.textColor, 0.1)
        }
        contentItem: ColumnLayout {
            spacing: 6
            Kirigami.Icon {
                source: choice.symbol
                Layout.preferredWidth: 24
                Layout.preferredHeight: 24
                color: choice.selected ? Kirigami.Theme.highlightColor : Kirigami.Theme.textColor
            }
            Controls.Label {
                text: choice.text
                font.weight: Font.DemiBold
            }
            Controls.Label {
                Layout.fillWidth: true
                text: choice.caption
                wrapMode: Text.WordWrap
                font.pixelSize: 11
                color: Kirigami.Theme.disabledTextColor
            }
        }
    }

    ColumnLayout {
        id: content
        readonly property bool wide: width >= 860
        width: page.availableWidth
        spacing: Kirigami.Units.gridUnit

        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: page.client && page.client.error_message.length > 0
            text: page.client ? page.client.error_message : ""
            type: Kirigami.MessageType.Error
        }

        PageHeader {
            eyebrow: qsTr("Krotrek")
            title: qsTr("Settings")
            description: qsTr("How the Library looks, what Krotrek tells you about, and where artwork comes from.")
        }

        SectionCard {
            heading: qsTr("Library view")
            symbol: "view-grid"
            description: qsTr("How games are laid out on the Library page.")
            RowLayout {
                Layout.fillWidth: true
                spacing: Kirigami.Units.largeSpacing
                ViewChoice {
                    objectName: "posterViewChoice"
                    mode: "poster"
                    text: qsTr("Poster")
                    symbol: "view-preview"
                    caption: qsTr("Artwork grid with playtime and last played")
                }
                ViewChoice {
                    objectName: "detailViewChoice"
                    mode: "detail"
                    text: qsTr("Detail")
                    symbol: "view-list-details"
                    caption: qsTr("A list with tracking information")
                }
                ViewChoice {
                    objectName: "iconViewChoice"
                    mode: "icon"
                    text: qsTr("Icon")
                    symbol: "view-list-icons"
                    caption: qsTr("Square icons when available")
                }
            }
        }

        GridLayout {
            Layout.fillWidth: true
            columns: content.wide ? 2 : 1
            columnSpacing: Kirigami.Units.gridUnit
            rowSpacing: Kirigami.Units.gridUnit

            SectionCard {
                heading: qsTr("Notifications")
                symbol: "notifications"
                actions: [
                    Controls.Switch {
                        id: notificationsSwitch
                        checked: page.client ? page.client.notifications_enabled : true
                        Accessible.name: qsTr("Game notifications")
                        onToggled: {
                            if (!page.client.save_notifications(checked)) checked = !checked
                        }
                    }
                ]
                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    text: qsTr("When a configured game starts, krotrekd sends one native Plasma notification and begins tracking the play session. New achievement unlocks also notify, with the game name and achievement; a Goldberg-compatible definition file supplies a friendly name, description, and icon.")
                    color: Kirigami.Theme.disabledTextColor
                }
                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    text: qsTr("Unlocks found on the first scan or imported from another Krotrek are recorded silently.")
                    font.pixelSize: 11
                    color: Kirigami.Theme.disabledTextColor
                }
            }

            SectionCard {
                heading: qsTr("SteamGridDB artwork")
                symbol: "folder-pictures"
                actions: [
                    StatusPill {
                        text: page.client && page.client.steamgriddb_key_configured
                            ? qsTr("Key saved") : qsTr("No key")
                        tone: page.client && page.client.steamgriddb_key_configured
                            ? Kirigami.Theme.positiveTextColor : Kirigami.Theme.disabledTextColor
                    }
                ]
                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    text: qsTr("Optional community posters, icons and game page banners. Krotrek stores the key locally with owner-only access. New or refreshed games use it; Steam artwork remains the fallback.")
                    color: Kirigami.Theme.disabledTextColor
                }
                Controls.TextField {
                    id: apiKeyField
                    Layout.fillWidth: true
                    echoMode: TextInput.Password
                    placeholderText: page.client && page.client.steamgriddb_key_configured
                        ? qsTr("Key saved — enter a new key to replace it")
                        : qsTr("SteamGridDB API key")
                    Accessible.name: qsTr("SteamGridDB API key")
                }
                RowLayout {
                    Layout.fillWidth: true
                    Controls.Button {
                        text: qsTr("Save key")
                        icon.name: "document-save"
                        enabled: apiKeyField.text.trim().length > 0
                        onClicked: {
                            if (page.client.save_steamgriddb_key(apiKeyField.text.trim()))
                                apiKeyField.clear()
                        }
                    }
                    Controls.Button {
                        text: qsTr("Remove key")
                        icon.name: "edit-delete"
                        flat: true
                        enabled: page.client && page.client.steamgriddb_key_configured
                        onClicked: page.client.remove_steamgriddb_key()
                    }
                }
                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    text: qsTr("Get a personal key from steamgriddb.com/profile/preferences/api. Use a game's Refresh metadata button to update existing artwork.")
                    font.pixelSize: 11
                    color: Kirigami.Theme.disabledTextColor
                }
            }
        }

        Controls.Label {
            objectName: "appVersionLabel"
            Layout.alignment: Qt.AlignHCenter
            text: qsTr("Krotrek %1").arg(Qt.application.version)
            font.pixelSize: 11
            color: Kirigami.Theme.disabledTextColor
        }
    }
}
