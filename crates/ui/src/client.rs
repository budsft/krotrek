//! The small bridge-facing client used by the settings window.
//!
//! The daemon is the owner of all long-lived work.  The UI deliberately talks
//! to it through a handful of JSON-returning D-Bus methods and never reads
//! tracker state directly.  Keeping this boundary boring also means the UI
//! can be started, queried, and closed without leaving a second watcher.
//! An explicit connection test uses a temporary HTTP client on a worker thread.

use cxx_qt_lib::QString;
use krotrek_core::config::validate_api_url;
use krotrek_core::credentials;
use krotrek_core::emulator_inspection::inspect_target;
use krotrek_core::{AppConfig, AppPaths, ConfigStore};
use serde::Deserialize;
use std::path::Path;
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
    last_krollect_contact: Option<String>,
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
    pub(crate) library_json: QString,
    pub(crate) discovery_settings_json: QString,
    pub(crate) selected_game_json: QString,
    pub(crate) error_message: QString,
    pub(crate) server_url: QString,
    pub(crate) last_sync_error: QString,
    pub(crate) last_krollect_contact: QString,
    pub(crate) connection_test_message: QString,
    pub(crate) connection_test_contact: QString,
    pub(crate) connection_test_succeeded: bool,
    pub(crate) testing_connection: bool,
    pub(crate) connected: bool,
    pub(crate) paused: bool,
    pub(crate) allow_insecure_http: bool,
    pub(crate) notifications_enabled: bool,
    pub(crate) token_configured: bool,
    pub(crate) steamgriddb_key_configured: bool,
    pub(crate) pending_sessions: i32,
    pub(crate) pending_achievements: i32,
    pub(crate) pending_catalogs: i32,
    pub(crate) pending_assets: i32,
    pub(crate) emulator_inspection_json: QString,
}

#[derive(Debug, Default)]
pub struct RefreshSnapshot {
    pub status_json: String,
    pub profiles_json: String,
    pub library_json: String,
    pub discovery_settings_json: String,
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
    pub last_krollect_contact: String,
    pub token_configured: bool,
}

