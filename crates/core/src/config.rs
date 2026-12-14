use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use thiserror::Error;
use url::Url;

const APP_DIR: &str = "krotrek";
const CONFIG_FILE: &str = "config.json";
const TOKEN_FILE: &str = "api-token";
const STEAMGRIDDB_KEY_FILE: &str = "steamgriddb-api-key";
/// Upper bound for [`AppConfig::min_session_seconds`]: one hour.
pub const MAX_MIN_SESSION_SECONDS: u64 = 3_600;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("configuration I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("configuration JSON is invalid: {0}")]
    Json(#[from] serde_json::Error),
    #[error("API URL is invalid: {0}")]
    InvalidApiUrl(String),
    #[error("automatic discovery interval must be between 15 and 86400 seconds")]
    InvalidDiscoveryInterval,
    #[error("process scan interval must be between 3 and 300 seconds")]
    InvalidProcessScanInterval,
    #[error("minimum session length must be at most 3600 seconds")]
    InvalidMinSessionDuration,
    #[error("ignored Steam game is invalid: {0}")]
    InvalidIgnoredLaunchedGame(String),
    #[error("discovery location is invalid: {0}")]
    InvalidDiscoveryLocation(String),
    #[error("SteamGridDB API key must be 16 to 256 visible ASCII characters")]
    InvalidSteamGridDbKey,
    #[error("API token must be 32 to 256 characters and contain no whitespace")]
    InvalidApiToken,
}

/// Contents of the owner-only fallback token file.  `origin` is `None` only
/// for files written by releases that did not bind a token to its server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FallbackToken {
    pub origin: Option<String>,
    pub token: String,
}

pub fn validate_api_token(token: &str) -> Result<(), ConfigError> {
    if !(32..=256).contains(&token.len()) || token.chars().any(char::is_whitespace) {
        return Err(ConfigError::InvalidApiToken);
    }
    Ok(())
}

