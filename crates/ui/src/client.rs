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
use krotrek_core::transfer::{ExportRequest, MAX_EXPORT_BYTES};
use krotrek_core::{AppConfig, AppPaths, ConfigStore};
use serde::Deserialize;
use std::io::{Read as _, Write as _};
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;
use zbus::{Connection, Proxy};

pub const BUS_NAME: &str = "io.github.budsft.Krotrek1";
pub const OBJECT_PATH: &str = "/io/github/budsft/Krotrek1";
pub const INTERFACE: &str = "io.github.budsft.Krotrek1";

/// Status is intentionally tolerant: a newer daemon may add fields without
/// making an older settings window unusable.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct DaemonStatus {
    paused: bool,
    // Missing from daemons that predate these settings, where both were on.
    #[serde(default = "enabled_by_default")]
    auto_sync: bool,
    #[serde(default = "enabled_by_default")]
    process_scanning: bool,
    configured: bool,
    #[serde(default)]
    sync: DaemonSync,
    #[serde(alias = "lastError")]
    last_error: Option<String>,
    // The older name comes from a daemon that is still running after an update.
    #[serde(alias = "last_krollect_contact")]
    last_kronoir_contact: Option<String>,
}

fn enabled_by_default() -> bool {
    true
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
    pub(crate) last_kronoir_contact: QString,
    pub(crate) connection_test_message: QString,
    pub(crate) connection_test_contact: QString,
    pub(crate) connection_test_succeeded: bool,
    pub(crate) testing_connection: bool,
    pub(crate) connected: bool,
    pub(crate) paused: bool,
    pub(crate) auto_sync: bool,
    pub(crate) process_scanning: bool,
    pub(crate) kronoir_configured: bool,
    pub(crate) allow_insecure_http: bool,
    pub(crate) notifications_enabled: bool,
    pub(crate) notify_game_stopped: bool,
    pub(crate) sound_game_started: QString,
    pub(crate) sound_game_stopped: QString,
    pub(crate) sound_achievement: QString,
    pub(crate) token_configured: bool,
    pub(crate) steamgriddb_key_configured: bool,
    pub(crate) artwork_json: QString,
    pub(crate) artwork_error: QString,
    pub(crate) artwork_saving: bool,
    pub(crate) pending_sessions: i32,
    pub(crate) pending_achievements: i32,
    pub(crate) pending_catalogs: i32,
    pub(crate) emulator_inspection_json: QString,
    pub(crate) sessions_json: QString,
    pub(crate) import_preview_json: QString,
    pub(crate) transfer_message: QString,
    pub(crate) steam_playtime_json: QString,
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
    pub auto_sync: bool,
    pub process_scanning: bool,
    pub kronoir_configured: bool,
    pub server_url: String,
    pub allow_insecure_http: bool,
    pub notifications_enabled: bool,
    pub pending_sessions: u64,
    pub pending_achievements: u64,
    pub pending_catalogs: u64,
    pub last_sync_error: String,
    pub last_kronoir_contact: String,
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
        let notify_game_stopped = config.notify_game_stopped;
        let sound_game_started = QString::from(config.sound_game_started.as_str());
        let sound_game_stopped = QString::from(config.sound_game_stopped.as_str());
        let sound_achievement = QString::from(config.sound_achievement.as_str());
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
            last_kronoir_contact: QString::from(""),
            connection_test_message: QString::from(""),
            connection_test_contact: QString::from(""),
            connection_test_succeeded: false,
            testing_connection: false,
            connected: false,
            paused: false,
            auto_sync: true,
            process_scanning: true,
            kronoir_configured: false,
            allow_insecure_http,
            notifications_enabled,
            notify_game_stopped,
            sound_game_started,
            sound_game_stopped,
            sound_achievement,
            token_configured: false,
            steamgriddb_key_configured: store.load_steamgriddb_key().ok().flatten().is_some(),
            artwork_json: QString::from("{}"),
            artwork_error: QString::from(""),
            artwork_saving: false,
            pending_sessions: 0,
            pending_achievements: 0,
            pending_catalogs: 0,
            emulator_inspection_json: QString::from("{}"),
            sessions_json: QString::from("[]"),
            import_preview_json: QString::from("{}"),
            transfer_message: QString::from(""),
            steam_playtime_json: QString::from("[]"),
        }
    }
}

impl ClientRust {
    fn store(&self) -> ConfigStore {
        ConfigStore::new(self.paths.clone())
    }

