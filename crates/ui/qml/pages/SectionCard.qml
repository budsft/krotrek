import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// A rounded card holding one section of a page: an icon and heading, an
// optional description, optional controls on the heading's right, then
// the section's content.
Rectangle {
    id: card
    property string heading: ""
    property string symbol: ""
    property string description: ""
    property alias actions: actionRow.data
    default property alias body: sectionBody.data
    Layout.fillWidth: true
    Layout.preferredWidth: 1
    Layout.alignment: Qt.AlignTop
    implicitHeight: sectionColumn.implicitHeight + 36
    radius: 14
    color: Kirigami.Theme.alternateBackgroundColor
    border.color: Qt.alpha(Kirigami.Theme.textColor, 0.06)

    ColumnLayout {
        id: sectionColumn
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.top: parent.top
        anchors.margins: 18
        spacing: 14
        ColumnLayout {
            Layout.fillWidth: true
            spacing: 6
            RowLayout {
                Layout.fillWidth: true
                spacing: 10
                Kirigami.Icon {
                    visible: card.symbol.length > 0
                    source: card.symbol
                    Layout.preferredWidth: 18
                    Layout.preferredHeight: 18
                    color: Kirigami.Theme.disabledTextColor
                }
                Controls.Label {
                    Layout.fillWidth: true
                    Layout.minimumWidth: 0
                    text: card.heading
                    font.pixelSize: 15
                    font.weight: Font.DemiBold
                    elide: Text.ElideRight
                }
                RowLayout {
                    id: actionRow
                    spacing: Kirigami.Units.smallSpacing
                }
            }
            Controls.Label {
                Layout.fillWidth: true
                visible: card.description.length > 0
                text: card.description
                wrapMode: Text.WordWrap
                font.pixelSize: 12
                color: Kirigami.Theme.disabledTextColor
            }
        }
        ColumnLayout {
            id: sectionBody
            Layout.fillWidth: true
            spacing: 10
        }
    }
}