/// Reject anything other than an owner-only regular file before a secret is
/// read from it.
fn check_owner_only_file(path: &Path, label: &str) -> Result<bool, ConfigError> {
    match fs::symlink_metadata(path) {
        Ok(metadata)
            if metadata.file_type().is_symlink()
                || !metadata.is_file()
                || metadata.permissions().mode() & 0o077 != 0 =>
        {
            Err(ConfigError::Io(io::Error::new(
                ErrorKind::PermissionDenied,
                format!("{label} must be an owner-only regular file"),
            )))
        }
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Write a secret through a fresh owner-only temporary file and an atomic
/// rename, so an existing file's mode or a planted symlink is never reused.
fn write_owner_only_file(path: &Path, contents: &[u8]) -> Result<(), ConfigError> {
    let temp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&temp)?;
    let written = std::io::Write::write_all(&mut file, contents).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = written.and_then(|()| fs::rename(&temp, path)) {
        let _ = fs::remove_file(&temp);
        return Err(error.into());
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub runtime_dir: PathBuf,
}

impl AppPaths {
    pub fn discover() -> Self {
        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let config_base = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        let data_base = env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"));
        let cache_base = env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".cache"));
        let runtime_base = env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));

        Self {
            config_dir: config_base.join(APP_DIR),
            data_dir: data_base.join(APP_DIR),
            cache_dir: cache_base.join(APP_DIR),
            runtime_dir: runtime_base.join(APP_DIR),
        }
    }

    pub fn with_root(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            cache_dir: root.join("cache"),
            runtime_dir: root.join("runtime"),
        }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join(CONFIG_FILE)
    }

    pub fn database_file(&self) -> PathBuf {
        self.data_dir.join("krotrek.sqlite3")
    }

    pub fn fallback_token_file(&self) -> PathBuf {
        self.config_dir.join(TOKEN_FILE)
    }

    pub fn steamgriddb_key_file(&self) -> PathBuf {
        self.config_dir.join(STEAMGRIDDB_KEY_FILE)
    }

    /// Durable, content-addressed achievement artwork retained for offline
    /// notifications and content-hash based synchronization.
    pub fn achievement_assets_dir(&self) -> PathBuf {
        self.data_dir.join("achievement-assets")
    }

    /// Durable per-game catalog exports used for notification metadata.
    pub fn achievement_catalogs_dir(&self) -> PathBuf {
        self.data_dir.join("games")
    }

    /// All metadata that belongs exclusively to one Steam application.
    pub fn game_data_dir(&self, app_id: &str) -> PathBuf {
        self.data_dir.join("games").join(app_id)
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryMode {
    #[default]
    Auto,
    Manual,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiscoveryLocation {
    pub id: uuid::Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub path: PathBuf,
    #[serde(default)]
    pub mode: DiscoveryMode,
    #[serde(default)]
    pub ignored_app_ids: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ignored_game_titles: BTreeMap<String, String>,
    /// Import a Steam client game only once it unlocks an achievement it did
    /// not have when the location was first scanned; the others are listed
    /// as available.  Set for locations added since this existed, so older
    /// locations keep importing every game.
    #[serde(default)]
    pub steam_games_on_activity: bool,
}

impl DiscoveryLocation {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            id: uuid::Uuid::new_v4(),
            label: None,
            path: path.into(),
            mode: DiscoveryMode::Auto,
            ignored_app_ids: BTreeSet::new(),
            ignored_game_titles: BTreeMap::new(),
            steam_games_on_activity: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AppConfig {
    /// Base URL of the Krollect server.  The client derives its versioned
    /// routes below this URL; an empty value means the client is not connected
    /// yet and prevents accidental network traffic.
    #[serde(alias = "api_url", alias = "game_sync_url", alias = "kronoir_url")]
    pub server_url: String,
    /// HTTP is accepted only for an explicitly enabled loopback development
    /// endpoint.  This is intentionally not inferred from the hostname.
    pub allow_insecure_http: bool,
    pub onboarding_complete: bool,
    /// Pauses all of the daemon's automatic work: process, folder, and
    /// achievement scans, metadata fetches, and automatic sync.
    pub paused: bool,
    pub notifications_enabled: bool,
    /// Also notify when a tracked game stops, with how long it was played.
    pub notify_game_stopped: bool,
    /// Sounds played with the game-started, game-stopped and achievement
    /// notifications: a key from the daemon's built-in list, or empty for
    /// none.
    pub sound_game_started: String,
    pub sound_game_stopped: String,
    pub sound_achievement: String,
    /// Send queued sessions and unlocks to Krollect as they are recorded.
    /// Off leaves them queued until a manual sync.
    pub auto_sync_enabled: bool,
    pub discovery_locations: Vec<DiscoveryLocation>,
    pub auto_scan_interval_seconds: u64,
    /// Watch running processes for playtime.  Off stops all playtime
    /// tracking, including executable binding of newly discovered games.
    pub process_scan_enabled: bool,
    /// Match processes the Steam client launched by their AppID, and add
    /// such games to the Library when they are not there yet.
    pub steam_launch_detection: bool,
    pub process_scan_interval_seconds: u64,
    /// Play sessions shorter than this are discarded instead of recorded, so
    /// a mistaken launch or an early crash does not count.  Zero keeps every
    /// session of at least one second.
    pub min_session_seconds: u64,
    /// Games removed and ignored, by AppID with their last known title, that
    /// Steam launch detection must not add back.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub ignored_launched_games: BTreeMap<String, String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            server_url: String::new(),
            allow_insecure_http: false,
            onboarding_complete: false,
            paused: false,
            notifications_enabled: true,
            notify_game_stopped: true,
            sound_game_started: String::new(),
            sound_game_stopped: String::new(),
            sound_achievement: String::new(),
            auto_sync_enabled: true,
            discovery_locations: Vec::new(),
            auto_scan_interval_seconds: 60,
            process_scan_enabled: true,
            steam_launch_detection: true,
            process_scan_interval_seconds: 10,
            min_session_seconds: 0,
            ignored_launched_games: BTreeMap::new(),
        }
    }
}

impl AppConfig {
    pub fn validate_api_url(&self) -> Result<Url, ConfigError> {
        validate_api_url(&self.server_url, self.allow_insecure_http)
    }

    pub fn validate_discovery(&self) -> Result<(), ConfigError> {
        if !(15..=86_400).contains(&self.auto_scan_interval_seconds) {
            return Err(ConfigError::InvalidDiscoveryInterval);
        }
        if !(3..=300).contains(&self.process_scan_interval_seconds) {
            return Err(ConfigError::InvalidProcessScanInterval);
        }
        if self.min_session_seconds > MAX_MIN_SESSION_SECONDS {
            return Err(ConfigError::InvalidMinSessionDuration);
        }
        for app_id in self.ignored_launched_games.keys() {
            crate::models::canonical_steam_app_id(app_id)
                .map_err(|error| ConfigError::InvalidIgnoredLaunchedGame(error.to_string()))?;
        }
        let mut ids = BTreeSet::new();
        for location in &self.discovery_locations {
            if location.path.as_os_str().is_empty() || !location.path.is_absolute() {
                return Err(ConfigError::InvalidDiscoveryLocation(
                    "paths must be absolute and nonempty".to_owned(),
                ));
            }
            if !ids.insert(location.id) {
                return Err(ConfigError::InvalidDiscoveryLocation(format!(
                    "duplicate location id {}",
                    location.id
                )));
            }
            for app_id in &location.ignored_app_ids {
                crate::models::canonical_steam_app_id(app_id)
                    .map_err(|error| ConfigError::InvalidDiscoveryLocation(error.to_string()))?;
            }
        }
        Ok(())
    }
}

pub fn validate_api_url(value: &str, allow_insecure_http: bool) -> Result<Url, ConfigError> {
    if value.trim().is_empty() {
        return Err(ConfigError::InvalidApiUrl(
            "API URL is not configured".to_owned(),
        ));
    }
    let parsed =
        Url::parse(value).map_err(|error| ConfigError::InvalidApiUrl(error.to_string()))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ConfigError::InvalidApiUrl(
            "embedded credentials are not permitted".to_owned(),
        ));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(ConfigError::InvalidApiUrl(
            "query strings and fragments are not permitted".to_owned(),
        ));
    }
    let path = parsed.path().trim_end_matches('/');
    if path == "/api/v1/game-sync" {
        return Err(ConfigError::InvalidApiUrl(
            "the abandoned /api/v1/game-sync endpoint is not supported; configure the Krollect server base URL"
                .to_owned(),
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| ConfigError::InvalidApiUrl("URL must contain a host".to_owned()))?;
    match parsed.scheme() {
        "https" => {}
        "http" if allow_insecure_http && is_loopback(host) => {}
        "http" => {
            return Err(ConfigError::InvalidApiUrl(
                "HTTP is allowed only for an explicitly enabled loopback development server"
                    .to_owned(),
            ));
        }
        scheme => {
            return Err(ConfigError::InvalidApiUrl(format!(
                "unsupported URL scheme: {scheme}"
            )));
        }
    }
    Ok(parsed)
}

fn is_loopback(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "::1" | "[::1]")
}

