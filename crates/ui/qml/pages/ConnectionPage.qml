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
    leftPadding: Kirigami.Units.gridUnit * 1.5
    rightPadding: Kirigami.Units.gridUnit * 1.5
    topPadding: Kirigami.Units.gridUnit * 1.5
    bottomPadding: Kirigami.Units.gridUnit * 1.5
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
            ? new Date(page.client.last_kronoir_contact).getTime() : NaN
        if (isNaN(testedAt)) return syncedAt
        return isNaN(syncedAt) ? testedAt : Math.max(testedAt, syncedAt)
    }

    function hasLastSuccessfulContact() {
        return !isNaN(lastSuccessfulContactTime())
    }

    function lastSuccessfulContactText() {
        if (!hasLastSuccessfulContact())
            return qsTr("No successful Kronoir connection yet")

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

    Controls.Dialog {
        id: disconnectDialog
        objectName: "disconnectDialog"
        parent: Controls.Overlay.overlay
        width: parent ? Math.min(480, parent.width * 0.8) : 480
        anchors.centerIn: parent
        title: qsTr("Disconnect Kronoir?")
        modal: true
        standardButtons: Controls.Dialog.Cancel | Controls.Dialog.Ok
        onAccepted: {
            savedMessage.visible = false
            page.testResultStale = true
            if (page.client.disconnect_kronoir()) {
                tokenField.clear()
                contactHistory.lastTestServerUrl = ""
                contactHistory.lastTestContact = ""
            }
            // Show the saved address again: none, or the kept one on failure.
            page.serverUrlEdited = false
        }
        ColumnLayout {
            width: disconnectDialog.availableWidth
            Controls.Label {
                Layout.fillWidth: true
                wrapMode: Text.WordWrap
                text: qsTr("Krotrek stops syncing and forgets the server address and API token. Your playtime and achievements stay on this computer, and what Kronoir already received stays there.")
            }
        }
    }

    component FieldCaption: Controls.Label {
        font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.85
        font.weight: Font.DemiBold
        font.letterSpacing: 1.3
        font.capitalization: Font.AllUppercase
        color: Kirigami.Theme.disabledTextColor
    }

    ColumnLayout {
        id: content
        readonly property bool wide: width >= 860
        readonly property bool configured: !!page.client && page.client.kronoir_configured
        readonly property int waiting: page.client
            ? (page.client.pending_sessions || 0) + (page.client.pending_achievements || 0) : 0
        width: page.availableWidth
        spacing: Kirigami.Units.gridUnit

        PageHeader {
            eyebrow: qsTr("Optional")
            title: qsTr("Kronoir")
            description: content.configured
                ? qsTr("Krotrek keeps your playtime and achievements on this computer and sends a copy to your Kronoir server.")
                : qsTr("Krotrek works fully without a server. If you host Kronoir, connect it here to keep a copy of your playtime and achievements there. Everything you have already recorded is sent too. Kronoir creates the token under Settings, Connections.")
        }

        Flow {
            objectName: "connectionStats"
            visible: content.configured
            Layout.fillWidth: true
            spacing: Kirigami.Units.gridUnit * 2
            StatBlock {
                objectName: "lastContactStat"
                label: qsTr("Last connected")
                value: page.hasLastSuccessfulContact() ? page.lastSuccessfulContactText() : qsTr("Never")
                valueColor: page.hasLastSuccessfulContact()
                    ? Kirigami.Theme.positiveTextColor : Kirigami.Theme.neutralTextColor
                tip: page.hasLastSuccessfulContact()
                    ? qsTr("Last connected to Kronoir %1").arg(page.lastSuccessfulContactText())
                    : page.lastSuccessfulContactText()
            }
            StatBlock {
                label: qsTr("Waiting to sync")
                value: String(content.waiting)
                valueColor: content.waiting > 0 && page.client.auto_sync ? Kirigami.Theme.neutralTextColor : Kirigami.Theme.textColor
                tip: page.client ? qsTr("%1 sessions · %2 achievements")
                    .arg(page.client.pending_sessions || 0).arg(page.client.pending_achievements || 0) : ""
            }
            StatBlock {
                label: qsTr("Auto sync")
                value: page.client && page.client.auto_sync ? qsTr("On") : qsTr("Off")
            }
        }

        GridLayout {
            Layout.fillWidth: true
            columns: content.wide ? 2 : 1
            columnSpacing: Kirigami.Units.gridUnit
            rowSpacing: Kirigami.Units.gridUnit

            SectionCard {
                objectName: "serverSection"
                heading: qsTr("Server")
                symbol: "network-server"
                actions: [
                    StatusPill {
                        // A saved server without a sync client: the daemon
                        // is not running or cannot read the token (yet).
                        readonly property bool saved: !!page.client && page.client.server_url.length > 0
                        text: content.configured ? qsTr("Configured")
                            : !saved ? qsTr("Not set up")
                            : page.client.connected ? qsTr("Token unavailable") : qsTr("Daemon unavailable")
                        tone: content.configured ? Kirigami.Theme.positiveTextColor
                            : saved ? Kirigami.Theme.neutralTextColor : Kirigami.Theme.disabledTextColor
                    }
                ]
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 4
                    FieldCaption { text: qsTr("Base URL") }
                    Controls.TextField {
                        id: serverField
                        Layout.fillWidth: true
                        text: page.client && !page.serverUrlEdited
                            ? page.client.server_url : page.serverUrlDraft
                        placeholderText: "https://kronoir.example"
                        inputMethodHints: Qt.ImhUrlCharactersOnly
                        Accessible.name: qsTr("Kronoir base URL")
                        onTextEdited: {
                            page.serverUrlDraft = text
                            page.serverUrlEdited = true
                            page.testResultStale = true
                        }
                    }
                }
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 4
                    FieldCaption { text: qsTr("API token") }
                    Controls.TextField {
                        id: tokenField
                        Layout.fillWidth: true
                        echoMode: TextInput.Password
                        placeholderText: page.client && page.client.token_configured
                            ? qsTr("Leave blank to keep the saved token")
                            : qsTr("Paste an upload token from Kronoir")
                        Accessible.name: qsTr("Kronoir API token")
                        onTextEdited: page.testResultStale = true
                    }
                }
                Controls.CheckBox {
                    id: insecureField
                    text: qsTr("Allow HTTP for localhost only (development)")
                    Layout.fillWidth: true
                    checked: page.client ? page.client.allow_insecure_http : false
                    onClicked: page.testResultStale = true
                }
                Flow {
                    Layout.fillWidth: true
                    spacing: Kirigami.Units.smallSpacing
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
                        highlighted: true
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
                    Controls.Button {
                        objectName: "disconnectButton"
                        visible: page.client && page.client.server_url.length > 0
                        text: qsTr("Disconnect")
                        icon.name: "network-disconnect"
                        enabled: page.client && page.client.connected
                        onClicked: disconnectDialog.open()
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
            }

            ColumnLayout {
                Layout.fillWidth: true
                Layout.preferredWidth: 1
                Layout.alignment: Qt.AlignTop
                spacing: Kirigami.Units.gridUnit

                SectionCard {
                    objectName: "autoSyncSection"
                    visible: content.configured
                    heading: qsTr("Auto Sync")
                    symbol: "view-refresh"
                    actions: [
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
                    ]
                    Controls.Label {
                        Layout.fillWidth: true
                        wrapMode: Text.WordWrap
                        text: qsTr("Sends new sessions and unlocks to Kronoir as they are recorded. When off, they stay on this computer until you sync manually.")
                        color: Kirigami.Theme.disabledTextColor
                    }
                    Controls.Button {
                        text: qsTr("Sync now")
                        icon.name: "view-refresh"
                        enabled: page.client && page.client.connected
                        onClicked: page.client.sync_now()
                    }
                }

                SectionCard {
                    heading: qsTr("Privacy and transport")
                    symbol: "security-high"
                    Controls.Label {
                        Layout.fillWidth: true
                        wrapMode: Text.WordWrap
                        text: qsTr("The token is written with owner-only permissions and is never sent over Krotrek's D-Bus control interface. KDE Secret Service/KWallet is preferred by the daemon; the local credential file is used only as its explicit fallback. HTTPS is required for non-loopback servers.")
                        color: Kirigami.Theme.disabledTextColor
                    }
                }
            }
        }
    }
}
