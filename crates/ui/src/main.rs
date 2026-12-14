//! On-demand Qt/Kirigami settings application.
//!
//! Krotrek's tracker is the resident process (`krotrekd`).  This binary owns
//! the QML window only while the user is changing settings or inspecting
//! status.  It has no process watcher, achievement parser, or polling loop of
//! its own beyond the visible window's inexpensive status refresh.

mod client;
mod window_service;

use client::ClientRust;
use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QString, QUrl, QVector};
use std::pin::Pin;

#[cxx_qt::bridge(namespace = "io::github::budsft::krotrek")]
mod ffi {
    #[namespace = ""]
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qguiapplication.h");
        type QGuiApplication = cxx_qt_lib::QGuiApplication;
        include!("cxx-qt-lib/core/qvector/qvector_QByteArray.h");
        type QVector_QByteArray = cxx_qt_lib::QVector<cxx_qt_lib::QByteArray>;
        include!("application_style.h");
        type QQmlApplicationEngine = cxx_qt_lib::QQmlApplicationEngine;
        fn configure_application_style(
            engine: Pin<&mut QQmlApplicationEngine>,
            style_chosen_by_user: bool,
        );
        fn new_desktop_application(args: &QVector_QByteArray) -> UniquePtr<QGuiApplication>;
        fn restart_application();
        fn activate_main_window(activation_token: &str);
        fn quit_application();
    }

    unsafe extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qproperty(QString, status_json)]
        #[qproperty(QString, profiles_json)]
        #[qproperty(QString, candidates_json)]
        #[qproperty(QString, discovery_json)]
        #[qproperty(QString, library_json)]
        #[qproperty(QString, discovery_settings_json)]
        #[qproperty(QString, selected_game_json)]
        #[qproperty(QString, error_message)]
        #[qproperty(QString, server_url)]
        #[qproperty(QString, last_sync_error)]
        #[qproperty(QString, last_krollect_contact)]
        #[qproperty(QString, connection_test_message)]
        #[qproperty(QString, connection_test_contact)]
        #[qproperty(bool, connection_test_succeeded)]
        #[qproperty(bool, testing_connection)]
        #[qproperty(bool, connected)]
        #[qproperty(bool, paused)]
        #[qproperty(bool, auto_sync)]
        #[qproperty(bool, process_scanning)]
        #[qproperty(bool, krollect_configured)]
        #[qproperty(bool, allow_insecure_http)]
        #[qproperty(bool, notifications_enabled)]
        #[qproperty(bool, notify_game_stopped)]
        #[qproperty(QString, sound_game_started)]
        #[qproperty(QString, sound_game_stopped)]
        #[qproperty(QString, sound_achievement)]
        #[qproperty(bool, token_configured)]
        #[qproperty(bool, steamgriddb_key_configured)]
        #[qproperty(QString, artwork_json)]
        #[qproperty(QString, artwork_error)]
        #[qproperty(bool, artwork_saving)]
        #[qproperty(i32, pending_sessions)]
        #[qproperty(i32, pending_achievements)]
        #[qproperty(i32, pending_catalogs)]
        #[qproperty(QString, emulator_inspection_json)]
        #[qproperty(QString, sessions_json)]
        #[qproperty(QString, import_preview_json)]
        #[qproperty(QString, transfer_message)]
        #[qproperty(QString, steam_playtime_json)]
        type KrotrekClient = super::ClientRust;

        #[qinvokable]
        fn refresh(self: Pin<&mut KrotrekClient>);
        #[qinvokable]
        fn refresh_candidates(self: Pin<&mut KrotrekClient>);
        #[qinvokable]
        fn discover(self: Pin<&mut KrotrekClient>, path: QString);
        #[qinvokable]
        fn update_profile(self: Pin<&mut KrotrekClient>, profile_json: QString);
        #[qinvokable]
        fn remove_profile(self: Pin<&mut KrotrekClient>, app_id: QString) -> bool;
        #[qinvokable]
        fn load_library_game(self: Pin<&mut KrotrekClient>, profile_id: QString);
        #[qinvokable]
        fn save_game_install_path(
            self: Pin<&mut KrotrekClient>,
            profile_id: QString,
            path: QString,
        );
        #[qinvokable]
        fn remove_achievement_source(
            self: Pin<&mut KrotrekClient>,
            profile_id: QString,
            state_path: QString,
        );
        #[qinvokable]
        fn upsert_discovery_location(self: Pin<&mut KrotrekClient>, location_json: QString)
        -> bool;
        #[qinvokable]
        fn remove_discovery_location(self: Pin<&mut KrotrekClient>, location_id: QString);
        #[qinvokable]
        fn scan_discovery_location(self: Pin<&mut KrotrekClient>, location_id: QString);
        #[qinvokable]
        fn scan_all_discovery_locations(self: Pin<&mut KrotrekClient>);
        #[qinvokable]
        fn save_scan_interval(self: Pin<&mut KrotrekClient>, seconds: i32) -> bool;
        #[qinvokable]
        fn save_process_scanning(
            self: Pin<&mut KrotrekClient>,
            enabled: bool,
            steam_launch_detection: bool,
            interval_seconds: i32,
        ) -> bool;
        #[qinvokable]
        fn save_min_session_seconds(self: Pin<&mut KrotrekClient>, seconds: i32) -> bool;
        #[qinvokable]
        fn restore_ignored_launched_game(self: Pin<&mut KrotrekClient>, app_id: QString);
        #[qinvokable]
        fn add_available_games(
            self: Pin<&mut KrotrekClient>,
            location_id: QString,
            app_ids_json: QString,
        ) -> i32;
        #[qinvokable]
        fn restore_ignored_game(
            self: Pin<&mut KrotrekClient>,
            location_id: QString,
            app_id: QString,
        );
        #[qinvokable]
        fn refresh_game_metadata(self: Pin<&mut KrotrekClient>, app_id: QString);
        #[qinvokable]
        fn load_artwork(self: Pin<&mut KrotrekClient>, app_id: QString, kind: QString);
        #[qinvokable]
        fn choose_artwork(
            self: Pin<&mut KrotrekClient>,
            app_id: QString,
            kind: QString,
            url: QString,
        );
        #[qinvokable]
        fn bind_profile_process(
            self: Pin<&mut KrotrekClient>,
            profile_id: QString,
            matcher_json: QString,
        );
        #[qinvokable]
        fn bind_profile_executable(
            self: Pin<&mut KrotrekClient>,
            profile_id: QString,
            executable_path: QString,
        );
        #[qinvokable]
        fn rescan(self: Pin<&mut KrotrekClient>, app_id: QString);
        #[qinvokable]
        fn change_paused(self: Pin<&mut KrotrekClient>, paused: bool);
        #[qinvokable]
        fn sync_now(self: Pin<&mut KrotrekClient>);
        #[qinvokable]
        fn save_connection(
            self: Pin<&mut KrotrekClient>,
            server_url: QString,
            token: QString,
            allow_insecure_http: bool,
        ) -> bool;
        #[qinvokable]
        fn disconnect_krollect(self: Pin<&mut KrotrekClient>) -> bool;
        #[qinvokable]
        fn save_notifications(self: Pin<&mut KrotrekClient>, enabled: bool) -> bool;
        #[qinvokable]
        fn save_notification_options(self: Pin<&mut KrotrekClient>, options_json: QString) -> bool;
        #[qinvokable]
        fn preview_sound(self: Pin<&mut KrotrekClient>, key: QString);
        #[qinvokable]
        fn restart_window(self: Pin<&mut KrotrekClient>);
        #[qinvokable]
        fn save_auto_sync(self: Pin<&mut KrotrekClient>, enabled: bool) -> bool;
        #[qinvokable]
        fn test_connection(
            self: Pin<&mut KrotrekClient>,
            server_url: QString,
            token: QString,
            allow_insecure_http: bool,
        );
        #[qinvokable]
        fn stop_service(self: Pin<&mut KrotrekClient>) -> bool;
        #[qinvokable]
        fn start_service(self: Pin<&mut KrotrekClient>) -> bool;
        #[qinvokable]
        fn restart_service(self: Pin<&mut KrotrekClient>) -> bool;
        #[qinvokable]
        fn save_steamgriddb_key(self: Pin<&mut KrotrekClient>, key: QString) -> bool;
        #[qinvokable]
        fn remove_steamgriddb_key(self: Pin<&mut KrotrekClient>) -> bool;
        #[qinvokable]
        fn inspect_game_folder(self: Pin<&mut KrotrekClient>, path: QString);
        #[qinvokable]
        fn load_sessions(self: Pin<&mut KrotrekClient>);
        #[qinvokable]
        fn export_sessions(
            self: Pin<&mut KrotrekClient>,
            path: QString,
            request_json: QString,
        ) -> bool;
        #[qinvokable]
        fn delete_sessions(self: Pin<&mut KrotrekClient>, session_ids_json: QString) -> bool;
        #[qinvokable]
        fn preview_import(self: Pin<&mut KrotrekClient>, path: QString) -> bool;
        #[qinvokable]
        fn import_sessions(self: Pin<&mut KrotrekClient>, path: QString) -> bool;
        #[qinvokable]
        fn load_steam_playtime(self: Pin<&mut KrotrekClient>) -> bool;
        #[qinvokable]
        fn import_steam_playtime(self: Pin<&mut KrotrekClient>, app_ids_json: QString) -> bool;
    }
    impl cxx_qt::Threading for KrotrekClient {}
}