#[derive(Debug)]
pub struct ConfigStore {
    paths: AppPaths,
}

impl ConfigStore {
    pub fn new(paths: AppPaths) -> Self {
        Self { paths }
    }

    pub fn paths(&self) -> &AppPaths {
        &self.paths
    }

    pub fn load(&self) -> Result<AppConfig, ConfigError> {
        let path = self.paths.config_file();
        match fs::read_to_string(path) {
            Ok(value) => Ok(serde_json::from_str(&value)?),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(AppConfig::default()),
            Err(error) => Err(error.into()),
        }
    }

    /// Atomically save configuration with owner-only permissions.  The
    /// temporary file is kept in the same directory so rename is atomic on
    /// the same filesystem.
    pub fn save(&self, config: &AppConfig) -> Result<(), ConfigError> {
        fs::create_dir_all(&self.paths.config_dir)?;
        let path = self.paths.config_file();
        let temp = path.with_extension("json.tmp");
        let encoded = serde_json::to_vec_pretty(config)?;
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(&temp)?;
        std::io::Write::write_all(&mut file, &encoded)?;
        file.sync_all()?;
        drop(file);
        fs::rename(temp, path)?;
        Ok(())
    }

    pub fn load_steamgriddb_key(&self) -> Result<Option<String>, ConfigError> {
        let path = self.paths.steamgriddb_key_file();
        if !check_owner_only_file(&path, "SteamGridDB key path")? {
            return Ok(None);
        }
        let key = fs::read_to_string(path)?.trim().to_owned();
        Ok((!key.is_empty()).then_some(key))
    }

