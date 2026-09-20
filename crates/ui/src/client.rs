//! The small bridge-facing client used by the settings window.
//!
//! The daemon is the owner of all long-lived work.  The UI deliberately talks
//! to it through a handful of JSON-returning D-Bus methods and never reads
//! tracker state directly.  Keeping this boundary boring also means the UI
//! can be started, queried, and closed without leaving a second watcher or
//! HTTP client behind.

use cxx_qt_lib::QString;
use krotrek_core::{AppConfig, AppPaths, ConfigStore, GameProfile};
use serde::Deserialize;
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;
use zbus::blocking::{Connection, Proxy};

pub const BUS_NAME: &str = "io.github.budsft.Krotrek1";
pub const OBJECT_PATH: &str = "/io/github/budsft/Krotrek1";
pub const INTERFACE: &str = "io.github.budsft.Krotrek1";

/// Status is intentionally tolerant: a newer daemon may add fields without
/// making an older settings window unusable.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct DaemonStatus {
    paused: bool,
    #[serde(default)]
    sync: DaemonSync,
    #[serde(alias = "lastError")]
    last_error: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct DaemonSync {
    #[serde(alias = "pendingSessions")]
    pending_sessions: u64,
    #[serde(alias = "pendingAchievements")]
    pending_achievements: u64,
    #[serde(alias = "pendingCatalogs")]
    pending_catalogs: u64,
    #[serde(alias = "pendingAssets")]
    pending_assets: u64,
    #[serde(alias = "lastError")]
    last_error: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("could not connect to the Krotrek daemon: {0}")]
    Bus(String),
    #[error("the Krotrek daemon rejected the request: {0}")]
    Daemon(String),
    #[error("local configuration could not be saved: {0}")]
    Config(String),
    #[error("the response from the Krotrek daemon was invalid: {0}")]
    Response(String),
}

impl From<zbus::Error> for ClientError {
    fn from(error: zbus::Error) -> Self {
        // zbus errors may contain method arguments.  The UI does not log the
        // value, but retaining only the error's text is still useful feedback
        // in the diagnostics page and does not reveal the bearer token (it is
        // never a D-Bus argument).
        Self::Bus(error.to_string())
    }
}

/// One instance is enough for all of the synchronous calls made by this
/// short-lived GUI.  It avoids constructing a new bus connection every five
/// seconds while still allowing the daemon to disappear and return later.
pub struct ClientRust {
    pub(crate) paths: AppPaths,
    pub(crate) config: AppConfig,
    pub(crate) bus: Option<Connection>,
    pub(crate) status_json: QString,
    pub(crate) profiles_json: QString,
    pub(crate) candidates_json: QString,
    pub(crate) discovery_json: QString,
    pub(crate) error_message: QString,
    pub(crate) server_url: QString,
    pub(crate) last_sync_error: QString,
    pub(crate) connected: bool,
    pub(crate) paused: bool,
    pub(crate) allow_insecure_http: bool,
    pub(crate) notifications_enabled: bool,
    pub(crate) token_configured: bool,
    pub(crate) pending_sessions: i32,
    pub(crate) pending_achievements: i32,
    pub(crate) pending_catalogs: i32,
    pub(crate) pending_assets: i32,
    pub(crate) setup_busy: bool,
    pub(crate) setup_result_json: QString,
    pub(crate) setup_progress: QString,
    pub(crate) setup_inspection_json: QString,
    pub(crate) setup_worker: crate::achievement_setup::SetupWorker,
    pub(crate) setup_attach_profile: bool,
}

#[derive(Debug, Default)]
pub struct RefreshSnapshot {
    pub status_json: String,
    pub profiles_json: String,
    pub candidates_json: String,
    pub connected: bool,
    pub paused: bool,
    pub server_url: String,
    pub allow_insecure_http: bool,
    pub notifications_enabled: bool,
    pub pending_sessions: u64,
    pub pending_achievements: u64,
    pub pending_catalogs: u64,
    pub pending_assets: u64,
    pub last_sync_error: String,
    pub token_configured: bool,
}