fn qstring(value: &str) -> QString {
    QString::from(value)
}

fn string(value: &QString) -> String {
    value.to_string()
}

/// One sentence describing a finished import, from the daemon's report.
fn import_summary(report_json: &str) -> String {
    let report: serde_json::Value = serde_json::from_str(report_json).unwrap_or_default();
    let count = |key: &str| report[key].as_u64().unwrap_or(0);
    let sessions = count("sessions_new");
    let unlocks = count("unlocks_new") + count("unlocks_updated");
    let games = count("games_created");
    let mut message = format!(
        "Imported {sessions} {} and {unlocks} achievement {}",
        if sessions == 1 { "session" } else { "sessions" },
        if unlocks == 1 { "unlock" } else { "unlocks" },
    );
    if games > 0 {
        message.push_str(&format!(
            "; added {games} {} to the Library",
            if games == 1 { "game" } else { "games" }
        ));
    }
    message.push('.');
    let skipped = count("sessions_duplicate");
    if skipped > 0 {
        message.push_str(&format!(" {skipped} already present."));
    }
    let conflicts = count("sessions_conflict");
    if conflicts > 0 {
        message.push_str(&format!(
            " {conflicts} skipped because they differ from sessions already stored here."
        ));
    }
    message
}

/// One sentence describing a finished Steam playtime import.
fn steam_import_summary(report_json: &str) -> String {
    let report: serde_json::Value = serde_json::from_str(report_json).unwrap_or_default();
    let games = report["sessions_new"].as_u64().unwrap_or(0);
    let created = report["games_created"].as_u64().unwrap_or(0);
    let mut message = format!(
        "Added Steam playtime to {games} {}",
        if games == 1 { "game" } else { "games" }
    );
    if created > 0 {
        message.push_str(&format!(
            "; {created} of them {} new to the Library",
            if created == 1 { "is" } else { "are" }
        ));
    }
    message.push('.');
    message
}

