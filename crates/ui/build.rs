use cxx_qt_build::{CxxQtBuilder, QmlModule};

fn main() {
    CxxQtBuilder::new_qml_module(
        QmlModule::new("io.github.budsft.krotrek")
            .qml_file("qml/Main.qml")
            .qml_file("qml/pages/ConnectionPage.qml")
            .qml_file("qml/pages/LibraryPage.qml")
            .qml_file("qml/pages/LibraryGameDetailPage.qml")
            .qml_file("qml/pages/DiscoveryPage.qml")
            .qml_file("qml/pages/SettingsPage.qml")
            .qml_file("qml/pages/NotificationsPage.qml")
            .qml_file("qml/pages/DiagnosticsPage.qml"),
    )
    .qrc("qml/assets.qrc")
    .qt_module("QuickControls2")
    .files(["src/main.rs"])
    .build();
}
