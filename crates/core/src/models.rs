use crate::Timestamp;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::PathBuf;
use thiserror::Error;
use uuid::Uuid;

/// A Steam application id in the canonical form required by Krollect.
pub type SteamAppId = String;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ModelError {
    #[error("Steam app id must be a positive decimal number without leading zeroes")]
    InvalidSteamAppId,
}

/// Validate and normalize an app id once at the edge of the application.
pub fn canonical_steam_app_id(value: &str) -> Result<SteamAppId, ModelError> {
    if value.is_empty() || value == "0" || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(ModelError::InvalidSteamAppId);
    }
    if value.len() > 1 && value.starts_with('0') {
        return Err(ModelError::InvalidSteamAppId);
    }
    Ok(value.to_owned())
}

/// The supported on-disk achievement formats.  The parser implementations
/// live in the daemon; keeping this enum in core makes profiles serializable
/// and lets the UI display a stable format name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AchievementParserKind {
    GoldbergJson,
    GbeForkJson,
    CodexIni,
    RuneIni,
    SteamStats,
}

impl AchievementParserKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GoldbergJson => "goldberg_json",
            Self::GbeForkJson => "gbe_fork_json",
            Self::CodexIni => "codex_ini",
            Self::RuneIni => "rune_ini",
            Self::SteamStats => "steam_stats",
        }
    }
}

impl std::str::FromStr for AchievementParserKind {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "goldberg_json" => Ok(Self::GoldbergJson),
            "gbe_fork_json" => Ok(Self::GbeForkJson),
            "codex_ini" => Ok(Self::CodexIni),
            "rune_ini" => Ok(Self::RuneIni),
            "steam_stats" => Ok(Self::SteamStats),
            _ => Err(format!("unsupported achievement parser: {value}")),
        }
    }
}

/// A constrained executable matcher.  Matching is intentionally explicit:
/// Krotrek never guesses a game from an arbitrary launcher process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessMatcher {
    /// Basename of the executable (case-insensitive on Linux for Wine names,
    /// but callers should preserve the user's spelling).
    pub executable: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_prefix: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wine_prefix: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_line_suffix: Option<String>,
}

impl ProcessMatcher {
    pub fn new(executable: impl Into<String>) -> Self {
        Self {
            executable: executable.into(),
            path_prefix: None,
            wine_prefix: None,
            command_line_suffix: None,
        }
    }
}

/// One runtime state file and its optional manually-provided definition file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AchievementSource {
    pub kind: AchievementParserKind,
    pub state_path: PathBuf,
    /// Goldberg-compatible definitions are metadata only. Krotrek may point
    /// this at its own cached catalog and never writes into the game directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition_path: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameProfile {
    pub id: Uuid,
    pub app_id: SteamAppId,
    pub display_name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub notifications_enabled: bool,
    /// Retained for simple profiles and backwards-compatible UI forms.  A
    /// profile may also have multiple entries in `sources`.
    pub parser: AchievementParserKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition_path: Option<PathBuf>,
    /// User-selected installation directory used for emulator inspection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_install_path: Option<PathBuf>,
    pub runtime_state_path: PathBuf,
    #[serde(default)]
    pub matchers: Vec<ProcessMatcher>,
    #[serde(default)]
    pub sources: Vec<AchievementSource>,
    #[serde(default)]
    pub discovery_roots: Vec<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceHealth {
    Waiting,
    Healthy,
    Missing,
    Unreadable,
    ParseError,
}

impl SourceHealth {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Healthy => "healthy",
            Self::Missing => "missing",
            Self::Unreadable => "unreadable",
            Self::ParseError => "parse_error",
        }
    }
}

