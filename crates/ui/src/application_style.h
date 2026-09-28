#pragma once

#include <QtGui/QGuiApplication>
#include <QtGui/QIcon>
#include <QtQml/QQmlApplicationEngine>

inline void configure_application_style(QQmlApplicationEngine &engine)
{
    QGuiApplication::setWindowIcon(QIcon(QStringLiteral(
        ":/qt/qml/io/github/budsft/krotrek/assets/krotrek.svg")));
    // Fusion fixes the white path bar; Krotrek supplies compact breadcrumb buttons.
    engine.setExtraFileSelectors({QStringLiteral("Krotrek"), QStringLiteral("Fusion")});
}
