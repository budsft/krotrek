use serde::{Deserialize, Serialize};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use thiserror::Error;
use url::Url;

const APP_DIR: &str = "krotrek";
const CONFIG_FILE: &str = "config.json";
const TOKEN_FILE: &str = "api-token";

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("configuration I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("configuration JSON is invalid: {0}")]
    Json(#[from] serde_json::Error),
    #[error("API URL is invalid: {0}")]
    InvalidApiUrl(String),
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

    /// Durable, content-addressed achievement artwork retained for offline
    /// regeneration and future content-hash based synchronization.
    pub fn achievement_assets_dir(&self) -> PathBuf {
        self.data_dir.join("achievement-assets")
    }

    /// Durable per-game catalog exports used for notification metadata.
    pub fn achievement_catalogs_dir(&self) -> PathBuf {
        self.data_dir.join("achievement-catalogs")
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
    pub paused: bool,
    pub notifications_enabled: bool,
    pub discovery_roots: Vec<PathBuf>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            server_url: String::new(),
            allow_insecure_http: false,
            onboarding_complete: false,
            paused: false,
            notifications_enabled: true,
            discovery_roots: Vec::new(),
        }
    }
}

impl AppConfig {
    pub fn validate_api_url(&self) -> Result<Url, ConfigError> {
        validate_api_url(&self.server_url, self.allow_insecure_http)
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
            ))
        }
        scheme => {
            return Err(ConfigError::InvalidApiUrl(format!(
                "unsupported URL scheme: {scheme}"
            )))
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

    pub fn load_fallback_token(&self) -> Result<Option<String>, ConfigError> {
        match fs::read_to_string(self.paths.fallback_token_file()) {
            Ok(value) => {
                let token = value.trim().to_owned();
                if token.is_empty() {
                    Ok(None)
                } else {
                    Ok(Some(token))
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// Fallback credentials are deliberately opt-in, owner-only, and never
    /// included in configuration JSON or D-Bus responses.  The daemon should
    /// prefer KDE Secret Service/KWallet and call this only when that backend
    /// is unavailable.
    pub fn save_fallback_token(&self, token: &str) -> Result<(), ConfigError> {
        if token.is_empty() || token.chars().any(char::is_whitespace) {
            return Err(ConfigError::InvalidApiUrl(
                "API token must be nonempty and contain no whitespace".to_owned(),
            ));
        }
        fs::create_dir_all(&self.paths.config_dir)?;
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(self.paths.fallback_token_file())?;
        std::io::Write::write_all(&mut file, token.as_bytes())?;
        file.sync_all()?;
        Ok(())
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
            PathBuf::from("/tmp/krotrek-test/data/achievement-catalogs")
        );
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
        store.save_fallback_token("token-value").unwrap();
        assert_eq!(
            store.load_fallback_token().unwrap().as_deref(),
            Some("token-value")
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
}
