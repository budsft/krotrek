import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

Kirigami.ScrollablePage {
    id: page
    property var client
    title: qsTr("Connection")

    header: Kirigami.InlineMessage {
        id: errorMessage
        visible: page.client && page.client.error_message.length > 0
        text: page.client ? page.client.error_message : ""
        type: Kirigami.MessageType.Error
    }

    ColumnLayout {
        width: page.availableWidth
        spacing: Kirigami.Units.largeSpacing

        Kirigami.Heading {
            text: qsTr("Kronoir server")
            level: 2
        }

        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            text: qsTr("Krotrek records offline play and achievements locally, then sends the durable queue to your Kronoir server. The daemon continues tracking when this window is closed.")
            color: Kirigami.Theme.neutralTextColor
        }

        Kirigami.FormLayout {
            Layout.fillWidth: true

            Controls.TextField {
                id: serverField
                Kirigami.FormData.label: qsTr("Game sync URL:")
                Layout.fillWidth: true
                text: page.client ? page.client.server_url : ""
                placeholderText: "https://kronoir.example/api/v1/game-sync"
                inputMethodHints: Qt.ImhUrlCharactersOnly
            }

            Controls.CheckBox {
                id: insecureField
                Kirigami.FormData.label: qsTr("Development transport:")
                text: qsTr("Allow HTTP for localhost only")
                checked: page.client ? page.client.allow_insecure_http : false
            }

            Controls.TextField {
                id: tokenField
                Kirigami.FormData.label: qsTr("API token:")
                Layout.fillWidth: true
                echoMode: TextInput.Password
                placeholderText: page.client && page.client.token_configured
                    ? qsTr("Leave blank to keep the saved token")
                    : qsTr("Paste the token configured on Kronoir")
                Accessible.name: qsTr("Kronoir API token")
            }
        }

        RowLayout {
            Layout.fillWidth: true
            Controls.Button {
                text: qsTr("Save connection")
                icon.name: "document-save"
                enabled: serverField.text.length > 0
                onClicked: {
                    if (page.client.save_connection(
                            serverField.text, tokenField.text, insecureField.checked)) {
                        tokenField.clear()
                        savedMessage.visible = true
                    }
                }
            }
            Controls.Button {
                text: qsTr("Refresh")
                icon.name: "view-refresh"
                onClicked: page.client.refresh()
            }
            Item { Layout.fillWidth: true }
            Controls.Label {
                text: page.client && page.client.connected
                    ? qsTr("Connected to daemon")
                    : qsTr("Start the user service to connect")
                color: page.client && page.client.connected
                    ? Kirigami.Theme.positiveTextColor
                    : Kirigami.Theme.neutralTextColor
            }
        }

        RowLayout {
            Layout.fillWidth: true
            Controls.Button {
                text: qsTr("Enable background tracking")
                icon.name: "media-playback-start"
                enabled: page.client && page.client.connected
                onClicked: {
                    if (page.client.enable_service()) serviceMessage.visible = true
                }
            }
            Controls.Label {
                Layout.fillWidth: true
                wrapMode: Text.WordWrap
                text: qsTr("This enables krotrekd as a per-user systemd service. It starts with your graphical session and does not require administrator privileges.")
                color: Kirigami.Theme.neutralTextColor
            }
        }

        Kirigami.InlineMessage {
            id: serviceMessage
            Layout.fillWidth: true
            visible: false
            text: qsTr("Background tracking is enabled for this user.")
            type: Kirigami.MessageType.Positive
            showCloseButton: true
        }

        Kirigami.InlineMessage {
            id: savedMessage
            Layout.fillWidth: true
            visible: false
            text: qsTr("Connection saved. The daemon will use the new settings on its next sync.")
            type: Kirigami.MessageType.Positive
            showCloseButton: true
        }

        Kirigami.Separator { Layout.fillWidth: true }

        Kirigami.Heading {
            text: qsTr("Privacy and transport")
            level: 2
        }
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            text: qsTr("The token is written with owner-only permissions and is never sent over Krotrek's D-Bus control interface. KDE Secret Service/KWallet is preferred by the daemon; the local credential file is used only as its explicit fallback. HTTPS is required for non-loopback servers.")
            color: Kirigami.Theme.neutralTextColor
        }
    }
}
