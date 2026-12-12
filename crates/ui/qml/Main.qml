import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import QtCore
import org.kde.kirigami as Kirigami
import io.github.budsft.krotrek 1.0

Controls.ApplicationWindow {
    id: window

    // The size is restored per layout once the window is created.
    width: 790
    height: 570
    minimumWidth: 640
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
    property alias posterSize: uiPreferences.posterSize
    property alias windowLayout: windowPreferences.layout
    // Classic is the original look; Modern has a sidebar in the style of
    // Vaemur. Both can be resized, and each remembers its own size.
    readonly property bool modern: windowLayout === "modern"
    readonly property size classicSize: Qt.size(790, 570)
    readonly property size modernSize: Qt.size(1080, 720)
    property bool sizeRestored: false
    readonly property string pageTitle: {
        let page = contentStack.children[contentStack.currentIndex]
        return page && page.title ? page.title : ""
    }

    Settings {
        id: uiPreferences
        category: "Library"
        property string libraryViewMode: "poster"
        property string posterSize: "medium"
    }
    Settings {
        id: windowPreferences
        category: "Window"
        property string layout: "classic"
        property int classicWidth: 790
        property int classicHeight: 570
        property int modernWidth: 1080
        property int modernHeight: 720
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

    function restoreSize() {
        sizeRestored = false
        width = Math.max(minimumWidth, modern ? windowPreferences.modernWidth : windowPreferences.classicWidth)
        height = Math.max(minimumHeight, modern ? windowPreferences.modernHeight : windowPreferences.classicHeight)
        sizeRestored = true
    }
    function rememberSize() {
        if (!sizeRestored || visibility === Window.Maximized || visibility === Window.FullScreen) return
        if (modern) {
            windowPreferences.modernWidth = Math.max(minimumWidth, width)
            windowPreferences.modernHeight = Math.max(minimumHeight, height)
        } else {
            windowPreferences.classicWidth = Math.max(minimumWidth, width)
            windowPreferences.classicHeight = Math.max(minimumHeight, height)
        }
    }
    function setWindowLayout(layout) {
        if (layout === windowLayout) return
        windowLayout = layout
        restoreSize()
    }
    function resetWindowSize() {
        let size = modern ? modernSize : classicSize
        if (modern) {
            windowPreferences.modernWidth = size.width
            windowPreferences.modernHeight = size.height
        } else {
            windowPreferences.classicWidth = size.width
            windowPreferences.classicHeight = size.height
        }
        restoreSize()
    }
    onWidthChanged: rememberSize()
    onHeightChanged: rememberSize()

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

    Controls.Menu {
        id: serviceMenu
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

    component MinimizeButton: Controls.ToolButton {
        id: minimizeButton
        Layout.preferredWidth: 44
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
    component CloseButton: Controls.ToolButton {
        id: closeButton
        Accessible.name: qsTr("Close")
        Layout.preferredWidth: 44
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

    // Daemon state on the left, the Krollect queue on the right.
    component StatusLine: RowLayout {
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
            color: Kirigami.Theme.disabledTextColor
        }
        Item { Layout.fillWidth: true }
        // Krollect is optional, and with auto sync off waiting is
        // what the user chose: the queue is shown only while it
        // is meant to empty itself.
        Controls.Label {
            objectName: "syncQueueStatusLabel"
            readonly property int waiting: daemonClient.pending_sessions
                + daemonClient.pending_achievements + daemonClient.pending_catalogs
            visible: daemonClient.connected && daemonClient.krollect_configured
                && daemonClient.auto_sync
            text: waiting > 0 ? qsTr("%1 item(s) waiting to sync").arg(waiting) : qsTr("Up to date")
            color: waiting > 0
                ? Kirigami.Theme.neutralTextColor : Kirigami.Theme.positiveTextColor
        }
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
                visible: !window.modern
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
                    }
                    Controls.Label {
                        text: qsTr("Krotrek")
                        font.bold: true
                        font.pixelSize: 16
                        color: Kirigami.Theme.textColor
                    }
                    Item { Layout.fillWidth: true }
                    MinimizeButton {
                        Layout.preferredHeight: titleBar.height
                    }
                    CloseButton {
                        Layout.preferredHeight: titleBar.height
                    }
                }
            }

            RowLayout {
                Layout.fillWidth: true
                Layout.fillHeight: true
                spacing: 0

                Rectangle {
                    visible: !window.modern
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
                    visible: !window.modern
                    Layout.preferredWidth: 1
                    Layout.fillHeight: true
                    color: Kirigami.Theme.alternateBackgroundColor
                }

                ModernSidebar {
                    id: modernSidebar
                    objectName: "modernSidebar"
                    visible: window.modern
                    Layout.fillHeight: true
                    Layout.preferredWidth: implicitWidth
                    appWindow: window
                    collapsed: window.width < 820
                    selectedIndex: window.selectedNavigationIndex
                    libraryCount: trackedGamesPage.library.length
                    gameRunning: trackedGamesPage.library.some(function(game) { return game.running })
                    libraryViewMode: window.libraryViewMode
                    posterSize: window.posterSize
                    statusDot: !daemonClient.connected ? Kirigami.Theme.negativeTextColor
                        : (daemonClient.paused ? Kirigami.Theme.neutralTextColor : "transparent")
                    waitingToSync: daemonClient.krollect_configured && daemonClient.auto_sync
                        ? daemonClient.pending_sessions + daemonClient.pending_achievements
                            + daemonClient.pending_catalogs
                        : 0
                    onPageRequested: function(index) { window.showPage(index) }
                    onServiceMenuRequested: serviceMenu.popup()
                    onLibraryViewModeRequested: function(mode) { window.libraryViewMode = mode }
                    onPosterSizeRequested: function(size) { window.posterSize = size }
                }

                ColumnLayout {
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    spacing: 0

                    // Modern: the page's name, the window controls, and room to move the window.
                    Item {
                        id: modernTopBar
                        visible: window.modern
                        Layout.fillWidth: true
                        Layout.preferredHeight: 44
                        MouseArea {
                            anchors.fill: parent
                            acceptedButtons: Qt.LeftButton
                            onPressed: window.startSystemMove()
                        }
                        RowLayout {
                            anchors.fill: parent
                            anchors.leftMargin: Kirigami.Units.gridUnit * 1.5
                            spacing: 0
                            Controls.Label {
                                Layout.fillWidth: true
                                text: window.pageTitle
                                textFormat: Text.PlainText
                                elide: Text.ElideRight
                                font.pixelSize: 15
                                font.weight: Font.DemiBold
                                color: Kirigami.Theme.textColor
                            }
                            MinimizeButton {
                                Layout.preferredHeight: modernTopBar.height
                            }
                            CloseButton {
                                Layout.preferredHeight: modernTopBar.height
                            }
                        }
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
                            posterSize: window.posterSize
                            onOpenGame: function(profileId) { window.openGame(profileId) }
                            onViewModeRequested: function(mode) { window.libraryViewMode = mode }
                            onPosterSizeRequested: function(size) { window.posterSize = size }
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
                            posterSize: window.posterSize
                            windowLayout: window.windowLayout
                            onLibraryViewModeRequested: function(mode) { window.libraryViewMode = mode }
                            onPosterSizeRequested: function(size) { window.posterSize = size }
                            onWindowLayoutRequested: function(layout) { window.setWindowLayout(layout) }
                            onWindowSizeResetRequested: window.resetWindowSize()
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

                    Item {
                        visible: window.modern
                        Layout.fillWidth: true
                        Layout.preferredHeight: 30
                        Rectangle {
                            anchors.left: parent.left
                            anchors.right: parent.right
                            anchors.top: parent.top
                            height: 1
                            color: Qt.alpha(Kirigami.Theme.textColor, 0.06)
                        }
                        StatusLine {
                            anchors.fill: parent
                            anchors.leftMargin: Kirigami.Units.gridUnit * 1.5
                            anchors.rightMargin: Kirigami.Units.gridUnit * 1.5
                        }
                    }
                }
            }

            Rectangle {
                id: statusBar
                visible: !window.modern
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

                StatusLine {
                    anchors.fill: parent
                    anchors.leftMargin: Kirigami.Units.largeSpacing
                    anchors.rightMargin: Kirigami.Units.largeSpacing
                }
            }
        }
    }

    // A frameless window has no border to drag, so thin strips along its
    // edges and corners ask the compositor to resize it.
    component ResizeEdge: MouseArea {
        property int edges: 0
        z: 100
        hoverEnabled: true
        acceptedButtons: Qt.LeftButton
        onPressed: window.startSystemResize(edges)
    }
    readonly property int resizeEdge: 5
    readonly property int resizeCorner: 14
    ResizeEdge {
        edges: Qt.LeftEdge
        cursorShape: Qt.SizeHorCursor
        x: 0; y: window.resizeCorner
        width: window.resizeEdge; height: window.height - 2 * window.resizeCorner
    }
    ResizeEdge {
        edges: Qt.RightEdge
        cursorShape: Qt.SizeHorCursor
        x: window.width - window.resizeEdge; y: window.resizeCorner
        width: window.resizeEdge; height: window.height - 2 * window.resizeCorner
    }
    ResizeEdge {
        edges: Qt.TopEdge
        cursorShape: Qt.SizeVerCursor
        x: window.resizeCorner; y: 0
        width: window.width - 2 * window.resizeCorner; height: 3
    }
    ResizeEdge {
        edges: Qt.BottomEdge
        cursorShape: Qt.SizeVerCursor
        x: window.resizeCorner; y: window.height - window.resizeEdge
        width: window.width - 2 * window.resizeCorner; height: window.resizeEdge
    }
    ResizeEdge {
        edges: Qt.TopEdge | Qt.LeftEdge
        cursorShape: Qt.SizeFDiagCursor
        x: 0; y: 0; width: window.resizeCorner; height: 6
    }
    ResizeEdge {
        edges: Qt.TopEdge | Qt.RightEdge
        cursorShape: Qt.SizeBDiagCursor
        x: window.width - 6; y: 0; width: 6; height: 6
    }
    ResizeEdge {
        edges: Qt.BottomEdge | Qt.LeftEdge
        cursorShape: Qt.SizeBDiagCursor
        x: 0; y: window.height - window.resizeCorner
        width: window.resizeCorner; height: window.resizeCorner
    }
    ResizeEdge {
        edges: Qt.BottomEdge | Qt.RightEdge
        cursorShape: Qt.SizeFDiagCursor
        x: window.width - window.resizeCorner; y: window.height - window.resizeCorner
        width: window.resizeCorner; height: window.resizeCorner
    }

    Component.onCompleted: {
        // The Detail list became the Minimal view.
        if (["poster", "icon", "minimal"].indexOf(libraryViewMode) < 0) libraryViewMode = "minimal"
        if (["small", "medium", "large"].indexOf(posterSize) < 0) posterSize = "medium"
        if (["classic", "modern"].indexOf(windowLayout) < 0) windowLayout = "classic"
        restoreSize()
        daemonClient.refresh()
    }
}