impl ffi::KrotrekClient {
    fn set_error(mut self: Pin<&mut Self>, message: impl AsRef<str>) {
        self.as_mut().set_error_message(qstring(message.as_ref()));
    }

    fn clear_error(mut self: Pin<&mut Self>) {
        self.as_mut().set_error_message(qstring(""));
    }

    fn refresh(self: Pin<&mut Self>) {
        let mut this = self;
        let result = {
            let mut rust = this.as_mut().rust_mut();
            rust.refresh_all()
        };
        match result {
            Ok(snapshot) => {
                this.as_mut()
                    .set_status_json(qstring(&snapshot.status_json));
                this.as_mut()
                    .set_profiles_json(qstring(&snapshot.profiles_json));
                this.as_mut()
                    .set_library_json(qstring(&snapshot.library_json));
                this.as_mut()
                    .set_discovery_settings_json(qstring(&snapshot.discovery_settings_json));
                this.as_mut()
                    .set_candidates_json(qstring(&snapshot.candidates_json));
                this.as_mut().set_connected(snapshot.connected);
                this.as_mut().set_paused(snapshot.paused);
                this.as_mut().set_auto_sync(snapshot.auto_sync);
                this.as_mut()
                    .set_process_scanning(snapshot.process_scanning);
                this.as_mut()
                    .set_krollect_configured(snapshot.krollect_configured);
                this.as_mut()
                    .set_allow_insecure_http(snapshot.allow_insecure_http);
                this.as_mut().set_server_url(qstring(&snapshot.server_url));
                this.as_mut()
                    .set_notifications_enabled(snapshot.notifications_enabled);
                this.as_mut()
                    .set_pending_sessions(snapshot.pending_sessions.min(i32::MAX as u64) as i32);
                this.as_mut().set_pending_achievements(
                    snapshot.pending_achievements.min(i32::MAX as u64) as i32,
                );
                this.as_mut()
                    .set_pending_catalogs(snapshot.pending_catalogs.min(i32::MAX as u64) as i32);
                this.as_mut()
                    .set_last_sync_error(qstring(&snapshot.last_sync_error));
                this.as_mut()
                    .set_last_krollect_contact(qstring(&snapshot.last_krollect_contact));
                this.as_mut()
                    .set_token_configured(snapshot.token_configured);
                this.as_mut().clear_error();
            }
            Err(message) => {
                this.as_mut().set_connected(false);
                this.as_mut().set_error(message);
            }
        }
    }

