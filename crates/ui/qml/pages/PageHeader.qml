import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// The large heading each page opens with: a small uppercase caption, a bold
// title and a short description, with optional actions on the right, or
// below it when the page is too narrow for both side by side.
GridLayout {
    id: header
    property string eyebrow: ""
    property string title: ""
    property string description: ""
    default property alias actions: actionRow.data
    // The header's width comes from its page, never from its content, so
    // this cannot feed back into itself.
    readonly property bool stacked: width > 0 && width < actionRow.implicitWidth + 320
    Layout.fillWidth: true
    Layout.bottomMargin: Kirigami.Units.smallSpacing
    columns: stacked ? 1 : 2
    columnSpacing: Kirigami.Units.gridUnit
    rowSpacing: Kirigami.Units.largeSpacing

    ColumnLayout {
        Layout.fillWidth: true
        Layout.minimumWidth: 0
        spacing: 6
        Controls.Label {
            visible: header.eyebrow.length > 0
            text: header.eyebrow
            font.pixelSize: 11
            font.weight: Font.DemiBold
            font.letterSpacing: 1.4
            font.capitalization: Font.AllUppercase
            color: Kirigami.Theme.disabledTextColor
        }
        Controls.Label {
            Layout.fillWidth: true
            text: header.title
            textFormat: Text.PlainText
            font.pixelSize: 30
            font.weight: Font.Bold
            elide: Text.ElideRight
        }
        Controls.Label {
            Layout.fillWidth: true
            visible: header.description.length > 0
            text: header.description
            wrapMode: Text.WordWrap
            color: Kirigami.Theme.disabledTextColor
        }
    }
    RowLayout {
        id: actionRow
        visible: children.length > 0
        Layout.alignment: header.stacked ? Qt.AlignLeft : Qt.AlignBottom
        spacing: Kirigami.Units.smallSpacing
    }
}