impl Default for ClientRust {
    fn default() -> Self {
        let paths = AppPaths::discover();
        let store = ConfigStore::new(paths.clone());
        let config = store.load().unwrap_or_default();
        let allow_insecure_http = config.allow_insecure_http;
        Self {
            paths,
            config,
            bus: None,
            status_json: QString::from("{}"),
            profiles_json: QString::from("[]"),
            candidates_json: QString::from("[]"),
            discovery_json: QString::from("[]"),
            error_message: QString::from(""),
            server_url: QString::from(""),
            last_sync_error: QString::from(""),
            connected: false,
            paused: false,
            allow_insecure_http,
            notifications_enabled: true,
            token_configured: false,
            pending_sessions: 0,
            pending_achievements: 0,
            pending_catalogs: 0,
            pending_assets: 0,
            setup_busy: false,
            setup_result_json: QString::from("{}"),
            setup_progress: QString::from(""),
            setup_inspection_json: QString::from("{}"),
            setup_worker: crate::achievement_setup::SetupWorker::default(),
            setup_attach_profile: false,
        }
    }
}

impl ClientRust {
    fn store(&self) -> ConfigStore {
        ConfigStore::new(self.paths.clone())
    }

    fn bus(&mut self) -> Result<&Connection, ClientError> {
        if self.bus.is_none() {
            self.bus =
                Some(Connection::session().map_err(|error| ClientError::Bus(error.to_string()))?);
        }
        self.bus
            .as_ref()
            .ok_or_else(|| ClientError::Bus("session bus connection is unavailable".to_owned()))
    }

