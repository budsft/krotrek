use crate::state::DaemonState;
use std::sync::Arc;
use zbus::object_server::SignalEmitter;

pub const BUS_NAME: &str = "io.github.budsft.Krotrek1";
pub const OBJECT_PATH: &str = "/io/github/budsft/Krotrek1";

#[derive(Clone)]
pub struct DbusApi {
    state: Arc<DaemonState>,
}

impl DbusApi {
    pub fn new(state: Arc<DaemonState>) -> Self {
        Self { state }
    }

    async fn signal_status(&self, emitter: &SignalEmitter<'_>) -> zbus::Result<()> {
        let status = self
            .state
            .status_json()
            .unwrap_or_else(|error| error_json(&error));
        Self::status_changed(emitter, status).await
    }

    async fn signal_profiles(&self, emitter: &SignalEmitter<'_>) -> zbus::Result<()> {
        let profiles = self
            .state
            .list_profiles_json()
            .unwrap_or_else(|error| error_json(&error));
        Self::profiles_changed(emitter, profiles).await
    }
}

#[zbus::interface(name = "io.github.budsft.Krotrek1")]
impl DbusApi {
    /// The daemon returns JSON strings for complex values so the interface is
    /// easy to consume from QML and remains extensible without changing the
    /// D-Bus signature.  The JSON is generated solely from typed core models.
    async fn get_status(&self) -> zbus::fdo::Result<String> {
        self.state.status_json().map_err(fdo_error)
    }

    async fn list_profiles(&self) -> zbus::fdo::Result<String> {
        self.state.list_profiles_json().map_err(fdo_error)
    }

    async fn list_library(&self) -> zbus::fdo::Result<String> {
        self.state.library_json().map_err(fdo_error)
    }

    async fn get_library_game(&self, profile_id: String) -> zbus::fdo::Result<String> {
        self.state.library_game_json(&profile_id).map_err(fdo_error)
    }
    async fn set_game_install_path(
        &self,
        profile_id: String,
        path: String,
    ) -> zbus::fdo::Result<()> {
        self.state
            .set_game_install_path(&profile_id, &path)
            .map_err(fdo_error)
    }

    async fn get_discovery_settings(&self) -> zbus::fdo::Result<String> {
        self.state.discovery_settings_json().map_err(fdo_error)
    }

    async fn upsert_discovery_location(&self, location_json: String) -> zbus::fdo::Result<String> {
        self.state
            .upsert_discovery_location_json(&location_json)
            .map_err(fdo_error)
    }

    /// Import Steam games a location lists as available.  `app_ids_json` is
    /// a JSON array of AppIDs; returns how many joined the Library.
    async fn add_available_games(
        &self,
        location_id: String,
        app_ids_json: String,
    ) -> zbus::fdo::Result<u32> {
        let app_ids: Vec<String> = serde_json::from_str(&app_ids_json).map_err(fdo_error)?;
        let added = self
            .state
            .add_available_games(&location_id, &app_ids)
            .map_err(fdo_error)?;
        Ok(u32::try_from(added).unwrap_or(u32::MAX))
    }

    async fn remove_discovery_location(&self, location_id: String) -> zbus::fdo::Result<bool> {
        self.state
            .remove_discovery_location(&location_id)
            .map_err(fdo_error)
    }

    async fn set_auto_scan_interval(&self, seconds: u64) -> zbus::fdo::Result<()> {
        self.state
            .set_auto_scan_interval(seconds)
            .map_err(fdo_error)
    }

    async fn set_process_scanning(
        &self,
        enabled: bool,
        steam_launch_detection: bool,
        interval_seconds: u64,
    ) -> zbus::fdo::Result<()> {
        self.state
            .set_process_scanning(enabled, steam_launch_detection, interval_seconds)
            .map_err(fdo_error)
    }

    async fn set_min_session_duration(&self, seconds: u64) -> zbus::fdo::Result<()> {
        self.state
            .set_min_session_seconds(seconds)
            .map_err(fdo_error)
    }

    async fn restore_ignored_launched_game(&self, app_id: String) -> zbus::fdo::Result<bool> {
        self.state
            .restore_ignored_launched_game(&app_id)
            .map_err(fdo_error)
    }

