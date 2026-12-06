import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// The large heading each page opens with: a small uppercase caption, a bold
// title and a short description, with optional actions on the right.
RowLayout {
    id: header
    property string eyebrow: ""
    property string title: ""
    property string description: ""
    default property alias actions: actionRow.data
    Layout.fillWidth: true
    Layout.bottomMargin: Kirigami.Units.smallSpacing
    spacing: Kirigami.Units.gridUnit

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
        Layout.alignment: Qt.AlignBottom
        spacing: Kirigami.Units.smallSpacing
    }
}
