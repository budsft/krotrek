// Copyright (C) 2021 The Qt Company Ltd.
// SPDX-License-Identifier: LicenseRef-Qt-Commercial OR LGPL-3.0-only OR GPL-3.0-only
// Adapted from Qt Quick Dialogs' Fusion breadcrumb template for compact buttons.

import QtQuick
import QtQuick.Controls.Fusion as FusionControls
import QtQuick.Controls.impl as ControlsImpl
import QtQuick.Dialogs.quickimpl as DialogsImpl

DialogsImpl.FolderBreadcrumbBar {
    id: bar

    implicitWidth: implicitContentWidth + upButton.implicitWidth + upButtonSpacing
        + leftPadding + rightPadding
    implicitHeight: Math.max(implicitContentHeight, upButton.implicitHeight)
        + topPadding + bottomPadding
    upButtonSpacing: 6

    contentItem: ListView {
        model: bar.contentModel
        currentIndex: bar.currentIndex
        orientation: ListView.Horizontal
        snapMode: ListView.SnapToItem
        highlightMoveDuration: 0
        interactive: false
        clip: true

        Rectangle {
            anchors.fill: parent
            z: -1
            radius: 2
            color: bar.palette.light
            border.color: bar.palette.mid
        }
    }

    buttonDelegate: FusionControls.Button {
        required property int index
        required property string folderName
        text: folderName
        flat: true
        horizontalPadding: 6
        // Directory segments should fit their text, without a normal button's minimum width.
        implicitWidth: Math.max(24, implicitContentWidth + leftPadding + rightPadding)
    }

    separatorDelegate: ControlsImpl.IconImage {
        source: "qrc:/qt-project.org/imports/QtQuick/Dialogs/quickimpl/images/crumb-separator-icon-round.png"
        sourceSize: Qt.size(8, 8)
        width: 12
        height: bar.contentItem.height
        color: bar.palette.dark
    }

    upButton: FusionControls.Button {
        x: bar.leftPadding
        y: bar.topPadding
        width: height
        height: implicitHeight
        icon.source: "qrc:/qt-project.org/imports/QtQuick/Dialogs/quickimpl/images/up-icon-round.png"
        icon.width: 16
        icon.height: 16
        focusPolicy: Qt.TabFocus
    }

    textField: FusionControls.TextField {
        text: (bar.dialog as DialogsImpl.FileDialogImpl)?.selectedFile
            ?? (bar.dialog as DialogsImpl.FolderDialogImpl).currentFolder
    }
}
