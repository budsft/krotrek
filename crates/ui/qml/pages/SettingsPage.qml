pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

Kirigami.ScrollablePage {
    id: page
    property var client
    property string libraryViewMode: "poster"
    property string posterSize: "medium"
    property string windowLayout: "classic"
    property string librarySort: "title"
    property int interfaceSize: 100
    // The size the window opened with. Qt applies a new one on restart.
    property int appliedInterfaceSize: 100
    signal librarySortRequested(string order)
    signal libraryViewModeRequested(string mode)
    signal posterSizeRequested(string size)
    signal windowLayoutRequested(string layout)
    signal windowSizeResetRequested()
    signal interfaceSizeRequested(int size)
    signal restartRequested()
    title: qsTr("Settings")
    leftPadding: Kirigami.Units.gridUnit * 1.5
    rightPadding: Kirigami.Units.gridUnit * 1.5
    topPadding: Kirigami.Units.gridUnit * 1.5
    bottomPadding: Kirigami.Units.gridUnit * 1.5

    // Keep in step with SOUNDS in crates/daemon/src/sounds.rs.
    readonly property var sounds: [
        {value: "", text: qsTr("None"), kind: ""},
        {value: "classic", text: qsTr("Classic"), kind: qsTr("Bells")},
        {value: "softbell", text: qsTr("Soft bell"), kind: qsTr("Bells")},
        {value: "crystal", text: qsTr("Crystal"), kind: qsTr("Bells")},
        {value: "marimba", text: qsTr("Marimba"), kind: qsTr("Bells")},
        {value: "bowl", text: qsTr("Singing bowl"), kind: qsTr("Bells")},
        {value: "musicbox", text: qsTr("Music box"), kind: qsTr("Bells")},
        {value: "windchime", text: qsTr("Wind chimes"), kind: qsTr("Bells")},
        {value: "pulse", text: qsTr("Pulse"), kind: qsTr("Futuristic")},
        {value: "holo", text: qsTr("Hologram"), kind: qsTr("Futuristic")},
        {value: "starship", text: qsTr("Starship"), kind: qsTr("Futuristic")},
        {value: "quantum", text: qsTr("Quantum"), kind: qsTr("Futuristic")},
        {value: "neon", text: qsTr("Neon"), kind: qsTr("Cyberpunk")},
        {value: "netrunner", text: qsTr("Netrunner"), kind: qsTr("Cyberpunk")},
        {value: "overdrive", text: qsTr("Overdrive"), kind: qsTr("Cyberpunk")},
        {value: "chrome", text: qsTr("Chrome"), kind: qsTr("Cyberpunk")},
        {value: "glitch", text: qsTr("Glitch"), kind: qsTr("Cyberpunk")}
    ]

    // A notification's sound: picking one saves it and plays it once.
    component SoundChoice: RowLayout {
        id: soundChoice
        property string label: ""
        property string option: ""
        property string current: ""
        Layout.fillWidth: true
        spacing: Kirigami.Units.smallSpacing
        Controls.Label {
            Layout.fillWidth: true
            Layout.minimumWidth: 0
            text: soundChoice.label
            elide: Text.ElideRight
        }
        Controls.ComboBox {
            id: soundPicker
            // The widest row, name and kind: the popup is as wide as the
            // box only, which would cut the longer names short.
            property real widestRow: 0
            popup.width: Math.max(width, widestRow + popup.leftPadding + popup.rightPadding)
            objectName: soundChoice.option + "Picker"
            implicitContentWidthPolicy: Controls.ComboBox.WidestText
            textRole: "text"
            valueRole: "value"
            model: page.sounds
            // The binding cannot see inside indexOfValue(): naming count makes it
            // run again once the model's rows exist, else a saved value shows
            // as the first row after a restart.
            currentIndex: count > 0 ? Math.max(0, indexOfValue(soundChoice.current)) : -1
            Accessible.name: qsTr("%1 sound").arg(soundChoice.label)
            // Each row names its sound, with what kind of sound it is on the right.
            delegate: Controls.ItemDelegate {
                id: soundRow
                required property var modelData
                required property int index
                width: ListView.view ? ListView.view.width : implicitWidth
                highlighted: soundPicker.highlightedIndex === index
                onImplicitWidthChanged: soundPicker.widestRow = Math.max(soundPicker.widestRow, implicitWidth)
                Component.onCompleted: soundPicker.widestRow = Math.max(soundPicker.widestRow, implicitWidth)
                Accessible.name: modelData.kind ? qsTr("%1, %2").arg(modelData.text).arg(modelData.kind)
                                                : modelData.text
                contentItem: RowLayout {
                    spacing: Kirigami.Units.largeSpacing
                    Controls.Label {
                        objectName: "soundName"
                        Layout.fillWidth: true
                        text: soundRow.modelData.text
                        elide: Text.ElideRight
                        font.weight: soundRow.index === soundPicker.currentIndex ? Font.DemiBold : Font.Normal
                    }
                    Controls.Label {
                        text: soundRow.modelData.kind
                        opacity: 0.55
                        font.pointSize: Kirigami.Theme.smallFont.pointSize
                    }
                }
            }
            onActivated: {
                let options = {}
                options[soundChoice.option] = currentValue
                if (page.client.save_notification_options(JSON.stringify(options)))
                    page.client.preview_sound(currentValue)
            }
        }
        Controls.ToolButton {
            icon.name: "media-playback-start"
            text: qsTr("Play")
            display: Controls.AbstractButton.IconOnly
            enabled: soundChoice.current.length > 0
            Accessible.name: qsTr("Play the %1 sound").arg(soundChoice.label)
            Controls.ToolTip.visible: hovered
            Controls.ToolTip.text: qsTr("Play")
            onClicked: page.client.preview_sound(soundChoice.current)
        }
    }

    // One selectable tile of a picker.
    component ViewChoice: Controls.AbstractButton {
        id: choice
        property string mode: ""
        property string symbol: ""
        property string caption: ""
        property bool selected: page.libraryViewMode === mode
        Layout.fillWidth: true
        Layout.preferredWidth: 1
        hoverEnabled: true
        focusPolicy: Qt.StrongFocus
        Accessible.role: Accessible.RadioButton
        Accessible.name: text
        Accessible.checkable: true
        Accessible.checked: selected
        padding: 14
        background: Rectangle {
            radius: 12
            color: choice.selected ? Qt.alpha(Kirigami.Theme.highlightColor, 0.14)
                : (choice.hovered ? Qt.alpha(Kirigami.Theme.textColor, 0.05) : Kirigami.Theme.backgroundColor)
            border.width: choice.selected || choice.visualFocus ? 2 : 1
            border.color: choice.selected || choice.visualFocus
                ? Kirigami.Theme.highlightColor : Qt.alpha(Kirigami.Theme.textColor, 0.1)
        }
        contentItem: ColumnLayout {
            spacing: 6
            Kirigami.Icon {
                source: choice.symbol
                Layout.preferredWidth: 24
                Layout.preferredHeight: 24
                color: choice.selected ? Kirigami.Theme.highlightColor : Kirigami.Theme.textColor
            }
            Controls.Label {
                text: choice.text
                font.weight: Font.DemiBold
            }
            Controls.Label {
                Layout.fillWidth: true
                text: choice.caption
                wrapMode: Text.WordWrap
                font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
                color: Kirigami.Theme.disabledTextColor
            }
        }
    }

    ColumnLayout {
        id: content
        readonly property bool wide: width >= 860
        width: page.availableWidth
        spacing: Kirigami.Units.gridUnit

        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: page.client && page.client.error_message.length > 0
            text: page.client ? page.client.error_message : ""
            type: Kirigami.MessageType.Error
        }

        PageHeader {
            eyebrow: qsTr("Krotrek")
            title: qsTr("Settings")
            description: qsTr("How the window and Library look, what Krotrek tells you about, and where artwork comes from.")
        }

        SectionCard {
            heading: qsTr("Window layout")
            symbol: "window"
            description: qsTr("Drag any edge of the window to resize it. Each layout remembers its own size.")
            actions: [
                Controls.Button {
                    objectName: "resetWindowSizeButton"
                    text: qsTr("Default size")
                    icon.name: "view-restore"
                    flat: true
                    onClicked: page.windowSizeResetRequested()
                }
            ]
            GridLayout {
                Layout.fillWidth: true
                columns: content.width >= 600 ? 3 : 1
                columnSpacing: Kirigami.Units.largeSpacing
                rowSpacing: Kirigami.Units.smallSpacing
                ViewChoice {
                    objectName: "classicLayoutChoice"
                    text: qsTr("Classic")
                    symbol: "view-split-left-right"
                    caption: qsTr("The original window with tiles")
                    selected: page.windowLayout === "classic"
                    onClicked: page.windowLayoutRequested("classic")
                }
                ViewChoice {
                    objectName: "modernLayoutChoice"
                    text: qsTr("Modern")
                    symbol: "sidebar-show-symbolic"
                    caption: qsTr("A sidebar and posters")
                    selected: page.windowLayout === "modern"
                    onClicked: page.windowLayoutRequested("modern")
                }
                ViewChoice {
                    objectName: "minimalLayoutChoice"
                    text: qsTr("Minimal")
                    symbol: "view-list-text"
                    caption: qsTr("A narrow list of games")
                    selected: page.windowLayout === "minimal"
                    onClicked: page.windowLayoutRequested("minimal")
                }
            }
            RowLayout {
                Layout.fillWidth: true
                spacing: Kirigami.Units.smallSpacing
                Controls.Label {
                    Layout.fillWidth: true
                    text: qsTr("Interface size")
                    color: Kirigami.Theme.disabledTextColor
                    wrapMode: Text.Wrap
                }
                Controls.Button {
                    objectName: "restartForInterfaceSizeButton"
                    visible: page.interfaceSize !== page.appliedInterfaceSize
                    text: qsTr("Restart to apply")
                    icon.name: "view-refresh"
                    flat: true
                    onClicked: page.restartRequested()
                }
                Repeater {
                    model: [80, 90, 100, 110, 120]
                    delegate: Controls.Button {
                        required property int modelData
                        text: qsTr("%1%").arg(modelData)
                        checkable: true
                        autoExclusive: true
                        checked: page.interfaceSize === modelData
                        Controls.ToolTip.visible: hovered
                        Controls.ToolTip.delay: 600
                        Controls.ToolTip.text: qsTr("Makes everything in Krotrek smaller or larger, on top of the display's scale.")
                        onClicked: page.interfaceSizeRequested(modelData)
                    }
                }
            }
        }

        // Minimal always lists rows and Modern always shows posters, so only
        // what the current layout offers is shown.
        SectionCard {
            objectName: "libraryViewSection"
            heading: qsTr("Library")
            symbol: "view-grid"
            description: qsTr("How games are laid out and ordered on the Library page.")
            RowLayout {
                visible: page.windowLayout === "classic"
                Layout.fillWidth: true
                spacing: Kirigami.Units.largeSpacing
                ViewChoice {
                    objectName: "posterViewChoice"
                    mode: "poster"
                    text: qsTr("Poster")
                    symbol: "view-preview"
                    caption: qsTr("Artwork grid with playtime and last played")
                    onClicked: page.libraryViewModeRequested(mode)
                }
                ViewChoice {
                    objectName: "iconViewChoice"
                    mode: "icon"
                    text: qsTr("Icon")
                    symbol: "view-list-icons"
                    caption: qsTr("Square icons when available")
                    onClicked: page.libraryViewModeRequested(mode)
                }
            }
            // Five buttons need the full width of a narrow window, so the
            // label goes above them there.
            GridLayout {
                visible: page.windowLayout === "modern"
                    || (page.windowLayout === "classic" && page.libraryViewMode === "poster")
                Layout.fillWidth: true
                columns: content.width >= posterSizeButtons.implicitWidth + Kirigami.Units.gridUnit * 9 ? 2 : 1
                columnSpacing: Kirigami.Units.smallSpacing
                rowSpacing: Kirigami.Units.smallSpacing
                Controls.Label {
                    Layout.fillWidth: true
                    text: qsTr("Poster size")
                    color: Kirigami.Theme.disabledTextColor
                }
                RowLayout {
                    id: posterSizeButtons
                    spacing: Kirigami.Units.smallSpacing
                    Repeater {
                        model: [
                            {value: "xsmall", label: qsTr("Extra small")},
                            {value: "small", label: qsTr("Small")},
                            {value: "medium", label: qsTr("Medium")},
                            {value: "large", label: qsTr("Large")},
                            {value: "xlarge", label: qsTr("Extra large")}
                        ]
                        delegate: Controls.Button {
                            required property var modelData
                            objectName: "posterSize_" + modelData.value
                            text: modelData.label
                            checkable: true
                            autoExclusive: true
                            checked: page.posterSize === modelData.value
                            onClicked: page.posterSizeRequested(modelData.value)
                        }
                    }
                }
            }
            RowLayout {
                Layout.fillWidth: true
                spacing: Kirigami.Units.smallSpacing
                Controls.Label {
                    Layout.fillWidth: true
                    text: qsTr("Sort by")
                    color: Kirigami.Theme.disabledTextColor
                }
                Controls.ComboBox {
                    objectName: "librarySortPicker"
                    implicitContentWidthPolicy: Controls.ComboBox.WidestText
                    textRole: "text"
                    valueRole: "value"
                    model: [
                        {value: "title", text: qsTr("Name")},
                        {value: "lastPlayed", text: qsTr("Last played")},
                        {value: "playtime", text: qsTr("Playtime")},
                        {value: "achievements", text: qsTr("Achievements")}
                    ]
                    // The binding cannot see inside indexOfValue(): naming count makes it
                    // run again once the model's rows exist, else a saved value shows
                    // as the first row after a restart.
                    currentIndex: count > 0 ? Math.max(0, indexOfValue(page.librarySort)) : -1
                    Accessible.name: qsTr("Sort the Library by")
                    onActivated: page.librarySortRequested(currentValue)
                }
            }
        }

        GridLayout {
            Layout.fillWidth: true
            columns: content.wide ? 2 : 1
            columnSpacing: Kirigami.Units.gridUnit
            rowSpacing: Kirigami.Units.gridUnit

            SectionCard {
                heading: qsTr("Notifications")
                symbol: "notifications"
                actions: [
                    Controls.Switch {
                        id: notificationsSwitch
                        checked: page.client ? page.client.notifications_enabled : true
                        Accessible.name: qsTr("Game notifications")
                        onToggled: {
                            if (!page.client.save_notifications(checked)) checked = !checked
                        }
                    }
                ]
                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    text: qsTr("When a configured game starts, krotrekd sends one native Plasma notification and begins tracking the play session. New achievement unlocks also notify, with the game name and achievement; a Goldberg-compatible definition file supplies a friendly name, description, and icon.")
                    color: Kirigami.Theme.disabledTextColor
                }
                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    text: qsTr("Unlocks found on the first scan or imported from another Krotrek are recorded silently.")
                    font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
                    color: Kirigami.Theme.disabledTextColor
                }
                RowLayout {
                    Layout.fillWidth: true
                    enabled: notificationsSwitch.checked
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 2
                        Controls.Label {
                            text: qsTr("When a game stops")
                            font.weight: Font.DemiBold
                        }
                        Controls.Label {
                            Layout.fillWidth: true
                            wrapMode: Text.WordWrap
                            text: qsTr("Notify when a tracked game ends, with how long it was played.")
                            font.pointSize: Kirigami.Theme.defaultFont.pointSize
                            color: Kirigami.Theme.disabledTextColor
                        }
                    }
                    Controls.Switch {
                        objectName: "notifyGameStoppedSwitch"
                        checked: page.client ? page.client.notify_game_stopped : true
                        Accessible.name: qsTr("Notify when a game stops")
                        onToggled: {
                            if (!page.client.save_notification_options(
                                    JSON.stringify({notify_game_stopped: checked})))
                                checked = !checked
                        }
                    }
                }
                ColumnLayout {
                    objectName: "notificationSounds"
                    Layout.fillWidth: true
                    enabled: notificationsSwitch.checked
                    spacing: Kirigami.Units.smallSpacing
                    Controls.Label {
                        text: qsTr("Sounds")
                        font.weight: Font.DemiBold
                    }
                    SoundChoice {
                        label: qsTr("Game starts")
                        option: "sound_game_started"
                        current: page.client ? page.client.sound_game_started : ""
                    }
                    SoundChoice {
                        label: qsTr("Game stops")
                        option: "sound_game_stopped"
                        current: page.client ? page.client.sound_game_stopped : ""
                    }
                    SoundChoice {
                        label: qsTr("Achievement unlocked")
                        option: "sound_achievement"
                        current: page.client ? page.client.sound_achievement : ""
                    }
                }
            }

            SectionCard {
                heading: qsTr("SteamGridDB artwork")
                symbol: "folder-pictures"
                actions: [
                    StatusPill {
                        text: page.client && page.client.steamgriddb_key_configured
                            ? qsTr("Key saved") : qsTr("No key")
                        tone: page.client && page.client.steamgriddb_key_configured
                            ? Kirigami.Theme.positiveTextColor : Kirigami.Theme.disabledTextColor
                    }
                ]
                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    text: qsTr("Optional community posters, icons and game page banners. Krotrek stores the key locally with owner-only access. New or refreshed games use it; Steam artwork remains the fallback.")
                    color: Kirigami.Theme.disabledTextColor
                }
                Controls.TextField {
                    id: apiKeyField
                    Layout.fillWidth: true
                    echoMode: TextInput.Password
                    placeholderText: page.client && page.client.steamgriddb_key_configured
                        ? qsTr("Key saved — enter a new key to replace it")
                        : qsTr("SteamGridDB API key")
                    Accessible.name: qsTr("SteamGridDB API key")
                }
                RowLayout {
                    Layout.fillWidth: true
                    Controls.Button {
                        text: qsTr("Save key")
                        icon.name: "document-save"
                        enabled: apiKeyField.text.trim().length > 0
                        onClicked: {
                            if (page.client.save_steamgriddb_key(apiKeyField.text.trim()))
                                apiKeyField.clear()
                        }
                    }
                    Controls.Button {
                        text: qsTr("Remove key")
                        icon.name: "edit-delete"
                        flat: true
                        enabled: page.client && page.client.steamgriddb_key_configured
                        onClicked: page.client.remove_steamgriddb_key()
                    }
                }
                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    text: qsTr("Get a personal key from steamgriddb.com/profile/preferences/api. Use a game's Refresh metadata button to update existing artwork.")
                    font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
                    color: Kirigami.Theme.disabledTextColor
                }
            }
        }

        Controls.Label {
            objectName: "appVersionLabel"
            Layout.alignment: Qt.AlignHCenter
            text: qsTr("Krotrek %1").arg(Qt.application.version)
            font.pointSize: Kirigami.Theme.defaultFont.pointSize * 0.9
            color: Kirigami.Theme.disabledTextColor
        }
    }
}
