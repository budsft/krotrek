pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// The sidebar of the Modern and Minimal layouts: Krotrek's logo and name, the
// pages as rows with an icon, a name and an optional badge, the most
// recently played games, and the daemon's state beside Settings at the
// bottom. When `collapsed` it is an icon-only rail.
Rectangle {
    id: sidebar
    property var appWindow
    property int selectedIndex: 0
    property bool collapsed: false
    property var library: []
    property bool connected: false
    property bool paused: false
    property bool processScanning: true
    property bool krollectConfigured: false
    property bool autoSync: true
    property int waitingToSync: 0
    signal pageRequested(int index)
    signal gameRequested(string profileId)
    signal serviceMenuRequested()

    // Matches the window's rounding, which the sidebar's left corners follow.
    property real cornerRadius: 11

    readonly property var sections: [
        {
            title: qsTr("Browse"),
            pages: [
                {label: qsTr("Library"), iconName: "folder-games-symbolic", pageIndex: 0},
                {label: qsTr("Discovery"), iconName: "map-flat-symbolic", pageIndex: 1},
                {label: qsTr("Transfer"), iconName: "document-swap-symbolic", pageIndex: 3}
            ]
        },
        {
            title: qsTr("System"),
            pages: [
                {label: qsTr("Connect"), iconName: "network-connect", pageIndex: 2},
                {label: qsTr("Status"), iconName: "help-about-symbolic", pageIndex: 4},
                {label: qsTr("Directory"), iconName: "folder", pageIndex: 7}
            ]
        }
    ]
    // Up to three games, the one playing now first, then most recently played.
    readonly property var recentGames: library
        .filter(function(game) { return game.running || !!game.last_played_at })
        .sort(function(a, b) {
            if (a.running !== b.running) return a.running ? -1 : 1
            return Date.parse(b.last_played_at || 0) - Date.parse(a.last_played_at || 0)
        })
        .slice(0, 3)
    readonly property color stateColor: !connected ? Kirigami.Theme.negativeTextColor
        : (paused ? Kirigami.Theme.neutralTextColor : Kirigami.Theme.positiveTextColor)
    readonly property string stateText: !connected ? qsTr("Daemon unavailable")
        : (paused ? qsTr("Daemon paused") : qsTr("Daemon running"))
    readonly property string stateDetail: {
        if (!connected || paused) return qsTr("Open Status")
        let parts = [processScanning ? qsTr("Scanning on") : qsTr("Scanning off")]
        if (krollectConfigured && autoSync)
            parts.push(waitingToSync > 0 ? qsTr("%1 to sync").arg(waitingToSync) : qsTr("Synced"))
        return parts.join(" · ")
    }

    implicitWidth: collapsed ? 64 : 212
    Behavior on implicitWidth { NumberAnimation { duration: 160; easing.type: Easing.OutCubic } }
    color: "transparent"

    function artworkUrl(path, version) {
        return path ? "file://" + path + "?v=" + (version || 0) : ""
    }

    // Only the left corners are rounded: the right ones are clipped off.
    Item {
        anchors.fill: parent
        clip: true
        Rectangle {
            width: parent.width + sidebar.cornerRadius
            height: parent.height
            radius: sidebar.cornerRadius
            color: Kirigami.Theme.alternateBackgroundColor
        }
    }
    Rectangle {
        anchors.right: parent.right
        anchors.top: parent.top
        anchors.bottom: parent.bottom
        width: 1
        color: Qt.alpha(Kirigami.Theme.textColor, 0.06)
    }

    // A small round icon button.
    component RoundButton: Controls.AbstractButton {
        id: roundButton
        property string iconName: ""
        property string tip: ""
        property bool active: false
        implicitWidth: 34
        implicitHeight: 34
        hoverEnabled: true
        Accessible.name: tip
        Controls.ToolTip.visible: hovered && tip.length > 0
        Controls.ToolTip.delay: 600
        Controls.ToolTip.text: tip
        background: Rectangle {
            radius: height / 2
            color: roundButton.active ? Qt.alpha(Kirigami.Theme.highlightColor, 0.18)
                : (roundButton.hovered ? Qt.alpha(Kirigami.Theme.textColor, 0.09) : "transparent")
            border.width: roundButton.visualFocus ? 2 : 0
            border.color: Kirigami.Theme.highlightColor
        }
        contentItem: Item {
            Kirigami.Icon {
                anchors.centerIn: parent
                width: 18
                height: 18
                source: roundButton.iconName
                isMask: true
                color: roundButton.active || roundButton.hovered
                    ? Kirigami.Theme.highlightColor : Kirigami.Theme.textColor
            }
        }
    }

    // One page in the list.
    component NavigationRow: Controls.AbstractButton {
        id: row
        required property var page
        readonly property bool active: sidebar.selectedIndex === page.pageIndex
        readonly property string badge: page.pageIndex === 0 && sidebar.library.length > 0
            ? String(sidebar.library.length) : ""
        Layout.fillWidth: true
        implicitHeight: 38
        hoverEnabled: true
        focusPolicy: Qt.StrongFocus
        Accessible.role: Accessible.PageTab
        Accessible.name: page.label
        onClicked: sidebar.pageRequested(page.pageIndex)
        Controls.ToolTip.visible: sidebar.collapsed && hovered
        Controls.ToolTip.delay: 300
        Controls.ToolTip.text: page.label

        background: Rectangle {
            radius: 11
            color: row.active ? Qt.alpha(Kirigami.Theme.highlightColor, 0.16)
                : (row.hovered ? Qt.alpha(Kirigami.Theme.textColor, 0.07) : "transparent")
            border.width: row.visualFocus ? 1 : 0
            border.color: Kirigami.Theme.highlightColor
            Behavior on color { ColorAnimation { duration: 140 } }

            Rectangle {
                visible: row.active && !sidebar.collapsed
                anchors.verticalCenter: parent.verticalCenter
                width: 3
                height: 18
                radius: 1.5
                color: Kirigami.Theme.highlightColor
            }
        }
        contentItem: Item {
            Kirigami.Icon {
                id: rowIcon
                x: sidebar.collapsed ? (parent.width - width) / 2 : 6
                anchors.verticalCenter: parent.verticalCenter
                width: 20
                height: 20
                source: row.page.iconName
                isMask: true
                color: row.active || row.hovered ? Kirigami.Theme.highlightColor : Kirigami.Theme.textColor
            }
            Controls.Label {
                visible: !sidebar.collapsed
                anchors.left: rowIcon.right
                anchors.leftMargin: 11
                anchors.right: badgeItem.visible ? badgeItem.left : parent.right
                anchors.rightMargin: 6
                anchors.verticalCenter: parent.verticalCenter
                text: row.page.label
                elide: Text.ElideRight
                font.pointSize: Kirigami.Theme.defaultFont.pointSize
                font.weight: row.active ? Font.DemiBold : Font.Normal
                color: Kirigami.Theme.textColor
            }
            Rectangle {
                id: badgeItem
                visible: !sidebar.collapsed && row.badge.length > 0
                anchors.right: parent.right
                anchors.rightMargin: 4
                anchors.verticalCenter: parent.verticalCenter
                width: Math.max(22, badgeText.implicitWidth + 12)
                height: Math.max(20, badgeText.implicitHeight + 6)
                radius: height / 2
                color: row.active ? Qt.alpha(Kirigami.Theme.highlightColor, 0.28) : Qt.alpha(Kirigami.Theme.textColor, 0.07)
                Controls.Label {
                    id: badgeText
                    anchors.centerIn: parent
                    text: row.badge
                    font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.8
                    font.weight: Font.DemiBold
                    color: row.active ? Kirigami.Theme.textColor : Kirigami.Theme.disabledTextColor
                }
            }
        }
    }

    // A recently played game: its icon and title, green while it runs.
    component RecentRow: Controls.AbstractButton {
        id: recent
        required property var game
        readonly property string title: game.title || qsTr("Steam %1").arg(game.app_id)
        Layout.fillWidth: true
        implicitHeight: 34
        hoverEnabled: true
        focusPolicy: Qt.StrongFocus
        Accessible.name: qsTr("Open %1").arg(title)
        onClicked: sidebar.gameRequested(game.profile_id)
        background: Rectangle {
            radius: 10
            color: recent.hovered ? Qt.alpha(Kirigami.Theme.textColor, 0.07) : "transparent"
            border.width: recent.visualFocus ? 1 : 0
            border.color: Kirigami.Theme.highlightColor
        }
        contentItem: RowLayout {
            spacing: 10
            Item {
                Layout.leftMargin: 4
                Layout.preferredWidth: 24
                Layout.preferredHeight: 24
                Kirigami.ShadowedRectangle {
                    anchors.fill: parent
                    radius: 6
                    color: Kirigami.Theme.backgroundColor
                    Kirigami.ShadowedTexture {
                        anchors.fill: parent
                        radius: parent.radius
                        color: "transparent"
                        visible: recentIcon.status === Image.Ready
                        source: Image {
                            id: recentIcon
                            source: sidebar.artworkUrl(recent.game.icon_path, recent.game.artwork_version)
                            sourceSize.width: 72
                            asynchronous: true
                            visible: false
                        }
                    }
                    Kirigami.Icon {
                        anchors.centerIn: parent
                        width: 14
                        height: 14
                        visible: recentIcon.status !== Image.Ready
                        source: "input-gaming"
                        isMask: true
                        color: Kirigami.Theme.disabledTextColor
                    }
                }
                Rectangle {
                    visible: !!recent.game.running
                    x: parent.width - 6
                    y: -3
                    width: 9
                    height: 9
                    radius: 4.5
                    color: Kirigami.Theme.positiveTextColor
                    border.width: 1.5
                    border.color: Kirigami.Theme.alternateBackgroundColor
                }
            }
            Controls.Label {
                Layout.fillWidth: true
                Layout.minimumWidth: 0
                text: recent.title
                textFormat: Text.PlainText
                elide: Text.ElideRight
                font.pointSize: Kirigami.Theme.defaultFont.pointSize
                color: recent.game.running ? Kirigami.Theme.positiveTextColor : Kirigami.Theme.textColor
            }
        }
    }

    component SectionLabel: Controls.Label {
        visible: !sidebar.collapsed
        Layout.leftMargin: 8
        Layout.topMargin: 14
        Layout.bottomMargin: 4
        font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.85
        font.weight: Font.DemiBold
        font.letterSpacing: 1.3
        font.capitalization: Font.AllUppercase
        color: Kirigami.Theme.disabledTextColor
    }

    ColumnLayout {
        anchors.fill: parent
        anchors.topMargin: 14
        anchors.bottomMargin: 10
        anchors.leftMargin: 10
        anchors.rightMargin: 11
        spacing: 2

        // The logo opens the service menu; the rest of the header moves the window.
        Item {
            Layout.fillWidth: true
            Layout.preferredHeight: 40
            Layout.bottomMargin: 6
            MouseArea {
                anchors.fill: parent
                acceptedButtons: Qt.LeftButton
                onPressed: if (sidebar.appWindow) sidebar.appWindow.startSystemMove()
            }
            Row {
                x: sidebar.collapsed ? (parent.width - logoButton.width) / 2 : 0
                anchors.verticalCenter: parent.verticalCenter
                spacing: 8
                Controls.ToolButton {
                    id: logoButton
                    width: 38
                    height: 38
                    padding: 0
                    Accessible.name: qsTr("Krotrek service menu")
                    onClicked: sidebar.serviceMenuRequested()
                    contentItem: Item {
                        Image {
                            anchors.centerIn: parent
                            width: 30
                            height: 30
                            source: "qrc:/qt/qml/io/github/budsft/krotrek/assets/krotrek.svg"
                            sourceSize.width: 60
                            sourceSize.height: 60
                            fillMode: Image.PreserveAspectFit
                        }
                    }
                    background: Rectangle {
                        radius: 9
                        color: logoButton.hovered ? Qt.alpha(Kirigami.Theme.textColor, 0.09) : "transparent"
                    }
                }
                Controls.Label {
                    visible: !sidebar.collapsed
                    anchors.verticalCenter: parent.verticalCenter
                    text: qsTr("Krotrek")
                    font.pointSize: Kirigami.Theme.defaultFont.pointSize * 1.3
                    font.weight: Font.Bold
                    color: Kirigami.Theme.textColor
                }
            }
        }

        Repeater {
            model: sidebar.sections
            delegate: ColumnLayout {
                id: section
                required property var modelData
                required property int index
                Layout.fillWidth: true
                spacing: 2
                SectionLabel {
                    Layout.topMargin: section.index === 0 ? 4 : 14
                    text: section.modelData.title
                }
                Kirigami.Separator {
                    visible: sidebar.collapsed && section.index > 0
                    Layout.fillWidth: true
                    Layout.topMargin: 8
                    Layout.bottomMargin: 8
                    Layout.leftMargin: 8
                    Layout.rightMargin: 8
                    opacity: 0.5
                }
                Repeater {
                    model: section.modelData.pages
                    delegate: NavigationRow {
                        required property var modelData
                        page: modelData
                    }
                }
            }
        }

        ColumnLayout {
            objectName: "sidebarRecentGames"
            visible: !sidebar.collapsed && sidebar.recentGames.length > 0
            Layout.fillWidth: true
            spacing: 2
            SectionLabel {
                text: qsTr("Recent")
            }
            Repeater {
                model: sidebar.recentGames
                delegate: RecentRow {
                    required property var modelData
                    game: modelData
                }
            }
        }

        Item { Layout.fillHeight: true }

        Rectangle {
            Layout.fillWidth: true
            Layout.leftMargin: 4
            Layout.rightMargin: 4
            Layout.bottomMargin: 6
            Layout.preferredHeight: 1
            color: Qt.alpha(Kirigami.Theme.textColor, 0.08)
        }

        // The daemon's state, which opens the Status page, beside Settings.
        GridLayout {
            Layout.fillWidth: true
            columns: sidebar.collapsed ? 1 : 2
            columnSpacing: 4
            rowSpacing: 4

            Controls.AbstractButton {
                id: stateButton
                objectName: "sidebarDaemonState"
                Layout.fillWidth: !sidebar.collapsed
                Layout.alignment: Qt.AlignHCenter
                implicitHeight: 40
                implicitWidth: sidebar.collapsed ? 34 : 120
                hoverEnabled: true
                Accessible.name: sidebar.stateText
                onClicked: sidebar.pageRequested(4)
                Controls.ToolTip.visible: sidebar.collapsed && hovered
                Controls.ToolTip.delay: 300
                Controls.ToolTip.text: sidebar.stateText + "\n" + sidebar.stateDetail
                background: Rectangle {
                    radius: 10
                    color: stateButton.hovered ? Qt.alpha(Kirigami.Theme.textColor, 0.07) : "transparent"
                }
                contentItem: Item {
                    Rectangle {
                        id: stateDot
                        x: sidebar.collapsed ? (parent.width - width) / 2 : 8
                        anchors.verticalCenter: parent.verticalCenter
                        width: 10
                        height: 10
                        radius: 5
                        color: sidebar.stateColor
                        Rectangle {
                            anchors.centerIn: parent
                            width: 18
                            height: 18
                            radius: 9
                            color: "transparent"
                            border.width: 2
                            border.color: sidebar.stateColor
                            opacity: 0
                            SequentialAnimation on opacity {
                                running: sidebar.connected && !sidebar.paused && stateButton.visible
                                loops: Animation.Infinite
                                NumberAnimation { from: 0.45; to: 0; duration: 1600 }
                                PauseAnimation { duration: 2400 }
                            }
                        }
                    }
                    Column {
                        visible: !sidebar.collapsed
                        anchors.left: stateDot.right
                        anchors.leftMargin: 10
                        anchors.right: parent.right
                        anchors.verticalCenter: parent.verticalCenter
                        spacing: 1
                        Controls.Label {
                            width: parent.width
                            text: sidebar.stateText
                            elide: Text.ElideRight
                            font.pointSize: Kirigami.Theme.defaultFont.pointSize
                            font.weight: Font.DemiBold
                            color: sidebar.connected && !sidebar.paused
                                ? Kirigami.Theme.textColor : sidebar.stateColor
                        }
                        Controls.Label {
                            width: parent.width
                            text: sidebar.stateDetail
                            elide: Text.ElideRight
                            font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
                            color: Kirigami.Theme.disabledTextColor
                        }
                    }
                }
            }
            RoundButton {
                objectName: "sidebarSettingsButton"
                Layout.alignment: Qt.AlignHCenter
                iconName: "settings-configure"
                tip: qsTr("Settings")
                active: sidebar.selectedIndex === 5
                onClicked: sidebar.pageRequested(5)
            }
        }
    }
}