    fn refresh_candidates(mut self: Pin<&mut Self>) {
        let result = self.as_mut().rust_mut().refresh_candidates();
        match result {
            Ok(json) => {
                self.as_mut().set_candidates_json(qstring(&json));
                self.as_mut().clear_error();
            }
            Err(message) => self.as_mut().set_error(message),
        }
    }

    fn discover(mut self: Pin<&mut Self>, path: QString) {
        let result = self.as_mut().rust_mut().discover(&string(&path));
        match result {
            Ok(json) => {
                self.as_mut().set_discovery_json(qstring(&json));
                self.as_mut().clear_error();
            }
            Err(message) => self.as_mut().set_error(message),
        }
    }

    fn update_profile(mut self: Pin<&mut Self>, profile_json: QString) {
        let result = self
            .as_mut()
            .rust_mut()
            .update_profile(&string(&profile_json));
        match result {
            Ok(()) => self.as_mut().refresh(),
            Err(message) => self.as_mut().set_error(message),
        }
    }

    fn remove_profile(mut self: Pin<&mut Self>, app_id: QString) -> bool {
        let result = self.as_mut().rust_mut().remove_profile(&string(&app_id));
        match result {
            Ok(()) => {
                self.as_mut().refresh();
                true
            }
            Err(message) => {
                self.as_mut().set_error(message);
                false
            }
        }
    }

    fn load_library_game(mut self: Pin<&mut Self>, profile_id: QString) {
        match self
            .as_mut()
            .rust_mut()
            .load_library_game(&string(&profile_id))
        {
            Ok(json) => {
                self.as_mut().set_selected_game_json(qstring(&json));
                self.as_mut().clear_error();
            }
            Err(message) => self.as_mut().set_error(message),
        }
    }

    fn save_game_install_path(mut self: Pin<&mut Self>, profile_id: QString, path: QString) {
        match self
            .as_mut()
            .rust_mut()
            .save_game_install_path(&string(&profile_id), &string(&path))
        {
            Ok(json) => {
                self.as_mut().set_selected_game_json(qstring(&json));
                self.as_mut().clear_error();
                self.as_mut().refresh();
            }
            Err(message) => self.as_mut().set_error(message),
        }
    }

    fn remove_achievement_source(
        mut self: Pin<&mut Self>,
        profile_id: QString,
        state_path: QString,
    ) {
        match self
            .as_mut()
            .rust_mut()
            .remove_achievement_source(&string(&profile_id), &string(&state_path))
        {
            Ok(json) => {
                self.as_mut().set_selected_game_json(qstring(&json));
                self.as_mut().clear_error();
                self.as_mut().refresh();
            }
            Err(message) => self.as_mut().set_error(message),
        }
    }

    fn upsert_discovery_location(mut self: Pin<&mut Self>, location_json: QString) -> bool {
        match self
            .as_mut()
            .rust_mut()
            .upsert_discovery_location(&string(&location_json))
        {
            Ok(_) => {
                self.as_mut().refresh();
                true
            }
            Err(message) => {
                self.as_mut().set_error(message);
                false
            }
        }
    }

    fn remove_discovery_location(mut self: Pin<&mut Self>, location_id: QString) {
        match self
            .as_mut()
            .rust_mut()
            .remove_discovery_location(&string(&location_id))
        {
            Ok(()) => self.as_mut().refresh(),
            Err(message) => self.as_mut().set_error(message),
        }
    }

    fn scan_discovery_location(mut self: Pin<&mut Self>, location_id: QString) {
        match self
            .as_mut()
            .rust_mut()
            .scan_discovery_location(&string(&location_id))
        {
            Ok(()) => self.as_mut().refresh(),
            Err(message) => self.as_mut().set_error(message),
        }
    }

    fn scan_all_discovery_locations(mut self: Pin<&mut Self>) {
        match self.as_mut().rust_mut().scan_all_discovery_locations() {
            Ok(()) => self.as_mut().refresh(),
            Err(message) => self.as_mut().set_error(message),
        }
    }

