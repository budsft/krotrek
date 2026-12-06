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

    ColumnLayout {
        width: page.availableWidth
        spacing: Kirigami.Units.largeSpacing

        Kirigami.Heading {
            text: qsTr("Library")
            level: 2
        }
        RowLayout {
            Layout.fillWidth: true
            Controls.Label { text: qsTr("Library view") }
            Controls.ComboBox {
                id: viewPicker
                Layout.preferredWidth: 160
                model: [qsTr("Poster"), qsTr("Detail"), qsTr("Icon")]
                currentIndex: page.libraryViewMode === "detail" ? 1
                    : (page.libraryViewMode === "icon" ? 2 : 0)
                Accessible.name: qsTr("Library view")
                onActivated: page.libraryViewModeRequested(
                    currentIndex === 1 ? "detail" : (currentIndex === 2 ? "icon" : "poster"))
            }
        }
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            text: qsTr("Poster is the default. Icon uses square artwork when available; Detail shows tracking information in a list.")
            color: Kirigami.Theme.disabledTextColor
        }

        Kirigami.Separator { Layout.fillWidth: true }
        Kirigami.Heading {
            text: qsTr("Notifications")
            level: 2
        }
        Controls.Switch {
            id: notificationsSwitch
            text: qsTr("Game notifications")
            checked: page.client ? page.client.notifications_enabled : true
            Accessible.name: qsTr("Game notifications")
            onToggled: {
                if (!page.client.save_notifications(checked)) checked = !checked
            }
        }
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            text: qsTr("When a configured game starts, krotrekd sends one native Plasma notification and begins tracking the play session. New achievement unlocks also notify, with the game name and achievement; a Goldberg-compatible definition file supplies a friendly name, description, and icon. Unlocks found on the first scan or imported from another Krotrek are recorded silently.")
            color: Kirigami.Theme.disabledTextColor
        }

        Kirigami.Separator { Layout.fillWidth: true }
        Kirigami.Heading {
            text: qsTr("SteamGridDB artwork")
            level: 2
        }
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            text: qsTr("Optional community posters and icons. Enter your SteamGridDB API key; Krotrek stores it locally with owner-only access. New or refreshed games use it. Steam artwork remains the fallback.")
            color: Kirigami.Theme.disabledTextColor
        }
        RowLayout {
            Layout.fillWidth: true
            Controls.TextField {
                id: apiKeyField
                Layout.fillWidth: true
                echoMode: TextInput.Password
                placeholderText: page.client && page.client.steamgriddb_key_configured
                    ? qsTr("Key saved — enter a new key to replace it")
                    : qsTr("SteamGridDB API key")
                Accessible.name: qsTr("SteamGridDB API key")
            }
            Controls.Button {
                text: qsTr("Save key")
                enabled: apiKeyField.text.trim().length > 0
                onClicked: {
                    if (page.client.save_steamgriddb_key(apiKeyField.text.trim()))
                        apiKeyField.clear()
                }
            }
            Controls.Button {
                text: qsTr("Remove key")
                enabled: page.client && page.client.steamgriddb_key_configured
                onClicked: page.client.remove_steamgriddb_key()
            }
        }
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            text: qsTr("Get a personal API key from steamgriddb.com/profile/preferences/api. Use a game's Refresh metadata action to update existing artwork.")
            color: Kirigami.Theme.disabledTextColor
        }
        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: page.client && page.client.error_message.length > 0
            text: page.client ? page.client.error_message : ""
            type: Kirigami.MessageType.Error
        }
    }
}