impl std::str::FromStr for SourceHealth {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "waiting" => Ok(Self::Waiting),
            "healthy" => Ok(Self::Healthy),
            "missing" => Ok(Self::Missing),
            "unreadable" => Ok(Self::Unreadable),
            "parse_error" => Ok(Self::ParseError),
            _ => Err(format!("unsupported source health: {value}")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibrarySourceStatus {
    pub state_path: PathBuf,
    pub kind: AchievementParserKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location_id: Option<Uuid>,
    pub detection: String,
    pub health: SourceHealth,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_at: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryGameSummary {
    pub profile_id: Uuid,
    pub app_id: SteamAppId,
    pub title: String,
    pub enabled: bool,
    pub notifications_enabled: bool,
    pub running: bool,
    pub playtime_configured: bool,
    pub total_playtime_seconds: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_played_at: Option<Timestamp>,
    pub unlocked_achievements: u64,
    pub total_achievements: u64,
    pub source_health: SourceHealth,
    pub emulator_evidence: Vec<AchievementParserKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poster_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hero_path: Option<PathBuf>,
    /// Changes when a poster, icon or hero file is replaced under the same path,
    /// so the window can tell its cached image is stale.
    #[serde(default)]
    pub artwork_version: u64,
    pub metadata_state: String,
    pub cached_catalog: bool,
    /// When the achievement catalog, and so its global rates, was last fetched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_refreshed_at: Option<Timestamp>,
}

/// How the current executable matcher was selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BindingMethod {
    RunningProcess,
    InstallFolder,
    FaugusLauncher,
    ChosenExecutable,
    ChosenProcess,
    ProfileEditor,
}

impl BindingMethod {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RunningProcess => "running_process",
            Self::InstallFolder => "install_folder",
            Self::FaugusLauncher => "faugus_launcher",
            Self::ChosenExecutable => "chosen_executable",
            Self::ChosenProcess => "chosen_process",
            Self::ProfileEditor => "profile_editor",
        }
    }
}