    fn save_scan_interval(mut self: Pin<&mut Self>, seconds: i32) -> bool {
        let result = u64::try_from(seconds)
            .map_err(|_| "scan interval cannot be negative".to_owned())
            .and_then(|seconds| self.as_mut().rust_mut().save_scan_interval(seconds));
        match result {
            Ok(()) => {
                self.as_mut().refresh();
                true
            }
            Err(message) => {
                self.as_mut().set_error(message);
                false
            }
        }
    }

    fn save_process_scanning(
        mut self: Pin<&mut Self>,
        enabled: bool,
        steam_launch_detection: bool,
        interval_seconds: i32,
    ) -> bool {
        let result = u64::try_from(interval_seconds)
            .map_err(|_| "scan interval cannot be negative".to_owned())
            .and_then(|seconds| {
                self.as_mut().rust_mut().save_process_scanning(
                    enabled,
                    steam_launch_detection,
                    seconds,
                )
            });
        match result {
            Ok(()) => {
                self.as_mut().refresh();
                true
            }
            Err(message) => {
                self.as_mut().set_error(message);
                false
            }
        }
    }

    fn save_min_session_seconds(mut self: Pin<&mut Self>, seconds: i32) -> bool {
        let result = u64::try_from(seconds)
            .map_err(|_| "minimum session length cannot be negative".to_owned())
            .and_then(|seconds| self.as_mut().rust_mut().save_min_session_seconds(seconds));
        match result {
            Ok(()) => {
                self.as_mut().refresh();
                true
            }
            Err(message) => {
                self.as_mut().set_error(message);
                false
            }
        }
    }

    fn add_available_games(
        mut self: Pin<&mut Self>,
        location_id: QString,
        app_ids_json: QString,
    ) -> i32 {
        match self
            .as_mut()
            .rust_mut()
            .add_available_games(&string(&location_id), &string(&app_ids_json))
        {
            Ok(added) => {
                self.as_mut().refresh();
                i32::try_from(added).unwrap_or(i32::MAX)
            }
            Err(message) => {
                self.as_mut().set_error(message);
                -1
            }
        }
    }

    fn restore_ignored_launched_game(mut self: Pin<&mut Self>, app_id: QString) {
        match self
            .as_mut()
            .rust_mut()
            .restore_ignored_launched_game(&string(&app_id))
        {
            Ok(()) => self.as_mut().refresh(),
            Err(message) => self.as_mut().set_error(message),
        }
    }

    fn restore_ignored_game(mut self: Pin<&mut Self>, location_id: QString, app_id: QString) {
        match self
            .as_mut()
            .rust_mut()
            .restore_ignored_game(&string(&location_id), &string(&app_id))
        {
            Ok(()) => self.as_mut().refresh(),
            Err(message) => self.as_mut().set_error(message),
        }
    }

    fn refresh_game_metadata(mut self: Pin<&mut Self>, app_id: QString) {
        match self
            .as_mut()
            .rust_mut()
            .refresh_game_metadata(&string(&app_id))
        {
            Ok(()) => self.as_mut().refresh(),
            Err(message) => self.as_mut().set_error(message),
        }
    }

    fn bind_profile_process(mut self: Pin<&mut Self>, profile_id: QString, matcher_json: QString) {
        match self
            .as_mut()
            .rust_mut()
            .bind_profile_process(&string(&profile_id), &string(&matcher_json))
        {
            Ok(()) => self.as_mut().refresh(),
            Err(message) => self.as_mut().set_error(message),
        }
    }

    fn bind_profile_executable(
        mut self: Pin<&mut Self>,
        profile_id: QString,
        executable_path: QString,
    ) {
        match self
            .as_mut()
            .rust_mut()
            .bind_profile_executable(&string(&profile_id), &string(&executable_path))
        {
            Ok(()) => {
                self.as_mut().refresh();
                self.as_mut().load_library_game(profile_id);
            }
            Err(message) => self.as_mut().set_error(message),
        }
    }

    fn rescan(mut self: Pin<&mut Self>, app_id: QString) {
        let value = string(&app_id);
        let result = self.as_mut().rust_mut().rescan(if value.is_empty() {
            None
        } else {
            Some(value.as_str())
        });
        match result {
            Ok(()) => self.as_mut().refresh(),
            Err(message) => self.as_mut().set_error(message),
        }
    }

    fn change_paused(mut self: Pin<&mut Self>, paused: bool) {
        let result = self.as_mut().rust_mut().set_paused(paused);
        match result {
            Ok(()) => {
                self.as_mut().set_paused(paused);
                self.as_mut().clear_error();
            }
            Err(message) => self.as_mut().set_error(message),
        }
    }

