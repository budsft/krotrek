use cxx_qt_build::{CxxQtBuilder, QmlModule};

fn main() {
    println!("cargo::rerun-if-changed=src/application_style.h");
    CxxQtBuilder::new_qml_module(
        QmlModule::new("io.github.budsft.krotrek")
            .qml_file("qml/Main.qml")
            .qml_file("qml/pages/ConnectionPage.qml")
            .qml_file("qml/pages/LibraryPage.qml")
            .qml_file("qml/pages/LibraryGameDetailPage.qml")
            .qml_file("qml/pages/DiscoveryPage.qml")
            .qml_file("qml/pages/SettingsPage.qml")
            .qml_file("qml/pages/TransferPage.qml")
            .qml_file("qml/pages/DiagnosticsPage.qml")
            .qml_file("qml/pages/DirectoryPage.qml")
            .qml_file("qml/pages/ArtworkDialog.qml")
            .qml_file("qml/pages/RemoveGameDialog.qml")
            .qml_file("qml/pages/DeleteSessionsDialog.qml")
            .qml_file("qml/pages/SteamImportDialog.qml")
            .qml_file("qml/pages/ModernSidebar.qml")
            .qml_file("qml/pages/WindowChrome.qml")
            .qml_file("qml/pages/PageHeader.qml")
            .qml_file("qml/pages/SectionCard.qml")
            .qml_file("qml/pages/StatBlock.qml")
            .qml_file("qml/pages/StatusPill.qml"),
    )
    .include_dir("src")
    .qrc("qml/assets.qrc")
    .qt_module("QuickControls2")
    .qt_module("Widgets")
    .files(["src/main.rs"])
    .build();
}
