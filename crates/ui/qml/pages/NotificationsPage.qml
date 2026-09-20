import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

Kirigami.ScrollablePage {
    id: page
    property var client
    title: qsTr("Notifications")

    ColumnLayout {
        width: page.availableWidth
        spacing: Kirigami.Units.largeSpacing

        Kirigami.Heading {
            text: qsTr("Game notifications")
            level: 2
        }
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            text: qsTr("When a configured game starts, krotrekd sends one native Plasma notification and begins tracking the play session. Achievement unlocks also produce notifications. Existing unlocks discovered on the first scan are recorded silently.")
            color: Kirigami.Theme.neutralTextColor
        }

        Controls.Switch {
            id: notificationsSwitch
            text: checked ? qsTr("Notifications enabled") : qsTr("Notifications disabled")
            checked: page.client ? page.client.notifications_enabled : true
            onToggled: {
                if (!page.client.save_notifications(checked)) checked = !checked
            }
        }

        Kirigami.Separator { Layout.fillWidth: true }

        Kirigami.Heading {
            text: qsTr("What is included")
            level: 2
        }
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            text: qsTr("Launch notifications include the configured game name. Achievement notifications include the game name and achievement key. A Goldberg-compatible definition file can provide a friendly achievement name, description and icon.")
            color: Kirigami.Theme.neutralTextColor
        }

        Controls.Button {
            text: qsTr("Refresh daemon status")
            icon.name: "view-refresh"
            onClicked: page.client.refresh()
        }
    }
}