    fn sync_now(mut self: Pin<&mut Self>) {
        let result = self.as_mut().rust_mut().sync_now();
        match result {
            Ok(()) => self.as_mut().refresh(),
            Err(message) => self.as_mut().set_error(message),
        }
    }

    fn save_connection(
        mut self: Pin<&mut Self>,
        server_url: QString,
        token: QString,
        allow_insecure_http: bool,
    ) -> bool {
        let value = string(&server_url).trim().to_owned();
        let previous_url = string(self.server_url());
        let secret = string(&token);
        let result = self.as_mut().rust_mut().save_connection(
            &value,
            if secret.is_empty() {
                None
            } else {
                Some(secret.as_str())
            },
            allow_insecure_http,
        );
        match result {
            Ok(()) => {
                let configured = self.as_mut().rust_mut().token_configured();
                self.as_mut().set_server_url(qstring(&value));
                self.as_mut().set_allow_insecure_http(allow_insecure_http);
                self.as_mut().set_token_configured(configured);
                if previous_url != value {
                    self.as_mut().set_last_krollect_contact(qstring(""));
                }
                self.as_mut().clear_error();
                self.as_mut().refresh();
                true
            }
            Err(message) => {
                self.as_mut().set_error(message);
                false
            }
        }
    }

    fn disconnect_krollect(mut self: Pin<&mut Self>) -> bool {
        let result = self.as_mut().rust_mut().disconnect();
        // The server can be gone although its token could not be removed.
        self.as_mut().refresh();
        match result {
            Ok(()) => true,
            Err(message) => {
                self.as_mut().set_error(message);
                false
            }
        }
    }

    fn load_sessions(mut self: Pin<&mut Self>) {
        match self.as_mut().rust_mut().list_sessions() {
            Ok(json) => {
                self.as_mut().set_sessions_json(qstring(&json));
                self.as_mut().clear_error();
            }
            Err(message) => self.as_mut().set_error(message),
        }
    }

    /// Delete sessions, then reload the totals and the session list.  The
    /// game page reloads its own detail.
    fn delete_sessions(mut self: Pin<&mut Self>, session_ids_json: QString) -> bool {
        let result = self
            .as_mut()
            .rust_mut()
            .delete_sessions(&string(&session_ids_json));
        match result {
            Ok(_) => {
                self.as_mut().refresh();
                self.as_mut().load_sessions();
                true
            }
            Err(message) => {
                self.as_mut().set_error(message);
                false
            }
        }
    }

    fn export_sessions(mut self: Pin<&mut Self>, path: QString, request_json: QString) -> bool {
        let path = string(&path);
        match self
            .as_mut()
            .rust_mut()
            .export_sessions(&path, &string(&request_json))
        {
            Ok(written) => {
                let count = serde_json::from_str::<serde_json::Value>(&string(&request_json))
                    .ok()
                    .and_then(|request| request["session_ids"].as_array().map(Vec::len))
                    .unwrap_or(0);
                let name = std::path::Path::new(&written)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or(written);
                let noun = if count == 1 { "session" } else { "sessions" };
                self.as_mut()
                    .set_transfer_message(qstring(&format!("Exported {count} {noun} to {name}.")));
                self.as_mut().load_sessions();
                true
            }
            Err(message) => {
                self.as_mut().set_error(message);
                false
            }
        }
    }

    fn preview_import(mut self: Pin<&mut Self>, path: QString) -> bool {
        match self.as_mut().rust_mut().preview_import(&string(&path)) {
            Ok(json) => {
                self.as_mut().set_import_preview_json(qstring(&json));
                self.as_mut().clear_error();
                true
            }
            Err(message) => {
                self.as_mut().set_import_preview_json(qstring("{}"));
                self.as_mut().set_error(message);
                false
            }
        }
    }

    fn import_sessions(mut self: Pin<&mut Self>, path: QString) -> bool {
        match self.as_mut().rust_mut().import_sessions(&string(&path)) {
            Ok(json) => {
                self.as_mut()
                    .set_transfer_message(qstring(&import_summary(&json)));
                self.as_mut().set_import_preview_json(qstring("{}"));
                self.as_mut().refresh();
                self.as_mut().load_sessions();
                true
            }
            Err(message) => {
                self.as_mut().set_error(message);
                false
            }
        }
    }

    fn load_steam_playtime(mut self: Pin<&mut Self>) -> bool {
        match self.as_mut().rust_mut().list_steam_playtime() {
            Ok(json) => {
                self.as_mut().set_steam_playtime_json(qstring(&json));
                self.as_mut().clear_error();
                true
            }
            Err(message) => {
                self.as_mut().set_steam_playtime_json(qstring("[]"));
                self.as_mut().set_error(message);
                false
            }
        }
    }

