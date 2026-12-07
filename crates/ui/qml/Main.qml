import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import QtCore
import org.kde.kirigami as Kirigami
import io.github.budsft.krotrek 1.0

Controls.ApplicationWindow {
    id: window

    width: 790
    height: 570
    minimumWidth: 680
    minimumHeight: 460
    visible: true
    flags: Qt.Window | Qt.FramelessWindowHint
    color: "transparent"
    title: qsTr("Krotrek")
    background: Item {}
    // Fallback dialogs inherit Qt palettes rather than Kirigami's attached theme.
    palette.window: Kirigami.Theme.backgroundColor
    palette.windowText: Kirigami.Theme.textColor
    palette.base: Kirigami.Theme.backgroundColor
    palette.text: Kirigami.Theme.textColor
    palette.button: Kirigami.Theme.alternateBackgroundColor
    palette.buttonText: Kirigami.Theme.textColor
    palette.light: Kirigami.Theme.alternateBackgroundColor
    palette.mid: Kirigami.Theme.disabledTextColor
    palette.dark: Kirigami.Theme.disabledTextColor
    palette.placeholderText: Kirigami.Theme.disabledTextColor
    palette.highlight: Kirigami.Theme.highlightColor
    palette.highlightedText: Kirigami.Theme.highlightedTextColor
    property int selectedNavigationIndex: 0
    property alias libraryViewMode: uiPreferences.libraryViewMode

    Settings {
        id: uiPreferences
        category: "Library"
        property string libraryViewMode: "poster"
    }

    function showPage(index) {
        contentStack.currentIndex = index
        selectedNavigationIndex = index
    }

    function openTransfer(appId) {
        transferPage.prepare(appId)
        showPage(3)
    }

    function openGame(profileId) {
        libraryGameDetailPage.prepare(profileId)
        contentStack.currentIndex = 6
        selectedNavigationIndex = 0
    }

    KrotrekClient {
        id: daemonClient
    }

    // The UI is intentionally pull-based. The daemon owns all watches and
    // emits desktop notifications; this timer keeps the open window current.
    Timer {
        id: refreshTimer
        interval: 5_000
        repeat: true
        running: window.visible
        onTriggered: daemonClient.refresh()
    }

    Rectangle {
        id: windowSurface
        anchors.fill: parent
        radius: 12
        color: Kirigami.Theme.backgroundColor
        border.width: 1
        border.color: Kirigami.Theme.alternateBackgroundColor
        clip: true

        ColumnLayout {
            anchors.fill: parent
            anchors.margins: 1
            spacing: 0

            Rectangle {
                id: titleBar
                Layout.fillWidth: true
                Layout.preferredHeight: 44
                radius: 12
                color: Kirigami.Theme.alternateBackgroundColor
                Rectangle {
                    anchors.left: parent.left
                    anchors.right: parent.right
                    anchors.bottom: parent.bottom
                    height: 12
                    color: titleBar.color
                }

                MouseArea {
                    anchors.fill: parent
                    acceptedButtons: Qt.LeftButton
                    onPressed: window.startSystemMove()
                }

                RowLayout {
                    anchors.fill: parent
                    anchors.leftMargin: Kirigami.Units.largeSpacing
                    anchors.rightMargin: Kirigami.Units.smallSpacing

                    Controls.ToolButton {
                        id: appMenuButton
                        Layout.preferredWidth: 36
                        Layout.preferredHeight: 36
                        padding: 0
                        Accessible.name: qsTr("Krotrek service menu")
                        onClicked: serviceMenu.popup()
                        contentItem: Item {
                            Image {
                                anchors.centerIn: parent
                                width: parent.width * 0.8
                                height: parent.height * 0.8
                                source: "qrc:/qt/qml/io/github/budsft/krotrek/assets/krotrek.svg"
                                fillMode: Image.PreserveAspectFit
                            }
                        }
                        background: Rectangle {
                            radius: 6
                            color: appMenuButton.hovered ? "#3b3d3f" : "transparent"
                        }
                        MouseArea {
                            anchors.fill: parent
                            acceptedButtons: Qt.RightButton
                            onClicked: serviceMenu.popup()
                        }
                        Controls.Menu {
                            id: serviceMenu
                            y: appMenuButton.height
                            Controls.MenuItem {
                                text: qsTr("Start krotrekd service")
                                onTriggered: daemonClient.start_service()
                            }
                            Controls.MenuItem {
                                text: qsTr("Restart krotrekd service")
                                onTriggered: daemonClient.restart_service()
                            }
                            Controls.MenuSeparator {}
                            Controls.MenuItem {
                                text: qsTr("Stop krotrekd service")
                                Kirigami.Theme.inherit: false
                                Kirigami.Theme.textColor: window.Kirigami.Theme.negativeTextColor
                                palette.windowText: window.Kirigami.Theme.negativeTextColor
                                onTriggered: daemonClient.stop_service()
                            }
                            Controls.MenuItem {
                                text: qsTr("Quit Krotrek")
                                Kirigami.Theme.inherit: false
                                Kirigami.Theme.textColor: window.Kirigami.Theme.negativeTextColor
                                palette.windowText: window.Kirigami.Theme.negativeTextColor
                                onTriggered: {
                                    if (daemonClient.stop_service()) Qt.quit()
                                }
                            }
                        }
                    }
                    Controls.Label {
                        text: qsTr("Krotrek")
                        font.bold: true
                        font.pixelSize: 16
                        color: Kirigami.Theme.textColor
                    }
                    Item { Layout.fillWidth: true }
                    Controls.ToolButton {
                        id: minimizeButton
                        Layout.preferredWidth: 44
                        Layout.preferredHeight: titleBar.height
                        Accessible.name: qsTr("Minimize")
                        onClicked: window.showMinimized()
                        contentItem: Controls.Label {
                            text: "−"
                            font.pixelSize: 22
                            horizontalAlignment: Text.AlignHCenter
                            verticalAlignment: Text.AlignVCenter
                            color: minimizeButton.hovered ? "#f2f2f3" : Kirigami.Theme.textColor
                        }
                        background: Rectangle {
                            radius: windowSurface.radius
                            color: minimizeButton.hovered ? "#55585e" : "transparent"
                        }
                    }
                    Controls.ToolButton {
                        id: closeButton
                        Accessible.name: qsTr("Close")
                        Layout.preferredWidth: 44
                        Layout.preferredHeight: titleBar.height
                        onClicked: window.close()
                        contentItem: Controls.Label {
                            text: "×"
                            font.pixelSize: 22
                            horizontalAlignment: Text.AlignHCenter
                            verticalAlignment: Text.AlignVCenter
                            color: closeButton.hovered ? "#ff6b76" : "#e55362"
                        }
                        background: Rectangle {
                            radius: windowSurface.radius
                            color: closeButton.hovered ? "#35e55362" : "transparent"
                        }
                    }
                }
            }

            RowLayout {
                Layout.fillWidth: true
                Layout.fillHeight: true
                spacing: 0

                Rectangle {
                    Layout.preferredWidth: 106
                    Layout.fillHeight: true
                    color: Kirigami.Theme.alternateBackgroundColor

                    ColumnLayout {
                        anchors.fill: parent
                        anchors.margins: 7
                        spacing: 4

                        Repeater {
                            model: [
                                {label: qsTr("Library"), iconName: "folder-games-symbolic", pageIndex: 0},
                                {label: qsTr("Discovery"), iconName: "map-flat-symbolic", pageIndex: 1},
                                {label: qsTr("Connect"), iconName: "network-connect", pageIndex: 2},
                                {label: qsTr("Status"), iconName: "dialog-information", pageIndex: 4},
                                {label: qsTr("Directory"), iconName: "folder", pageIndex: 7},
                                {label: qsTr("Transfer"), iconName: "document-swap-symbolic", pageIndex: 3}
                            ]
                            delegate: Controls.Button {
                                id: navigationButton
                                required property var modelData
                                Layout.fillWidth: true
                                Layout.preferredHeight: 62
                                padding: 2
                                checkable: true
                                hoverEnabled: true
                                checked: window.selectedNavigationIndex === modelData.pageIndex
                                Accessible.name: modelData.label
                                onClicked: window.showPage(modelData.pageIndex)
                                background: Rectangle {
                                    radius: Kirigami.Units.smallSpacing
                                    color: navigationButton.hovered
                                        ? Qt.lighter(navigationButton.checked
                                            ? Kirigami.Theme.backgroundColor
                                            : Kirigami.Theme.alternateBackgroundColor, 1.28)
                                        : (navigationButton.checked ? Kirigami.Theme.backgroundColor : "transparent")
                                    border.width: navigationButton.checked || navigationButton.hovered ? 1 : 0
                                    border.color: Kirigami.Theme.highlightColor
                                }
                                contentItem: ColumnLayout {
                                    spacing: 1
                                    Kirigami.Icon {
                                        source: navigationButton.modelData.iconName
                                        isMask: true
                                        Layout.preferredWidth: 30
                                        Layout.preferredHeight: 30
                                        Layout.alignment: Qt.AlignHCenter
                                        color: navigationButton.checked || navigationButton.hovered
                                            ? Kirigami.Theme.highlightColor : Kirigami.Theme.textColor
                                    }
                                    Controls.Label {
                                        text: navigationButton.modelData.label
                                        Layout.fillWidth: true
                                        Layout.preferredHeight: 19
                                        horizontalAlignment: Text.AlignHCenter
                                        verticalAlignment: Text.AlignVCenter
                                        font.pixelSize: 13
                                        color: Kirigami.Theme.textColor
                                    }
                                }
                            }
                        }

                        Item { Layout.fillHeight: true }
                        Kirigami.Separator { Layout.fillWidth: true }

                        Controls.Button {
                            id: settingsNavigationButton
                            Layout.fillWidth: true
                            Layout.preferredHeight: 62
                            padding: 2
                            checkable: true
                            hoverEnabled: true
                            checked: window.selectedNavigationIndex === 5
                            Accessible.name: qsTr("Settings")
                            onClicked: window.showPage(5)
                            background: Rectangle {
                                radius: Kirigami.Units.smallSpacing
                                color: settingsNavigationButton.hovered
                                    ? Qt.lighter(settingsNavigationButton.checked
                                        ? Kirigami.Theme.backgroundColor
                                        : Kirigami.Theme.alternateBackgroundColor, 1.28)
                                    : (settingsNavigationButton.checked ? Kirigami.Theme.backgroundColor : "transparent")
                                border.width: settingsNavigationButton.checked || settingsNavigationButton.hovered ? 1 : 0
                                border.color: Kirigami.Theme.highlightColor
                            }
                            contentItem: ColumnLayout {
                                spacing: 1
                                Kirigami.Icon {
                                    source: "settings-configure"
                                    isMask: true
                                    Layout.preferredWidth: 30
                                    Layout.preferredHeight: 30
                                    Layout.alignment: Qt.AlignHCenter
                                    color: settingsNavigationButton.checked || settingsNavigationButton.hovered
                                        ? Kirigami.Theme.highlightColor : Kirigami.Theme.textColor
                                }
                                Controls.Label {
                                    text: qsTr("Settings")
                                    Layout.fillWidth: true
                                    Layout.preferredHeight: 19
                                    horizontalAlignment: Text.AlignHCenter
                                    verticalAlignment: Text.AlignVCenter
                                    font.pixelSize: 13
                                    color: Kirigami.Theme.textColor
                                }
                            }
                        }
                    }
                }

                Rectangle {
                    Layout.preferredWidth: 1
                    Layout.fillHeight: true
                    color: Kirigami.Theme.alternateBackgroundColor
                }

                StackLayout {
                    id: contentStack
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    currentIndex: 0

                    LibraryPage {
                        id: trackedGamesPage
                        client: daemonClient
                        appWindow: window
                        viewMode: window.libraryViewMode
                        onOpenGame: function(profileId) { window.openGame(profileId) }
                    }
                    DiscoveryPage {
                        id: discoveryPage
                        client: daemonClient
                        appWindow: window
                    }
                    ConnectionPage {
                        id: connectionPage
                        client: daemonClient
                    }
                    TransferPage {
                        id: transferPage
                        client: daemonClient
                        appWindow: window
                    }
                    DiagnosticsPage {
                        id: diagnosticsPage
                        client: daemonClient
                    }
                    SettingsPage {
                        id: settingsPage
                        client: daemonClient
                        libraryViewMode: window.libraryViewMode
                        onLibraryViewModeRequested: function(mode) { window.libraryViewMode = mode }
                    }
                    LibraryGameDetailPage {
                        id: libraryGameDetailPage
                        client: daemonClient
                        appWindow: window
                        onBackToLibrary: window.showPage(0)
                        onExportSessionsRequested: function(appId) { window.openTransfer(appId) }
                    }
                    DirectoryPage {}
                }
            }

            Rectangle {
                id: statusBar
                Layout.fillWidth: true
                Layout.preferredHeight: 34
                radius: 12
                color: Kirigami.Theme.alternateBackgroundColor
                Rectangle {
                    anchors.left: parent.left
                    anchors.right: parent.right
                    anchors.top: parent.top
                    height: 12
                    color: statusBar.color
                }

                RowLayout {
                    anchors.fill: parent
                    anchors.leftMargin: Kirigami.Units.largeSpacing
                    anchors.rightMargin: Kirigami.Units.largeSpacing

                    Controls.Label {
                        text: daemonClient.connected
                            ? (daemonClient.paused
                                ? qsTr("Daemon paused")
                                : qsTr("Daemon running"))
                            : qsTr("Daemon unavailable")
                        color: !daemonClient.connected
                            ? Kirigami.Theme.negativeTextColor
                            : (daemonClient.paused
                                ? Kirigami.Theme.neutralTextColor : Kirigami.Theme.textColor)
                    }
                    // While paused nothing runs automatically, so the
                    // individual switches are not shown.
                    Controls.Label {
                        objectName: "processScanningStatusLabel"
                        visible: daemonClient.connected && !daemonClient.paused
                        text: daemonClient.process_scanning
                            ? qsTr("· Process scanning on")
                            : qsTr("· Process scanning off")
                        color: daemonClient.process_scanning ? Kirigami.Theme.disabledTextColor : Kirigami.Theme.neutralTextColor
                    }
                    Controls.Label {
                        objectName: "autoSyncStatusLabel"
                        visible: daemonClient.connected && !daemonClient.paused
                            && daemonClient.krollect_configured
                        text: daemonClient.auto_sync
                            ? qsTr("· Auto sync on")
                            : qsTr("· Auto sync off")
                        color: daemonClient.auto_sync ? Kirigami.Theme.disabledTextColor : Kirigami.Theme.neutralTextColor
                    }
                    Item { Layout.fillWidth: true }
                    Controls.Label {
                        text: daemonClient.pending_sessions + daemonClient.pending_achievements
                            + daemonClient.pending_catalogs + daemonClient.pending_assets > 0
                            ? qsTr("%1 item(s) waiting to sync").arg(
                                daemonClient.pending_sessions + daemonClient.pending_achievements
                                + daemonClient.pending_catalogs + daemonClient.pending_assets)
                            : qsTr("Up to date")
                        color: daemonClient.pending_sessions + daemonClient.pending_achievements
                            + daemonClient.pending_catalogs + daemonClient.pending_assets > 0
                            ? Kirigami.Theme.neutralTextColor : Kirigami.Theme.positiveTextColor
                    }
                }
            }
        }
    }

    Component.onCompleted: daemonClient.refresh()
}
