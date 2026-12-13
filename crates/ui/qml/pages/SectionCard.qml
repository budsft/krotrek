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
            // In a narrow card the actions move under the heading instead of
            // squeezing it; the card's width never depends on them.
            GridLayout {
                id: headingGrid
                // Card margins, icon and gaps, and up to 110 px of heading.
                readonly property bool stacked: card.width > 0
                    && card.width < 74 + Math.min(headingLabel.implicitWidth, 110)
                        + actionRow.implicitWidth
                Layout.fillWidth: true
                columnSpacing: 10
                rowSpacing: 8
                Kirigami.Icon {
                    visible: card.symbol.length > 0
                    source: card.symbol
                    Layout.row: 0
                    Layout.column: 0
                    Layout.preferredWidth: 18
                    Layout.preferredHeight: 18
                    color: Kirigami.Theme.disabledTextColor
                }
                Controls.Label {
                    id: headingLabel
                    Layout.row: 0
                    Layout.column: 1
                    Layout.fillWidth: true
                    Layout.minimumWidth: 0
                    text: card.heading
                    font.pointSize: Kirigami.Theme.defaultFont.pointSize * 1.15
                    font.weight: Font.DemiBold
                    elide: Text.ElideRight
                }
                RowLayout {
                    id: actionRow
                    Layout.row: headingGrid.stacked ? 1 : 0
                    Layout.column: headingGrid.stacked ? 1 : 2
                    spacing: Kirigami.Units.smallSpacing
                }
            }
            Controls.Label {
                Layout.fillWidth: true
                visible: card.description.length > 0
                text: card.description
                wrapMode: Text.WordWrap
                font.pointSize: Kirigami.Theme.defaultFont.pointSize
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