    fn import_steam_playtime(mut self: Pin<&mut Self>, app_ids_json: QString) -> bool {
        match self
            .as_mut()
            .rust_mut()
            .import_steam_playtime(&string(&app_ids_json))
        {
            Ok(json) => {
                self.as_mut()
                    .set_transfer_message(qstring(&steam_import_summary(&json)));
                self.as_mut().refresh();
                self.as_mut().load_sessions();
                true
            }
            Err(message) => {
                self.as_mut().set_error(message);
                false
            }
        }
    }

    fn save_auto_sync(mut self: Pin<&mut Self>, enabled: bool) -> bool {
        match self.as_mut().rust_mut().save_auto_sync(enabled) {
            Ok(()) => {
                self.as_mut().set_auto_sync(enabled);
                self.as_mut().clear_error();
                true
            }
            Err(message) => {
                self.as_mut().set_error(message);
                false
            }
        }
    }

    fn save_notifications(mut self: Pin<&mut Self>, enabled: bool) -> bool {
        match self.as_mut().rust_mut().save_notifications(enabled) {
            Ok(()) => {
                self.as_mut().set_notifications_enabled(enabled);
                self.as_mut().clear_error();
                true
            }
            Err(message) => {
                self.as_mut().set_error(message);
                false
            }
        }
    }

    fn save_notification_options(mut self: Pin<&mut Self>, options_json: QString) -> bool {
        match self
            .as_mut()
            .rust_mut()
            .save_notification_options(&string(&options_json))
        {
            Ok(()) => {
                let config = self.as_ref().rust().config.clone();
                self.as_mut()
                    .set_notify_game_stopped(config.notify_game_stopped);
                self.as_mut()
                    .set_sound_game_started(qstring(&config.sound_game_started));
                self.as_mut()
                    .set_sound_game_stopped(qstring(&config.sound_game_stopped));
                self.as_mut()
                    .set_sound_achievement(qstring(&config.sound_achievement));
                self.as_mut().clear_error();
                true
            }
            Err(message) => {
                self.as_mut().set_error(message);
                false
            }
        }
    }

    fn preview_sound(mut self: Pin<&mut Self>, key: QString) {
        if let Err(message) = self.as_mut().rust_mut().preview_sound(&string(&key)) {
            self.as_mut().set_error(message);
        }
    }

    fn restart_window(self: Pin<&mut Self>) {
        // The new window must be able to own the single-window name.
        window_service::release();
        ffi::restart_application();
    }

    fn save_steamgriddb_key(mut self: Pin<&mut Self>, key: QString) -> bool {
        match self.as_mut().rust_mut().save_steamgriddb_key(&string(&key)) {
            Ok(()) => {
                self.as_mut().set_steamgriddb_key_configured(true);
                self.as_mut().clear_error();
                true
            }
            Err(message) => {
                self.as_mut().set_error(message);
                false
            }
        }
    }

    fn remove_steamgriddb_key(mut self: Pin<&mut Self>) -> bool {
        match self.as_mut().rust_mut().remove_steamgriddb_key() {
            Ok(()) => {
                self.as_mut().set_steamgriddb_key_configured(false);
                self.as_mut().clear_error();
                true
            }
            Err(message) => {
                self.as_mut().set_error(message);
                false
            }
        }
    }

    fn start_service(mut self: Pin<&mut Self>) -> bool {
        match self.as_mut().rust_mut().start_service() {
            Ok(()) => {
                self.as_mut().clear_error();
                true
            }
            Err(message) => {
                self.as_mut().set_error(message);
                false
            }
        }
    }

    fn restart_service(mut self: Pin<&mut Self>) -> bool {
        match self.as_mut().rust_mut().restart_service() {
            Ok(()) => {
                self.as_mut().clear_error();
                true
            }
            Err(message) => {
                self.as_mut().set_error(message);
                false
            }
        }
    }

    fn stop_service(mut self: Pin<&mut Self>) -> bool {
        match self.as_mut().rust_mut().stop_service() {
            Ok(()) => {
                self.as_mut().clear_error();
                true
            }
            Err(message) => {
                self.as_mut().set_error(message);
                false
            }
        }
    }

    /// The session bus for a background artwork request.
    fn artwork_bus(mut self: Pin<&mut Self>) -> Option<zbus::Connection> {
        self.as_mut().set_artwork_error(qstring(""));
        match self.as_mut().rust_mut().bus() {
            Ok(bus) => Some(bus),
            Err(error) => {
                self.set_artwork_error(qstring(&error.to_string()));
                None
            }
        }
    }