impl std::str::FromStr for BindingMethod {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "running_process" => Ok(Self::RunningProcess),
            "install_folder" => Ok(Self::InstallFolder),
            "faugus_launcher" => Ok(Self::FaugusLauncher),
            "chosen_executable" => Ok(Self::ChosenExecutable),
            "chosen_process" => Ok(Self::ChosenProcess),
            "profile_editor" => Ok(Self::ProfileEditor),
            _ => Err(format!("unknown binding method: {value}")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryAchievement {
    pub achievement_key: String,
    pub display_name: String,
    pub description: String,
    #[serde(default)]
    pub rarity_percent: Option<f64>,
    pub unlocked: bool,
    pub unlocked_at: Option<Timestamp>,
    pub icon_path: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryGameDetail {
    pub summary: LibraryGameSummary,
    pub profile: GameProfile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding_method: Option<BindingMethod>,
    pub sources: Vec<LibrarySourceStatus>,
    pub achievement_keys: Vec<String>,
    #[serde(default)]
    pub achievements: Vec<LibraryAchievement>,
    #[serde(default)]
    pub last_played_at: Option<Timestamp>,
    pub metadata_error: Option<String>,
    pub session_count: u64,
    pub recent_sessions: Vec<CompletedSession>,
    pub pending_sessions: u64,
    pub pending_achievements: u64,
    pub sync_state: SyncState,
    pub sync_next_attempt_at: Option<Timestamp>,
    pub sync_error: Option<String>,
    /// All of the game's history came from another Krotrek instance: no
    /// session was played here and none is running.
    #[serde(default)]
    pub imported_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryScanStatus {
    pub location_id: Uuid,
    pub state: String,
    pub started_at: Option<Timestamp>,
    pub completed_at: Option<Timestamp>,
    pub duration_ms: Option<u64>,
    pub directories_examined: u64,
    pub results_found: u64,
    pub truncated: bool,
    pub error: Option<String>,
}

/// A Steam game found in a discovery location that adds Steam games only on
/// activity, with what the location's last scan read from its files.  The
/// unlocked keys are the baseline a new unlock is measured against.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvailableGame {
    pub location_id: Uuid,
    pub app_id: String,
    pub title: Option<String>,
    pub stats_path: PathBuf,
    /// Changes whenever the stats file or its schema changes, so unchanged
    /// files are not parsed again.
    pub fingerprint: String,
    pub unlocked_keys: BTreeSet<String>,
    pub total_achievements: u64,
    /// When the stats file was last written, a sign of when it was played.
    pub last_played: Option<Timestamp>,
}

fn default_true() -> bool {
    true
}

impl GameProfile {
    pub fn new(
        app_id: impl AsRef<str>,
        display_name: impl Into<String>,
        parser: AchievementParserKind,
        runtime_state_path: impl Into<PathBuf>,
    ) -> Result<Self, ModelError> {
        Ok(Self {
            id: Uuid::new_v4(),
            app_id: canonical_steam_app_id(app_id.as_ref())?,
            display_name: display_name.into(),
            enabled: true,
            notifications_enabled: true,
            parser,
            definition_path: None,
            runtime_state_path: runtime_state_path.into(),
            matchers: Vec::new(),
            sources: Vec::new(),
            discovery_roots: Vec::new(),
            game_install_path: None,
        })
    }

    /// Return explicitly configured sources, falling back to the legacy
    /// single runtime/definition pair when a profile was created by an older
    /// UI or a hand-written config.  An empty runtime path marks a game with
    /// no local source yet, such as one added by importing play history.
    pub fn effective_sources(&self) -> Vec<AchievementSource> {
        if !self.sources.is_empty() {
            return self.sources.clone();
        }
        if self.runtime_state_path.as_os_str().is_empty() {
            return Vec::new();
        }
        vec![AchievementSource {
            kind: self.parser,
            state_path: self.runtime_state_path.clone(),
            definition_path: self.definition_path.clone(),
        }]
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AchievementObservation {
    pub achievement_key: String,
    pub unlocked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlocked_at: Option<Timestamp>,
}

impl AchievementObservation {
    pub fn unlocked(key: impl Into<String>, unlocked_at: Option<Timestamp>) -> Self {
        Self {
            achievement_key: key.into(),
            unlocked: true,
            unlocked_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AchievementUnlock {
    pub profile_id: Uuid,
    pub app_id: SteamAppId,
    pub achievement_key: String,
    pub unlocked_at: Option<Timestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveSession {
    pub session_id: Uuid,
    pub profile_id: Uuid,
    pub app_id: SteamAppId,
    pub started_at: Timestamp,
    pub last_checkpoint_at: Timestamp,
    /// Accumulated monotonic seconds.  It is persisted at checkpoints so a
    /// daemon restart never fabricates elapsed time from wall-clock values.
    pub duration_seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletedSession {
    pub session_id: Uuid,
    pub profile_id: Uuid,
    pub app_id: SteamAppId,
    pub duration_seconds: u64,
    pub ended_at: Timestamp,
    pub synced: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncState {
    Idle,
    Retrying,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncStatus {
    pub state: SyncState,
    pub pending_sessions: u64,
    pub pending_achievements: u64,
    #[serde(default)]
    pub pending_catalogs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_attempt_at: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

/// Wire-compatible with Krollect's `POST /api/v1/sync/progress` endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameProgressSync {
    pub source: String,
    #[serde(rename = "sourceGameId")]
    pub source_game_id: SteamAppId,
    pub sessions: Vec<SyncSession>,
    pub achievements: Vec<SyncAchievement>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncSession {
    #[serde(rename = "sessionId")]
    pub session_id: Uuid,
    #[serde(rename = "durationSeconds")]
    pub duration_seconds: u64,
    #[serde(rename = "endedAt")]
    pub ended_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncAchievement {
    #[serde(rename = "achievementKey")]
    pub achievement_key: String,
    #[serde(rename = "unlockedAt", skip_serializing_if = "Option::is_none")]
    pub unlocked_at: Option<Timestamp>,
}

impl GameProgressSync {
    pub fn new(source_game_id: SteamAppId) -> Self {
        Self {
            source: "steam".to_owned(),
            source_game_id,
            sessions: Vec::new(),
            achievements: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetrySchedule {
    pub attempts: u32,
    pub next_attempt_at: Timestamp,
    pub error: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_app_ids_are_strict() {
        assert_eq!(canonical_steam_app_id("480").unwrap(), "480");
        for value in ["", "0", "0480", "4.8", "-1", "٤٨٠"] {
            assert_eq!(
                canonical_steam_app_id(value),
                Err(ModelError::InvalidSteamAppId)
            );
        }
    }

    #[test]
    fn game_progress_uses_krollect_wire_names() {
        let mut payload = GameProgressSync::new("480".to_owned());
        payload.sessions.push(SyncSession {
            session_id: Uuid::nil(),
            duration_seconds: 3,
            ended_at: Timestamp::parse_rfc3339("2026-09-09T00:00:00Z").unwrap(),
        });
        let json = serde_json::to_value(payload).unwrap();
        assert_eq!(json["source"], "steam");
        assert_eq!(json["sourceGameId"], "480");
        assert_eq!(json["sessions"][0]["sessionId"], Uuid::nil().to_string());
        assert_eq!(json["sessions"][0]["durationSeconds"], 3);
        assert_eq!(json["sessions"][0]["endedAt"], "2026-09-09T00:00:00Z");
    }

    #[test]
    fn legacy_source_is_materialized() {
        let profile = GameProfile::new(
            "480",
            "Example",
            AchievementParserKind::GoldbergJson,
            "/tmp/achievements.json",
        )
        .unwrap();
        assert_eq!(profile.effective_sources().len(), 1);
        assert_eq!(
            profile.effective_sources()[0].state_path,
            PathBuf::from("/tmp/achievements.json")
        );
    }

    #[test]
    fn sourceless_profile_has_no_effective_sources() {
        let profile =
            GameProfile::new("480", "Example", AchievementParserKind::GoldbergJson, "").unwrap();
        assert!(profile.effective_sources().is_empty());
    }
}
