import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import io.github.budsft.krotrek 1.0

Kirigami.ApplicationWindow {
    id: window

    width: 1_050
    height: 700
    visible: true
    title: qsTr("Krotrek")

    KrotrekClient {
        id: daemonClient
    }

    // The UI is intentionally pull-based.  The daemon owns all watches and
    // emits desktop notifications; this timer only keeps an open settings
    // window current and stops when the window is hidden.
    Timer {
        id: refreshTimer
        interval: 5_000
        repeat: true
        running: window.visible
        onTriggered: daemonClient.refresh()
    }

    globalDrawer: Kirigami.GlobalDrawer {
        title: qsTr("Krotrek")
        titleIcon: "games-config-custom"

        actions: [
            Kirigami.Action {
                text: qsTr("Connection")
                icon.name: "network-connect"
                onTriggered: window.pageStack.replace(connectionPage)
            },
            Kirigami.Action {
                text: qsTr("Tracked Games")
                icon.name: "games-config-custom"
                onTriggered: window.pageStack.replace(trackedGamesPage)
            },
            Kirigami.Action {
                text: qsTr("Achievement Setup")
                icon.name: "applications-games"
                onTriggered: window.pageStack.replace(achievementSetupPage)
            },
            Kirigami.Action {
                text: qsTr("Notifications")
                icon.name: "preferences-desktop-notification"
                onTriggered: window.pageStack.replace(notificationsPage)
            },
            Kirigami.Action {
                text: qsTr("Status & Diagnostics")
                icon.name: "dialog-information"
                onTriggered: window.pageStack.replace(diagnosticsPage)
            }
        ]
    }

    pageStack.initialPage: connectionPage

    ConnectionPage {
        id: connectionPage
        client: daemonClient
        visible: false
    }
    TrackedGamesPage {
        id: trackedGamesPage
        client: daemonClient
        visible: false
    }
    AchievementSetupPage {
        id: achievementSetupPage
        client: daemonClient
        visible: false
    }
    NotificationsPage {
        id: notificationsPage
        client: daemonClient
        visible: false
    }
    DiagnosticsPage {
        id: diagnosticsPage
        client: daemonClient
        visible: false
    }

    footer: Controls.ToolBar {
        contentItem: RowLayout {
            Controls.Label {
                Layout.fillWidth: true
                Layout.leftMargin: Kirigami.Units.largeSpacing
                text: daemonClient.connected
                    ? (daemonClient.paused
                        ? qsTr("Tracking paused")
                        : qsTr("Tracking active"))
                    : qsTr("Daemon unavailable")
                color: daemonClient.connected
                    ? Kirigami.Theme.textColor
                    : Kirigami.Theme.disabledTextColor
            }
            Controls.Label {
                text: daemonClient.pending_sessions + daemonClient.pending_achievements
                    + daemonClient.pending_catalogs + daemonClient.pending_assets > 0
                    ? qsTr("%1 item(s) waiting to sync").arg(
                        daemonClient.pending_sessions + daemonClient.pending_achievements
                        + daemonClient.pending_catalogs + daemonClient.pending_assets)
                    : qsTr("Up to date")
                Layout.rightMargin: Kirigami.Units.largeSpacing
                color: Kirigami.Theme.neutralTextColor
            }
        }
    }

    Component.onCompleted: daemonClient.refresh()
}
