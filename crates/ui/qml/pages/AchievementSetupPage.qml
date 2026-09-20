pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Dialogs
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

Kirigami.ScrollablePage {
    id: page
    property var client
    property var inspection: ({})
    property var catalog: ({})
    property var detectedFiles: []
    property var plannedWrites: []
    property var inspectionIssues: []
    property bool catalogReady: false
    property bool rebuildingEmulatorChoices: false
    property string targetPath: ""
    property var emulatorChoices: [
        { label: qsTr("Goldberg / GBE Fork"), value: "goldberg" },
        { label: qsTr("CODEX"), value: "codex" },
        { label: qsTr("RUNE"), value: "rune" },
        { label: qsTr("SmartSteamEmu"), value: "smartsteamemu" },
        { label: qsTr("ALI213"), value: "ali213" },
        { label: qsTr("CPY"), value: "cpy" },
        { label: qsTr("TENOKE"), value: "tenoke" },
        { label: qsTr("EMPRESS"), value: "empress" },
        { label: qsTr("Online-Fix"), value: "online-fix" },
        { label: qsTr("Unknown / manual"), value: "unknown" }
    ]

    title: qsTr("Achievement Setup")

    function parse(value, fallback) {
        try {
            return value && value.length > 0 ? JSON.parse(value) : fallback
        } catch (error) {
            return fallback
        }
    }

    function pick(object, names, fallback) {
        if (!object) return fallback
        for (var index = 0; index < names.length; ++index) {
            var value = object[names[index]]
            if (value !== undefined && value !== null &&
                    (!(typeof value === "string") || value.length > 0))
                return value
        }
        return fallback
    }

    function textValue(value, fallback) {
        if (value === undefined || value === null || value === "") return fallback
        if (typeof value === "boolean") return value ? qsTr("Yes") : qsTr("No")
        if (typeof value === "object") {
            var nested = pick(value, ["label", "name", "family", "kind", "parser", "path"], "")
            return nested === "" ? fallback : String(nested)
        }
        return String(value)
    }

    function arrayValue(value) {
        if (Array.isArray(value)) return value
        if (value && Array.isArray(value.items)) return value.items
        if (value && Array.isArray(value.paths)) return value.paths
        if (value && Array.isArray(value.files)) return value.files
        return []
    }

    function arrayFrom(object, names) {
        return arrayValue(pick(object, names, []))
    }

    function catalogObject() {
        var nested = pick(page.catalog, ["catalog", "preview", "metadata"], null)
        return nested && typeof nested === "object" && !Array.isArray(nested)
            ? nested : page.catalog
    }

    function catalogValue(names, fallback) {
        var nested = catalogObject()
        var value = pick(nested, names, undefined)
        if (value !== undefined) return value
        return pick(page.catalog, names, fallback)
    }

    function hasCatalog(value) {
        if (!value || typeof value !== "object" || Array.isArray(value)) return false
        var status = textValue(pick(value, ["status", "state"], ""), "").toLowerCase()
        if (status === "error" || status === "failed" || status === "failure") return false
        if (value.ready !== undefined) return value.ready === true
        return pick(value, ["catalog", "preview", "metadata", "achievements",
                            "achievement_count", "achievementCount", "count"],
                   undefined) !== undefined
    }

    function appId() {
        return appIdField.text.trim()
    }

    function validAppId() {
        return /^[1-9][0-9]{0,11}$/.test(appId())
    }

    function language() {
        var selected = languagePicker.currentIndex >= 0
            ? page.steamLanguages[languagePicker.currentIndex] : null
        return selected && selected.value ? selected.value : "english"
    }

    function urlToPath(url) {
        var selected = url.toString()
        if (selected.indexOf("file://") === 0) {
            try {
                return decodeURIComponent(selected.slice(7))
            } catch (error) {
                return selected.slice(7)
            }
        }
        return selected
    }

    function target() {
        return targetPath.trim()
    }

    function invalidateCatalog() {
        page.catalog = ({})
        page.catalogReady = false
        page.plannedWrites = []
        if (page.client && !page.client.setup_busy)
            page.client.invalidate_achievement_setup()
    }

    function normalizedFamily(value) {
        var family = textValue(value, "").toLowerCase()
        if (family.indexOf("goldberg") >= 0 || family.indexOf("gbe") >= 0)
            return "goldberg"
        if (family.indexOf("codex") >= 0)
            return "codex"
        if (family.indexOf("rune") >= 0)
            return "rune"
        if (family.indexOf("smartsteam") >= 0)
            return "smartsteamemu"
        if (family.indexOf("ali213") >= 0)
            return "ali213"
        if (family.indexOf("cpy") >= 0)
            return "cpy"
        if (family.indexOf("tenoke") >= 0)
            return "tenoke"
        if (family.indexOf("empress") >= 0)
            return "empress"
        if (family.indexOf("online") >= 0 || family.indexOf("fix") >= 0)
            return "online-fix"
        return ""
    }

    function detectedFamily() {
        return pick(page.inspection,
                    ["emulator", "emulator_family", "emulatorFamily", "family",
                     "detection", "parser"], "")
    }

    function selectedFamily() {
        if (emulatorPicker.currentIndex >= 0 &&
                emulatorPicker.currentIndex < page.emulatorChoices.length) {
            var item = page.emulatorChoices[emulatorPicker.currentIndex]
            if (item && item.value) {
                // An editable ComboBox has currentIndex == -1 after a manual
                // value is entered; otherwise the selected canonical value is
                // preferred over the translated label.
                if (!emulatorPicker.editable || emulatorPicker.editText.trim() === "" ||
                        emulatorPicker.editText === emulatorPicker.currentText)
                    return String(item.value)
            }
        }
        var typed = emulatorPicker.editText ? emulatorPicker.editText.trim() : ""
        return typed.length > 0 ? typed : (emulatorPicker.currentText || "").trim()
    }

    function rebuildEmulatorChoices() {
        page.rebuildingEmulatorChoices = true
        var detected = normalizedFamily(detectedFamily())
        var choices = [
            { label: qsTr("Goldberg / GBE Fork"), value: "goldberg" },
            { label: qsTr("CODEX"), value: "codex" },
            { label: qsTr("RUNE"), value: "rune" },
            { label: qsTr("SmartSteamEmu"), value: "smartsteamemu" },
            { label: qsTr("ALI213"), value: "ali213" },
            { label: qsTr("CPY"), value: "cpy" },
            { label: qsTr("TENOKE"), value: "tenoke" },
            { label: qsTr("EMPRESS"), value: "empress" },
            { label: qsTr("Online-Fix"), value: "online-fix" },
            { label: qsTr("Unknown / manual"), value: "unknown" }
        ]
        if (detected.length > 0) {
            for (var index = 0; index < choices.length; ++index) {
                if (choices[index].value === detected) {
                    page.emulatorChoices = choices
                    emulatorPicker.currentIndex = index
                    page.rebuildingEmulatorChoices = false
                    return
                }
            }
            choices.push({ label: textValue(detectedFamily(), detected), value: detected })
            page.emulatorChoices = choices
            emulatorPicker.currentIndex = choices.length - 1
            page.rebuildingEmulatorChoices = false
            return
        }
        page.emulatorChoices = choices
        page.rebuildingEmulatorChoices = false
    }

    function reloadState() {
        if (!page.client) return
        var nextInspection = parse(page.client.setup_inspection_json, ({}))
        var nextCatalog = parse(page.client.setup_result_json, ({}))
        page.inspection = nextInspection
        page.catalog = nextCatalog
        page.catalogReady = hasCatalog(nextCatalog)
        page.detectedFiles = arrayFrom(nextInspection,
                                       ["detected_files", "detectedFiles", "files", "markers"])
        page.inspectionIssues = arrayFrom(nextInspection, ["issues", "warnings"])
        page.plannedWrites = extractPlannedWrites(nextCatalog)
        page.rebuildEmulatorChoices()
    }

    function extractPlannedWrites(value) {
        var plan = value && typeof value === "object"
            ? pick(value, ["install_plan", "installPlan", "plan"], null) : null
        if (!plan || typeof plan !== "object") plan = value
        return arrayFrom(plan, ["planned_writes", "plannedWrites", "writes", "files"])
    }

    function displayFile(value) {
        if (typeof value === "string") return value
        if (value && typeof value === "object") {
            var action = textValue(pick(value, ["action", "operation"], ""), "")
            var path = textValue(pick(value, ["path", "relative_path", "relativePath", "file"], ""), "")
            if (action.length > 0 && path.length > 0) return action + ": " + path
            if (path.length > 0) return path
            return textValue(pick(value, ["name", "description"], ""), JSON.stringify(value))
        }
        return String(value)
    }

    function sourceText() {
        var value = catalogValue(["source", "source_name", "sourceName", "provider", "origin"], "")
        return textValue(value, qsTr("Unknown"))
    }

    function countText() {
        var achievements = catalogValue(["achievements", "items", "definitions"], null)
        if (Array.isArray(achievements)) return String(achievements.length)
        var value = catalogValue(["achievement_count", "achievementCount", "count", "total"], null)
        if (value !== null && value !== undefined) return textValue(value, qsTr("Unknown"))
        return qsTr("Unknown")
    }

    function iconText() {
        var value = catalogValue(["icon_completeness", "iconCompleteness", "icons", "icons_complete"], null)
        if (typeof value === "boolean") return value ? qsTr("Complete") : qsTr("Incomplete")
        if (typeof value === "number")
            return value <= 1 ? Math.round(value * 100) + "%" : String(value)
        if (value && typeof value === "object") {
            var downloaded = pick(value, ["downloaded", "available", "complete", "present"], null)
            var total = pick(value, ["total", "expected"], null)
            if (downloaded !== null && total !== null) return String(downloaded) + "/" + String(total)
            return textValue(downloaded, qsTr("Unknown"))
        }
        var available = catalogValue(["icons_downloaded", "iconsDownloaded"], null)
        var expected = catalogValue(["icons_total", "iconsTotal"], null)
        if (available !== null && expected !== null) return String(available) + "/" + String(expected)
        return textValue(value, qsTr("Unknown"))
    }

    function cacheText() {
        var age = catalogValue(["cache_age", "cacheAge", "cache_age_seconds", "cacheAgeSeconds"], null)
        if (age !== null && age !== undefined) return String(age) + qsTr(" seconds")
        var cached = catalogValue(["from_cache", "fromCache", "cached"], null)
        if (cached !== null && cached !== undefined)
            return cached ? qsTr("Using saved catalog") : qsTr("Fresh fetch")
        var fetchedAt = catalogValue(["fetched_at", "fetchedAt", "timestamp"], null)
        return textValue(fetchedAt, qsTr("Unknown"))
    }

    function completenessText() {
        var value = catalogValue(["completeness", "catalog_completeness", "catalogCompleteness",
                                   "complete", "quality"], null)
        if (typeof value === "boolean") return value ? qsTr("Complete") : qsTr("Degraded / partial")
        return textValue(value, qsTr("Unknown"))
    }

    function setupError() {
        var value = pick(page.catalog, ["error", "error_message", "errorMessage"], "")
        if (textValue(value, "").length > 0) return textValue(value, "")
        return page.client ? page.client.error_message : ""
    }

    function statusText() {
        if (page.client && page.client.setup_busy) {
            var running = page.client.setup_progress || ""
            return running.length > 0 ? running : qsTr("Working...")
        }
        var status = textValue(pick(page.catalog, ["status", "message", "result"], ""), "")
        if (status.length > 0) return status
        return page.catalogReady ? qsTr("Catalog is ready for review.") : qsTr("Choose a target to begin.")
    }

    property var steamLanguages: [
        { label: qsTr("English"), value: "english" },
        { label: qsTr("German"), value: "german" },
        { label: qsTr("French"), value: "french" },
        { label: qsTr("Italian"), value: "italian" },
        { label: qsTr("Korean"), value: "koreana" },
        { label: qsTr("Spanish"), value: "spanish" },
        { label: qsTr("Simplified Chinese"), value: "schinese" },
        { label: qsTr("Traditional Chinese"), value: "tchinese" },
        { label: qsTr("Russian"), value: "russian" },
        { label: qsTr("Thai"), value: "thai" },
        { label: qsTr("Japanese"), value: "japanese" },
        { label: qsTr("Portuguese - Portugal"), value: "portuguese" },
        { label: qsTr("Portuguese - Brazil"), value: "brazilian" },
        { label: qsTr("Danish"), value: "danish" },
        { label: qsTr("Dutch"), value: "dutch" },
        { label: qsTr("Finnish"), value: "finnish" },
        { label: qsTr("Norwegian"), value: "norwegian" },
        { label: qsTr("Polish"), value: "polish" },
        { label: qsTr("Swedish"), value: "swedish" },
        { label: qsTr("Czech"), value: "czech" },
        { label: qsTr("Hungarian"), value: "hungarian" },
        { label: qsTr("Romanian"), value: "romanian" },
        { label: qsTr("Turkish"), value: "turkish" },
        { label: qsTr("Ukrainian"), value: "ukrainian" },
        { label: qsTr("Vietnamese"), value: "vietnamese" },
        { label: qsTr("Bulgarian"), value: "bulgarian" },
        { label: qsTr("Greek"), value: "greek" },
        { label: qsTr("Spanish - Latin America"), value: "latam" }
    ]

    Connections {
        target: page.client
        function onSetup_result_jsonChanged() { page.reloadState() }
        function onSetup_inspection_jsonChanged() { page.reloadState() }
    }

    Timer {
        id: setupPollTimer
        interval: 250
        repeat: true
        running: !!page.client && page.client.setup_busy
        onTriggered: page.client.poll_achievement_setup()
    }

    Component.onCompleted: {
        languagePicker.currentIndex = 0
        page.reloadState()
    }

    FolderDialog {
        id: folderDialog
        title: qsTr("Choose a game or emulator configuration folder")
        onAccepted: {
            pathField.text = page.urlToPath(selectedFolder)
            pathField.forceActiveFocus()
        }
    }

    ColumnLayout {
        width: page.availableWidth
        spacing: Kirigami.Units.largeSpacing

        Kirigami.InlineMessage {
            id: errorMessage
            Layout.fillWidth: true
            visible: page.setupError().length > 0
            text: page.setupError()
            type: Kirigami.MessageType.Error
            showCloseButton: true
        }

        Kirigami.Heading {
            text: qsTr("Credential-free achievement metadata")
            level: 2
        }

        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            text: qsTr("Fetch public Steam achievement metadata, inspect a selected game folder, and review every planned file before installing it. Steam credentials are never required.")
            color: Kirigami.Theme.neutralTextColor
        }

        Kirigami.FormLayout {
            Layout.fillWidth: true

            Controls.TextField {
                id: appIdField
                Kirigami.FormData.label: qsTr("Steam AppID:")
                Layout.fillWidth: true
                placeholderText: qsTr("For example, 570")
                inputMethodHints: Qt.ImhDigitsOnly
                validator: RegularExpressionValidator {
                    regularExpression: /^[1-9][0-9]{0,11}$/
                }
                enabled: !page.client || !page.client.setup_busy
                onTextChanged: page.invalidateCatalog()
            }

            Controls.Label {
                Kirigami.FormData.label: ""
                visible: appIdField.text.length > 0 && !page.validAppId()
                text: qsTr("Enter a positive decimal AppID (up to 12 digits).")
                color: Kirigami.Theme.negativeTextColor
                wrapMode: Text.WordWrap
            }

            Controls.ComboBox {
                id: languagePicker
                Kirigami.FormData.label: qsTr("Language:")
                Layout.fillWidth: true
                model: page.steamLanguages
                textRole: "label"
                valueRole: "value"
                enabled: !page.client || !page.client.setup_busy
                onCurrentIndexChanged: page.invalidateCatalog()
            }

            RowLayout {
                Kirigami.FormData.label: qsTr("Game/config folder:")
                Layout.fillWidth: true
                Controls.TextField {
                    id: pathField
                    Layout.fillWidth: true
                    placeholderText: qsTr("Select the intended game or emulator folder")
                    selectByMouse: true
                    enabled: !page.client || !page.client.setup_busy
                    onTextChanged: {
                        var next = text.trim()
                        if (page.targetPath !== next) {
                            page.targetPath = next
                            page.invalidateCatalog()
                        }
                    }
                }
                Controls.Button {
                    text: qsTr("Browse...")
                    icon.name: "folder-open"
                    enabled: !page.client || !page.client.setup_busy
                    onClicked: folderDialog.open()
                }
            }

            Controls.ComboBox {
                id: emulatorPicker
                Kirigami.FormData.label: qsTr("Emulator family:")
                Layout.fillWidth: true
                model: page.emulatorChoices
                textRole: "label"
                valueRole: "value"
                editable: true
                enabled: !page.client || !page.client.setup_busy
                Accessible.name: qsTr("Emulator family override")
                onCurrentIndexChanged: {
                    if (!page.rebuildingEmulatorChoices) page.invalidateCatalog()
                }
                onEditTextChanged: {
                    if (!page.rebuildingEmulatorChoices) page.invalidateCatalog()
                }
            }

            Controls.CheckBox {
                id: attachProfileCheck
                Kirigami.FormData.label: qsTr("Krotrek profile:")
                text: qsTr("Attach catalog to the matching tracked game")
                checked: true
                enabled: !page.client || !page.client.setup_busy
            }
        }

        RowLayout {
            Layout.fillWidth: true
            Controls.Button {
                text: qsTr("Inspect & detect")
                icon.name: "system-search"
                enabled: !!page.client && page.target().length > 0 && !page.client.setup_busy
                onClicked: {
                    page.client.inspect_achievement_target(page.target())
                }
            }
            Controls.Button {
                text: qsTr("Fetch / refresh catalog")
                icon.name: "view-refresh"
                enabled: !!page.client && page.validAppId() && page.target().length > 0 &&
                         !page.client.setup_busy
                onClicked: {
                    page.catalog = ({})
                    page.catalogReady = false
                    page.plannedWrites = []
                    page.client.fetch_achievement_catalog(
                        page.appId(), page.language(), page.target(),
                        page.selectedFamily(), attachProfileCheck.checked)
                }
            }
            Item { Layout.fillWidth: true }
            Controls.BusyIndicator {
                running: !!page.client && page.client.setup_busy
                visible: running
                implicitWidth: Kirigami.Units.iconSizes.small
                implicitHeight: Kirigami.Units.iconSizes.small
            }
            Controls.Label {
                Layout.maximumWidth: 300
                text: page.statusText()
                color: page.client && page.client.setup_busy
                    ? Kirigami.Theme.neutralTextColor
                    : Kirigami.Theme.positiveTextColor
                elide: Text.ElideRight
            }
        }

        Controls.ProgressBar {
            Layout.fillWidth: true
            visible: !!page.client && page.client.setup_busy
            indeterminate: true
        }

        Kirigami.Heading {
            text: qsTr("Detected target")
            level: 2
        }

        Kirigami.FormLayout {
            Layout.fillWidth: true
            Controls.Label {
                Kirigami.FormData.label: qsTr("Detected family:")
                text: page.inspection && Object.keys(page.inspection).length > 0
                    ? page.textValue(page.detectedFamily(), qsTr("Not detected"))
                    : qsTr("Run inspection to detect a family")
                elide: Text.ElideMiddle
                Layout.fillWidth: true
            }
            Controls.Label {
                Kirigami.FormData.label: qsTr("Selected folder:")
                text: page.target().length > 0 ? page.target() : qsTr("None")
                elide: Text.ElideMiddle
                Layout.fillWidth: true
            }
        }

        Controls.Label {
            Layout.fillWidth: true
            visible: page.inspectionIssues.length > 0
            wrapMode: Text.WordWrap
            text: qsTr("Inspection notes: %1").arg(page.inspectionIssues.map(page.displayFile).join("; "))
            color: Kirigami.Theme.neutralTextColor
        }

        ListView {
            id: detectedFileList
            Layout.fillWidth: true
            Layout.preferredHeight: Math.min(contentHeight, 220)
            visible: page.detectedFiles.length > 0
            model: page.detectedFiles
            spacing: Kirigami.Units.smallSpacing
            clip: true
            delegate: Controls.Label {
                required property var modelData
                width: detectedFileList.width
                text: qsTr("• %1").arg(page.displayFile(modelData))
                elide: Text.ElideMiddle
                color: Kirigami.Theme.neutralTextColor
            }
        }

        Kirigami.Separator { Layout.fillWidth: true }

        Kirigami.Heading {
            text: qsTr("Catalog preview")
            level: 2
        }

        Controls.Label {
            Layout.fillWidth: true
            visible: !page.catalogReady
            wrapMode: Text.WordWrap
            text: qsTr("Fetch a catalog to see its source, freshness, icon coverage, completeness, and planned writes here.")
            color: Kirigami.Theme.neutralTextColor
        }

        Kirigami.FormLayout {
            Layout.fillWidth: true
            visible: page.catalogReady

            Controls.Label {
                Kirigami.FormData.label: qsTr("Source:")
                text: page.sourceText()
                Layout.fillWidth: true
            }
            Controls.Label {
                Kirigami.FormData.label: qsTr("Achievements:")
                text: page.countText()
            }
            Controls.Label {
                Kirigami.FormData.label: qsTr("Icons:")
                text: page.iconText()
            }
            Controls.Label {
                Kirigami.FormData.label: qsTr("Cache:")
                text: page.cacheText()
            }
            Controls.Label {
                Kirigami.FormData.label: qsTr("Completeness:")
                text: page.completenessText()
            }
        }

        Controls.Label {
            Layout.fillWidth: true
            visible: page.catalogReady && page.plannedWrites.length === 0
            wrapMode: Text.WordWrap
            text: qsTr("No native writes are planned for the selected family. The catalog can still be retained for Krotrek and offline regeneration.")
            color: Kirigami.Theme.neutralTextColor
        }

        ListView {
            id: plannedWriteList
            Layout.fillWidth: true
            Layout.preferredHeight: Math.min(contentHeight, 240)
            visible: page.catalogReady && page.plannedWrites.length > 0
            model: page.plannedWrites
            spacing: Kirigami.Units.smallSpacing
            clip: true
            delegate: Controls.Label {
                required property var modelData
                width: plannedWriteList.width
                text: qsTr("• %1").arg(page.displayFile(modelData))
                elide: Text.ElideMiddle
                color: Kirigami.Theme.neutralTextColor
            }
        }

        RowLayout {
            Layout.fillWidth: true
            visible: page.catalogReady
            Controls.Button {
                text: qsTr("Review and install")
                icon.name: "document-save"
                enabled: !!page.client && page.validAppId() && page.target().length > 0 &&
                         page.selectedFamily().length > 0 && page.plannedWrites.length > 0 &&
                         !page.client.setup_busy
                onClicked: installSheet.open()
            }
            Controls.Label {
                Layout.fillWidth: true
                wrapMode: Text.WordWrap
                text: qsTr("Existing files are backed up and verified before any managed file is changed.")
                color: Kirigami.Theme.neutralTextColor
            }
        }
    }

    Kirigami.OverlaySheet {
        id: installSheet
        header: Kirigami.Heading {
            text: qsTr("Confirm achievement installation")
            level: 2
        }
        contentItem: ColumnLayout {
            Controls.Label {
                Layout.fillWidth: true
                wrapMode: Text.WordWrap
                text: qsTr("Install the reviewed %1 catalog for Steam AppID %2 into:\n%3\n\nFamily override: %4\n\nKrotrek will preserve unknown settings and create a timestamped backup before writing.")
                    .arg(page.sourceText())
                    .arg(page.appId())
                    .arg(page.target())
                    .arg(page.selectedFamily())
            }
            RowLayout {
                Layout.fillWidth: true
                Layout.alignment: Qt.AlignRight
                Controls.Button {
                    text: qsTr("Cancel")
                    onClicked: installSheet.close()
                }
                Controls.Button {
                    text: qsTr("Install catalog")
                    icon.name: "document-save"
                    enabled: !!page.client && page.validAppId() && page.target().length > 0 &&
                             page.selectedFamily().length > 0 && page.plannedWrites.length > 0 &&
                             !page.client.setup_busy
                    onClicked: {
                        page.client.install_achievement_catalog(
                            page.appId(), page.language(), page.target(), page.selectedFamily())
                        installSheet.close()
                    }
                }
            }
        }
    }
}
