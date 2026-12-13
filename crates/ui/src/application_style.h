#pragma once

#include <algorithm>
#include <memory>

#include <QtCore/QByteArray>
#include <QtCore/QProcess>
#include <QtCore/QSettings>
#include <QtCore/QVector>
#include <QtGui/QGuiApplication>
#include <QtGui/QIcon>
#include <QtGui/QWindow>
#include <QtQuick/QQuickWindow>
#include <QtQml/QQmlApplicationEngine>
#include <QtQuickControls2/QQuickStyle>
#include <QtWidgets/QApplication>

#include "cxx-qt-lib/qcoreapplication.h"
#include "rust/cxx.h"

// Krotrek's own interface size, on top of the display's scale and the user's
// font size.  Qt reads QT_SCALE_FACTOR only when the application starts.
// Krotrek is designed to be seen a little larger than Qt draws it: its 100%
// is this factor, and the setting shrinks or enlarges the window from there.
constexpr double base_interface_scale = 1.25;

inline bool &interface_scale_set_by_krotrek()
{
    static bool set = false;
    return set;
}

inline void apply_interface_scale()
{
    // A scale factor the user set in the environment wins.
    if (qEnvironmentVariableIsSet("QT_SCALE_FACTOR")) {
        return;
    }
    const QSettings settings(QStringLiteral("budsft"), QStringLiteral("Krotrek"));
    const int percent =
        std::clamp(settings.value(QStringLiteral("Window/interfaceSize"), 100).toInt(), 80, 120);
    const double scale = base_interface_scale * percent / 100.0;
    if (!qFuzzyCompare(scale, 1.0)) {
        qputenv("QT_SCALE_FACTOR", QByteArray::number(scale));
        interface_scale_set_by_krotrek() = true;
    }
}

// Opens a new window with the same arguments, so that a changed interface
// size applies, and closes this one.
inline void restart_application()
{
    QProcess process;
    process.setProgram(QCoreApplication::applicationFilePath());
    process.setArguments(QCoreApplication::arguments().mid(1));
    if (interface_scale_set_by_krotrek()) {
        auto environment = QProcessEnvironment::systemEnvironment();
        environment.remove(QStringLiteral("QT_SCALE_FACTOR"));
        process.setProcessEnvironment(environment);
    }
    if (process.startDetached()) {
        QCoreApplication::quit();
    }
}

// Brings the open window to the front for another launch of Krotrek.  Called
// from the single-window D-Bus thread, so the work is queued on the
// application's thread.  The xdg-activation token, when the caller has one,
// lets the compositor give the window focus; Qt reads it from the
// environment when the window asks to be activated.
inline void activate_main_window(rust::Str activation_token)
{
    const QByteArray token(activation_token.data(), static_cast<qsizetype>(activation_token.size()));
    QMetaObject::invokeMethod(
        QCoreApplication::instance(),
        [token] {
            for (QWindow *window : QGuiApplication::topLevelWindows()) {
                // The main window, not a dialog of it.
                if (!qobject_cast<QQuickWindow *>(window) || window->transientParent()) {
                    continue;
                }
                if (!token.isEmpty()) {
                    qputenv("XDG_ACTIVATION_TOKEN", token);
                }
                window->setWindowStates(window->windowStates() & ~Qt::WindowMinimized);
                window->show();
                window->raise();
                window->requestActivate();
                return;
            }
        },
        Qt::QueuedConnection);
}

// Closes Krotrek's window when the tray quits Krotrek.
inline void quit_application()
{
    QMetaObject::invokeMethod(
        QCoreApplication::instance(), [] { QCoreApplication::quit(); }, Qt::QueuedConnection);
}

// A QApplication rather than a QGuiApplication: the desktop's platform theme
// (KDE's) offers its native file and folder dialogs only to widget
// applications, otherwise Qt Quick Dialogs fall back to their own, which
// cannot show hidden folders.  Built like cxx-qt-lib's qguiapplicationNew:
// the arguments live as long as the application.
inline std::unique_ptr<QGuiApplication>
new_desktop_application(const QVector<QByteArray> &args)
{
    apply_interface_scale();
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