    fn load_artwork(mut self: Pin<&mut Self>, app_id: QString, kind: QString) {
        self.as_mut().set_artwork_json(qstring("{}"));
        let Some(bus) = self.as_mut().artwork_bus() else {
            return;
        };
        let qt_thread = self.qt_thread();
        let (app_id, kind) = (string(&app_id), string(&kind));
        std::thread::spawn(move || {
            let result = client::list_artwork(&bus, &app_id, &kind);
            let _ = qt_thread.queue(move |mut this| match result {
                Ok(json) => this.as_mut().set_artwork_json(qstring(&json)),
                Err(message) => this.as_mut().set_artwork_error(qstring(&message)),
            });
        });
    }

    fn choose_artwork(mut self: Pin<&mut Self>, app_id: QString, kind: QString, url: QString) {
        if *self.artwork_saving() {
            return;
        }
        let Some(bus) = self.as_mut().artwork_bus() else {
            return;
        };
        self.as_mut().set_artwork_saving(true);
        let qt_thread = self.qt_thread();
        let (app_id, kind, url) = (string(&app_id), string(&kind), string(&url));
        std::thread::spawn(move || {
            let result = client::set_artwork(&bus, &app_id, &kind, &url);
            let _ = qt_thread.queue(move |mut this| {
                if let Err(message) = result {
                    this.as_mut().set_artwork_error(qstring(&message));
                }
                this.as_mut().set_artwork_saving(false);
                this.as_mut().refresh();
            });
        });
    }

    fn test_connection(
        mut self: Pin<&mut Self>,
        server_url: QString,
        token: QString,
        allow_insecure_http: bool,
    ) {
        if *self.testing_connection() {
            return;
        }
        self.as_mut().set_testing_connection(true);
        self.as_mut().set_connection_test_message(qstring(""));
        self.as_mut().set_connection_test_contact(qstring(""));
        self.as_mut().set_connection_test_succeeded(false);
        let paths = self.rust().paths.clone();
        let qt_thread = self.qt_thread();
        let url = string(&server_url);
        let secret = string(&token);
        std::thread::spawn(move || {
            let result = client::test_connection(paths, &url, secret, allow_insecure_http);
            let _ = qt_thread.queue(move |mut this| {
                this.as_mut().set_testing_connection(false);
                match result {
                    Ok(timestamp) => {
                        this.as_mut()
                            .set_connection_test_contact(qstring(&timestamp));
                        this.as_mut().set_connection_test_succeeded(true);
                        this.as_mut().set_connection_test_message(qstring(
                            "Successfully connected to Krollect. The API token allows syncing.",
                        ));
                    }
                    Err(message) => this.as_mut().set_connection_test_message(qstring(&message)),
                }
            });
        });
    }

    fn inspect_game_folder(mut self: Pin<&mut Self>, path: QString) {
        match self.as_mut().rust_mut().inspect_game_folder(&string(&path)) {
            Ok(json) => {
                self.as_mut().set_emulator_inspection_json(qstring(&json));
                self.as_mut().clear_error();
            }
            Err(message) => self.as_mut().set_error(message),
        }
    }
}

fn main() {
    // Read before the application starts: a platform theme may set it.
    let style_chosen_by_user = std::env::var_os("QT_QUICK_CONTROLS_STYLE").is_some();
    let mut args = QVector::<QByteArray>::default();
    for arg in std::env::args_os() {
        use std::os::unix::ffi::OsStrExt;
        args.append(QByteArray::from(arg.as_bytes()));
    }
    let mut app = ffi::new_desktop_application(&args);
    app.pin_mut().set_organization_name(&qstring("budsft"));
    app.pin_mut().set_organization_domain(&qstring("github.io"));
    app.pin_mut().set_application_name(&qstring("Krotrek"));
    app.pin_mut()
        .set_application_version(&qstring(env!("CARGO_PKG_VERSION")));
    QGuiApplication::set_desktop_file_name(&qstring("io.github.budsft.krotrek"));
    // Requests to the open window are queued on the application, so it
    // exists before the name is claimed.
    if !window_service::claim() {
        return;
    }
    let mut engine = QQmlApplicationEngine::new();
    ffi::configure_application_style(engine.pin_mut(), style_chosen_by_user);
    engine.pin_mut().load(&QUrl::from(
        "qrc:/qt/qml/io/github/budsft/krotrek/qml/Main.qml",
    ));
    app.pin_mut().exec();
}