    pub fn save_steamgriddb_key(&self, key: &str) -> Result<(), ConfigError> {
        if !(16..=256).contains(&key.len()) || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(ConfigError::InvalidSteamGridDbKey);
        }
        fs::create_dir_all(&self.paths.config_dir)?;
        write_owner_only_file(&self.paths.steamgriddb_key_file(), key.as_bytes())
    }

    pub fn remove_steamgriddb_key(&self) -> Result<(), ConfigError> {
        remove_if_present(&self.paths.steamgriddb_key_file())
    }

    /// Read the fallback token file.  The first line names the server origin
    /// the token was saved for and the second line holds the token.  A single
    /// line is an unbound token written by an earlier release.
    pub fn load_fallback_token(&self) -> Result<Option<FallbackToken>, ConfigError> {
        let path = self.paths.fallback_token_file();
        if !check_owner_only_file(&path, "API token file")? {
            return Ok(None);
        }
        let contents = fs::read_to_string(path)?;
        let lines = contents
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>();
        Ok(match lines.as_slice() {
            [token] => Some(FallbackToken {
                origin: None,
                token: (*token).to_owned(),
            }),
            [origin, token] => Some(FallbackToken {
                origin: Some((*origin).to_owned()),
                token: (*token).to_owned(),
            }),
            _ => None,
        })
    }

    /// Fallback credentials are owner-only, bound to one server origin, and
    /// never included in configuration JSON or D-Bus responses.  They are
    /// used only when KDE Secret Service/KWallet is unavailable.
    pub fn save_fallback_token(&self, origin: &str, token: &str) -> Result<(), ConfigError> {
        validate_api_token(token)?;
        if origin.is_empty() || origin.chars().any(char::is_whitespace) {
            return Err(ConfigError::InvalidApiUrl(
                "token origin must be nonempty and contain no whitespace".to_owned(),
            ));
        }
        fs::create_dir_all(&self.paths.config_dir)?;
        write_owner_only_file(
            &self.paths.fallback_token_file(),
            format!("{origin}\n{token}\n").as_bytes(),
        )
    }

    pub fn remove_fallback_token(&self) -> Result<(), ConfigError> {
        remove_if_present(&self.paths.fallback_token_file())
    }
}

