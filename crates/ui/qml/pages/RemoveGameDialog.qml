import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// Confirms removing a game and its local history from the Library.
Controls.Dialog {
    id: dialog
    objectName: "removeGameDialog"
    property var client
    property string profileId: ""
    property string gameTitle: ""
    signal removed()

    width: Math.min(480, parent.width * 0.8)
    height: Math.min(implicitHeight, parent.height * 0.8)
    x: (parent.width - width) / 2
    y: (parent.height - height) / 2
    title: qsTr("Remove from Library?")
    modal: true
    standardButtons: Controls.Dialog.Cancel | Controls.Dialog.Ok
    onAccepted: if (client.remove_profile(profileId)) removed()

    ColumnLayout {
        width: dialog.availableWidth
        spacing: Kirigami.Units.smallSpacing
        Controls.Label {
            Layout.fillWidth: true
            visible: text.length > 0
            text: dialog.gameTitle
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            font.weight: Font.DemiBold
        }
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            text: qsTr("Local playtime, achievement history, metadata, artwork, and cached catalogs will be deleted. The game installation, prefix, runtime saves, and emulator files will not be changed.")
        }
    }
}
