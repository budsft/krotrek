pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

Kirigami.ScrollablePage {
    id: page
    title: qsTr("Directory")
    leftPadding: Kirigami.Units.gridUnit * 1.5
    rightPadding: Kirigami.Units.gridUnit * 1.5
    topPadding: Kirigami.Units.gridUnit * 1.5
    bottomPadding: Kirigami.Units.gridUnit * 1.5

    readonly property var knownDirectories: [
        {
            name: qsTr("Steam (official client)"),
            paths: [
                "~/.local/share/Steam/appcache/stats/UserGameStats_<ACCOUNT>_<APPID>.bin",
                "~/.var/app/com.valvesoftware.Steam/.local/share/Steam/appcache/stats/UserGameStats_<ACCOUNT>_<APPID>.bin"
            ]
        },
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
        }
    ]

    ColumnLayout {
        id: content
        width: page.availableWidth
        spacing: Kirigami.Units.gridUnit

        PageHeader {
            eyebrow: qsTr("Reference")
            title: qsTr("Directory")
            description: qsTr("Known achievement file layouts supported by Krotrek. PREFIX is the Wine/Proton prefix, <USER> is its Windows user, and <APPID> is the Steam AppID. <ACCOUNT> is the Steam account ID; Steam games are read from the Steam client's own folder, not from a prefix. These paths are shown whether or not they exist on disk.")
        }

        GridLayout {
            Layout.fillWidth: true
            columns: content.width >= 860 ? 2 : 1
            columnSpacing: Kirigami.Units.gridUnit
            rowSpacing: Kirigami.Units.gridUnit

            Repeater {
                model: page.knownDirectories
                delegate: SectionCard {
                    id: emulator
                    required property var modelData
                    heading: modelData.name
                    symbol: "folder"
                    Repeater {
                        model: emulator.modelData.paths
                        delegate: Controls.TextArea {
                            id: pathRow
                            required property string modelData
                            Layout.fillWidth: true
                            text: pathRow.modelData
                            textFormat: TextEdit.PlainText
                            readOnly: true
                            selectByMouse: true
                            wrapMode: TextEdit.WrapAnywhere
                            font.family: "monospace"
                            font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
                            color: Kirigami.Theme.disabledTextColor
                            padding: 10
                            background: Rectangle {
                                radius: 8
                                color: Kirigami.Theme.backgroundColor
                            }
                            Accessible.name: qsTr("%1 runtime path").arg(emulator.modelData.name)
                        }
                    }
                }
            }
        }
    }
}
