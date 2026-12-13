import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import QtCore
import org.kde.kirigami as Kirigami
import io.github.budsft.krotrek 1.0

Controls.ApplicationWindow {
    id: window

    // The size is restored per layout and screen once the window is created.
    width: 790
    height: 570
    minimumWidth: fitScreen(windowLayout === "minimal" ? 360 : 640, Screen.width)
    minimumHeight: fitScreen(windowLayout === "minimal" ? 420 : 460, Screen.height)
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
    property alias librarySort: uiPreferences.sortOrder
    property alias windowLayout: windowPreferences.layout
    // Classic is the original look. Modern has a sidebar in the style of
    // Vaemur, and Minimal is a narrow window like Vaemur's Compact view, with
    // an icon rail and one row per game. Each remembers its own size.
    readonly property bool sidebarLayout: windowLayout !== "classic"
    // First-run sizes in grid units, so they follow the user's font size.
    readonly property var designSizes: ({
        classic: [44, 31.5],
        modern: [60, 40],
        minimal: [24.5, 36.5]
    })
    // Screen sizes are logical, so a display's scale changes them too. Each
    // screen setup remembers its own window size, as KDE applications do.
    readonly property string screenKey: Screen.width + "x" + Screen.height
    // The compositor may place the window on another screen after it opens.
    // Once the user moves it themselves, its size is left alone.
    property bool movedByUser: false
    // Minimal always lists rows and Modern always shows posters; Classic
    // offers posters or icons.
    readonly property string effectiveLibraryView: windowLayout === "minimal" ? "minimal"
        : (windowLayout === "modern" ? "poster" : libraryViewMode)
    property bool sizeRestored: false

    Settings {
        id: uiPreferences
        category: "Library"
        property string libraryViewMode: "poster"
        property string posterSize: "medium"
        property string sortOrder: "title"
        // Earlier versions had three poster sizes, whose ends are now
        // Extra small and Extra large.
        property bool fivePosterSizes: false
    }
    Settings {
        id: windowPreferences
        category: "Window"
        property string layout: "classic"
        property int interfaceSize: 100
    }
    // Read once: the startup code applies the stored size before the window opens.
    property int appliedInterfaceSize: 100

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

    // Leave room for panels. The screen size is 0 until Qt knows the screen.
    function fitScreen(length, screenLength) {
        return screenLength > 0 ? Math.min(length, Math.round(screenLength * 0.85)) : length
    }
    function defaultSize(layout) {
        let units = designSizes[layout]
        return Qt.size(fitScreen(Math.round(units[0] * Kirigami.Units.gridUnit), Screen.width),
                       fitScreen(Math.round(units[1] * Kirigami.Units.gridUnit), Screen.height))
    }
    function sizeKey(axis) {
        return windowLayout + axis + "_" + screenKey
    }
    function restoredLength(axis, defaultLength, screenLength) {
        // Earlier versions kept one size per layout for every screen.
        let earlier = Number(windowPreferences.value(windowLayout + axis, defaultLength))
        return Number(windowPreferences.value(sizeKey(axis), fitScreen(earlier, screenLength)))
    }
    function restoreSize() {
        sizeRestored = false
        let size = defaultSize(windowLayout)
        width = Math.max(minimumWidth, restoredLength("Width", size.width, Screen.width))
        height = Math.max(minimumHeight, restoredLength("Height", size.height, Screen.height))
        sizeRestored = true
    }
    function rememberSize() {
        if (!sizeRestored || visibility === Window.Maximized || visibility === Window.FullScreen) return
        windowPreferences.setValue(sizeKey("Width"), Math.max(minimumWidth, width))
        windowPreferences.setValue(sizeKey("Height"), Math.max(minimumHeight, height))
    }
    function moveWindow() {
        movedByUser = true
        startSystemMove()
    }
    function setWindowLayout(layout) {
        if (layout === windowLayout) return
        sizeRestored = false
        windowLayout = layout
        restoreSize()
    }
    function resetWindowSize() {
        let size = defaultSize(windowLayout)
        windowPreferences.setValue(sizeKey("Width"), size.width)
        windowPreferences.setValue(sizeKey("Height"), size.height)
        restoreSize()
    }
    onScreenKeyChanged: if (sizeRestored && !movedByUser) restoreSize()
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
                visible: !window.sidebarLayout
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
                    onPressed: window.moveWindow()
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
                        font.pointSize: Kirigami.Theme.defaultFont.pointSize * 1.2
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
                    visible: !window.sidebarLayout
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
                                        font.pointSize: Kirigami.Theme.defaultFont.pointSize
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
                                    font.pointSize: Kirigami.Theme.defaultFont.pointSize
                                    color: Kirigami.Theme.textColor
                                }
                            }
                        }
                    }
                }

                Rectangle {
                    visible: !window.sidebarLayout
                    Layout.preferredWidth: 1
                    Layout.fillHeight: true
                    color: Kirigami.Theme.alternateBackgroundColor
                }

                ModernSidebar {
                    id: modernSidebar
                    objectName: "modernSidebar"
                    visible: window.sidebarLayout
                    Layout.fillHeight: true
                    Layout.preferredWidth: implicitWidth
                    appWindow: window
                    collapsed: window.windowLayout === "minimal" || window.width < 820
                    selectedIndex: window.selectedNavigationIndex
                    library: trackedGamesPage.library
                    connected: daemonClient.connected
                    paused: daemonClient.paused
                    processScanning: daemonClient.process_scanning
                    krollectConfigured: daemonClient.krollect_configured
                    autoSync: daemonClient.auto_sync
                    waitingToSync: daemonClient.pending_sessions + daemonClient.pending_achievements
                        + daemonClient.pending_catalogs
                    onPageRequested: function(index) { window.showPage(index) }
                    onGameRequested: function(profileId) { window.openGame(profileId) }
                    onServiceMenuRequested: serviceMenu.popup()
                }

                ColumnLayout {
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    // Keeps square page corners inside the window's rounded ones.
                    Layout.rightMargin: window.sidebarLayout ? 4 : 0
                    Layout.bottomMargin: window.sidebarLayout ? 4 : 0
                    spacing: 0

                    StackLayout {
                        id: contentStack
                        Layout.fillWidth: true
                        Layout.fillHeight: true
                        // Room for the hidden drag pill and window buttons.
                        Layout.topMargin: window.sidebarLayout ? 10 : 0
                        currentIndex: 0

                        LibraryPage {
                            id: trackedGamesPage
                            client: daemonClient
                            appWindow: window
                            viewMode: window.effectiveLibraryView
                            posterSize: window.posterSize
                            sortOrder: window.librarySort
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
                            posterSize: window.posterSize
                            windowLayout: window.windowLayout
                            librarySort: window.librarySort
                            onLibrarySortRequested: function(order) { window.librarySort = order }
                            onLibraryViewModeRequested: function(mode) { window.libraryViewMode = mode }
                            onPosterSizeRequested: function(size) { window.posterSize = size }
                            onWindowLayoutRequested: function(layout) { window.setWindowLayout(layout) }
                            onWindowSizeResetRequested: window.resetWindowSize()
                            interfaceSize: windowPreferences.interfaceSize
                            appliedInterfaceSize: window.appliedInterfaceSize
                            onInterfaceSizeRequested: function(size) { windowPreferences.interfaceSize = size }
                            onRestartRequested: {
                                // The new window reads these from disk.
                                windowPreferences.sync()
                                uiPreferences.sync()
                                daemonClient.restart_window()
                            }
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
            }

            Rectangle {
                id: statusBar
                visible: !window.sidebarLayout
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

    HoverHandler {
        id: windowHover
        target: windowSurface
    }
    WindowChrome {
        anchors.fill: parent
        z: 50
        visible: window.sidebarLayout
        appWindow: window
        hover: windowHover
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
        // Earlier versions also had a Detail list.
        if (["poster", "icon"].indexOf(libraryViewMode) < 0) libraryViewMode = "poster"
        if (!uiPreferences.fivePosterSizes) {
            if (posterSize === "small") posterSize = "xsmall"
            else if (posterSize === "large") posterSize = "xlarge"
            uiPreferences.fivePosterSizes = true
        }
        if (["xsmall", "small", "medium", "large", "xlarge"].indexOf(posterSize) < 0) posterSize = "medium"
        if (["classic", "modern", "minimal"].indexOf(windowLayout) < 0) windowLayout = "classic"
        if (["title", "lastPlayed", "playtime", "achievements"].indexOf(librarySort) < 0) librarySort = "title"
        appliedInterfaceSize = windowPreferences.interfaceSize
        restoreSize()
        daemonClient.refresh()
    }
}