    fn proxy(&mut self) -> Result<Proxy<'_>, ClientError> {
        let bus = self.bus()?;
        Proxy::new(bus, BUS_NAME, OBJECT_PATH, INTERFACE).map_err(ClientError::from)
    }

    fn json_method(&mut self, method: &str) -> Result<String, ClientError> {
        let proxy = self.proxy()?;
        proxy
            .call(method, &())
            .map_err(|error: zbus::Error| ClientError::Daemon(error.to_string()))
    }

    fn json_method_arg(&mut self, method: &str, argument: &str) -> Result<String, ClientError> {
        let proxy = self.proxy()?;
        proxy
            .call(method, &argument.to_owned())
            .map_err(|error: zbus::Error| ClientError::Daemon(error.to_string()))
    }

    fn unit_method_string_bool(
        &mut self,
        method: &str,
        first: &str,
        second: bool,
    ) -> Result<(), ClientError> {
        let proxy = self.proxy()?;
        proxy
            .call::<_, _, ()>(method, &(first.to_owned(), second))
            .map_err(|error: zbus::Error| ClientError::Daemon(error.to_string()))
    }

    fn unit_method(&mut self, method: &str) -> Result<(), ClientError> {
        let proxy = self.proxy()?;
        proxy
            .call::<_, _, ()>(method, &())
            .map_err(|error: zbus::Error| ClientError::Daemon(error.to_string()))
    }

    fn unit_method_arg(&mut self, method: &str, argument: &str) -> Result<(), ClientError> {
        let proxy = self.proxy()?;
        proxy
            .call::<_, _, ()>(method, &argument.to_owned())
            .map_err(|error: zbus::Error| ClientError::Daemon(error.to_string()))
    }

    fn unit_method_bool(&mut self, method: &str, argument: bool) -> Result<(), ClientError> {
        let proxy = self.proxy()?;
        proxy
            .call::<_, _, ()>(method, &argument)
            .map_err(|error: zbus::Error| ClientError::Daemon(error.to_string()))
    }

    fn bool_method_arg(&mut self, method: &str, argument: &str) -> Result<bool, ClientError> {
        let proxy = self.proxy()?;
        proxy
            .call(method, &argument.to_owned())
            .map_err(|error: zbus::Error| ClientError::Daemon(error.to_string()))
    }

    fn daemon_status(&mut self) -> Result<String, ClientError> {
        self.json_method("GetStatus")
    }

    fn daemon_profiles(&mut self) -> Result<String, ClientError> {
        self.json_method("ListProfiles")
    }

    fn daemon_candidates(&mut self) -> Result<String, ClientError> {
        self.json_method("ListCandidates")
    }

    fn daemon_discover(&mut self, path: &str) -> Result<String, ClientError> {
        self.json_method_arg("Discover", path)
    }

    fn daemon_update_profile(&mut self, profile: &str) -> Result<(), ClientError> {
        self.unit_method_arg("UpsertProfile", profile)
    }

    fn daemon_remove_profile(&mut self, app_id: &str) -> Result<(), ClientError> {
        self.bool_method_arg("RemoveProfile", app_id).map(|_| ())
    }

    fn daemon_rescan(&mut self, app_id: Option<&str>) -> Result<(), ClientError> {
        self.json_method_arg("Rescan", app_id.unwrap_or_default())
            .map(|_| ())
    }

    fn daemon_pause(&mut self, paused: bool) -> Result<(), ClientError> {
        let proxy = self.proxy()?;
        let method = if paused { "Pause" } else { "Resume" };
        proxy
            .call::<_, _, ()>(method, &())
            .map_err(|error: zbus::Error| ClientError::Daemon(error.to_string()))
    }

    fn daemon_sync_now(&mut self) -> Result<(), ClientError> {
        self.unit_method("SyncNow")
    }

    fn daemon_set_endpoint(
        &mut self,
        endpoint: &str,
        allow_insecure_http: bool,
    ) -> Result<(), ClientError> {
        self.unit_method_string_bool("SetEndpoint", endpoint, allow_insecure_http)
    }

    fn daemon_set_notifications(&mut self, enabled: bool) -> Result<(), ClientError> {
        self.unit_method_bool("SetNotifications", enabled)
    }

    pub fn save_config(&mut self, next: AppConfig, token: Option<&str>) -> Result<(), ClientError> {
        // The token is written to KDE Secret Service/KWallet when available,
        // with the owner-only fallback file used only if that backend cannot
        // be reached. It is never sent through Krotrek's D-Bus interface.
        self.store()
            .save(&next)
            .map_err(|error| ClientError::Config(error.to_string()))?;
        if let Some(token) = token.filter(|value| !value.is_empty()) {
            crate::credentials::save_token(&self.store(), token).map_err(ClientError::Config)?;
        }
        self.config = next;
        // Copy these values before borrowing `self` mutably for the D-Bus
        // call.  Keeping the config update and daemon endpoint update in this
        // order means a failed daemon call leaves the durable local config in
        // place for the next launch.
        let endpoint = self.config.server_url.clone();
        let allow_insecure_http = self.config.allow_insecure_http;
        self.daemon_set_endpoint(&endpoint, allow_insecure_http)
    }

    pub fn config(&self) -> &AppConfig {
        &self.config
    }

    pub fn token_configured(&self) -> bool {
        crate::credentials::token_configured(&self.store())
    }

    pub fn refresh_all(&mut self) -> Result<RefreshSnapshot, String> {
        let status_json = self
            .daemon_status()
            .map_err(|error| redact_error(&user_error(&error)))?;
        let values = status_values(&status_json).unwrap_or_default();
        let profiles_json = self
            .daemon_profiles()
            .map_err(|error| redact_error(&user_error(&error)))?;
        let candidates_json = self
            .daemon_candidates()
            .map_err(|error| redact_error(&user_error(&error)))?;
        Ok(RefreshSnapshot {
            status_json,
            profiles_json,
            candidates_json,
            connected: true,
            paused: values.paused,
            server_url: self.config.server_url.clone(),
            allow_insecure_http: self.config.allow_insecure_http,
            notifications_enabled: self.config.notifications_enabled,
            pending_sessions: values.pending_sessions,
            pending_achievements: values.pending_achievements,
            pending_catalogs: values.pending_catalogs,
            pending_assets: values.pending_assets,
            last_sync_error: values.last_error,
            token_configured: self.token_configured(),
        })
    }

    pub fn refresh_candidates(&mut self) -> Result<String, String> {
        self.daemon_candidates()
            .map_err(|error| redact_error(&user_error(&error)))
    }

    pub fn discover(&mut self, path: &str) -> Result<String, String> {
        self.daemon_discover(path)
            .map_err(|error| redact_error(&user_error(&error)))
    }

    pub fn update_profile(&mut self, profile: &str) -> Result<(), String> {
        self.daemon_update_profile(profile)
            .map_err(|error| redact_error(&user_error(&error)))
    }

    /// Attach a durable generated catalog to every achievement source on the
    /// matching profile. Loaded profiles normally have explicit `sources`, so
    /// changing only the legacy top-level definition path would have no effect.
    pub fn attach_definition_catalog(
        &mut self,
        app_id: &str,
        definition_path: &str,
    ) -> Result<bool, String> {
        let profiles_json = self
            .daemon_profiles()
            .map_err(|error| redact_error(&user_error(&error)))?;
        let mut profiles: Vec<GameProfile> = serde_json::from_str(&profiles_json)
            .map_err(|error| format!("the daemon profile list is invalid: {error}"))?;
        let Some(profile) = profiles.iter_mut().find(|profile| profile.app_id == app_id) else {
            return Ok(false);
        };
        let path = PathBuf::from(definition_path);
        profile.definition_path = Some(path.clone());
        for source in &mut profile.sources {
            source.definition_path = Some(path.clone());
        }
        let json = serde_json::to_string(profile)
            .map_err(|error| format!("could not serialize the updated profile: {error}"))?;
        self.daemon_update_profile(&json)
            .map_err(|error| redact_error(&user_error(&error)))?;
        Ok(true)
    }

    pub fn inspect_achievement_target(&mut self, path: &str) -> Result<String, String> {
        crate::achievement_setup::inspection_json(PathBuf::from(path).as_path())
    }

    pub fn start_achievement_fetch(
        &mut self,
        app_id: &str,
        language: &str,
        path: &str,
        emulator: &str,
        attach_profile: bool,
    ) -> Result<(), String> {
        self.setup_attach_profile = attach_profile;
        self.setup_worker.begin_fetch(
            self.paths.clone(),
            app_id.trim().to_owned(),
            language.trim().to_owned(),
            PathBuf::from(path),
            emulator.to_owned(),
        )
    }

    pub fn start_achievement_install(
        &mut self,
        app_id: &str,
        language: &str,
        path: &str,
        emulator: &str,
    ) -> Result<(), String> {
        self.setup_worker.begin_install(
            self.paths.clone(),
            app_id.trim().to_owned(),
            language.trim().to_owned(),
            PathBuf::from(path),
            emulator.to_owned(),
        )
    }

    pub(crate) fn poll_achievement_setup(
        &mut self,
    ) -> Option<crate::achievement_setup::SetupCompletion> {
        let completion = self.setup_worker.poll();
        if matches!(
            completion,
            Some(crate::achievement_setup::SetupCompletion::Catalog { .. })
        ) {
            // The catalog worker persists its queue state through SQLite. A
            // best-effort D-Bus wake-up lets a running daemon upload it
            // immediately; startup discovery covers a stopped daemon.
            let _ = self.daemon_sync_now();
        }
        completion
    }

    pub(crate) fn invalidate_achievement_setup(&mut self) {
        self.setup_worker.clear_review();
    }

    pub fn remove_profile(&mut self, app_id: &str) -> Result<(), String> {
        self.daemon_remove_profile(app_id)
            .map_err(|error| redact_error(&user_error(&error)))
    }

    pub fn rescan(&mut self, app_id: Option<&str>) -> Result<(), String> {
        self.daemon_rescan(app_id)
            .map_err(|error| redact_error(&user_error(&error)))
    }

    pub fn set_paused(&mut self, paused: bool) -> Result<(), String> {
        self.daemon_pause(paused)
            .map_err(|error| redact_error(&user_error(&error)))?;
        let mut next = self.config.clone();
        next.paused = paused;
        self.store()
            .save(&next)
            .map_err(|error| redact_error(&error.to_string()))?;
        self.config = next;
        Ok(())
    }

    pub fn sync_now(&mut self) -> Result<(), String> {
        self.daemon_sync_now()
            .map_err(|error| redact_error(&user_error(&error)))
    }

    pub fn save_connection(
        &mut self,
        server_url: &str,
        token: Option<&str>,
        allow_insecure_http: bool,
    ) -> Result<(), String> {
        let mut next = self.config.clone();
        next.server_url = server_url.trim().to_owned();
        next.allow_insecure_http = allow_insecure_http;
        next.onboarding_complete = true;
        next.validate_api_url()
            .map_err(|error| redact_error(&error.to_string()))?;
        self.save_config(next, token)
            .map_err(|error| redact_error(&error.to_string()))
    }

    pub fn save_notifications(&mut self, enabled: bool) -> Result<(), String> {
        let mut next = self.config.clone();
        next.notifications_enabled = enabled;
        self.store()
            .save(&next)
            .map_err(|error| redact_error(&error.to_string()))?;
        self.daemon_set_notifications(enabled)
            .map_err(|error| redact_error(&user_error(&error)))?;
        self.config = next;
        Ok(())
    }

    pub fn enable_service(&self) -> Result<(), String> {
        let status = Command::new("systemctl")
            .args(["--user", "enable", "--now", "krotrekd.service"])
            .status()
            .map_err(|error| redact_error(&format!("could not start the user service: {error}")))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!(
                "systemctl --user could not enable krotrekd.service (exit status {status})"
            ))
        }
    }
}