fn remove_if_present(path: &Path) -> Result<(), ConfigError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn paths_follow_xdg_layout() {
        let paths = AppPaths::with_root("/tmp/krotrek-test");
        assert_eq!(
            paths.config_file(),
            PathBuf::from("/tmp/krotrek-test/config/config.json")
        );
        assert_eq!(
            paths.database_file(),
            PathBuf::from("/tmp/krotrek-test/data/krotrek.sqlite3")
        );
        assert_eq!(
            paths.fallback_token_file(),
            PathBuf::from("/tmp/krotrek-test/config/api-token")
        );
        assert_eq!(
            paths.achievement_assets_dir(),
            PathBuf::from("/tmp/krotrek-test/data/achievement-assets")
        );
        assert_eq!(
            paths.achievement_catalogs_dir(),
            PathBuf::from("/tmp/krotrek-test/data/games")
        );
        assert_eq!(
            paths.game_data_dir("480"),
            PathBuf::from("/tmp/krotrek-test/data/games/480")
        );
    }

    #[test]
    fn steamgriddb_key_is_owner_only_and_removable() {
        let root = tempdir().unwrap();
        let store = ConfigStore::new(AppPaths::with_root(root.path()));
        assert_eq!(store.load_steamgriddb_key().unwrap(), None);
        assert!(store.save_steamgriddb_key("too short").is_err());
        store
            .save_steamgriddb_key("0123456789abcdef0123456789abcdef")
            .unwrap();
        assert_eq!(
            store.load_steamgriddb_key().unwrap().as_deref(),
            Some("0123456789abcdef0123456789abcdef")
        );
        let mode = fs::metadata(store.paths().steamgriddb_key_file())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        store.remove_steamgriddb_key().unwrap();
        assert_eq!(store.load_steamgriddb_key().unwrap(), None);
    }

    #[test]
    fn transport_validation_is_strict() {
        assert!(validate_api_url("https://krollect.example", false).is_ok());
        assert!(validate_api_url("http://localhost:3000", true).is_ok());
        assert!(validate_api_url("http://localhost:3000", false).is_err());
        assert!(validate_api_url("https://kronoir.example/api/v1/game-sync", false).is_err());
        assert!(validate_api_url("http://kronoir.example/api/v1/game-sync", true).is_err());
        assert!(validate_api_url("https://user:pass@kronoir.example/sync", false).is_err());
        assert!(validate_api_url("ftp://kronoir.example/sync", false).is_err());
    }

    #[test]
    fn config_and_fallback_token_are_round_trippable() {
        let root = tempdir().unwrap();
        let store = ConfigStore::new(AppPaths::with_root(root.path()));
        let config = AppConfig {
            server_url: "https://krollect.example".to_owned(),
            onboarding_complete: true,
            ..AppConfig::default()
        };
        store.save(&config).unwrap();
        assert_eq!(store.load().unwrap(), config);
        let token = "t".repeat(32);
        store
            .save_fallback_token("https://krollect.example", &token)
            .unwrap();
        assert_eq!(
            store.load_fallback_token().unwrap(),
            Some(FallbackToken {
                origin: Some("https://krollect.example".to_owned()),
                token,
            })
        );
    }

    #[test]
    fn fallback_token_replaces_loose_file_and_rejects_unsafe_reads() {
        let root = tempdir().unwrap();
        let store = ConfigStore::new(AppPaths::with_root(root.path()));
        let path = store.paths().fallback_token_file();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "legacy-token\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(store.load_fallback_token().is_err());

        store
            .save_fallback_token("https://krollect.example", &"t".repeat(32))
            .unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(&path, "legacy-token\n").unwrap();
        assert_eq!(
            store.load_fallback_token().unwrap(),
            Some(FallbackToken {
                origin: None,
                token: "legacy-token".to_owned(),
            })
        );

        fs::remove_file(&path).unwrap();
        let target = root.path().join("elsewhere");
        fs::write(&target, "x").unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(store.load_fallback_token().is_err());
        store
            .save_fallback_token("https://krollect.example", &"t".repeat(32))
            .unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "x");
        assert!(
            !fs::symlink_metadata(&path)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn legacy_api_url_key_deserializes_but_new_config_uses_server_url() {
        let config: AppConfig =
            serde_json::from_str(r#"{"api_url":"https://krollect.example"}"#).unwrap();
        assert_eq!(config.server_url, "https://krollect.example");
        let encoded = serde_json::to_value(config).unwrap();
        assert_eq!(encoded["server_url"], "https://krollect.example");
        assert!(encoded.get("api_url").is_none());
    }

    #[test]
    fn ignored_game_titles_survive_config_reload_and_legacy_locations() {
        let root = tempdir().unwrap();
        let store = ConfigStore::new(AppPaths::with_root(root.path()));
        let mut location = DiscoveryLocation::new("/games");
        location.ignored_app_ids.insert("480".into());
        location
            .ignored_game_titles
            .insert("480".into(), "Spacewar".into());
        let config = AppConfig {
            discovery_locations: vec![location.clone()],
            ..AppConfig::default()
        };
        store.save(&config).unwrap();
        assert_eq!(store.load().unwrap(), config);

        let mut legacy = serde_json::to_value(location).unwrap();
        legacy
            .as_object_mut()
            .unwrap()
            .remove("ignored_game_titles");
        let decoded: DiscoveryLocation = serde_json::from_value(legacy).unwrap();
        assert!(decoded.ignored_game_titles.is_empty());
        assert!(decoded.ignored_app_ids.contains("480"));
    }

    #[test]
    fn discovery_defaults_and_interval_are_validated() {
        let mut config = AppConfig::default();
        assert_eq!(config.auto_scan_interval_seconds, 60);
        assert!(config.validate_discovery().is_ok());
        config.auto_scan_interval_seconds = 14;
        assert!(matches!(
            config.validate_discovery(),
            Err(ConfigError::InvalidDiscoveryInterval)
        ));
    }

    #[test]
    fn process_scan_defaults_and_interval_are_validated() {
        let mut config: AppConfig = serde_json::from_str("{}").unwrap();
        assert!(config.auto_sync_enabled);
        assert!(config.process_scan_enabled);
        assert!(config.steam_launch_detection);
        assert_eq!(config.process_scan_interval_seconds, 10);
        for (seconds, valid) in [(2, false), (3, true), (300, true), (301, false)] {
            config.process_scan_interval_seconds = seconds;
            assert_eq!(config.validate_discovery().is_ok(), valid, "{seconds}");
        }
        config.process_scan_interval_seconds = 10;
        config
            .ignored_launched_games
            .insert("0480".into(), "Bad".into());
        assert!(matches!(
            config.validate_discovery(),
            Err(ConfigError::InvalidIgnoredLaunchedGame(_))
        ));
    }
}
