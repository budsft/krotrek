#pragma once

#include <memory>

#include <QtCore/QByteArray>
#include <QtCore/QVector>
#include <QtGui/QGuiApplication>
#include <QtGui/QIcon>
#include <QtQml/QQmlApplicationEngine>
#include <QtQuickControls2/QQuickStyle>
#include <QtWidgets/QApplication>

#include "cxx-qt-lib/qcoreapplication.h"

// A QApplication rather than a QGuiApplication: the desktop's platform theme
// (KDE's) offers its native file and folder dialogs only to widget
// applications, otherwise Qt Quick Dialogs fall back to their own, which
// cannot show hidden folders.  Built like cxx-qt-lib's qguiapplicationNew:
// the arguments live as long as the application.
inline std::unique_ptr<QGuiApplication>
new_desktop_application(const QVector<QByteArray> &args)
{
    auto argsData = new rust::cxxqtlib1::ApplicationArgsData(args);
    auto app = std::make_unique<QApplication>(argsData->size(), argsData->data());
    argsData->setParent(app.get());
    return app;
}

inline void configure_application_style(QQmlApplicationEngine &engine,
                                        bool style_chosen_by_user)
{
    // KDE's platform theme gives widget applications the org.kde.desktop
    // controls style.  Krotrek's pages are designed for org.kde.breeze, the
    // one it gives Qt Quick applications, unless the user chose a style.
    if (!style_chosen_by_user
        && QQuickStyle::name() == QStringLiteral("org.kde.desktop")) {
        QQuickStyle::setStyle(QStringLiteral("org.kde.breeze"));
    }
    QGuiApplication::setWindowIcon(QIcon(QStringLiteral(
        ":/qt/qml/io/github/budsft/krotrek/assets/krotrek.svg")));
    // Fusion fixes the white path bar; Krotrek supplies compact breadcrumb buttons.
    engine.setExtraFileSelectors({QStringLiteral("Krotrek"), QStringLiteral("Fusion")});
}
