//! On-demand Qt/Kirigami settings application.
//!
//! Krotrek's tracker is the resident process (`krotrekd`).  This binary owns
//! the QML window only while the user is changing settings or inspecting
//! status.  It has no process watcher, achievement parser, or polling loop of
//! its own beyond the visible window's inexpensive status refresh.

mod achievement_setup;
mod client;
mod credentials;

use client::ClientRust;
use cxx_qt::CxxQtType;
use cxx_qt_lib::{QGuiApplication, QQmlApplicationEngine, QString, QUrl};
use std::pin::Pin;

#[cxx_qt::bridge(namespace = "io::github::budsft::krotrek")]
mod ffi {
    #[namespace = ""]
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    unsafe extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qproperty(QString, status_json)]
        #[qproperty(QString, profiles_json)]
        #[qproperty(QString, candidates_json)]
        #[qproperty(QString, discovery_json)]
        #[qproperty(QString, error_message)]
        #[qproperty(QString, server_url)]
        #[qproperty(QString, last_sync_error)]
        #[qproperty(bool, connected)]
        #[qproperty(bool, paused)]
        #[qproperty(bool, allow_insecure_http)]
        #[qproperty(bool, notifications_enabled)]
        #[qproperty(bool, token_configured)]
        #[qproperty(i32, pending_sessions)]
        #[qproperty(i32, pending_achievements)]
        #[qproperty(i32, pending_catalogs)]
        #[qproperty(i32, pending_assets)]
        #[qproperty(bool, setup_busy)]
        #[qproperty(QString, setup_result_json)]
        #[qproperty(QString, setup_progress)]
        #[qproperty(QString, setup_inspection_json)]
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
        fn remove_profile(self: Pin<&mut KrotrekClient>, app_id: QString);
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
        fn save_notifications(self: Pin<&mut KrotrekClient>, enabled: bool) -> bool;
        #[qinvokable]
        fn enable_service(self: Pin<&mut KrotrekClient>) -> bool;
        #[qinvokable]
        fn inspect_achievement_target(self: Pin<&mut KrotrekClient>, path: QString);
        #[qinvokable]
        fn fetch_achievement_catalog(
            self: Pin<&mut KrotrekClient>,
            app_id: QString,
            language: QString,
            path: QString,
            emulator: QString,
            attach_profile: bool,
        );
        #[qinvokable]
        fn install_achievement_catalog(
            self: Pin<&mut KrotrekClient>,
            app_id: QString,
            language: QString,
            path: QString,
            emulator: QString,
        );
        #[qinvokable]
        fn poll_achievement_setup(self: Pin<&mut KrotrekClient>);
        #[qinvokable]
        fn invalidate_achievement_setup(self: Pin<&mut KrotrekClient>);
    }
}

fn qstring(value: &str) -> QString {
    QString::from(value)
}

fn string(value: &QString) -> String {
    value.to_string()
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
                    .set_candidates_json(qstring(&snapshot.candidates_json));
                this.as_mut().set_connected(snapshot.connected);
                this.as_mut().set_paused(snapshot.paused);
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
                    .set_pending_assets(snapshot.pending_assets.min(i32::MAX as u64) as i32);
                this.as_mut()
                    .set_last_sync_error(qstring(&snapshot.last_sync_error));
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

    fn remove_profile(mut self: Pin<&mut Self>, app_id: QString) {
        let result = self.as_mut().rust_mut().remove_profile(&string(&app_id));
        match result {
            Ok(()) => self.as_mut().refresh(),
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
        let value = string(&server_url);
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

    fn enable_service(mut self: Pin<&mut Self>) -> bool {
        match self.as_mut().rust_mut().enable_service() {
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

    fn inspect_achievement_target(mut self: Pin<&mut Self>, path: QString) {
        match self
            .as_mut()
            .rust_mut()
            .inspect_achievement_target(&string(&path))
        {
            Ok(json) => {
                self.as_mut().set_setup_inspection_json(qstring(&json));
                self.as_mut().clear_error();
            }
            Err(message) => self.as_mut().set_error(message),
        }
    }

    fn fetch_achievement_catalog(
        mut self: Pin<&mut Self>,
        app_id: QString,
        language: QString,
        path: QString,
        emulator: QString,
        attach_profile: bool,
    ) {
        let result = self.as_mut().rust_mut().start_achievement_fetch(
            &string(&app_id),
            &string(&language),
            &string(&path),
            &string(&emulator),
            attach_profile,
        );
        match result {
            Ok(()) => {
                self.as_mut().set_setup_busy(true);
                self.as_mut()
                    .set_setup_progress(qstring("Fetching public achievement metadata and icons…"));
                self.as_mut().set_setup_result_json(qstring("{}"));
                self.as_mut().clear_error();
            }
            Err(message) => self.as_mut().set_error(message),
        }
    }

    fn install_achievement_catalog(
        mut self: Pin<&mut Self>,
        app_id: QString,
        language: QString,
        path: QString,
        emulator: QString,
    ) {
        let result = self.as_mut().rust_mut().start_achievement_install(
            &string(&app_id),
            &string(&language),
            &string(&path),
            &string(&emulator),
        );
        match result {
            Ok(()) => {
                self.as_mut().set_setup_busy(true);
                self.as_mut()
                    .set_setup_progress(qstring("Backing up and installing achievement metadata…"));
                self.as_mut().clear_error();
            }
            Err(message) => self.as_mut().set_error(message),
        }
    }

    fn poll_achievement_setup(mut self: Pin<&mut Self>) {
        let completion = self.as_mut().rust_mut().poll_achievement_setup();
        let Some(completion) = completion else {
            return;
        };
        self.as_mut().set_setup_busy(false);
        self.as_mut().set_setup_progress(qstring(""));
        match completion {
            achievement_setup::SetupCompletion::Catalog {
                result_json,
                definition_path,
                ..
            } => {
                let app_id = serde_json::from_str::<serde_json::Value>(&result_json)
                    .ok()
                    .and_then(|value| {
                        value
                            .get("catalog")?
                            .get("app_id")?
                            .as_str()
                            .map(str::to_owned)
                    });
                let (attach_profile, connected) = {
                    let rust = self.as_mut().rust_mut();
                    (rust.setup_attach_profile, rust.connected)
                };
                if attach_profile && connected {
                    if let Some(app_id) = app_id {
                        let definition = definition_path.to_string_lossy().into_owned();
                        if let Err(message) = self
                            .as_mut()
                            .rust_mut()
                            .attach_definition_catalog(&app_id, &definition)
                        {
                            self.as_mut().set_error(message);
                        } else {
                            self.as_mut().clear_error();
                        }
                    }
                } else {
                    self.as_mut().clear_error();
                }
                self.as_mut().set_setup_result_json(qstring(&result_json));
            }
            achievement_setup::SetupCompletion::Installed { result_json } => {
                self.as_mut().set_setup_result_json(qstring(&result_json));
                self.as_mut().clear_error();
            }
            achievement_setup::SetupCompletion::Failed {
                result_json,
                message,
            } => {
                self.as_mut().set_setup_result_json(qstring(&result_json));
                self.as_mut().set_error(message);
            }
        }
    }

    fn invalidate_achievement_setup(mut self: Pin<&mut Self>) {
        self.as_mut().rust_mut().invalidate_achievement_setup();
        self.as_mut().set_setup_result_json(qstring("{}"));
    }
}

fn main() {
    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    engine.pin_mut().load(&QUrl::from(
        "qrc:/qt/qml/io/github/budsft/krotrek/qml/Main.qml",
    ));
    app.pin_mut().exec();
}