    /// zbus 6 has no blocking API.  Every D-Bus call runs inside
    /// `zbus::block_on` on the Qt main thread, which also drives the cached
    /// connection while the call is in flight.  Never call these methods from
    /// an async task.
    pub(crate) fn bus(&mut self) -> Result<Connection, ClientError> {
        if self.bus.is_none() {
            self.bus = Some(
                zbus::block_on(Connection::session())
                    .map_err(|error| ClientError::Bus(error.to_string()))?,
            );
        }
        self.bus
            .clone()
            .ok_or_else(|| ClientError::Bus("session bus connection is unavailable".to_owned()))
    }

    fn call<B, R>(&mut self, method: &str, body: &B) -> Result<R, ClientError>
    where
        B: serde::Serialize + zbus::DynamicType,
        R: for<'d> zbus::wire::DynamicDeserialize<'d>,
    {
        call_daemon(&self.bus()?, method, body)
    }

    fn json_method(&mut self, method: &str) -> Result<String, ClientError> {
        self.call(method, &())
    }

    fn json_method_arg(&mut self, method: &str, argument: &str) -> Result<String, ClientError> {
        self.call(method, &argument)
    }

    fn unit_method_string_bool(
        &mut self,
        method: &str,
        first: &str,
        second: bool,
    ) -> Result<(), ClientError> {
        self.call(method, &(first, second))
    }

    fn unit_method(&mut self, method: &str) -> Result<(), ClientError> {
        self.call(method, &())
    }

    fn unit_method_arg(&mut self, method: &str, argument: &str) -> Result<(), ClientError> {
        self.call(method, &argument)
    }

    fn unit_method_bool(&mut self, method: &str, argument: bool) -> Result<(), ClientError> {
        self.call(method, &argument)
    }

    fn unit_method_u64(&mut self, method: &str, argument: u64) -> Result<(), ClientError> {
        self.call(method, &argument)
    }

    fn bool_method_two_strings(
        &mut self,
        method: &str,
        first: &str,
        second: &str,
    ) -> Result<bool, ClientError> {
        self.call(method, &(first, second))
    }

    fn unit_method_two_strings(
        &mut self,
        method: &str,
        first: &str,
        second: &str,
    ) -> Result<(), ClientError> {
        self.call(method, &(first, second))
    }