impl Default for ClientRust {
    fn default() -> Self {
        let paths = AppPaths::discover();
        let store = ConfigStore::new(paths.clone());
        let config = store.load().unwrap_or_default();
        let allow_insecure_http = config.allow_insecure_http;
        let server_url = QString::from(config.server_url.as_str());
        let notifications_enabled = config.notifications_enabled;
        Self {
            paths,
            config,
            bus: None,
            status_json: QString::from("{}"),
            profiles_json: QString::from("[]"),
            candidates_json: QString::from("[]"),
            discovery_json: QString::from("[]"),
            library_json: QString::from("[]"),
            discovery_settings_json: QString::from(
                "{\"locations\":[],\"auto_scan_interval_seconds\":60,\"scans\":[]}",
            ),
            selected_game_json: QString::from("{}"),
            error_message: QString::from(""),
            server_url,
            last_sync_error: QString::from(""),
            last_krollect_contact: QString::from(""),
            connection_test_message: QString::from(""),
            connection_test_contact: QString::from(""),
            connection_test_succeeded: false,
            testing_connection: false,
            connected: false,
            paused: false,
            allow_insecure_http,
            notifications_enabled,
            token_configured: false,
            steamgriddb_key_configured: store.load_steamgriddb_key().ok().flatten().is_some(),
            pending_sessions: 0,
            pending_achievements: 0,
            pending_catalogs: 0,
            pending_assets: 0,
            emulator_inspection_json: QString::from("{}"),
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

    fn unit_method_u64(&mut self, method: &str, argument: u64) -> Result<(), ClientError> {
        let proxy = self.proxy()?;
        proxy
            .call::<_, _, ()>(method, &argument)
            .map_err(|error: zbus::Error| ClientError::Daemon(error.to_string()))
    }

    fn bool_method_two_strings(
        &mut self,
        method: &str,
        first: &str,
        second: &str,
    ) -> Result<bool, ClientError> {
        let proxy = self.proxy()?;
        proxy
            .call(method, &(first.to_owned(), second.to_owned()))
            .map_err(|error: zbus::Error| ClientError::Daemon(error.to_string()))
    }

    fn unit_method_two_strings(
        &mut self,
        method: &str,
        first: &str,
        second: &str,
    ) -> Result<(), ClientError> {
        let proxy = self.proxy()?;
        proxy
            .call::<_, _, ()>(method, &(first.to_owned(), second.to_owned()))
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

    fn daemon_library(&mut self) -> Result<String, ClientError> {
        self.json_method("ListLibrary")
    }

    fn daemon_discovery_settings(&mut self) -> Result<String, ClientError> {
        self.json_method("GetDiscoverySettings")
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
        // The daemon owns the complete configuration so a UI process with a
        // stale snapshot cannot overwrite discovery locations. Credentials
        // remain a direct Secret Service/fallback-file operation and are
        // never D-Bus arguments.
        if let Some(token) = token.filter(|value| !value.is_empty()) {
            let url = next
                .validate_api_url()
                .map_err(|error| ClientError::Config(error.to_string()))?;
            credentials::save_token(&self.store(), &credentials::token_origin(&url), token)
                .map_err(|error| ClientError::Config(error.to_string()))?;
        }
        let endpoint = next.server_url.clone();
        let allow_insecure_http = next.allow_insecure_http;
        self.daemon_set_endpoint(&endpoint, allow_insecure_http)?;
        self.config = next;
        Ok(())
    }

    pub fn config(&self) -> &AppConfig {
        &self.config
    }

    pub fn token_configured(&self) -> bool {
        // Tokens are bound to a server origin; report the configured server's.
        self.config.validate_api_url().is_ok_and(|url| {
            credentials::token_configured(&self.store(), &credentials::token_origin(&url))
        })
    }

    pub fn save_steamgriddb_key(&self, key: &str) -> Result<(), String> {
        self.store()
            .save_steamgriddb_key(key)
            .map_err(|error| error.to_string())
    }

    pub fn remove_steamgriddb_key(&self) -> Result<(), String> {
        self.store()
            .remove_steamgriddb_key()
            .map_err(|error| error.to_string())
    }

    pub fn refresh_all(&mut self) -> Result<RefreshSnapshot, String> {
        let status_json = self
            .daemon_status()
            .map_err(|error| redact_error(&user_error(&error)))?;
        let values = status_values(&status_json).unwrap_or_default();
        let profiles_json = self
            .daemon_profiles()
            .map_err(|error| redact_error(&user_error(&error)))?;
        let library_json = self
            .daemon_library()
            .map_err(|error| redact_error(&user_error(&error)))?;
        let discovery_settings_json = self
            .daemon_discovery_settings()
            .map_err(|error| redact_error(&user_error(&error)))?;
        let candidates_json = self
            .daemon_candidates()
            .map_err(|error| redact_error(&user_error(&error)))?;
        Ok(RefreshSnapshot {
            status_json,
            profiles_json,
            library_json,
            discovery_settings_json,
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
            last_krollect_contact: values.last_krollect_contact,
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

    pub fn inspect_game_folder(&mut self, path: &str) -> Result<String, String> {
        let inspection = inspect_target(Path::new(path)).map_err(|error| error.to_string())?;
        serde_json::to_string(&inspection).map_err(|error| error.to_string())
    }

    pub fn remove_profile(&mut self, app_id: &str) -> Result<(), String> {
        self.daemon_remove_profile(app_id)
            .map_err(|error| redact_error(&user_error(&error)))
    }

    pub fn load_library_game(&mut self, profile_id: &str) -> Result<String, String> {
        self.json_method_arg("GetLibraryGame", profile_id)
            .map_err(|error| redact_error(&user_error(&error)))
    }

    pub fn save_game_install_path(
        &mut self,
        profile_id: &str,
        path: &str,
    ) -> Result<String, String> {
        self.unit_method_two_strings("SetGameInstallPath", profile_id, path)
            .map_err(|error| redact_error(&user_error(&error)))?;
        self.load_library_game(profile_id)
    }

    pub fn upsert_discovery_location(&mut self, json: &str) -> Result<String, String> {
        self.json_method_arg("UpsertDiscoveryLocation", json)
            .map_err(|error| redact_error(&user_error(&error)))
    }

    pub fn remove_discovery_location(&mut self, id: &str) -> Result<(), String> {
        self.bool_method_arg("RemoveDiscoveryLocation", id)
            .map(|_| ())
            .map_err(|error| redact_error(&user_error(&error)))
    }

    pub fn scan_discovery_location(&mut self, id: &str) -> Result<(), String> {
        self.json_method_arg("ScanDiscoveryLocation", id)
            .map(|_| ())
            .map_err(|error| redact_error(&user_error(&error)))
    }

    pub fn scan_all_discovery_locations(&mut self) -> Result<(), String> {
        let proxy = self
            .proxy()
            .map_err(|error| redact_error(&user_error(&error)))?;
        proxy
            .call::<_, _, u32>("ScanAllDiscoveryLocations", &())
            .map(|_| ())
            .map_err(|error| redact_error(&user_error(&ClientError::Daemon(error.to_string()))))
    }

    pub fn save_scan_interval(&mut self, seconds: u64) -> Result<(), String> {
        self.unit_method_u64("SetAutoScanInterval", seconds)
            .map_err(|error| redact_error(&user_error(&error)))
    }

    pub fn restore_ignored_game(&mut self, location_id: &str, app_id: &str) -> Result<(), String> {
        self.bool_method_two_strings("RestoreIgnoredGame", location_id, app_id)
            .map(|_| ())
            .map_err(|error| redact_error(&user_error(&error)))
    }

    pub fn refresh_game_metadata(&mut self, app_id: &str) -> Result<(), String> {
        self.unit_method_arg("RefreshGameMetadata", app_id)
            .map_err(|error| redact_error(&user_error(&error)))
    }

    pub fn bind_profile_process(
        &mut self,
        profile_id: &str,
        matcher_json: &str,
    ) -> Result<(), String> {
        self.unit_method_two_strings("BindProfileProcess", profile_id, matcher_json)
            .map_err(|error| redact_error(&user_error(&error)))
    }

    pub fn bind_profile_executable(
        &mut self,
        profile_id: &str,
        executable_path: &str,
    ) -> Result<(), String> {
        self.unit_method_two_strings("BindProfileExecutable", profile_id, executable_path)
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
        self.daemon_set_notifications(enabled)
            .map_err(|error| redact_error(&user_error(&error)))?;
        self.config = next;
        Ok(())
    }

    fn control_service(&self, action: &str) -> Result<(), String> {
        let status = Command::new("systemctl")
            .args(["--user", action, "krotrekd.service"])
            .status()
            .map_err(|error| {
                redact_error(&format!("could not {action} the user service: {error}"))
            })?;
        if status.success() {
            Ok(())
        } else {
            Err(format!(
                "systemctl --user could not {action} krotrekd.service (exit status {status})"
            ))
        }
    }

    pub fn start_service(&self) -> Result<(), String> {
        self.control_service("start")
    }

    pub fn restart_service(&self) -> Result<(), String> {
        self.control_service("restart")
    }

    pub fn stop_service(&self) -> Result<(), String> {
        self.control_service("stop")
    }
}

pub fn test_connection(
    paths: AppPaths,
    server_url: &str,
    token: String,
    allow_insecure_http: bool,
) -> Result<String, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("could not start the connection test: {error}"))?;
    let secret = if token.is_empty() {
        // Only a token saved for this server's origin may be sent to it.
        let url = validate_api_url(server_url.trim(), allow_insecure_http)
            .map_err(|error| error.to_string())?;
        credentials::load_token(&ConfigStore::new(paths), &credentials::token_origin(&url))
            .ok_or_else(|| {
                "No API token is saved for this server. Enter a token to test the connection."
                    .to_owned()
            })?
    } else {
        token
    };
    runtime.block_on(async move {
        let client = krotrek_core::SyncClient::new(server_url.trim(), secret, allow_insecure_http)
            .map_err(|error| error.to_string())?;
        client
            .test_connection()
            .await
            .map_err(|error| error.to_string())?;
        Ok(chrono::Utc::now().to_rfc3339())
    })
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
        last_krollect_contact: status.last_krollect_contact.unwrap_or_default(),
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
    pub last_krollect_contact: String,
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
                "active_sessions": 1,
                "last_krollect_contact": "2026-09-26T12:00:00Z"
            }"#,
        )
        .unwrap();
        assert_eq!(values.last_krollect_contact, "2026-09-26T12:00:00Z");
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