    async fn scan_discovery_location(&self, location_id: String) -> zbus::fdo::Result<String> {
        let location_id = uuid::Uuid::parse_str(&location_id).map_err(fdo_error)?;
        self.state
            .queue_discovery_scan(location_id)
            .map_err(fdo_error)?;
        Ok(r#"{"queued":true}"#.to_owned())
    }

    async fn scan_all_discovery_locations(&self) -> zbus::fdo::Result<u32> {
        self.state
            .queue_all_discovery_scans()
            .map(|count| count as u32)
            .map_err(fdo_error)
    }

    async fn restore_ignored_game(
        &self,
        location_id: String,
        app_id: String,
    ) -> zbus::fdo::Result<bool> {
        self.state
            .restore_ignored_app(&location_id, &app_id)
            .map_err(fdo_error)
    }

    async fn refresh_game_metadata(&self, app_id: String) -> zbus::fdo::Result<()> {
        self.state.refresh_game_metadata(&app_id).map_err(fdo_error)
    }

    /// SteamGridDB images for a game; `kind` is `poster`, `icon` or `hero`.
    async fn list_artwork(&self, app_id: String, kind: String) -> zbus::fdo::Result<String> {
        self.state
            .artwork_options_json(&app_id, &kind)
            .await
            .map_err(fdo_error)
    }

    /// Use one image from `ListArtwork`; an empty `url` is automatic.
    async fn set_artwork(
        &self,
        app_id: String,
        kind: String,
        url: String,
    ) -> zbus::fdo::Result<()> {
        self.state
            .choose_artwork(&app_id, &kind, &url)
            .await
            .map_err(fdo_error)
    }

    async fn get_cleanup_status(&self) -> zbus::fdo::Result<String> {
        self.state.cleanup_status_json().map_err(fdo_error)
    }

    async fn list_sessions(&self) -> zbus::fdo::Result<String> {
        self.state.transfer_sessions_json().map_err(fdo_error)
    }

    async fn export_sessions(&self, request_json: String) -> zbus::fdo::Result<String> {
        self.state
            .build_session_export_json(&request_json)
            .map_err(fdo_error)
    }

    async fn mark_sessions_exported(&self, session_ids_json: String) -> zbus::fdo::Result<()> {
        self.state
            .mark_sessions_exported_json(&session_ids_json)
            .map_err(fdo_error)
    }

    async fn delete_sessions(&self, session_ids_json: String) -> zbus::fdo::Result<u32> {
        self.state
            .delete_sessions_json(&session_ids_json)
            .map(|deleted| u32::try_from(deleted).unwrap_or(u32::MAX))
            .map_err(fdo_error)
    }

    async fn preview_session_import(&self, document_json: String) -> zbus::fdo::Result<String> {
        self.state
            .preview_session_import_json(&document_json)
            .map_err(fdo_error)
    }

    async fn import_sessions(
        &self,
        document_json: String,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<String> {
        let report = self
            .state
            .import_sessions_json(&document_json)
            .map_err(fdo_error)?;
        self.signal_profiles(&emitter).await.map_err(fdo_error)?;
        Ok(report)
    }

    async fn list_steam_playtime(&self) -> zbus::fdo::Result<String> {
        self.state.steam_playtime_json().map_err(fdo_error)
    }

    async fn import_steam_playtime(
        &self,
        app_ids_json: String,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<String> {
        let report = self
            .state
            .import_steam_playtime_json(&app_ids_json)
            .map_err(fdo_error)?;
        self.signal_profiles(&emitter).await.map_err(fdo_error)?;
        Ok(report)
    }

    async fn bind_profile_process(
        &self,
        profile_id: String,
        matcher_json: String,
    ) -> zbus::fdo::Result<()> {
        self.state
            .bind_profile_process_json(&profile_id, &matcher_json)
            .await
            .map_err(fdo_error)
    }

    async fn bind_profile_executable(
        &self,
        profile_id: String,
        executable_path: String,
    ) -> zbus::fdo::Result<()> {
        self.state
            .bind_profile_executable(&profile_id, &executable_path)
            .await
            .map_err(fdo_error)
    }

    async fn upsert_profile(
        &self,
        profile_json: String,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<()> {
        self.state
            .upsert_profile_json(&profile_json)
            .map_err(fdo_error)?;
        self.signal_profiles(&emitter).await.map_err(fdo_error)
    }

    async fn remove_profile(
        &self,
        profile_id: String,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<bool> {
        let removed = self
            .state
            .remove_profile(&profile_id)
            .await
            .map_err(fdo_error)?;
        self.signal_profiles(&emitter).await.map_err(fdo_error)?;
        Ok(removed)
    }

    async fn remove_achievement_source(
        &self,
        profile_id: String,
        state_path: String,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<bool> {
        let removed = self
            .state
            .remove_achievement_source(&profile_id, &state_path)
            .map_err(fdo_error)?;
        self.signal_profiles(&emitter).await.map_err(fdo_error)?;
        Ok(removed)
    }

    async fn remove_and_ignore(
        &self,
        profile_id: String,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<bool> {
        let removed = self
            .state
            .remove_and_ignore(&profile_id)
            .await
            .map_err(fdo_error)?;
        self.signal_profiles(&emitter).await.map_err(fdo_error)?;
        Ok(removed)
    }

    async fn discover(&self, root: String) -> zbus::fdo::Result<String> {
        // The daemon runs a current-thread runtime; a directory walk here would
        // stall D-Bus, tracking, and sync until it finished.
        tokio::task::spawn_blocking(move || DaemonState::discover_json(&root))
            .await
            .map_err(fdo_error)
    }

    async fn list_candidates(&self) -> zbus::fdo::Result<String> {
        tokio::task::spawn_blocking(DaemonState::candidates_json)
            .await
            .map_err(fdo_error)
    }

    async fn pause(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<()> {
        self.state.set_paused(true).map_err(fdo_error)?;
        self.signal_status(&emitter).await.map_err(fdo_error)
    }

    async fn resume(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<()> {
        self.state.set_paused(false).map_err(fdo_error)?;
        self.state.resume_sync(None).map_err(fdo_error)?;
        self.signal_status(&emitter).await.map_err(fdo_error)
    }

    async fn rescan(&self, app_id: String) -> zbus::fdo::Result<String> {
        self.state.request_rescan(&app_id).map_err(fdo_error)?;
        Ok(r#"{"queued":true}"#.to_owned())
    }

    async fn sync_now(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<()> {
        self.state.resume_sync(None).map_err(fdo_error)?;
        self.state.sync_now().await.map_err(fdo_error)?;
        self.signal_status(&emitter).await.map_err(fdo_error)
    }

    async fn set_endpoint(
        &self,
        endpoint: String,
        allow_insecure_http: bool,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<()> {
        self.state
            .set_endpoint(&endpoint, allow_insecure_http)
            .map_err(fdo_error)?;
        self.signal_status(&emitter).await.map_err(fdo_error)
    }

    async fn set_auto_sync(
        &self,
        enabled: bool,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<()> {
        self.state.set_auto_sync(enabled).map_err(fdo_error)?;
        self.signal_status(&emitter).await.map_err(fdo_error)
    }

    async fn set_notifications(&self, enabled: bool) -> zbus::fdo::Result<()> {
        self.state
            .set_notifications_enabled(enabled)
            .map_err(fdo_error)
    }

    async fn set_notification_options(&self, options_json: String) -> zbus::fdo::Result<()> {
        self.state
            .set_notification_options_json(&options_json)
            .map_err(fdo_error)
    }

    async fn preview_sound(&self, key: String) -> zbus::fdo::Result<()> {
        self.state.preview_sound(&key).map_err(fdo_error)
    }

    #[zbus(signal)]
    async fn status_changed(emitter: &SignalEmitter<'_>, status_json: String) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn profiles_changed(
        emitter: &SignalEmitter<'_>,
        profiles_json: String,
    ) -> zbus::Result<()>;
}

fn fdo_error(error: impl std::fmt::Display) -> zbus::fdo::Error {
    zbus::fdo::Error::Failed(error.to_string())
}

/// Serialize an error as `{"error": "..."}`; serde escapes control characters
/// such as newlines that a hand-built string would leave invalid.
fn error_json(error: impl std::fmt::Display) -> String {
    serde_json::json!({ "error": error.to_string() }).to_string()
}

#[cfg(test)]
mod tests {
    use super::error_json;

    #[test]
    fn error_json_is_valid_for_any_message() {
        let encoded = error_json("line one\nquote \" back\\slash\t\u{1}");
        let decoded: serde_json::Value = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded["error"], "line one\nquote \" back\\slash\t\u{1}");
    }
}
