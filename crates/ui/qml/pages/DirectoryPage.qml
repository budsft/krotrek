pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

Kirigami.ScrollablePage {
    id: page
    title: qsTr("Directory")

    readonly property var knownDirectories: [
        {
            name: qsTr("Goldberg"),
            paths: [
                "PREFIX/drive_c/users/<USER>/AppData/Roaming/Goldberg SteamEmu Saves/<APPID>/achievements.json",
                "PREFIX/drive_c/users/<USER>/AppData/Local/Goldberg SteamEmu Saves/<APPID>/achievements.json"
            ]
        },
        {
            name: qsTr("GBE Fork / GSE"),
            paths: [
                "PREFIX/drive_c/users/<USER>/AppData/Roaming/GSE Saves/<APPID>/achievements.json",
                "PREFIX/drive_c/users/<USER>/AppData/Local/GSE Saves/<APPID>/achievements.json"
            ]
        },
        {
            name: qsTr("CODEX"),
            paths: ["PREFIX/drive_c/users/<USER>/Documents/Steam/CODEX/<APPID>/achievements.ini"]
        },
        {
            name: qsTr("RUNE"),
            paths: ["PREFIX/drive_c/users/<USER>/Documents/Steam/RUNE/<APPID>/achievements.ini"]
        },
        {
            name: qsTr("Steam (official client)"),
            paths: [
                "~/.local/share/Steam/appcache/stats/UserGameStats_<ACCOUNT>_<APPID>.bin",
                "~/.var/app/com.valvesoftware.Steam/.local/share/Steam/appcache/stats/UserGameStats_<ACCOUNT>_<APPID>.bin"
            ]
        }
    ]

    ColumnLayout {
        width: page.availableWidth
        spacing: Kirigami.Units.largeSpacing

        Kirigami.Heading {
            text: qsTr("Known achievement runtime paths")
            level: 2
        }
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            textFormat: Text.PlainText
            text: qsTr("Known layouts supported by Krotrek. PREFIX is the Wine/Proton prefix, <USER> is its Windows user, and <APPID> is the Steam AppID. <ACCOUNT> is the Steam account ID; Steam games are read from the Steam client's own folder, not from a prefix. These paths are shown whether or not they exist on disk.")
            color: Kirigami.Theme.disabledTextColor
        }

        Repeater {
            model: page.knownDirectories
            delegate: ColumnLayout {
                id: emulator
                required property var modelData
                Layout.fillWidth: true
                spacing: Kirigami.Units.smallSpacing

                Kirigami.Heading {
                    text: emulator.modelData.name
                    level: 3
                }
                Repeater {
                    model: emulator.modelData.paths
                    delegate: RowLayout {
                        id: pathRow
                        required property string modelData
                        Layout.fillWidth: true
                        spacing: Kirigami.Units.smallSpacing

                        Controls.Label {
                            text: qsTr("DIR")
                            font.bold: true
                            color: Kirigami.Theme.positiveTextColor
                            Layout.alignment: Qt.AlignTop
                        }
                        Controls.TextArea {
                            Layout.fillWidth: true
                            text: pathRow.modelData
                            textFormat: TextEdit.PlainText
                            readOnly: true
                            selectByMouse: true
                            wrapMode: TextEdit.WrapAnywhere
                            font.family: "monospace"
                            padding: 0
                            background: null
                            Accessible.name: qsTr("%1 runtime path").arg(emulator.modelData.name)
                        }
                    }
                }
            }
        }
    }
}