/// Return a compact error suitable for the one-line QML diagnostics banner.
/// The full JSON response remains available in the diagnostics page.
pub fn user_error(error: &ClientError) -> String {
    error.to_string()
}

/// Parse the daemon status only for properties needed to update controls.  A
/// malformed response is retained in the raw JSON property for diagnostics.
pub fn status_values(raw: &str) -> Result<StatusValues, ClientError> {
    let status = serde_json::from_str::<DaemonStatus>(raw)
        .map_err(|error| ClientError::Response(error.to_string()))?;
    Ok(StatusValues {
        paused: status.paused,
        pending_sessions: status.sync.pending_sessions,
        pending_achievements: status.sync.pending_achievements,
        pending_catalogs: status.sync.pending_catalogs,
        pending_assets: status.sync.pending_assets,
        last_error: status
            .sync
            .last_error
            .or(status.last_error)
            .unwrap_or_default(),
    })
}

#[derive(Debug, Default)]
pub struct StatusValues {
    pub paused: bool,
    pub pending_sessions: u64,
    pub pending_achievements: u64,
    pub pending_catalogs: u64,
    pub pending_assets: u64,
    pub last_error: String,
}

/// Keep error text stable for UI and tests without ever formatting secrets.
pub fn redact_error(value: &str) -> String {
    static TOKEN_WORDS: OnceLock<Vec<&'static str>> = OnceLock::new();
    let words = TOKEN_WORDS.get_or_init(|| vec!["Authorization", "Bearer", "api-token"]);
    let mut result = value.to_owned();
    for word in words {
        result = result.replace(word, "credential");
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_daemon_status_shape() {
        let values = status_values(
            r#"{
                "paused": true,
                "configured": true,
                "sync": {
                    "pending_sessions": 4,
                    "pending_achievements": 7,
                    "last_error": "retry later"
                },
                "active_sessions": 1
            }"#,
        )
        .unwrap();
        assert!(values.paused);
        assert_eq!(values.pending_sessions, 4);
        assert_eq!(values.pending_achievements, 7);
        assert_eq!(values.last_error, "retry later");
    }

    #[test]
    fn accepts_camel_case_status_fields_from_a_newer_daemon() {
        let values = status_values(
            r#"{
                "paused": false,
                "configured": true,
                "sync": {
                    "pendingSessions": 2,
                    "pendingAchievements": 3,
                    "lastError": ""
                }
            }"#,
        )
        .unwrap();
        assert_eq!(values.pending_sessions, 2);
        assert_eq!(values.pending_achievements, 3);
    }

    #[test]
    fn redacts_credential_markers() {
        assert_eq!(
            redact_error("Authorization: Bearer token; api-token"),
            "credential: credential token; credential"
        );
    }
}
