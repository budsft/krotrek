import QtQuick
import QtCore
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

Kirigami.ScrollablePage {
    id: page
    property var client
    property bool testResultStale: false
    onTestResultStaleChanged: {
        if (testResultStale) testMessage.visible = false
    }
    property bool serverUrlEdited: false
    property string serverUrlDraft: ""
    property double relativeTimeReference: Date.now()
    property string testingServerUrl: ""
    title: qsTr("Connection")
    onVisibleChanged: {
        if (visible) relativeTimeReference = Date.now()
    }

    Settings {
        id: contactHistory
        category: "Connection"
        property string lastTestServerUrl: ""
        property string lastTestContact: ""
    }

    Connections {
        target: page.client
        function onConnection_test_messageChanged() {
            testMessage.visible = !page.testResultStale
                && (page.client.testing_connection || page.client.connection_test_message.length > 0)
            if (page.client.connection_test_succeeded && page.client.connection_test_contact) {
                contactHistory.lastTestServerUrl = page.testingServerUrl
                contactHistory.lastTestContact = page.client.connection_test_contact
            }
        }
    }

    function lastSuccessfulContactTime() {
        if (!page.client) return NaN
        var currentUrl = serverField.text.trim()
        var testedAt = currentUrl === contactHistory.lastTestServerUrl
            ? new Date(contactHistory.lastTestContact).getTime() : NaN
        var syncedAt = currentUrl === page.client.server_url
            ? new Date(page.client.last_krollect_contact).getTime() : NaN
        if (isNaN(testedAt)) return syncedAt
        return isNaN(syncedAt) ? testedAt : Math.max(testedAt, syncedAt)
    }

    function hasLastSuccessfulContact() {
        return !isNaN(lastSuccessfulContactTime())
    }

    function lastSuccessfulContactText() {
        if (!hasLastSuccessfulContact())
            return qsTr("No successful Krollect connection yet")

        var seconds = Math.max(1, Math.floor(
            (page.relativeTimeReference - lastSuccessfulContactTime()) / 1000))
        if (seconds < 60)
            return seconds === 1 ? qsTr("1 second ago") : qsTr("%1 seconds ago").arg(seconds)

        var minutes = Math.floor(seconds / 60)
        if (minutes < 60)
            return minutes === 1 ? qsTr("1 minute ago") : qsTr("%1 minutes ago").arg(minutes)

        var hours = Math.floor(minutes / 60)
        if (hours < 24)
            return hours === 1 ? qsTr("1 hour ago") : qsTr("%1 hours ago").arg(hours)

        var days = Math.floor(hours / 24)
        if (days < 30)
            return days === 1 ? qsTr("1 day ago") : qsTr("%1 days ago").arg(days)

        var months = Math.max(1, Math.floor(days / 30.4))
        if (months < 12)
            return months === 1 ? qsTr("1 month ago") : qsTr("%1 months ago").arg(months)

        var years = Math.max(1, Math.floor(days / 365.25))
        return years === 1 ? qsTr("1 year ago") : qsTr("%1 years ago").arg(years)
    }

    header: Kirigami.InlineMessage {
        id: errorMessage
        visible: page.client && page.client.error_message.length > 0
        text: page.client ? page.client.error_message : ""
        type: Kirigami.MessageType.Error
    }

    ColumnLayout {
        width: page.availableWidth
        spacing: Kirigami.Units.largeSpacing

        RowLayout {
            Layout.fillWidth: true

            Kirigami.Heading {
                text: qsTr("Krollect server")
                level: 2
            }

            Controls.Label {
                id: lastContactLabel
                Layout.fillWidth: true
                Layout.minimumWidth: 0
                horizontalAlignment: Text.AlignRight
                elide: Text.ElideRight
                text: page.hasLastSuccessfulContact()
                    ? qsTr("Last connected to Krollect %1").arg(page.lastSuccessfulContactText())
                    : page.lastSuccessfulContactText()
                color: page.hasLastSuccessfulContact()
                    ? Kirigami.Theme.positiveTextColor : Kirigami.Theme.neutralTextColor
                Controls.ToolTip.visible: lastContactHover.hovered && lastContactLabel.truncated
                Controls.ToolTip.text: lastContactLabel.text
                HoverHandler { id: lastContactHover }
            }
        }

        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            text: qsTr("Krotrek records offline play and achievements locally, then sends the durable queues to your Krollect server. The daemon continues tracking when this window is closed.")
            color: Kirigami.Theme.disabledTextColor
        }

        Kirigami.FormLayout {
            Layout.fillWidth: true

            Controls.TextField {
                id: serverField
                Kirigami.FormData.label: qsTr("Krollect base URL:")
                Layout.fillWidth: true
                text: page.client && !page.serverUrlEdited
                    ? page.client.server_url : page.serverUrlDraft
                placeholderText: "https://krollect.example"
                inputMethodHints: Qt.ImhUrlCharactersOnly
                onTextEdited: {
                    page.serverUrlDraft = text
                    page.serverUrlEdited = true
                    page.testResultStale = true
                }
            }

            Controls.CheckBox {
                id: insecureField
                Kirigami.FormData.label: qsTr("Development transport:")
                text: qsTr("Allow HTTP for localhost only")
                checked: page.client ? page.client.allow_insecure_http : false
                onClicked: page.testResultStale = true
            }

            Controls.TextField {
                id: tokenField
                Kirigami.FormData.label: qsTr("API token:")
                Layout.fillWidth: true
                echoMode: TextInput.Password
                placeholderText: page.client && page.client.token_configured
                    ? qsTr("Leave blank to keep the saved token")
                    : qsTr("Paste the token configured on Krollect")
                Accessible.name: qsTr("Krollect API token")
                onTextEdited: page.testResultStale = true
            }
        }

        RowLayout {
            Layout.alignment: Qt.AlignHCenter

            Controls.Button {
                text: qsTr("Test connection")
                icon.name: "network-connect"
                enabled: page.client && !page.client.testing_connection && serverField.text.length > 0
                onClicked: {
                    page.testResultStale = false
                    page.testingServerUrl = serverField.text.trim()
                    page.client.test_connection(serverField.text, tokenField.text, insecureField.checked)
                    testMessage.visible = true
                }
            }

            Controls.Button {
                text: qsTr("Save connection")
                icon.name: "document-save"
                enabled: serverField.text.length > 0
                onClicked: {
                    if (page.client.save_connection(
                            serverField.text, tokenField.text, insecureField.checked)) {
                        tokenField.clear()
                        page.serverUrlEdited = false
                        savedMessage.visible = true
                        page.testResultStale = true
                    }
                }
            }
        }

        Kirigami.InlineMessage {
            id: testMessage
            objectName: "connectionTestMessage"
            Layout.fillWidth: true
            visible: false
            text: !page.client ? "" : (page.client.testing_connection
                ? qsTr("Testing connection…") : page.client.connection_test_message)
            type: page.client && page.client.testing_connection
                ? Kirigami.MessageType.Information
                : (page.client && page.client.connection_test_succeeded
                    ? Kirigami.MessageType.Positive : Kirigami.MessageType.Error)
            showCloseButton: page.client && !page.client.testing_connection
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

        RowLayout {
            Layout.fillWidth: true
            Kirigami.Heading { text: qsTr("Auto Sync"); level: 2; Layout.fillWidth: true }
            Controls.Switch {
                id: autoSyncSwitch
                objectName: "autoSyncSwitch"
                Accessible.name: qsTr("Auto sync")
                checked: page.client ? page.client.auto_sync : true
                onClicked: {
                    page.client.save_auto_sync(checked)
                    checked = Qt.binding(function() { return page.client ? page.client.auto_sync : true })
                }
            }
        }
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            text: qsTr("Sends new sessions and unlocks to Krollect as they are recorded. When off, they wait in the queue until you sync manually.")
            color: Kirigami.Theme.disabledTextColor
        }
        Controls.Button {
            text: qsTr("Sync now")
            icon.name: "view-refresh"
            enabled: page.client && page.client.connected && page.client.krollect_configured
            onClicked: page.client.sync_now()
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
            color: Kirigami.Theme.disabledTextColor
        }
    }
}