    fn bool_method_arg(&mut self, method: &str, argument: &str) -> Result<bool, ClientError> {
        self.call(method, &argument)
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
        self.unit_method(if paused { "Pause" } else { "Resume" })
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

    fn daemon_set_auto_sync(&mut self, enabled: bool) -> Result<(), ClientError> {
        self.unit_method_bool("SetAutoSync", enabled)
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
            auto_sync: values.auto_sync,
            process_scanning: values.process_scanning,
            kronoir_configured: values.configured,
            server_url: self.config.server_url.clone(),
            allow_insecure_http: self.config.allow_insecure_http,
            notifications_enabled: self.config.notifications_enabled,
            pending_sessions: values.pending_sessions,
            pending_achievements: values.pending_achievements,
            pending_catalogs: values.pending_catalogs,
            last_sync_error: values.last_error,
            last_kronoir_contact: values.last_kronoir_contact,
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

    pub fn remove_achievement_source(
        &mut self,
        profile_id: &str,
        state_path: &str,
    ) -> Result<String, String> {
        self.bool_method_two_strings("RemoveAchievementSource", profile_id, state_path)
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
        self.call::<_, u32>("ScanAllDiscoveryLocations", &())
            .map(|_| ())
            .map_err(|error| redact_error(&user_error(&error)))
    }

    pub fn save_scan_interval(&mut self, seconds: u64) -> Result<(), String> {
        self.unit_method_u64("SetAutoScanInterval", seconds)
            .map_err(|error| redact_error(&user_error(&error)))
    }

    pub fn save_min_session_seconds(&mut self, seconds: u64) -> Result<(), String> {
        self.unit_method_u64("SetMinSessionDuration", seconds)
            .map_err(|error| redact_error(&user_error(&error)))
    }

    pub fn save_process_scanning(
        &mut self,
        enabled: bool,
        steam_launch_detection: bool,
        interval_seconds: u64,
    ) -> Result<(), String> {
        self.call::<_, ()>(
            "SetProcessScanning",
            &(enabled, steam_launch_detection, interval_seconds),
        )
        .map_err(|error| redact_error(&user_error(&error)))
    }

    /// Import Steam games a location lists as available; returns how many
    /// joined the Library.
    pub fn add_available_games(
        &mut self,
        location_id: &str,
        app_ids_json: &str,
    ) -> Result<u32, String> {
        self.call("AddAvailableGames", &(location_id, app_ids_json))
            .map_err(|error| redact_error(&user_error(&error)))
    }

    pub fn restore_ignored_launched_game(&mut self, app_id: &str) -> Result<(), String> {
        self.bool_method_arg("RestoreIgnoredLaunchedGame", app_id)
            .map(|_| ())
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

    pub fn list_sessions(&mut self) -> Result<String, String> {
        self.json_method("ListSessions")
            .map_err(|error| redact_error(&user_error(&error)))
    }

    /// Write the selected history to `path`, with the `.krotrek.json`
    /// extension enforced, and mark those sessions exported only after the
    /// file is safely on disk.  Returns the path written.
    pub fn export_sessions(&mut self, path: &str, request_json: &str) -> Result<String, String> {
        let request: ExportRequest =
            serde_json::from_str(request_json).map_err(|error| error.to_string())?;
        let path = export_path(path);
        let document = self
            .json_method_arg("ExportSessions", request_json)
            .map_err(|error| redact_error(&user_error(&error)))?;
        write_atomically(Path::new(&path), document.as_bytes())
            .map_err(|error| format!("could not write {path}: {error}"))?;
        let ids = serde_json::to_string(&request.session_ids).map_err(|error| error.to_string())?;
        self.unit_method_arg("MarkSessionsExported", &ids)
            .map_err(|error| redact_error(&user_error(&error)))?;
        Ok(path)
    }

    /// Delete the sessions in `session_ids_json`, a JSON array of ids;
    /// returns how many were removed.
    pub fn delete_sessions(&mut self, session_ids_json: &str) -> Result<u32, String> {
        self.call::<_, u32>("DeleteSessions", &session_ids_json)
            .map_err(|error| redact_error(&user_error(&error)))
    }

    pub fn preview_import(&mut self, path: &str) -> Result<String, String> {
        let document = read_export_file(Path::new(path))?;
        self.json_method_arg("PreviewSessionImport", &document)
            .map_err(|error| redact_error(&user_error(&error)))
    }

    pub fn import_sessions(&mut self, path: &str) -> Result<String, String> {
        let document = read_export_file(Path::new(path))?;
        self.json_method_arg("ImportSessions", &document)
            .map_err(|error| redact_error(&user_error(&error)))
    }

    pub fn list_steam_playtime(&mut self) -> Result<String, String> {
        self.json_method("ListSteamPlaytime")
            .map_err(|error| redact_error(&user_error(&error)))
    }

    pub fn import_steam_playtime(&mut self, app_ids_json: &str) -> Result<String, String> {
        self.json_method_arg("ImportSteamPlaytime", app_ids_json)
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

    /// Forget the server, then its token.
    pub fn disconnect(&mut self) -> Result<(), String> {
        let origin = self
            .config
            .validate_api_url()
            .ok()
            .map(|url| credentials::token_origin(&url));
        self.daemon_set_endpoint("", false)
            .map_err(|error| redact_error(&user_error(&error)))?;
        self.config.server_url.clear();
        self.config.allow_insecure_http = false;
        match origin {
            Some(origin) => credentials::remove_token(&self.store(), &origin).map_err(|error| {
                redact_error(&format!(
                    "Kronoir is disconnected, but its saved token could not be removed: {error}"
                ))
            }),
            None => Ok(()),
        }
    }

    pub fn save_auto_sync(&mut self, enabled: bool) -> Result<(), String> {
        self.daemon_set_auto_sync(enabled)
            .map_err(|error| redact_error(&user_error(&error)))
    }

    pub fn save_notifications(&mut self, enabled: bool) -> Result<(), String> {
        let mut next = self.config.clone();
        next.notifications_enabled = enabled;
        self.daemon_set_notifications(enabled)
            .map_err(|error| redact_error(&user_error(&error)))?;
        self.config = next;
        Ok(())
    }

    /// Save the notification choices beyond the main switch, given as the
    /// JSON the daemon's `SetNotificationOptions` takes.
    pub fn save_notification_options(&mut self, options_json: &str) -> Result<(), String> {
        let options: serde_json::Value =
            serde_json::from_str(options_json).map_err(|error| error.to_string())?;
        self.unit_method_arg("SetNotificationOptions", options_json)
            .map_err(|error| redact_error(&user_error(&error)))?;
        let mut next = self.config.clone();
        if let Some(enabled) = options["notify_game_stopped"].as_bool() {
            next.notify_game_stopped = enabled;
        }
        for (key, field) in [
            ("sound_game_started", &mut next.sound_game_started),
            ("sound_game_stopped", &mut next.sound_game_stopped),
            ("sound_achievement", &mut next.sound_achievement),
        ] {
            if let Some(sound) = options[key].as_str() {
                *field = sound.to_owned();
            }
        }
        self.config = next;
        Ok(())
    }

    pub fn preview_sound(&mut self, key: &str) -> Result<(), String> {
        self.unit_method_arg("PreviewSound", key)
            .map_err(|error| redact_error(&user_error(&error)))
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

fn call_daemon<B, R>(bus: &Connection, method: &str, body: &B) -> Result<R, ClientError>
where
    B: serde::Serialize + zbus::DynamicType,
    R: for<'d> zbus::wire::DynamicDeserialize<'d>,
{
    zbus::block_on(async {
        let proxy = Proxy::new(bus, BUS_NAME, OBJECT_PATH, INTERFACE)
            .await
            .map_err(ClientError::from)?;
        proxy
            .call(method, body)
            .await
            .map_err(|error: zbus::Error| ClientError::Daemon(error.to_string()))
    })
}

/// Waits for SteamGridDB, so call it off the UI thread.  The result names the
/// game and kind it is for, since the player may have moved on.
pub fn list_artwork(bus: &Connection, app_id: &str, kind: &str) -> Result<String, String> {
    let json: String = call_daemon(bus, "ListArtwork", &(app_id, kind))
        .map_err(|error| redact_error(&user_error(&error)))?;
    let mut options: serde_json::Value =
        serde_json::from_str(&json).map_err(|error| error.to_string())?;
    options["app_id"] = app_id.into();
    options["kind"] = kind.into();
    Ok(options.to_string())
}

/// Downloads the image, so call it off the UI thread.
pub fn set_artwork(bus: &Connection, app_id: &str, kind: &str, url: &str) -> Result<(), String> {
    call_daemon(bus, "SetArtwork", &(app_id, kind, url))
        .map_err(|error| redact_error(&user_error(&error)))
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
        Ok(krotrek_core::Timestamp::now().to_rfc3339())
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
        auto_sync: status.auto_sync,
        process_scanning: status.process_scanning,
        configured: status.configured,
        last_kronoir_contact: status.last_kronoir_contact.unwrap_or_default(),
        pending_sessions: status.sync.pending_sessions,
        pending_achievements: status.sync.pending_achievements,
        pending_catalogs: status.sync.pending_catalogs,
        last_error: status
            .sync
            .last_error
            .or(status.last_error)
            .unwrap_or_default(),
    })
}

#[derive(Debug, Default)]
pub struct StatusValues {
    pub last_kronoir_contact: String,
    pub paused: bool,
    pub auto_sync: bool,
    pub process_scanning: bool,
    pub configured: bool,
    pub pending_sessions: u64,
    pub pending_achievements: u64,
    pub pending_catalogs: u64,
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

/// Export files always end in `.krotrek.json`; a plain `.json` extension,
/// such as one a file dialog appended, is replaced.
fn export_path(path: &str) -> String {
    const SUFFIX: &str = ".krotrek.json";
    if path.to_ascii_lowercase().ends_with(SUFFIX) {
        return path.to_owned();
    }
    let stem = if path.to_ascii_lowercase().ends_with(".json") {
        &path[..path.len() - ".json".len()]
    } else {
        path
    };
    format!("{stem}{SUFFIX}")
}

/// Replace `path` only once the complete file is written, so a failed export
/// never leaves a truncated file behind.
fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let name = path
        .file_name()
        .ok_or_else(|| std::io::Error::other("the export path has no file name"))?;
    let mut temporary_name = std::ffi::OsString::from(".");
    temporary_name.push(name);
    temporary_name.push(format!(".{}.tmp", std::process::id()));
    let temporary = path.with_file_name(temporary_name);
    let result = (|| {
        let mut file = std::fs::File::create(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

fn read_export_file(path: &Path) -> Result<String, String> {
    let file = std::fs::File::open(path)
        .map_err(|error| format!("could not open {}: {error}", path.display()))?;
    let mut document = String::new();
    file.take(MAX_EXPORT_BYTES + 1)
        .read_to_string(&mut document)
        .map_err(|error| format!("could not read {}: {error}", path.display()))?;
    if document.len() as u64 > MAX_EXPORT_BYTES {
        return Err("the export file is larger than 16 MiB".to_owned());
    }
    Ok(document)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_paths_always_end_in_krotrek_json() {
        assert_eq!(export_path("/home/a/x"), "/home/a/x.krotrek.json");
        assert_eq!(export_path("/home/a/x.json"), "/home/a/x.krotrek.json");
        assert_eq!(export_path("/home/a/x.JSON"), "/home/a/x.krotrek.json");
        assert_eq!(
            export_path("/home/a/x.krotrek.json"),
            "/home/a/x.krotrek.json"
        );
        assert_eq!(export_path("/home/a/x.v2"), "/home/a/x.v2.krotrek.json");
    }

    #[test]
    fn export_files_are_replaced_whole_and_size_limited() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("history.krotrek.json");
        std::fs::write(&path, "old").unwrap();
        write_atomically(&path, b"{\"new\":true}").unwrap();
        assert_eq!(read_export_file(&path).unwrap(), "{\"new\":true}");
        let names = std::fs::read_dir(root.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>();
        assert_eq!(names, ["history.krotrek.json"]);

        assert!(write_atomically(&root.path().join("missing/history.json"), b"{}").is_err());
        let large = root.path().join("large.json");
        let file = std::fs::File::create(&large).unwrap();
        file.set_len(MAX_EXPORT_BYTES + 1).unwrap();
        assert!(read_export_file(&large).is_err());
    }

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
                "last_kronoir_contact": "2026-09-26T12:00:00Z"
            }"#,
        )
        .unwrap();
        assert_eq!(values.last_kronoir_contact, "2026-09-26T12:00:00Z");
        assert!(values.paused);
        assert!(values.configured);
        // A daemon without these settings had both on.
        assert!(values.auto_sync && values.process_scanning);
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
    fn parses_auto_sync_and_process_scanning_state() {
        let values =
            status_values(r#"{"paused": false, "auto_sync": false, "process_scanning": false}"#)
                .unwrap();
        assert!(!values.auto_sync && !values.process_scanning && !values.configured);
    }

    #[test]
    fn parses_status_built_from_the_daemon_models() {
        // The daemon serializes core's SyncStatus and Timestamp; keep the UI's
        // tolerant parser in step with that shape.
        let contact = krotrek_core::Timestamp::parse_rfc3339("2026-09-26T12:00:00.5Z").unwrap();
        let status = serde_json::json!({
            "paused": false,
            "configured": true,
            "sync": krotrek_core::SyncStatus {
                state: krotrek_core::SyncState::Retrying,
                pending_sessions: 1,
                pending_achievements: 2,
                pending_catalogs: 3,
                next_attempt_at: Some(contact),
                last_error: Some("offline".to_owned()),
            },
            "active_sessions": 0,
            "last_error": null,
            "last_kronoir_contact": contact,
        });
        let values = status_values(&status.to_string()).unwrap();
        assert_eq!(values.last_kronoir_contact, "2026-09-26T12:00:00.500Z");
        assert_eq!(
            [
                values.pending_sessions,
                values.pending_achievements,
                values.pending_catalogs
            ],
            [1, 2, 3]
        );
        assert_eq!(values.last_error, "offline");
    }

    #[test]
    fn sync_error_takes_precedence_over_the_daemon_error() {
        let with_both = r#"{"sync": {"last_error": "sync"}, "last_error": "daemon"}"#;
        assert_eq!(status_values(with_both).unwrap().last_error, "sync");
        let daemon_only = r#"{"sync": {}, "last_error": "daemon"}"#;
        assert_eq!(status_values(daemon_only).unwrap().last_error, "daemon");
        assert_eq!(status_values("{}").unwrap().last_error, "");
    }

    #[test]
    fn malformed_status_is_a_response_error() {
        assert!(matches!(
            status_values("not json"),
            Err(ClientError::Response(_))
        ));
        assert!(matches!(
            status_values(r#"{"paused": "yes"}"#),
            Err(ClientError::Response(_))
        ));
    }

    #[test]
    fn invalid_server_url_is_rejected_before_any_save() {
        let root = std::env::temp_dir().join(format!("krotrek-ui-test-{}", std::process::id()));
        let mut client = ClientRust {
            paths: AppPaths {
                config_dir: root.join("config"),
                data_dir: root.join("data"),
                cache_dir: root.join("cache"),
                runtime_dir: root.join("runtime"),
            },
            config: AppConfig::default(),
            ..ClientRust::default()
        };
        // Validation fails before the keyring or the daemon is contacted.
        for url in ["http://kronoir.example", "not a url", ""] {
            assert!(client.save_connection(url, Some("secret"), false).is_err());
        }
        assert_eq!(client.config(), &AppConfig::default());
        assert!(!root.exists(), "nothing may be written for a rejected URL");
    }

    #[test]
    fn redacts_credential_markers() {
        assert_eq!(
            redact_error("Authorization: Bearer token; api-token"),
            "credential: credential token; credential"
        );
    }
}
