import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

// Confirms deleting play sessions from the local history.
Controls.Dialog {
    id: dialog
    objectName: "deleteSessionsDialog"
    property var client
    // The sessions to delete: objects with session_id and duration_seconds.
    property var sessions: []
    // Says which session this is when there is only one, e.g. its date.
    property string sessionText: ""
    // False when the caller knows none of the sessions reached Krollect.
    property bool maybeSynced: true
    signal deleted()

    readonly property int totalSeconds: sessions.reduce(function(sum, session) {
        return sum + (session.duration_seconds || 0)
    }, 0)

    function playtime(seconds) {
        var hours = Math.floor(seconds / 3600)
        var minutes = Math.floor((seconds % 3600) / 60)
        if (hours > 0) return qsTr("%1h %2m").arg(hours).arg(minutes)
        if (minutes > 0) return qsTr("%1m").arg(minutes)
        return qsTr("%1s").arg(seconds)
    }

    width: Math.min(440, parent.width * 0.8)
    height: Math.min(implicitHeight, parent.height * 0.8)
    x: (parent.width - width) / 2
    y: (parent.height - height) / 2
    title: sessions.length === 1 ? qsTr("Delete session?")
                                 : qsTr("Delete %1 sessions?").arg(sessions.length)
    modal: true
    standardButtons: Controls.Dialog.Cancel | Controls.Dialog.Ok
    Component.onCompleted: standardButton(Controls.Dialog.Ok).text = qsTr("Delete")
    onAccepted: {
        var ids = sessions.map(function(session) { return session.session_id })
        if (client && client.delete_sessions(JSON.stringify(ids))) deleted()
    }

    ColumnLayout {
        width: dialog.availableWidth
        spacing: Kirigami.Units.smallSpacing
        Controls.Label {
            Layout.fillWidth: true
            text: dialog.sessions.length === 1 && dialog.sessionText.length > 0
                ? qsTr("%1 · %2").arg(dialog.sessionText).arg(dialog.playtime(dialog.totalSeconds))
                : qsTr("%1 of playtime").arg(dialog.playtime(dialog.totalSeconds))
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            font.weight: Font.DemiBold
        }
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            text: qsTr("Their playtime is removed from the totals. This cannot be undone.")
        }
        Controls.Label {
            Layout.fillWidth: true
            visible: dialog.maybeSynced && !!dialog.client && dialog.client.krollect_configured
            wrapMode: Text.WordWrap
            color: Kirigami.Theme.neutralTextColor
            text: qsTr("Sessions already sent to Krollect stay there; Krollect cannot delete them.")
        }
    }
}
