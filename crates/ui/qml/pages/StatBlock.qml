import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// A labelled figure: a small uppercase caption over a large value.
ColumnLayout {
    id: stat
    property string label: ""
    property string value: ""
    property string suffix: ""
    property string tip: ""
    property bool muted: false
    property bool small: false
    property color valueColor: Kirigami.Theme.textColor
    spacing: small ? 0 : 2
    Controls.Label {
        text: stat.label
        font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.85
        font.weight: Font.DemiBold
        font.letterSpacing: 1.3
        font.capitalization: Font.AllUppercase
        color: Kirigami.Theme.disabledTextColor
    }
    RowLayout {
        spacing: 6
        HoverHandler { id: statHover }
        Controls.ToolTip.visible: statHover.hovered && stat.tip.length > 0
        Controls.ToolTip.delay: 400
        Controls.ToolTip.text: stat.tip
        Controls.Label {
            text: stat.value
            textFormat: Text.PlainText
            font.pointSize: Kirigami.Theme.defaultFont.pointSize * (stat.small ? 1.3 : 1.65)
            font.weight: Font.DemiBold
            color: stat.muted ? Kirigami.Theme.disabledTextColor : stat.valueColor
        }
        Controls.Label {
            visible: stat.suffix.length > 0
            Layout.alignment: Qt.AlignBaseline
            text: stat.suffix
            font.pointSize: Kirigami.Theme.defaultFont.pointSize
            color: Kirigami.Theme.disabledTextColor
        }
    }
}
