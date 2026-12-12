import QtQuick
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami

// The sidebar layouts' hidden window controls, as in Vaemur: a drag pill
// that appears along the top edge's middle, and minimize and close buttons
// that appear near the top-right corner. `hover` follows the pointer over
// the whole window.
Item {
    id: chrome
    required property var appWindow
    required property HoverHandler hover

    readonly property point pointer: hover.point.position
    readonly property bool nearTop: hover.hovered && pointer.y < 40
    readonly property bool nearCorner: hover.hovered && pointer.x > width - 110 && pointer.y < 52

    MouseArea {
        id: pillArea
        objectName: "windowDragPill"
        width: 150
        height: 22
        anchors.horizontalCenter: parent.horizontalCenter
        hoverEnabled: true
        cursorShape: pressed ? Qt.ClosedHandCursor : Qt.OpenHandCursor
        onPressed: chrome.appWindow.startSystemMove()
        Accessible.role: Accessible.Grip
        Accessible.name: qsTr("Move window")

        Rectangle {
            anchors.centerIn: parent
            width: pillArea.containsMouse ? 58 : 42
            height: 5
            radius: 2.5
            color: pillArea.containsMouse ? Kirigami.Theme.highlightColor : Kirigami.Theme.textColor
            opacity: pillArea.containsMouse ? 0.8 : (chrome.nearTop ? 0.3 : 0)
            Behavior on opacity { NumberAnimation { duration: 160 } }
            Behavior on width { NumberAnimation { duration: 120; easing.type: Easing.OutCubic } }
        }
    }

    component CornerButton: Rectangle {
        id: cornerButton
        property string iconName: ""
        property string label: ""
        property color hoverColor: Qt.alpha(Kirigami.Theme.textColor, 0.18)
        property color hoverIconColor: Kirigami.Theme.textColor
        signal clicked()
        width: 24
        height: 24
        radius: 12
        opacity: chrome.nearCorner || area.containsMouse ? 1 : 0
        visible: opacity > 0
        color: area.containsMouse ? hoverColor : Qt.alpha(Kirigami.Theme.textColor, 0.09)
        Behavior on opacity { NumberAnimation { duration: 160 } }
        Behavior on color { ColorAnimation { duration: 120 } }
        Accessible.role: Accessible.Button
        Accessible.name: label

        Kirigami.Icon {
            anchors.centerIn: parent
            width: 14
            height: 14
            source: cornerButton.iconName
            isMask: true
            color: area.containsMouse ? cornerButton.hoverIconColor : Kirigami.Theme.textColor
        }
        MouseArea {
            id: area
            anchors.fill: parent
            anchors.margins: -4
            hoverEnabled: true
            cursorShape: Qt.PointingHandCursor
            onClicked: cornerButton.clicked()
        }
        Controls.ToolTip.visible: area.containsMouse
        Controls.ToolTip.delay: 900
        Controls.ToolTip.text: label
    }

    CornerButton {
        objectName: "hiddenMinimizeButton"
        x: chrome.width - 66
        y: 8
        iconName: "window-minimize-symbolic"
        label: qsTr("Minimize")
        onClicked: chrome.appWindow.showMinimized()
    }
    CornerButton {
        objectName: "hiddenCloseButton"
        x: chrome.width - 34
        y: 8
        iconName: "window-close-symbolic"
        label: qsTr("Close")
        hoverColor: "#e55362"
        hoverIconColor: "white"
        onClicked: chrome.appWindow.close()
    }
}
