pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// The Modern layout's navigation: Krotrek's logo and name, the pages as
// rows with an icon, a name and an optional badge, and the Library view and
// Settings at the bottom. When `collapsed` it is an icon-only rail.
Rectangle {
    id: sidebar
    property var appWindow
    property int selectedIndex: 0
    property bool collapsed: false
    property int libraryCount: 0
    property bool gameRunning: false
    property string libraryViewMode: "poster"
    property string posterSize: "medium"
    // The Status row's dot; transparent hides it.
    property color statusDot: "transparent"
    property int waitingToSync: 0
    signal pageRequested(int index)
    signal serviceMenuRequested()
    signal libraryViewModeRequested(string mode)
    signal posterSizeRequested(string size)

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

    // Matches the window's rounding, which the sidebar's left corners follow.
    property real cornerRadius: 11

    implicitWidth: collapsed ? 64 : 206
    Behavior on implicitWidth { NumberAnimation { duration: 160; easing.type: Easing.OutCubic } }
    color: "transparent"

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

    // A small round icon button, as in the footer.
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
        readonly property string badge: page.pageIndex === 0 && sidebar.libraryCount > 0
            ? String(sidebar.libraryCount)
            : (page.pageIndex === 2 && sidebar.waitingToSync > 0 ? String(sidebar.waitingToSync) : "")
        readonly property bool dot: (page.pageIndex === 4 && sidebar.statusDot.a > 0)
            || (page.pageIndex === 0 && sidebar.gameRunning)
        readonly property color dotColor: page.pageIndex === 0
            ? Kirigami.Theme.positiveTextColor : sidebar.statusDot
        Layout.fillWidth: true
        implicitHeight: 40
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
                anchors.right: badgeItem.visible ? badgeItem.left : (dotItem.visible ? dotItem.left : parent.right)
                anchors.rightMargin: 6
                anchors.verticalCenter: parent.verticalCenter
                text: row.page.label
                elide: Text.ElideRight
                font.pixelSize: 13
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
                height: 20
                radius: 10
                color: row.active ? Qt.alpha(Kirigami.Theme.highlightColor, 0.28) : Qt.alpha(Kirigami.Theme.textColor, 0.07)
                Controls.Label {
                    id: badgeText
                    anchors.centerIn: parent
                    text: row.badge
                    font.pixelSize: 11
                    font.weight: Font.DemiBold
                    color: row.active ? Kirigami.Theme.textColor : Kirigami.Theme.disabledTextColor
                }
            }
            // A running game or the daemon's state; in the corner when collapsed.
            Rectangle {
                id: dotItem
                visible: row.dot
                width: 8
                height: 8
                radius: 4
                x: sidebar.collapsed ? parent.width / 2 + 7
                    : (badgeItem.visible ? badgeItem.x - width - 6 : parent.width - width - 8)
                y: sidebar.collapsed ? 4 : (parent.height - height) / 2
                color: row.dotColor
                border.width: sidebar.collapsed ? 1.5 : 0
                border.color: Kirigami.Theme.alternateBackgroundColor
            }
        }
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
                    font.pixelSize: 17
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
                Controls.Label {
                    visible: !sidebar.collapsed
                    Layout.leftMargin: 8
                    Layout.topMargin: section.index === 0 ? 4 : 14
                    Layout.bottomMargin: 4
                    text: section.modelData.title
                    font.pixelSize: 10
                    font.weight: Font.DemiBold
                    font.letterSpacing: 1.3
                    font.capitalization: Font.AllUppercase
                    color: Kirigami.Theme.disabledTextColor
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

        Item { Layout.fillHeight: true }

        Rectangle {
            Layout.fillWidth: true
            Layout.leftMargin: 4
            Layout.rightMargin: 4
            Layout.bottomMargin: 6
            Layout.preferredHeight: 1
            color: Qt.alpha(Kirigami.Theme.textColor, 0.08)
        }
        GridLayout {
            Layout.alignment: Qt.AlignHCenter
            columns: sidebar.collapsed ? 1 : 2
            columnSpacing: 10
            rowSpacing: 4
            RoundButton {
                id: viewButton
                objectName: "sidebarViewButton"
                iconName: sidebar.libraryViewMode === "minimal" ? "view-list-text"
                    : (sidebar.libraryViewMode === "icon" ? "view-list-icons" : "view-grid")
                tip: qsTr("Library view")
                onClicked: viewMenu.popup(viewButton, 0, -viewMenu.implicitHeight - 4)
            }
            RoundButton {
                objectName: "sidebarSettingsButton"
                iconName: "settings-configure"
                tip: qsTr("Settings")
                active: sidebar.selectedIndex === 5
                onClicked: sidebar.pageRequested(5)
            }
        }
    }

    Controls.Menu {
        id: viewMenu
        Repeater {
            model: [
                {mode: "poster", label: qsTr("Poster"), iconName: "view-preview"},
                {mode: "icon", label: qsTr("Icon"), iconName: "view-list-icons"},
                {mode: "minimal", label: qsTr("Minimal"), iconName: "view-list-text"}
            ]
            delegate: Controls.MenuItem {
                required property var modelData
                text: modelData.label
                icon.name: modelData.iconName
                checkable: true
                checked: sidebar.libraryViewMode === modelData.mode
                onTriggered: sidebar.libraryViewModeRequested(modelData.mode)
            }
        }
        Controls.MenuSeparator {}
        Repeater {
            model: [
                {size: "small", label: qsTr("Small posters")},
                {size: "medium", label: qsTr("Medium posters")},
                {size: "large", label: qsTr("Large posters")}
            ]
            delegate: Controls.MenuItem {
                required property var modelData
                text: modelData.label
                checkable: true
                checked: sidebar.posterSize === modelData.size
                onTriggered: sidebar.posterSizeRequested(modelData.size)
            }
        }
    }
}
