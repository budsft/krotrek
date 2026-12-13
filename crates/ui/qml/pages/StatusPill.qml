import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// A rounded state badge: a coloured dot and a short label on a tint of
// the same colour.
Rectangle {
    id: pill
    property string text: ""
    property color tone: Kirigami.Theme.disabledTextColor
    property string tip: ""
    implicitWidth: pillRow.implicitWidth + 22
    implicitHeight: Math.max(26, pillRow.implicitHeight + 10)
    radius: height / 2
    color: Qt.alpha(tone, 0.12)
    border.color: Qt.alpha(tone, 0.4)
    HoverHandler { id: pillHover }
    Controls.ToolTip.visible: pillHover.hovered && pill.tip.length > 0
    Controls.ToolTip.delay: 400
    Controls.ToolTip.text: pill.tip
    RowLayout {
        id: pillRow
        anchors.centerIn: parent
        spacing: 7
        Rectangle {
            Layout.preferredWidth: 7
            Layout.preferredHeight: 7
            radius: 4
            color: pill.tone
        }
        Controls.Label {
            text: pill.text
            textFormat: Text.PlainText
            font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
            font.weight: Font.DemiBold
            color: pill.tone
        }
    }
}
