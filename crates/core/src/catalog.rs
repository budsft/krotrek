//! Credential-free Steam achievement catalogs.
//!
//! This module deliberately keeps network transport separate from catalog
//! parsing.  The parsers are pure functions, which makes refreshes easy to
//! fixture-test and means an already saved catalog can be used with the
//! network disabled.  No Steam API key, Steam session, or account identifier
//! is accepted by any of the public fetch methods.

use crate::Timestamp;
use crate::models::{SteamAppId, canonical_steam_app_id};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration as StdDuration, Instant, SystemTime, UNIX_EPOCH};
use thiserror::Error;
use url::Url;

/// Maximum size accepted for a metadata response.  The limit applies while
/// streaming, not only after buffering a response.
pub const MAX_CATALOG_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
/// Maximum size accepted for one achievement image.
pub const MAX_ACHIEVEMENT_ASSET_BYTES: usize = 512 * 1024;
pub const MAX_GAME_ARTWORK_BYTES: usize = 2 * 1024 * 1024;
/// Heroes are up to 3840x1240.
const MAX_HERO_BYTES: usize = 8 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
const MAX_ACHIEVEMENTS: usize = 10_000;
/// The Library draws icons at 90px; this covers a 2x display.
const MIN_STEAMGRIDDB_ICON_SIDE: u64 = 180;
const HOST_BACKOFF: StdDuration = StdDuration::from_millis(100);
/// Longest pause after a host answers "too many requests".
const MAX_RATE_LIMIT_PAUSE: StdDuration = StdDuration::from_secs(3600);
/// Pause after the first rate-limit answer that carries no Retry-After;
/// each further answer in a row doubles it.
const FIRST_RATE_LIMIT_PAUSE: StdDuration = StdDuration::from_secs(60);

const OFFICIAL_ENDPOINT: &str =
    "https://api.steampowered.com/IPlayerService/GetGameAchievements/v1/";
const STEAM_HUNTERS_ENDPOINTS: &[&str] = &[
    "https://steamhunters.com/api/apps/{app_id}/achievements",
    "https://steamhunters.com/api/steam-games/{app_id}/achievements",
    "https://steamhunters.com/apps/{app_id}/achievements.json",
];
const COMMUNITY_ENDPOINT: &str = "https://steamcommunity.com/stats/{app_id}/achievements";

/// Hosts used by the credential-free catalog sources and Steam's public image
/// CDNs.  Keeping this list exact prevents redirects from turning a metadata
/// request into an arbitrary URL fetch.
const ALLOWED_HOSTS: &[&str] = &[
    "api.steampowered.com",
    "store.steampowered.com",
    "steamhunters.com",
    "steamcommunity.com",
    "cdn.cloudflare.steamstatic.com",
    "steamcdn-a.akamaihd.net",
    "shared.steamstatic.com",
    "shared.akamai.steamstatic.com",
    "steamuserimages-a.akamaihd.net",
    "images.steamusercontent.com",
];

#[derive(Debug, Error)]
pub enum CatalogError {
    #[error("invalid Steam app id: {0}")]
    InvalidAppId(String),
    #[error("invalid Steam language: {0}")]
    InvalidLanguage(String),
    #[error("catalog URL is not allowed: {0}")]
    DisallowedUrl(String),
    #[error("catalog request failed for {url}: {message}")]
    Transport { url: String, message: String },
    #[error("catalog source returned HTTP {status} for {url}")]
    HttpStatus { url: String, status: u16 },
    #[error("catalog response from {url} exceeds {limit} bytes")]
    ResponseTooLarge { url: String, limit: usize },
    #[error("catalog response from {url} is not UTF-8")]
    InvalidUtf8 { url: String },
    #[error("catalog JSON is invalid: {0}")]
    Json(String),
    #[error("catalog shape is invalid: {0}")]
    InvalidShape(String),
    #[error("catalog contains no achievements")]
    NoAchievements,
    #[error("catalog contains no trustworthy API names")]
    NoApiNames,
    #[error("catalog sources unavailable: {0}")]
    SourcesUnavailable(String),
    #[error("{host} is limiting requests; retrying in {} s", retry_after.as_secs())]
    RateLimited {
        host: String,
        retry_after: StdDuration,
    },
    #[error("catalog I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("catalog JSON serialization failed: {0}")]
    Serialization(String),
}

impl From<serde_json::Error> for CatalogError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value.to_string())
    }
}

impl From<url::ParseError> for CatalogError {
    fn from(value: url::ParseError) -> Self {
        Self::DisallowedUrl(value.to_string())
    }
}

/// Where a catalog or part of a catalog came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogSource {
    OfficialSteam,
    SteamHunters,
    SteamCommunity,
    Local,
}

impl CatalogSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OfficialSteam => "official_steam",
            Self::SteamHunters => "steam_hunters",
            Self::SteamCommunity => "steam_community",
            Self::Local => "local",
        }
    }
}

/// A coarse status used by metadata consumers. Missing icons are represented
/// as `Partial`; a locally generated grayscale icon is represented as
/// `Degraded`.  `PreviewOnly` is never installable because it has no trusted
/// API-name mapping.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogCompleteness {
    Complete,
    #[default]
    Partial,
    Degraded,
    PreviewOnly,
}

/// A durable reference to one downloaded or local image.  A source response
/// may provide a URL before bytes have been downloaded, so all fields except
/// the URL/path are optional until persistence has completed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AchievementAssetRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<Url>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_path: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameMetadata {
    pub app_id: SteamAppId,
    pub title: String,
    pub cover_url: Option<Url>,
    pub cover: Option<FetchedAchievementAsset>,
    pub poster: Option<FetchedAchievementAsset>,
}

/// Metadata for an image whose bytes have been persisted in the durable data
/// directory.  This is intentionally separate from `AchievementAssetRef` so
/// a catalog can describe an icon URL without pretending it has already been
/// downloaded and hashed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AchievementAsset {
    pub sha256: String,
    pub mime_type: String,
    pub size: u64,
    pub source_url: Option<Url>,
    pub local_path: PathBuf,
}

impl AchievementAsset {
    pub fn as_ref(&self) -> AchievementAssetRef {
        AchievementAssetRef {
            sha256: Some(self.sha256.clone()),
            mime_type: Some(self.mime_type.clone()),
            source_url: self.source_url.clone(),
            local_path: Some(self.local_path.clone()),
        }
    }
}

/// One normalized Steam achievement definition.  `api_name` is always an
/// explicit source key; this module never derives it from a display title.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AchievementMetadata {
    #[serde(alias = "achievement_key", alias = "apiname")]
    pub api_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rarity_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlocked_asset: Option<AchievementAssetRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked_asset: Option<AchievementAssetRef>,
}

impl AchievementMetadata {
    pub fn achievement_key(&self) -> &str {
        &self.api_name
    }

    pub fn has_assets(&self) -> bool {
        self.unlocked_asset.is_some() || self.locked_asset.is_some()
    }
}

/// A normalized, serializable achievement catalog.  Catalogs are safe to
/// retain and regenerate without a network connection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AchievementCatalog {
    pub app_id: SteamAppId,
    pub language: String,
    pub source: CatalogSource,
    pub fetched_at: Timestamp,
    #[serde(default)]
    pub completeness: CatalogCompleteness,
    pub achievements: Vec<AchievementMetadata>,
}

impl AchievementCatalog {
    pub fn is_installable(&self) -> bool {
        !self.achievements.is_empty()
            && self.completeness != CatalogCompleteness::PreviewOnly
            && self
                .achievements
                .iter()
                .all(|entry| !entry.api_name.trim().is_empty())
    }

    pub fn locked_icon_count(&self) -> usize {
        self.achievements
            .iter()
            .filter(|entry| entry.locked_asset.is_some())
            .count()
    }

    pub fn unlocked_icon_count(&self) -> usize {
        self.achievements
            .iter()
            .filter(|entry| entry.unlocked_asset.is_some())
            .count()
    }

    /// Merge a successful refresh without deleting definitions that were
    /// absent because a provider returned a partial response.
    pub fn merge(&mut self, incoming: &AchievementCatalog) -> Result<usize, CatalogError> {
        if self.app_id != incoming.app_id {
            return Err(CatalogError::InvalidShape(format!(
                "cannot merge app {} into {}",
                incoming.app_id, self.app_id
            )));
        }
        if !self.language.eq_ignore_ascii_case(&incoming.language) {
            return Err(CatalogError::InvalidShape(format!(
                "cannot merge language {} into {}",
                incoming.language, self.language
            )));
        }

        let mut added = 0;
        for candidate in &incoming.achievements {
            let Some(existing) = self
                .achievements
                .iter_mut()
                .find(|entry| entry.api_name.eq_ignore_ascii_case(&candidate.api_name))
            else {
                self.achievements.push(candidate.clone());
                added += 1;
                continue;
            };
            merge_metadata(existing, candidate);
        }
        self.achievements.sort_by(|left, right| {
            left.api_name
                .to_ascii_lowercase()
                .cmp(&right.api_name.to_ascii_lowercase())
        });
        self.source = incoming.source;
        self.fetched_at = incoming.fetched_at;
        self.completeness = merge_completeness(self.completeness, incoming.completeness);
        Ok(added)
    }

    /// Render the metadata portion in the format consumed by Goldberg and GBE
    /// Fork.  Runtime state (`earned`, timestamps, and progress) is never
    /// included, so Krotrek's cached definitions cannot reset a
    /// user's progress.
    pub fn to_goldberg_json(&self) -> Value {
        let mut achievements = Map::new();
        for entry in &self.achievements {
            let mut value = Map::new();
            if let Some(name) = &entry.display_name {
                value.insert("displayName".to_owned(), Value::String(name.clone()));
            }
            if let Some(description) = &entry.description {
                value.insert("description".to_owned(), Value::String(description.clone()));
            }
            value.insert(
                "hidden".to_owned(),
                Value::String(if entry.hidden { "1" } else { "0" }.to_owned()),
            );
            if let Some(asset) = &entry.unlocked_asset {
                if let Some(path) = asset.local_path.as_ref() {
                    value.insert(
                        "icon".to_owned(),
                        Value::String(path.to_string_lossy().into_owned()),
                    );
                } else if let Some(url) = asset.source_url.as_ref() {
                    value.insert("icon".to_owned(), Value::String(url.to_string()));
                }
            }
            if let Some(asset) = &entry.locked_asset {
                if let Some(path) = asset.local_path.as_ref() {
                    value.insert(
                        "icongray".to_owned(),
                        Value::String(path.to_string_lossy().into_owned()),
                    );
                } else if let Some(url) = asset.source_url.as_ref() {
                    value.insert("icongray".to_owned(), Value::String(url.to_string()));
                }
            }
            achievements.insert(entry.api_name.clone(), Value::Object(value));
        }
        let mut root = Map::new();
        root.insert(
            "appid".to_owned(),
            self.app_id
                .parse::<u64>()
                .map(Value::from)
                .unwrap_or_else(|_| Value::String(self.app_id.clone())),
        );
        root.insert("achievements".to_owned(), Value::Object(achievements));
        Value::Object(root)
    }

    pub fn to_goldberg_json_bytes(&self) -> Result<Vec<u8>, CatalogError> {
        serde_json::to_vec_pretty(&self.to_goldberg_json())
            .map_err(|error| CatalogError::Serialization(error.to_string()))
    }
}

fn merge_completeness(
    left: CatalogCompleteness,
    right: CatalogCompleteness,
) -> CatalogCompleteness {
    use CatalogCompleteness::*;
    match (left, right) {
        (Degraded, _) | (_, Degraded) => Degraded,
        (PreviewOnly, other) | (other, PreviewOnly) => other,
        (Partial, _) | (_, Partial) => Partial,
        (Complete, Complete) => Complete,
    }
}

fn merge_metadata(existing: &mut AchievementMetadata, incoming: &AchievementMetadata) {
    if existing.display_name.is_none() {
        existing.display_name = incoming.display_name.clone();
    }
    if existing.description.is_none() {
        existing.description = incoming.description.clone();
    }
    existing.hidden |= incoming.hidden;
    // Global rates change daily, so the newest one wins; a source without
    // rates (a local Steam schema) keeps the stored one.
    if incoming.rarity_percent.is_some() {
        existing.rarity_percent = incoming.rarity_percent;
    }
    existing.unlocked_asset = merge_asset_ref(
        existing.unlocked_asset.take(),
        incoming.unlocked_asset.clone(),
    );
    existing.locked_asset =
        merge_asset_ref(existing.locked_asset.take(), incoming.locked_asset.clone());
}

fn merge_asset_ref(
    existing: Option<AchievementAssetRef>,
    incoming: Option<AchievementAssetRef>,
) -> Option<AchievementAssetRef> {
    let Some(mut existing) = existing else {
        return incoming;
    };
    let Some(incoming) = incoming else {
        return Some(existing);
    };
    if incoming.local_path.is_some() && incoming.sha256.is_some() {
        existing.sha256 = incoming.sha256;
        existing.mime_type = incoming.mime_type;
        existing.local_path = incoming.local_path;
        if incoming.source_url.is_some() {
            existing.source_url = incoming.source_url;
        }
        return Some(existing);
    }
    if existing.sha256.is_none() {
        existing.sha256 = incoming.sha256;
    }
    if existing.mime_type.is_none() {
        existing.mime_type = incoming.mime_type;
    }
    if existing.source_url.is_none() {
        existing.source_url = incoming.source_url;
    }
    if existing.local_path.is_none() {
        existing.local_path = incoming.local_path;
    }
    Some(existing)
}

/// Preview data from a SteamCommunity page.  A preview can be shown to a user
/// even when the page has no API-name mapping, but it cannot be installed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AchievementPreview {
    pub app_id: SteamAppId,
    pub language: String,
    pub source: CatalogSource,
    pub fetched_at: Timestamp,
    pub achievements: Vec<AchievementPreviewEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AchievementPreviewEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<AchievementAssetRef>,
}

impl AchievementPreview {
    pub fn is_installable(&self) -> bool {
        !self.achievements.is_empty()
            && self.achievements.iter().all(|entry| {
                entry
                    .api_name
                    .as_ref()
                    .is_some_and(|key| !key.trim().is_empty())
            })
    }

    pub fn into_catalog(self) -> Result<AchievementCatalog, CatalogError> {
        if !self.is_installable() {
            return Err(CatalogError::NoApiNames);
        }
        let achievements = self
            .achievements
            .into_iter()
            .map(|entry| AchievementMetadata {
                api_name: entry.api_name.expect("checked above"),
                display_name: entry.display_name,
                description: entry.description,
                hidden: false,
                rarity_percent: None,
                unlocked_asset: entry.icon.clone(),
                locked_asset: entry.icon,
            })
            .collect();
        Ok(AchievementCatalog {
            app_id: self.app_id,
            language: self.language,
            source: self.source,
            fetched_at: self.fetched_at,
            completeness: CatalogCompleteness::Partial,
            achievements,
        })
    }
}

/// Result of downloading an image before it is placed in the durable asset
/// store.  Keeping bytes here lets callers decide when to commit them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchedAchievementAsset {
    pub sha256: String,
    pub mime_type: String,
    pub size: u64,
    pub source_url: Url,
    pub bytes: Vec<u8>,
}

impl FetchedAchievementAsset {
    pub fn as_ref(&self, local_path: Option<PathBuf>) -> AchievementAssetRef {
        AchievementAssetRef {
            sha256: Some(self.sha256.clone()),
            mime_type: Some(self.mime_type.clone()),
            source_url: Some(self.source_url.clone()),
            local_path,
        }
    }
}

/// A bounded HTTP client for Steam's public metadata and image sources.
#[derive(Clone)]
pub struct CatalogFetcher {
    client: reqwest::Client,
    last_request_by_host: Arc<Mutex<HashMap<String, Instant>>>,
    /// Hosts that answered "too many requests": no request goes to them
    /// until the pause ends, from any caller.
    rate_limits: Arc<Mutex<HashMap<String, RateLimit>>>,
}

#[derive(Debug, Clone, Copy)]
struct RateLimit {
    until: Instant,
    strikes: u32,
}

impl std::fmt::Debug for CatalogFetcher {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CatalogFetcher")
            .field("client", &"<configured>")
            .finish()
    }
}

impl CatalogFetcher {
    pub fn new() -> Result<Self, CatalogError> {
        let client = reqwest::Client::builder()
            .connect_timeout(StdDuration::from_secs(10))
            .timeout(StdDuration::from_secs(30))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() >= MAX_REDIRECTS {
                    return attempt.stop();
                }
                if is_allowed_https_url(attempt.url()) {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }))
            .user_agent(concat!("krotrek/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|error| CatalogError::Transport {
                url: "client".to_owned(),
                message: error.to_string(),
            })?;
        Ok(Self {
            client,
            last_request_by_host: Arc::new(Mutex::new(HashMap::new())),
            rate_limits: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    /// Fetch only the keyless official Steam catalog, with no fallback.
    /// Used to complete a catalog already read from a local Steam schema.
    pub async fn fetch_official(
        &self,
        app_id: impl AsRef<str>,
        language: impl AsRef<str>,
    ) -> Result<AchievementCatalog, CatalogError> {
        let app_id = validate_app_id(app_id.as_ref())?;
        let language = validate_language(language.as_ref())?;
        let body = self.fetch_text(official_url(&app_id, &language)?).await?;
        parse_official_response_at(&body, &app_id, &language, Timestamp::now())
    }

    /// Fetch metadata using official Steam first and SteamHunters second.
    /// The request query contains only app id, language, and response format;
    /// no key or account credential can be supplied through this API.
    pub async fn fetch(
        &self,
        app_id: impl AsRef<str>,
        language: impl AsRef<str>,
    ) -> Result<AchievementCatalog, CatalogError> {
        let app_id = validate_app_id(app_id.as_ref())?;
        let language = validate_language(language.as_ref())?;
        let mut failures = Vec::new();

        let official_url = official_url(&app_id, &language)?;
        match self
            .fetch_text(official_url.clone())
            .await
            .and_then(|body| {
                parse_official_response_at(&body, &app_id, &language, Timestamp::now())
            }) {
            Ok(catalog) => return Ok(catalog),
            // Steam's own answer that the game has none is final: the
            // fallbacks would only fail or agree.
            Err(CatalogError::NoAchievements) => return Err(CatalogError::NoAchievements),
            Err(error) => failures.push(format!("official Steam: {error}")),
        }

        for endpoint in STEAM_HUNTERS_ENDPOINTS {
            let endpoint = endpoint.replace("{app_id}", &app_id);
            let url = Url::parse(&endpoint)?;
            match self.fetch_text(url).await.and_then(|body| {
                parse_steam_hunters_json_at(&body, &app_id, &language, Timestamp::now())
            }) {
                Ok(mut catalog) => {
                    if let Ok(preview) = self.fetch_community_preview(&app_id, &language).await {
                        let _ = enrich_catalog_from_community(&mut catalog, &preview);
                    }
                    return Ok(catalog);
                }
                Err(error) => failures.push(format!("SteamHunters: {error}")),
            }
        }

        // SteamCommunity pages often contain a JavaScript achievement map;
        // use that when it carries API names, otherwise callers can request a
        // preview separately.
        let community_url = community_url(&app_id, &language)?;
        match self.fetch_text(community_url).await.and_then(|body| {
            parse_steam_community_html_at(&body, &app_id, &language, Timestamp::now())
        }) {
            Ok(catalog) => return Ok(catalog),
            Err(error) => failures.push(format!("SteamCommunity: {error}")),
        }

        Err(CatalogError::SourcesUnavailable(failures.join("; ")))
    }

    /// Fetch public Store metadata and a validated header image.  Failure to
    /// download artwork does not discard the title.
    pub async fn fetch_game_metadata(
        &self,
        app_id: impl AsRef<str>,
        language: impl AsRef<str>,
    ) -> Result<GameMetadata, CatalogError> {
        let app_id = validate_app_id(app_id.as_ref())?;
        let language = validate_language(language.as_ref())?;
        let mut url = Url::parse("https://store.steampowered.com/api/appdetails")?;
        url.query_pairs_mut()
            .append_pair("appids", &app_id)
            .append_pair("l", &language);
        let root: Value = serde_json::from_str(&self.fetch_text(url).await?)?;
        let entry = store_app_entry(&root, &app_id)?;
        if entry.get("success").and_then(Value::as_bool) != Some(true) {
            return Err(CatalogError::InvalidShape(
                "Store metadata is unavailable".to_owned(),
            ));
        }
        let data = entry
            .get("data")
            .and_then(Value::as_object)
            .ok_or_else(|| {
                CatalogError::InvalidShape("Store response has no data object".to_owned())
            })?;
        let title = data
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                CatalogError::InvalidShape("Store response has no game title".to_owned())
            })?
            .to_owned();
        let cover_url = data
            .get("header_image")
            .and_then(Value::as_str)
            .and_then(|value| Url::parse(value).ok())
            .filter(is_allowed_https_url);
        let cover = if let Some(url) = &cover_url {
            match self.fetch_bytes(url.clone(), MAX_GAME_ARTWORK_BYTES).await {
                Ok((headers, bytes)) => validated_image(&headers, &bytes).ok().map(|mime_type| {
                    FetchedAchievementAsset {
                        sha256: hex_digest(&bytes),
                        mime_type,
                        size: bytes.len() as u64,
                        source_url: url.clone(),
                        bytes,
                    }
                }),
                Err(_) => None,
            }
        } else {
            None
        };
        let poster = self.fetch_library_capsule(&app_id).await;
        Ok(GameMetadata {
            app_id,
            title,
            cover_url,
            cover,
            poster,
        })
    }

    async fn fetch_library_capsule(&self, app_id: &str) -> Option<FetchedAchievementAsset> {
        for url in steam_library_capsule_urls(app_id) {
            let Ok((headers, bytes)) = self.fetch_bytes(url.clone(), MAX_GAME_ARTWORK_BYTES).await
            else {
                continue;
            };
            let Ok(mime_type) = validated_image(&headers, &bytes) else {
                continue;
            };
            if !image_dimensions(&mime_type, &bytes).is_some_and(|(width, height)| height > width) {
                continue;
            }
            return Some(FetchedAchievementAsset {
                sha256: hex_digest(&bytes),
                mime_type,
                size: bytes.len() as u64,
                source_url: url,
                bytes,
            });
        }
        None
    }

    /// Fetch the preferred static community image for a Steam AppID.
    pub async fn fetch_steamgriddb_artwork(
        &self,
        app_id: impl AsRef<str>,
        key: &str,
        kind: SteamGridDbArtwork,
    ) -> Result<Option<FetchedAchievementAsset>, CatalogError> {
        let images = self.list_steamgriddb_artwork(app_id, key, kind).await?;
        match select_steamgriddb_image(&images, kind) {
            Some(image) => self
                .fetch_steamgriddb_image(image.url.clone(), kind)
                .await
                .map(Some),
            None => Ok(None),
        }
    }

    /// List the static community images for a Steam AppID, best-ranked first.
    /// The key is sent only to the fixed SteamGridDB API origin.
    pub async fn list_steamgriddb_artwork(
        &self,
        app_id: impl AsRef<str>,
        key: &str,
        kind: SteamGridDbArtwork,
    ) -> Result<Vec<SteamGridDbImage>, CatalogError> {
        let app_id = validate_app_id(app_id.as_ref())?;
        let mut url = Url::parse(&format!(
            "https://www.steamgriddb.com/api/v2/{}/steam/{app_id}",
            kind.endpoint()
        ))?;
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("types", "static");
            query.append_pair("nsfw", "false");
            query.append_pair("humor", "false");
            query.append_pair("epilepsy", "false");
            if kind == SteamGridDbArtwork::Poster {
                query.append_pair("dimensions", "600x900");
            }
        }
        let api_client = reqwest::Client::builder()
            .connect_timeout(StdDuration::from_secs(10))
            .timeout(StdDuration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("krotrek/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|error| CatalogError::Transport {
                url: "SteamGridDB API".to_owned(),
                message: error.to_string(),
            })?;
        self.wait_for_host(&url).await;
        let response = api_client
            .get(url.clone())
            .bearer_auth(key)
            .send()
            .await
            .map_err(|error| CatalogError::Transport {
                url: url.to_string(),
                message: error.to_string(),
            })?;
        if response.status().as_u16() == 404 {
            return Ok(Vec::new());
        }
        if !response.status().is_success() {
            return Err(CatalogError::HttpStatus {
                url: url.to_string(),
                status: response.status().as_u16(),
            });
        }
        if response
            .content_length()
            .is_some_and(|size| size > 512 * 1024)
        {
            return Err(CatalogError::ResponseTooLarge {
                url: url.to_string(),
                limit: 512 * 1024,
            });
        }
        let mut body = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|error| CatalogError::Transport {
                url: url.to_string(),
                message: error.to_string(),
            })?;
            if body.len().saturating_add(chunk.len()) > 512 * 1024 {
                return Err(CatalogError::ResponseTooLarge {
                    url: url.to_string(),
                    limit: 512 * 1024,
                });
            }
            body.extend_from_slice(&chunk);
        }
        let root: Value = serde_json::from_slice(&body)?;
        Ok(parse_steamgriddb_images(&root, kind))
    }

    /// Download one image listed by [`Self::list_steamgriddb_artwork`].
    pub async fn fetch_steamgriddb_image(
        &self,
        image_url: Url,
        kind: SteamGridDbArtwork,
    ) -> Result<FetchedAchievementAsset, CatalogError> {
        if !is_allowed_steamgriddb_image_url(&image_url) {
            return Err(CatalogError::InvalidShape(
                "artwork must be a SteamGridDB image".to_owned(),
            ));
        }
        let (headers, bytes) = self
            .fetch_bytes(image_url.clone(), kind.max_bytes())
            .await?;
        let mime_type = validated_image(&headers, &bytes)?;
        if !image_dimensions(&mime_type, &bytes)
            .is_some_and(|(width, height)| kind.has_shape(width, height))
        {
            return Err(CatalogError::InvalidShape(format!(
                "SteamGridDB image has the wrong shape for a {}",
                kind.name()
            )));
        }
        Ok(FetchedAchievementAsset {
            sha256: hex_digest(&bytes),
            mime_type,
            size: bytes.len() as u64,
            source_url: image_url,
            bytes,
        })
    }

    /// Fetch metadata, falling back to a previously exported compatible local
    /// `achievements.json` when all network providers fail.
    pub async fn fetch_with_local_fallback(
        &self,
        app_id: impl AsRef<str>,
        language: impl AsRef<str>,
        local_path: impl AsRef<Path>,
    ) -> Result<AchievementCatalog, CatalogError> {
        let app_id = validate_app_id(app_id.as_ref())?;
        let language = validate_language(language.as_ref())?;
        match self.fetch(&app_id, &language).await {
            Ok(catalog) => Ok(catalog),
            Err(network_error) => {
                match import_local_achievements(&local_path, &app_id, &language) {
                    Ok(catalog) => Ok(catalog),
                    Err(local_error) => Err(CatalogError::SourcesUnavailable(format!(
                        "{network_error}; local fallback: {local_error}"
                    ))),
                }
            }
        }
    }

    pub async fn fetch_community_preview(
        &self,
        app_id: impl AsRef<str>,
        language: impl AsRef<str>,
    ) -> Result<AchievementPreview, CatalogError> {
        let app_id = validate_app_id(app_id.as_ref())?;
        let language = validate_language(language.as_ref())?;
        let url = community_url(&app_id, &language)?;
        let body = self.fetch_text(url).await?;
        parse_community_preview(&body, &app_id, &language)
    }

    /// Download and validate one image from the current Steam CDN variants.
    /// Steam normally returns a content hash, but older schemas may return a
    /// safe filename such as `winner.jpg`.
    /// Returned bytes are not persisted until `persist_asset` is called.
    pub async fn fetch_asset(
        &self,
        app_id: impl AsRef<str>,
        icon_identifier: impl AsRef<str>,
    ) -> Result<FetchedAchievementAsset, CatalogError> {
        let app_id = validate_app_id(app_id.as_ref())?;
        let identifier = icon_identifier.as_ref().trim();
        if !is_icon_identifier(identifier) {
            return Err(CatalogError::InvalidShape(
                "Steam icon identifier contains unsafe characters".to_owned(),
            ));
        }
        let mut failures = Vec::new();
        let mut rate_limited = None;
        let mut other_failure = false;
        for url in steam_icon_urls(&app_id, identifier) {
            match self
                .fetch_bytes(url.clone(), MAX_ACHIEVEMENT_ASSET_BYTES)
                .await
            {
                Ok((headers, bytes)) => match validated_image(&headers, &bytes) {
                    Ok(mime_type) => {
                        let sha256 = hex_digest(&bytes);
                        return Ok(FetchedAchievementAsset {
                            sha256,
                            mime_type,
                            size: bytes.len() as u64,
                            source_url: url,
                            bytes,
                        });
                    }
                    Err(error) => {
                        other_failure = true;
                        failures.push(format!("{}: {error}", url));
                    }
                },
                Err(error @ CatalogError::RateLimited { .. }) => {
                    failures.push(error.to_string());
                    rate_limited.get_or_insert(error);
                }
                Err(error) => {
                    other_failure = true;
                    failures.push(error.to_string());
                }
            }
        }
        // Every mirror refusing for load is a reason to wait, not a
        // missing image.
        match rate_limited {
            Some(error) if !other_failure => Err(error),
            _ => Err(CatalogError::SourcesUnavailable(failures.join("; "))),
        }
    }

    async fn fetch_text(&self, url: Url) -> Result<String, CatalogError> {
        let (headers, bytes) = self
            .fetch_bytes(url.clone(), MAX_CATALOG_RESPONSE_BYTES)
            .await?;
        let _ = headers;
        String::from_utf8(bytes).map_err(|_| CatalogError::InvalidUtf8 {
            url: url.to_string(),
        })
    }

    async fn fetch_bytes(
        &self,
        url: Url,
        limit: usize,
    ) -> Result<(reqwest::header::HeaderMap, Vec<u8>), CatalogError> {
        if !is_allowed_https_url(&url) {
            return Err(CatalogError::DisallowedUrl(url.to_string()));
        }
        self.check_rate_limit(&url)?;
        self.wait_for_host(&url).await;
        let response =
            self.client
                .get(url.clone())
                .send()
                .await
                .map_err(|error| CatalogError::Transport {
                    url: url.to_string(),
                    message: error.to_string(),
                })?;
        let status = response.status();
        let headers = response.headers().clone();
        if matches!(
            status,
            reqwest::StatusCode::TOO_MANY_REQUESTS | reqwest::StatusCode::SERVICE_UNAVAILABLE
        ) {
            let retry_after = headers
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok());
            return Err(self.record_rate_limit(&url, retry_after));
        }
        self.clear_rate_limit(&url);
        if !status.is_success() {
            return Err(CatalogError::HttpStatus {
                url: url.to_string(),
                status: status.as_u16(),
            });
        }
        if headers
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<usize>().ok())
            .is_some_and(|length| length > limit)
        {
            return Err(CatalogError::ResponseTooLarge {
                url: url.to_string(),
                limit,
            });
        }

        let mut body = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|error| CatalogError::Transport {
                url: url.to_string(),
                message: error.to_string(),
            })?;
            if body.len().saturating_add(chunk.len()) > limit {
                return Err(CatalogError::ResponseTooLarge {
                    url: url.to_string(),
                    limit,
                });
            }
            body.extend_from_slice(&chunk);
        }
        Ok((headers, body))
    }

    fn check_rate_limit(&self, url: &Url) -> Result<(), CatalogError> {
        let Some(host) = url.host_str().map(str::to_ascii_lowercase) else {
            return Ok(());
        };
        let Ok(limits) = self.rate_limits.lock() else {
            return Ok(());
        };
        match limits.get(&host) {
            Some(limit) if limit.until > Instant::now() => Err(CatalogError::RateLimited {
                retry_after: limit.until.saturating_duration_since(Instant::now()),
                host,
            }),
            _ => Ok(()),
        }
    }

    fn record_rate_limit(&self, url: &Url, retry_after: Option<&str>) -> CatalogError {
        let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
        let mut pause = FIRST_RATE_LIMIT_PAUSE;
        if let Ok(mut limits) = self.rate_limits.lock() {
            let strikes = limits.get(&host).map_or(0, |limit| limit.strikes);
            pause = rate_limit_pause(retry_after, strikes);
            limits.insert(
                host.clone(),
                RateLimit {
                    until: Instant::now() + pause,
                    strikes: strikes.saturating_add(1),
                },
            );
        }
        CatalogError::RateLimited {
            host,
            retry_after: pause,
        }
    }

    fn clear_rate_limit(&self, url: &Url) {
        if let (Some(host), Ok(mut limits)) = (url.host_str(), self.rate_limits.lock()) {
            limits.remove(&host.to_ascii_lowercase());
        }
    }

    async fn wait_for_host(&self, url: &Url) {
        let Some(host) = url.host_str().map(str::to_ascii_lowercase) else {
            return;
        };
        let wait = {
            let mut guard = self.last_request_by_host.lock().ok();
            let Some(ref mut requests) = guard else {
                return;
            };
            let now = Instant::now();
            let wait = requests
                .get(&host)
                .and_then(|last| {
                    host_interval(&host).checked_sub(now.saturating_duration_since(*last))
                })
                .unwrap_or_default();
            requests.insert(host, now + wait);
            wait
        };
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }
}

/// Least time between two requests to one host.  The Store and Community
/// web pages are limited per address far more strictly than the image CDNs
/// and the Web API.
fn host_interval(host: &str) -> StdDuration {
    match host {
        "store.steampowered.com" => StdDuration::from_millis(1500),
        "steamcommunity.com" => StdDuration::from_secs(3),
        "steamhunters.com" => StdDuration::from_secs(1),
        _ => HOST_BACKOFF,
    }
}

/// How long to leave a host alone after it refused for load: its
/// Retry-After (seconds or an HTTP date) when given, otherwise a doubling
/// pause.
fn rate_limit_pause(retry_after: Option<&str>, strikes: u32) -> StdDuration {
    let asked = retry_after.map(str::trim).and_then(|value| {
        value
            .parse::<u64>()
            .ok()
            .map(StdDuration::from_secs)
            .or_else(|| {
                httpdate::parse_http_date(value)
                    .ok()
                    .map(|at| at.duration_since(SystemTime::now()).unwrap_or_default())
            })
    });
    asked
        .map(|pause| pause.max(StdDuration::from_secs(1)))
        .unwrap_or_else(|| FIRST_RATE_LIMIT_PAUSE.saturating_mul(1 << strikes.min(6)))
        .min(MAX_RATE_LIMIT_PAUSE)
}

fn validate_app_id(value: &str) -> Result<SteamAppId, CatalogError> {
    canonical_steam_app_id(value.trim())
        .map_err(|error| CatalogError::InvalidAppId(error.to_string()))
}

fn validate_language(value: &str) -> Result<String, CatalogError> {
    let value = value.trim();
    if value.is_empty()
        || value.len() > 32
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(CatalogError::InvalidLanguage(value.to_owned()));
    }
    Ok(value.to_owned())
}

fn official_url(app_id: &str, language: &str) -> Result<Url, CatalogError> {
    let mut url = Url::parse(OFFICIAL_ENDPOINT)?;
    url.query_pairs_mut()
        .append_pair("appid", app_id)
        .append_pair("language", language)
        .append_pair("format", "json");
    Ok(url)
}

fn community_url(app_id: &str, language: &str) -> Result<Url, CatalogError> {
    let endpoint = COMMUNITY_ENDPOINT.replace("{app_id}", app_id);
    let mut url = Url::parse(&endpoint)?;
    url.query_pairs_mut().append_pair("l", language);
    Ok(url)
}

/// Return stable image URLs for a Steam icon hash.  Steam serves every
/// game's achievement icons from `community_assets`, while the older
/// `steamcommunity/public` path lacks those of newer games (Path of Exile 2,
/// for one); it stays last for when the current CDN is unavailable.
pub fn steam_icon_urls(app_id: &str, icon_identifier: &str) -> Vec<Url> {
    if canonical_steam_app_id(app_id).is_err() || !is_icon_identifier(icon_identifier) {
        return Vec::new();
    }
    let filename = if icon_identifier.contains('.') {
        icon_identifier.to_owned()
    } else {
        format!("{icon_identifier}.jpg")
    };
    [
        "https://shared.steamstatic.com/community_assets/images/apps/",
        "https://shared.akamai.steamstatic.com/community_assets/images/apps/",
        "https://cdn.cloudflare.steamstatic.com/steamcommunity/public/images/apps/",
    ]
    .iter()
    .filter_map(|prefix| Url::parse(&format!("{prefix}{app_id}/{filename}")).ok())
    .collect()
}

fn steam_library_capsule_urls(app_id: &str) -> Vec<Url> {
    if canonical_steam_app_id(app_id).is_err() {
        return Vec::new();
    }
    [
        "https://cdn.cloudflare.steamstatic.com/steam/apps/",
        "https://shared.akamai.steamstatic.com/steam/apps/",
        "https://steamcdn-a.akamaihd.net/steam/apps/",
    ]
    .iter()
    .filter_map(|prefix| Url::parse(&format!("{prefix}{app_id}/library_600x900.jpg")).ok())
    .collect()
}

fn is_icon_hash(value: &str) -> bool {
    (8..=128).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn is_icon_identifier(value: &str) -> bool {
    if is_icon_hash(value) {
        return true;
    }
    let Some((stem, extension)) = value.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty()
        && stem.len() <= 128
        && stem
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        && matches!(
            extension.to_ascii_lowercase().as_str(),
            "jpg" | "jpeg" | "png"
        )
}

fn is_allowed_https_url(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.host_str().is_some_and(|host| {
            ALLOWED_HOSTS
                .iter()
                .any(|allowed| host.eq_ignore_ascii_case(allowed))
                || is_allowed_steamgriddb_image_url(url)
        })
}

/// The kinds of SteamGridDB artwork Krotrek keeps for a game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SteamGridDbArtwork {
    Poster,
    Icon,
    /// The wide banner behind the game page's header.
    Hero,
}

impl SteamGridDbArtwork {
    pub const ALL: [Self; 3] = [Self::Poster, Self::Icon, Self::Hero];

    /// Name used over D-Bus and for saved choices.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Poster => "poster",
            Self::Icon => "icon",
            Self::Hero => "hero",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// File name, without extension, in the game's artwork folder.
    pub const fn file_stem(self) -> &'static str {
        match self {
            Self::Poster => "sgdb_600x900",
            Self::Icon => "sgdb_icon",
            Self::Hero => "sgdb_hero",
        }
    }

    const fn endpoint(self) -> &'static str {
        match self {
            Self::Poster => "grids",
            Self::Icon => "icons",
            Self::Hero => "heroes",
        }
    }

    const fn max_bytes(self) -> usize {
        match self {
            Self::Poster | Self::Icon => MAX_GAME_ARTWORK_BYTES,
            Self::Hero => MAX_HERO_BYTES,
        }
    }

    const fn has_shape(self, width: u32, height: u32) -> bool {
        match self {
            Self::Poster => height > width,
            Self::Icon => width == height,
            Self::Hero => width > height,
        }
    }
}

/// One community image offered by SteamGridDB.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamGridDbImage {
    pub url: Url,
    pub thumb: Url,
    pub width: u64,
    pub height: u64,
}

/// The usable images in a SteamGridDB response, in its ranking order.
fn parse_steamgriddb_images(root: &Value, kind: SteamGridDbArtwork) -> Vec<SteamGridDbImage> {
    let image_url = |value: &Value| {
        Url::parse(value.as_str()?)
            .ok()
            .filter(is_allowed_steamgriddb_image_url)
    };
    root.get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let url = image_url(item.get("url")?)?;
            let side = |name| item.get(name).and_then(Value::as_u64).unwrap_or(0);
            Some(SteamGridDbImage {
                thumb: item
                    .get("thumb")
                    .and_then(image_url)
                    .unwrap_or_else(|| url.clone()),
                url,
                width: side("width"),
                height: side("height"),
            })
        })
        .filter(|image| {
            // ICO files are not a supported artwork format.
            !image.url.path().to_ascii_lowercase().ends_with(".ico")
                && (kind != SteamGridDbArtwork::Icon || image.width == image.height)
        })
        .collect()
}

/// Pick the best-ranked image. Icons come in every size from 8px up, so prefer
/// the best-ranked one that stays sharp in the Library, else the largest.
fn select_steamgriddb_image(
    images: &[SteamGridDbImage],
    kind: SteamGridDbArtwork,
) -> Option<&SteamGridDbImage> {
    if kind != SteamGridDbArtwork::Icon {
        return images.first();
    }
    images
        .iter()
        .find(|image| image.width >= MIN_STEAMGRIDDB_ICON_SIDE)
        // `max_by_key` keeps the last of equals; reverse to keep the best-ranked.
        .or_else(|| images.iter().rev().max_by_key(|image| image.width))
}

fn is_allowed_steamgriddb_image_url(url: &Url) -> bool {
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let path = match url.host_str() {
        Some("cdn2.steamgriddb.com" | "cdn.steamgriddb.com") => Some(url.path()),
        Some("s3.amazonaws.com") => url.path().strip_prefix("/steamgriddb"),
        _ => None,
    };
    path.is_some_and(|path| {
        [
            "/grid/",
            "/hero/",
            "/icon/",
            "/thumb/",
            "/hero_thumb/",
            "/icon_thumb/",
        ]
        .iter()
        .any(|prefix| path.starts_with(prefix))
    })
}

/// Exposed for tests and callers that construct source URLs themselves.
pub fn url_is_allowed(url: &Url) -> bool {
    is_allowed_https_url(url)
}

/// Parse the keyless official response using the current time as fetch time.
pub fn parse_official_response(
    input: &str,
    app_id: impl AsRef<str>,
    language: impl AsRef<str>,
) -> Result<AchievementCatalog, CatalogError> {
    let app_id = validate_app_id(app_id.as_ref())?;
    let language = validate_language(language.as_ref())?;
    parse_official_response_at(input, &app_id, &language, Timestamp::now())
}

fn parse_official_response_at(
    input: &str,
    app_id: &str,
    language: &str,
    fetched_at: Timestamp,
) -> Result<AchievementCatalog, CatalogError> {
    let root: Value = serde_json::from_str(input)?;
    let Some(entries) = find_array_at_paths(
        &root,
        &[
            &["playerstats", "achievements"],
            &["response", "achievements"],
            &["game", "availableGameStats", "achievements"],
            &["achievements"],
        ],
    ) else {
        // Steam answers `{"response":{}}` for a game without achievements.
        if root
            .get("response")
            .and_then(Value::as_object)
            .is_some_and(|response| !response.contains_key("achievements"))
        {
            return Err(CatalogError::NoAchievements);
        }
        return Err(CatalogError::InvalidShape(
            "official response has no achievements array".to_owned(),
        ));
    };
    parse_array_catalog(
        entries,
        app_id,
        language,
        CatalogSource::OfficialSteam,
        fetched_at,
        false,
    )
}

/// Parse the public SteamHunters per-app JSON response.  Both array and
/// object-map response shapes are accepted; object keys count as explicit API
/// names, while display titles never become keys.
pub fn parse_steam_hunters_json(
    input: &str,
    app_id: impl AsRef<str>,
    language: impl AsRef<str>,
) -> Result<AchievementCatalog, CatalogError> {
    let app_id = validate_app_id(app_id.as_ref())?;
    let language = validate_language(language.as_ref())?;
    parse_steam_hunters_json_at(input, &app_id, &language, Timestamp::now())
}

fn store_app_entry<'a>(
    root: &'a Value,
    app_id: &str,
) -> Result<&'a Map<String, Value>, CatalogError> {
    let entries = root
        .as_object()
        .ok_or_else(|| CatalogError::InvalidShape("Store response has no app entry".to_owned()))?;
    let inner_id = |entry: &Map<String, Value>| {
        entry
            .get("data")
            .and_then(Value::as_object)
            .and_then(|data| data.get("steam_appid"))
            .and_then(|id| {
                id.as_u64()
                    .map(|id| id.to_string())
                    .or_else(|| id.as_str().map(str::to_owned))
            })
    };
    if let Some(entry) = entries.get(app_id).and_then(Value::as_object) {
        if inner_id(entry).is_some_and(|id| id != app_id) {
            return Err(CatalogError::InvalidShape(
                "Store app entry identifies a different game".to_owned(),
            ));
        }
        return Ok(entry);
    }
    let mut matching = entries
        .values()
        .filter_map(Value::as_object)
        .filter(|entry| inner_id(entry).as_deref() == Some(app_id));
    match (matching.next(), matching.next()) {
        (Some(entry), None) => Ok(entry),
        _ => Err(CatalogError::InvalidShape(
            "Store response has no unique app entry".to_owned(),
        )),
    }
}

fn parse_steam_hunters_json_at(
    input: &str,
    app_id: &str,
    language: &str,
    fetched_at: Timestamp,
) -> Result<AchievementCatalog, CatalogError> {
    let root: Value = serde_json::from_str(input)?;
    if let Some(entries) = root.as_array().map(Vec::as_slice).or_else(|| {
        find_array_at_paths(
            &root,
            &[&["achievements"], &["data", "achievements"], &["results"]],
        )
    }) {
        return parse_array_catalog(
            entries,
            app_id,
            language,
            CatalogSource::SteamHunters,
            fetched_at,
            false,
        );
    }
    let map = find_object_at_paths(&root, &[&["achievements"], &["data", "achievements"]])
        .or_else(|| root.as_object());
    let Some(map) = map else {
        return Err(CatalogError::InvalidShape(
            "SteamHunters response has no achievements".to_owned(),
        ));
    };
    parse_map_catalog(
        map,
        app_id,
        language,
        CatalogSource::SteamHunters,
        fetched_at,
        true,
    )
}

/// Parse a SteamCommunity achievement page into a preview.  Most HTML pages
/// expose titles and artwork but no API names, so this function intentionally
/// retains `Option<String>` rather than guessing from a title.
pub fn parse_community_preview(
    input: &str,
    app_id: impl AsRef<str>,
    language: impl AsRef<str>,
) -> Result<AchievementPreview, CatalogError> {
    let app_id = validate_app_id(app_id.as_ref())?;
    let language = validate_language(language.as_ref())?;
    parse_community_preview_at(input, &app_id, &language, Timestamp::now())
}

fn parse_community_preview_at(
    input: &str,
    app_id: &str,
    language: &str,
    fetched_at: Timestamp,
) -> Result<AchievementPreview, CatalogError> {
    if let Some(root) = embedded_community_json(input)
        && let Some(map) = root.as_object()
    {
        let entries = map
            .iter()
            .filter_map(|(key, value)| {
                let object = value.as_object()?;
                Some(AchievementPreviewEntry {
                    api_name: nonempty(key),
                    display_name: first_string(object, &["displayName", "display_name", "name"]),
                    description: first_string(object, &["description", "desc"]),
                    icon: icon_ref_from_object(
                        object,
                        app_id,
                        &["icon", "icon_url", "iconUnlocked"],
                    ),
                })
            })
            .collect::<Vec<_>>();
        if !entries.is_empty() {
            return Ok(AchievementPreview {
                app_id: app_id.to_owned(),
                language: language.to_owned(),
                source: CatalogSource::SteamCommunity,
                fetched_at,
                achievements: entries,
            });
        }
    }

    let mut achievements = Vec::new();
    let mut positions = input.match_indices("achieveRow").peekable();
    while let Some((position, _)) = positions.next() {
        let start = input[..position].rfind('<').unwrap_or(position);
        let end = positions
            .peek()
            .map(|(next, _)| *next)
            .unwrap_or(input.len());
        let block = &input[start..end];
        let api_name = first_attribute(
            block,
            &["data-api-name", "data-apiname", "data-achievement-name"],
        )
        .and_then(|value| nonempty(&value));
        let display_name = extract_class_text(block, &["achieveName", "achievement_name"]);
        let description = extract_class_text(block, &["achieveDesc", "achievement_desc"]);
        let icon = extract_image_url(block).and_then(|value| asset_ref_url(&value));
        if api_name.is_some() || display_name.is_some() || description.is_some() || icon.is_some() {
            achievements.push(AchievementPreviewEntry {
                api_name,
                display_name,
                description,
                icon,
            });
        }
    }
    if achievements.is_empty() {
        return Err(CatalogError::NoAchievements);
    }
    Ok(AchievementPreview {
        app_id: app_id.to_owned(),
        language: language.to_owned(),
        source: CatalogSource::SteamCommunity,
        fetched_at,
        achievements,
    })
}

/// Parse a SteamCommunity page as an installable catalog only when the page
/// carries an explicit API-name mapping (usually its `g_rgAchievements` JSON).
pub fn parse_steam_community_html(
    input: &str,
    app_id: impl AsRef<str>,
    language: impl AsRef<str>,
) -> Result<AchievementCatalog, CatalogError> {
    let app_id = validate_app_id(app_id.as_ref())?;
    let language = validate_language(language.as_ref())?;
    parse_steam_community_html_at(input, &app_id, &language, Timestamp::now())
}

fn parse_steam_community_html_at(
    input: &str,
    app_id: &str,
    language: &str,
    fetched_at: Timestamp,
) -> Result<AchievementCatalog, CatalogError> {
    parse_community_preview_at(input, app_id, language, fetched_at)?.into_catalog()
}

/// Merge API-name keyed Community metadata into an existing catalog.  Entries
/// without a key remain preview-only and are ignored.
pub fn enrich_catalog_from_community(
    catalog: &mut AchievementCatalog,
    preview: &AchievementPreview,
) -> Result<usize, CatalogError> {
    if catalog.app_id != preview.app_id || !catalog.language.eq_ignore_ascii_case(&preview.language)
    {
        return Err(CatalogError::InvalidShape(
            "community preview app/language does not match catalog".to_owned(),
        ));
    }
    let mut changed = 0;
    for candidate in &preview.achievements {
        let by_api_name = candidate.api_name.as_deref().and_then(|api_name| {
            catalog
                .achievements
                .iter()
                .position(|entry| entry.api_name.eq_ignore_ascii_case(api_name))
        });
        // SteamCommunity normally omits API names. Its localized title can
        // still enrich artwork without becoming an identity key, but only
        // when that title maps uniquely on both sides.
        let by_unique_title = candidate.display_name.as_deref().and_then(|title| {
            let catalog_matches = catalog
                .achievements
                .iter()
                .enumerate()
                .filter(|(_, entry)| {
                    entry
                        .display_name
                        .as_deref()
                        .is_some_and(|name| name.eq_ignore_ascii_case(title))
                })
                .map(|(index, _)| index)
                .collect::<Vec<_>>();
            let preview_matches = preview
                .achievements
                .iter()
                .filter(|entry| {
                    entry
                        .display_name
                        .as_deref()
                        .is_some_and(|name| name.eq_ignore_ascii_case(title))
                })
                .count();
            (catalog_matches.len() == 1 && preview_matches == 1).then_some(catalog_matches[0])
        });
        let Some(index) = by_api_name.or(by_unique_title) else {
            continue;
        };
        let existing = &mut catalog.achievements[index];
        let before = existing.clone();
        if existing.display_name.is_none() {
            existing.display_name = candidate.display_name.clone();
        }
        if existing.description.is_none() {
            existing.description = candidate.description.clone();
        }
        existing.unlocked_asset =
            merge_asset_ref(existing.unlocked_asset.take(), candidate.icon.clone());
        existing.locked_asset =
            merge_asset_ref(existing.locked_asset.take(), candidate.icon.clone());
        if *existing != before {
            changed += 1;
        }
    }
    Ok(changed)
}

/// Build a catalog from the Steam client's own `UserGameStatsSchema_<appid>.bin`,
/// so a game played through Steam needs no catalog request.  Icons are
/// referenced by their CDN URLs and downloaded later.
pub fn steam_schema_catalog(
    schema_path: impl AsRef<Path>,
    app_id: impl AsRef<str>,
    language: impl AsRef<str>,
) -> Result<AchievementCatalog, CatalogError> {
    let app_id = validate_app_id(app_id.as_ref())?;
    let language = validate_language(language.as_ref())?;
    let schema = crate::tracking::read_steam_schema(schema_path.as_ref(), &language)
        .map_err(|error| CatalogError::InvalidShape(error.to_string()))?;
    if schema.achievements.len() > MAX_ACHIEVEMENTS {
        return Err(CatalogError::InvalidShape(format!(
            "achievement count exceeds {MAX_ACHIEVEMENTS}"
        )));
    }
    let mut achievements = schema
        .achievements
        .into_iter()
        .map(|entry| AchievementMetadata {
            unlocked_asset: entry
                .icon
                .as_deref()
                .and_then(|icon| icon_ref_from_identifier(&app_id, icon)),
            locked_asset: entry
                .icon_gray
                .as_deref()
                .and_then(|icon| icon_ref_from_identifier(&app_id, icon)),
            api_name: entry.api_name,
            display_name: entry.display_name,
            description: entry.description,
            hidden: entry.hidden,
            rarity_percent: None,
        })
        .collect::<Vec<_>>();
    dedup_metadata(&mut achievements);
    Ok(AchievementCatalog {
        app_id,
        language,
        source: CatalogSource::Local,
        fetched_at: Timestamp::now(),
        completeness: CatalogCompleteness::Complete,
        achievements,
    })
}

/// Import an existing Goldberg/GBE-compatible `achievements.json`.  The file
/// may contain runtime fields (`earned`, progress) in addition to metadata;
/// runtime fields are intentionally ignored.  Local icon paths are retained
/// and hashed when their bytes are available.
pub fn import_local_achievements(
    path: impl AsRef<Path>,
    app_id: impl AsRef<str>,
    language: impl AsRef<str>,
) -> Result<AchievementCatalog, CatalogError> {
    let path = path.as_ref();
    let app_id = validate_app_id(app_id.as_ref())?;
    let language = validate_language(language.as_ref())?;
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(CatalogError::InvalidShape(format!(
            "local catalog {} must be a regular, non-symlink file",
            path.display()
        )));
    }
    if metadata.len() > MAX_CATALOG_RESPONSE_BYTES as u64 {
        return Err(CatalogError::InvalidShape(format!(
            "local catalog {} exceeds {} bytes",
            path.display(),
            MAX_CATALOG_RESPONSE_BYTES
        )));
    }
    let mut input = String::new();
    File::open(path)?
        .take(MAX_CATALOG_RESPONSE_BYTES as u64 + 1)
        .read_to_string(&mut input)?;
    if input.len() > MAX_CATALOG_RESPONSE_BYTES {
        return Err(CatalogError::InvalidShape(format!(
            "local catalog {} exceeds {} bytes",
            path.display(),
            MAX_CATALOG_RESPONSE_BYTES
        )));
    }
    let root: Value = serde_json::from_str(&input)?;
    if let Some(root_app_id) = root
        .get("appid")
        .or_else(|| root.get("app_id"))
        .and_then(value_as_string)
        && root_app_id != app_id
    {
        return Err(CatalogError::InvalidShape(format!(
            "local achievements app id {root_app_id} does not match {app_id}"
        )));
    }
    let entries = root.get("achievements").unwrap_or(&root);
    let parent = path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .canonicalize()?;
    let achievements = match entries {
        Value::Object(map) => map
            .iter()
            .filter_map(|(key, value)| {
                let object = value.as_object()?;
                if key.eq_ignore_ascii_case("appid") || key.eq_ignore_ascii_case("version") {
                    return None;
                }
                Some(local_metadata(key, object, &parent))
            })
            .collect::<Result<Vec<_>, _>>()?,
        Value::Array(array) => array
            .iter()
            .filter_map(|value| {
                let object = value.as_object()?;
                let key = first_string(
                    object,
                    &[
                        "api_name",
                        "apiName",
                        "apiname",
                        "key",
                        "achievement_key",
                        "name",
                    ],
                )?;
                Some(local_metadata(&key, object, &parent))
            })
            .collect::<Result<Vec<_>, _>>()?,
        _ => {
            return Err(CatalogError::InvalidShape(
                "local achievements must be an object or array".to_owned(),
            ));
        }
    };
    if achievements.is_empty() {
        return Err(CatalogError::NoAchievements);
    }
    let completeness = if achievements.iter().all(|entry| {
        entry
            .unlocked_asset
            .as_ref()
            .and_then(|asset| asset.local_path.as_ref())
            .is_some()
            && entry
                .locked_asset
                .as_ref()
                .and_then(|asset| asset.local_path.as_ref())
                .is_some()
    }) {
        CatalogCompleteness::Complete
    } else {
        CatalogCompleteness::Partial
    };
    let mut catalog = AchievementCatalog {
        app_id,
        language,
        source: CatalogSource::Local,
        fetched_at: Timestamp::now(),
        completeness,
        achievements,
    };
    catalog
        .achievements
        .sort_by(|left, right| left.api_name.cmp(&right.api_name));
    dedup_metadata(&mut catalog.achievements);
    Ok(catalog)
}

/// Alias with a descriptive name for callers that do not care about the
/// source format's Goldberg history.
pub fn load_local_catalog(
    path: impl AsRef<Path>,
    app_id: impl AsRef<str>,
    language: impl AsRef<str>,
) -> Result<AchievementCatalog, CatalogError> {
    import_local_achievements(path, app_id, language)
}

fn local_metadata(
    key: &str,
    object: &Map<String, Value>,
    parent: &Path,
) -> Result<AchievementMetadata, CatalogError> {
    let unlocked_asset = local_asset_ref(object, parent, &["icon", "icon_path", "iconPath"])?;
    let locked_asset = local_asset_ref(
        object,
        parent,
        &[
            "icongray",
            "icon_gray",
            "icon_gray_path",
            "iconGray",
            "locked_icon",
        ],
    )?;
    Ok(AchievementMetadata {
        api_name: key.trim().to_owned(),
        display_name: first_string(object, &["displayName", "display_name", "name_display"]),
        description: first_string(object, &["description", "desc"]),
        hidden: object
            .get("hidden")
            .or_else(|| object.get("is_hidden"))
            .is_some_and(parse_bool),
        rarity_percent: object
            .get("rarity")
            .or_else(|| object.get("rarity_percent"))
            .and_then(value_as_f64),
        unlocked_asset,
        locked_asset,
    })
}

fn local_asset_ref(
    object: &Map<String, Value>,
    parent: &Path,
    keys: &[&str],
) -> Result<Option<AchievementAssetRef>, CatalogError> {
    let raw = keys
        .iter()
        .find_map(|key| object.get(*key).and_then(Value::as_str))
        .unwrap_or_default()
        .trim();
    if raw.is_empty() {
        return Ok(None);
    }
    let relative = PathBuf::from(raw);
    if relative.is_absolute()
        || relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_) | Component::CurDir))
    {
        return Err(CatalogError::InvalidShape(format!(
            "local icon path `{raw}` must stay below the catalog directory"
        )));
    }
    let path = parent.join(&relative);
    let mut current = parent.to_path_buf();
    for component in relative.components() {
        let Component::Normal(component) = component else {
            continue;
        };
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(CatalogError::InvalidShape(format!(
                    "local icon path {} contains a symlink",
                    current.display()
                )));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        }
    }
    let canonical = path.canonicalize()?;
    if !canonical.starts_with(parent) {
        return Err(CatalogError::InvalidShape(format!(
            "local icon path {} escapes the catalog directory",
            path.display()
        )));
    }
    let (bytes, mime_type) = read_local_image(&canonical)?;
    Ok(Some(AchievementAssetRef {
        sha256: Some(hex_digest(&bytes)),
        mime_type: Some(mime_type),
        source_url: None,
        local_path: Some(canonical),
    }))
}

/// Copy a validated local import into Krotrek's durable content-addressed
/// asset store so regeneration remains possible after the source is removed.
pub fn persist_local_asset(
    assets_dir: impl AsRef<Path>,
    source: impl AsRef<Path>,
) -> Result<AchievementAsset, CatalogError> {
    let source = source.as_ref();
    let metadata = fs::symlink_metadata(source)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(CatalogError::InvalidShape(format!(
            "local icon {} must be a regular, non-symlink file",
            source.display()
        )));
    }
    let (bytes, mime_type) = read_local_image(source)?;
    let sha256 = hex_digest(&bytes);
    let local_path = persist_asset_bytes(assets_dir.as_ref(), &sha256, &mime_type, &bytes)?;
    Ok(AchievementAsset {
        sha256,
        mime_type,
        size: bytes.len() as u64,
        source_url: None,
        local_path,
    })
}

/// Persist a fetched image under a content-addressed durable directory.  The
/// operation is idempotent and uses a same-directory temporary file followed
/// by rename, so a catalog never points at a partially written asset.
pub fn persist_asset(
    assets_dir: impl AsRef<Path>,
    asset: &FetchedAchievementAsset,
) -> Result<AchievementAsset, CatalogError> {
    let assets_dir = assets_dir.as_ref();
    if !asset.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        || asset.sha256.len() != 64
        || hex_digest(&asset.bytes) != asset.sha256
        || asset.size != asset.bytes.len() as u64
    {
        return Err(CatalogError::InvalidShape(
            "asset hash does not match downloaded bytes".to_owned(),
        ));
    }
    let detected_mime = validate_image_bytes(&asset.bytes)?;
    let supplied_mime = asset.mime_type.split(';').next().unwrap_or_default().trim();
    if !matches!(
        (supplied_mime, detected_mime),
        ("image/jpeg" | "image/jpg", "image/jpeg")
            | ("image/png", "image/png")
            | ("image/gif", "image/gif")
            | ("image/webp", "image/webp")
    ) {
        return Err(CatalogError::InvalidShape(format!(
            "asset MIME type {} does not match {} bytes",
            asset.mime_type, detected_mime
        )));
    }
    let destination = persist_asset_bytes(assets_dir, &asset.sha256, detected_mime, &asset.bytes)?;
    Ok(AchievementAsset {
        sha256: asset.sha256.clone(),
        mime_type: detected_mime.to_owned(),
        size: asset.bytes.len() as u64,
        source_url: Some(asset.source_url.clone()),
        local_path: destination,
    })
}

pub fn is_valid_persisted_asset(path: impl AsRef<Path>, expected_sha256: &str) -> bool {
    let path = path.as_ref();
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return false;
    };
    if metadata.file_type().is_symlink()
        || !metadata.is_file()
        || metadata.len() > MAX_ACHIEVEMENT_ASSET_BYTES as u64
    {
        return false;
    }
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    hex_digest(&bytes) == expected_sha256 && validate_image_bytes(&bytes).is_ok()
}

fn persist_asset_bytes(
    assets_dir: &Path,
    sha256: &str,
    mime_type: &str,
    bytes: &[u8],
) -> Result<PathBuf, CatalogError> {
    fs::create_dir_all(assets_dir)?;
    let extension = extension_for_mime(mime_type);
    let destination = assets_dir.join(format!("{sha256}.{extension}"));
    match fs::symlink_metadata(&destination) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(CatalogError::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "refusing to overwrite symlinked achievement asset",
            )));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let should_publish = !is_valid_persisted_asset(&destination, sha256);
    if should_publish {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let temp = assets_dir.join(format!(".{}.{}.{}.tmp", sha256, std::process::id(), nonce));
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, &destination)?;
    }
    Ok(destination)
}

/// Save a serialized catalog atomically.  The caller chooses the durable
/// catalog path (normally under `AppPaths::achievement_catalogs_dir()`).
pub fn save_catalog(
    path: impl AsRef<Path>,
    catalog: &AchievementCatalog,
) -> Result<(), CatalogError> {
    let path = path.as_ref();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let encoded = serde_json::to_vec_pretty(catalog)
        .map_err(|error| CatalogError::Serialization(error.to_string()))?;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temp = path.with_extension(format!("json.{}.{}.tmp", std::process::id(), nonce));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temp)?;
    file.write_all(&encoded)?;
    file.sync_all()?;
    drop(file);
    fs::rename(temp, path)?;
    Ok(())
}

pub fn load_saved_catalog(path: impl AsRef<Path>) -> Result<AchievementCatalog, CatalogError> {
    let input = fs::read_to_string(path)?;
    Ok(serde_json::from_str(&input)?)
}

fn parse_array_catalog(
    entries: &[Value],
    app_id: &str,
    language: &str,
    source: CatalogSource,
    fetched_at: Timestamp,
    map_key_is_api: bool,
) -> Result<AchievementCatalog, CatalogError> {
    if entries.len() > MAX_ACHIEVEMENTS {
        return Err(CatalogError::InvalidShape(format!(
            "achievement count exceeds {MAX_ACHIEVEMENTS}"
        )));
    }
    let mut achievements = Vec::new();
    let mut skipped = 0;
    for value in entries {
        let Some(object) = value.as_object() else {
            skipped += 1;
            continue;
        };
        let Some(metadata) = network_metadata(None, object, app_id, map_key_is_api) else {
            skipped += 1;
            continue;
        };
        achievements.push(metadata);
    }
    if achievements.is_empty() {
        return Err(if skipped == 0 {
            CatalogError::NoAchievements
        } else {
            CatalogError::NoApiNames
        });
    }
    dedup_metadata(&mut achievements);
    Ok(AchievementCatalog {
        app_id: app_id.to_owned(),
        language: language.to_owned(),
        source,
        fetched_at,
        completeness: if skipped == 0 {
            CatalogCompleteness::Complete
        } else {
            CatalogCompleteness::Partial
        },
        achievements,
    })
}

fn parse_map_catalog(
    entries: &Map<String, Value>,
    app_id: &str,
    language: &str,
    source: CatalogSource,
    fetched_at: Timestamp,
    map_key_is_api: bool,
) -> Result<AchievementCatalog, CatalogError> {
    if entries.len() > MAX_ACHIEVEMENTS {
        return Err(CatalogError::InvalidShape(format!(
            "achievement count exceeds {MAX_ACHIEVEMENTS}"
        )));
    }
    let mut achievements = Vec::new();
    let mut skipped = 0;
    for (key, value) in entries {
        let Some(object) = value.as_object() else {
            skipped += 1;
            continue;
        };
        if key.eq_ignore_ascii_case("appid")
            || key.eq_ignore_ascii_case("app_id")
            || key.eq_ignore_ascii_case("version")
        {
            continue;
        }
        let Some(metadata) = network_metadata(Some(key), object, app_id, map_key_is_api) else {
            skipped += 1;
            continue;
        };
        achievements.push(metadata);
    }
    if achievements.is_empty() {
        return Err(if skipped == 0 {
            CatalogError::NoAchievements
        } else {
            CatalogError::NoApiNames
        });
    }
    dedup_metadata(&mut achievements);
    Ok(AchievementCatalog {
        app_id: app_id.to_owned(),
        language: language.to_owned(),
        source,
        fetched_at,
        completeness: if skipped == 0 {
            CatalogCompleteness::Complete
        } else {
            CatalogCompleteness::Partial
        },
        achievements,
    })
}

fn network_metadata(
    map_key: Option<&str>,
    object: &Map<String, Value>,
    app_id: &str,
    map_key_is_api: bool,
) -> Option<AchievementMetadata> {
    // `name` is deliberately not accepted as the key: in SteamCommunity and
    // third-party payloads it is commonly the localized display title.
    let api_name = first_string(
        object,
        &[
            "internal_name",
            "apiname",
            "api_name",
            "apiName",
            "achievement_key",
            "achievementKey",
            "key",
            "achievement_name",
        ],
    )
    .or_else(|| {
        map_key_is_api
            .then_some(map_key)
            .flatten()
            .and_then(nonempty)
    })?;
    Some(AchievementMetadata {
        api_name,
        display_name: first_string(
            object,
            &[
                "localized_name",
                "displayName",
                "display_name",
                "title",
                "name_display",
                "name",
            ],
        ),
        description: first_string(object, &["localized_desc", "description", "desc"]),
        hidden: object
            .get("hidden")
            .or_else(|| object.get("is_hidden"))
            .or_else(|| object.get("bHidden"))
            .is_some_and(parse_bool),
        rarity_percent: object
            .get("rarity")
            .or_else(|| object.get("rarity_percent"))
            .or_else(|| object.get("global_percent"))
            .or_else(|| object.get("player_percent_unlocked"))
            .or_else(|| object.get("steamPercentage"))
            .or_else(|| object.get("estimatedSteamPercentage"))
            .and_then(value_as_f64),
        unlocked_asset: icon_ref_from_object(
            object,
            app_id,
            &[
                "icon",
                "icon_url",
                "iconUnlocked",
                "icon_unlocked",
                "unlocked_icon",
            ],
        ),
        locked_asset: icon_ref_from_object(
            object,
            app_id,
            &[
                "icongray",
                "iconGray",
                "icon_gray",
                "icon_locked",
                "locked_icon",
            ],
        ),
    })
}

fn dedup_metadata(entries: &mut Vec<AchievementMetadata>) {
    entries.sort_by(|left, right| {
        left.api_name
            .to_ascii_lowercase()
            .cmp(&right.api_name.to_ascii_lowercase())
    });
    let mut deduped: Vec<AchievementMetadata> = Vec::with_capacity(entries.len());
    for candidate in entries.drain(..) {
        if let Some(existing) = deduped
            .iter_mut()
            .find(|entry| entry.api_name.eq_ignore_ascii_case(&candidate.api_name))
        {
            merge_metadata(existing, &candidate);
        } else {
            deduped.push(candidate);
        }
    }
    *entries = deduped;
}

fn find_array_at_paths<'a>(root: &'a Value, paths: &[&[&str]]) -> Option<&'a [Value]> {
    paths.iter().find_map(|path| {
        value_at_path(root, path)
            .and_then(Value::as_array)
            .map(Vec::as_slice)
    })
}

fn find_object_at_paths<'a>(root: &'a Value, paths: &[&[&str]]) -> Option<&'a Map<String, Value>> {
    paths
        .iter()
        .find_map(|path| value_at_path(root, path).and_then(Value::as_object))
}

fn value_at_path<'a>(root: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter().try_fold(root, |value, key| value.get(*key))
}

fn first_string(object: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|key| object.get(*key).and_then(Value::as_str).and_then(nonempty))
}

fn nonempty(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn value_as_string(value: &Value) -> Option<String> {
    match value {
        Value::String(value) => nonempty(value),
        Value::Number(value) => Some(value.to_string()),
        _ => None,
    }
}

fn value_as_f64(value: &Value) -> Option<f64> {
    match value {
        Value::Number(value) => value.as_f64(),
        Value::String(value) => value.trim().parse().ok(),
        _ => None,
    }
    .filter(|value: &f64| value.is_finite() && (0.0..=100.0).contains(value))
}

fn parse_bool(value: &Value) -> bool {
    match value {
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_i64().is_some_and(|value| value != 0),
        Value::String(value) => matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        _ => false,
    }
}

fn icon_ref_from_object(
    object: &Map<String, Value>,
    app_id: &str,
    keys: &[&str],
) -> Option<AchievementAssetRef> {
    let raw = keys.iter().find_map(|key| {
        object.get(*key).and_then(|value| match value {
            Value::String(value) => nonempty(value),
            _ => None,
        })
    })?;
    if let Some(asset) = asset_ref_url(&raw) {
        return Some(asset);
    }
    icon_ref_from_identifier(app_id, &raw)
}

/// A not yet downloaded Steam CDN icon named by its identifier.
fn icon_ref_from_identifier(app_id: &str, identifier: &str) -> Option<AchievementAssetRef> {
    if !is_icon_identifier(identifier) {
        return None;
    }
    steam_icon_urls(app_id, identifier)
        .into_iter()
        .next()
        .map(|source_url| AchievementAssetRef {
            sha256: None,
            mime_type: Some("image/jpeg".to_owned()),
            source_url: Some(source_url),
            local_path: None,
        })
}

fn asset_ref_url(value: &str) -> Option<AchievementAssetRef> {
    let url = Url::parse(value).ok()?;
    is_allowed_https_url(&url).then_some(AchievementAssetRef {
        sha256: None,
        mime_type: None,
        source_url: Some(url),
        local_path: None,
    })
}

fn embedded_community_json(input: &str) -> Option<Value> {
    let marker = input.find("g_rgAchievements")?;
    let start = input[marker..].find('{')? + marker;
    let json = balanced_json_object(&input[start..])?;
    serde_json::from_str(json).ok()
}

fn balanced_json_object(input: &str) -> Option<&str> {
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    for (index, byte) in input.bytes().enumerate() {
        if quoted {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = false;
            }
            continue;
        }
        match byte {
            b'"' => quoted = true,
            b'{' => depth += 1,
            b'}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(&input[..=index]);
                }
            }
            _ => {}
        }
    }
    None
}

fn first_attribute(input: &str, names: &[&str]) -> Option<String> {
    for name in names {
        let marker = format!("{name}=");
        let start = input.find(&marker)? + marker.len();
        let quote = input.as_bytes().get(start).copied()?;
        if quote != b'"' && quote != b'\'' {
            continue;
        }
        let value_start = start + 1;
        let end = input[value_start..].find(quote as char)? + value_start;
        if let Some(value) = nonempty(&html_unescape(&input[value_start..end])) {
            return Some(value);
        }
    }
    None
}

fn extract_image_url(input: &str) -> Option<String> {
    let image_start = input.find("<img")?;
    let image_end = input[image_start..].find('>')? + image_start;
    first_attribute(&input[image_start..image_end], &["src", "data-src"])
}

fn extract_class_text(input: &str, classes: &[&str]) -> Option<String> {
    for class in classes {
        let marker = format!("class=\"{class}");
        let marker_single = format!("class='{class}");
        let start = input.find(&marker).or_else(|| input.find(&marker_single))?;
        let content_start = input[start..].find('>')? + start + 1;
        let content_end = input[content_start..].find('<')? + content_start;
        let value = strip_tags(&input[content_start..content_end]);
        if let Some(value) = nonempty(&html_unescape(&value)) {
            return Some(value);
        }
    }
    None
}

fn strip_tags(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    let mut in_tag = false;
    for character in value.chars() {
        match character {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => output.push(character),
            _ => {}
        }
    }
    output
}

fn html_unescape(value: &str) -> String {
    value
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

fn hex_digest(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn extension_for_mime(mime_type: &str) -> &'static str {
    match mime_type.split(';').next().unwrap_or_default().trim() {
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/avif" => "avif",
        _ => "jpg",
    }
}

fn validated_image(
    headers: &reqwest::header::HeaderMap,
    bytes: &[u8],
) -> Result<String, CatalogError> {
    let sniffed = validate_image_bytes(bytes)?;
    if let Some(header) = headers
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
    {
        let header = header
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let header = if header == "image/jpg" {
            "image/jpeg".to_owned()
        } else {
            header
        };
        if header != sniffed {
            return Err(CatalogError::InvalidShape(format!(
                "image response content type {header} does not match {sniffed} bytes"
            )));
        }
    }
    Ok(sniffed.to_owned())
}

fn read_local_image(path: &Path) -> Result<(Vec<u8>, String), CatalogError> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(CatalogError::InvalidShape(format!(
            "local icon {} must be a regular, non-symlink file",
            path.display()
        )));
    }
    if metadata.len() > MAX_ACHIEVEMENT_ASSET_BYTES as u64 {
        return Err(CatalogError::InvalidShape(format!(
            "local icon {} exceeds {} bytes",
            path.display(),
            MAX_ACHIEVEMENT_ASSET_BYTES
        )));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    File::open(path)?
        .take(MAX_ACHIEVEMENT_ASSET_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_ACHIEVEMENT_ASSET_BYTES {
        return Err(CatalogError::InvalidShape(format!(
            "local icon {} exceeds {} bytes",
            path.display(),
            MAX_ACHIEVEMENT_ASSET_BYTES
        )));
    }
    let mime_type = validate_image_bytes(&bytes)?.to_owned();
    Ok((bytes, mime_type))
}

fn validate_image_bytes(bytes: &[u8]) -> Result<&'static str, CatalogError> {
    const MAX_IMAGE_DIMENSION: u32 = 8192;
    let mime_type = sniff_image_mime(bytes).ok_or_else(|| {
        CatalogError::InvalidShape("response is not a complete recognized image".to_owned())
    })?;
    let (width, height) = image_dimensions(mime_type, bytes).ok_or_else(|| {
        CatalogError::InvalidShape("image header is truncated or malformed".to_owned())
    })?;
    if width == 0 || height == 0 || width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION {
        return Err(CatalogError::InvalidShape(format!(
            "image dimensions {width}x{height} exceed the supported limit"
        )));
    }
    Ok(mime_type)
}

fn image_dimensions(mime_type: &str, bytes: &[u8]) -> Option<(u32, u32)> {
    match mime_type {
        "image/png"
            if bytes.len() >= 45
                && bytes.get(8..12) == Some(&[0, 0, 0, 13])
                && bytes.get(12..16) == Some(b"IHDR")
                && bytes.get(bytes.len() - 8..bytes.len() - 4) == Some(b"IEND") =>
        {
            Some((
                u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?),
                u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?),
            ))
        }
        "image/gif" if bytes.len() >= 14 && bytes.last() == Some(&0x3b) => Some((
            u16::from_le_bytes(bytes.get(6..8)?.try_into().ok()?) as u32,
            u16::from_le_bytes(bytes.get(8..10)?.try_into().ok()?) as u32,
        )),
        "image/jpeg" => jpeg_dimensions(bytes),
        "image/webp" => webp_dimensions(bytes),
        _ => None,
    }
}

fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if !bytes.starts_with(b"\xff\xd8") || !bytes.ends_with(b"\xff\xd9") {
        return None;
    }
    let mut cursor = 2usize;
    while cursor + 4 <= bytes.len() {
        while bytes.get(cursor) == Some(&0xff) {
            cursor += 1;
        }
        let marker = *bytes.get(cursor)?;
        cursor += 1;
        if marker == 0xd9 || marker == 0xda {
            return None;
        }
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        let length = u16::from_be_bytes(bytes.get(cursor..cursor + 2)?.try_into().ok()?) as usize;
        if length < 2 || cursor.checked_add(length)? > bytes.len() {
            return None;
        }
        if matches!(
            marker,
            0xc0 | 0xc1
                | 0xc2
                | 0xc3
                | 0xc5
                | 0xc6
                | 0xc7
                | 0xc9
                | 0xca
                | 0xcb
                | 0xcd
                | 0xce
                | 0xcf
        ) {
            let height = u16::from_be_bytes(bytes.get(cursor + 3..cursor + 5)?.try_into().ok()?);
            let width = u16::from_be_bytes(bytes.get(cursor + 5..cursor + 7)?.try_into().ok()?);
            return Some((width as u32, height as u32));
        }
        cursor += length;
    }
    None
}

fn webp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let declared = u32::from_le_bytes(bytes.get(4..8)?.try_into().ok()?) as usize + 8;
    if declared > bytes.len() {
        return None;
    }
    match bytes.get(12..16)? {
        b"VP8X" if bytes.len() >= 30 => {
            let width = 1 + u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]);
            let height = 1 + u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]);
            Some((width, height))
        }
        b"VP8L" if bytes.len() >= 25 && bytes[20] == 0x2f => {
            let bits = u32::from_le_bytes(bytes.get(21..25)?.try_into().ok()?);
            Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
        }
        b"VP8 " if bytes.len() >= 30 && bytes.get(23..26) == Some(&[0x9d, 0x01, 0x2a]) => {
            let width = u16::from_le_bytes(bytes.get(26..28)?.try_into().ok()?) & 0x3fff;
            let height = u16::from_le_bytes(bytes.get(28..30)?.try_into().ok()?) & 0x3fff;
            Some((width as u32, height as u32))
        }
        _ => None,
    }
}

fn sniff_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn steam_schema_becomes_a_catalog_without_a_request() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("UserGameStatsSchema_480.bin");
        fs::write(&path, crate::tracking::steam::test_support::schema_file()).unwrap();

        let catalog = steam_schema_catalog(&path, "480", "english").unwrap();
        assert_eq!(catalog.source, CatalogSource::Local);
        assert!(catalog.is_installable());
        assert_eq!(catalog.achievements.len(), 4);
        let first = &catalog.achievements[0];
        assert_eq!(first.api_name, "ACH_A");
        assert_eq!(first.description.as_deref(), Some("Do it"));
        assert!(catalog.achievements[3].hidden);
        let icon = first.unlocked_asset.as_ref().unwrap();
        assert!(icon.local_path.is_none());
        assert_eq!(
            icon.source_url.as_ref().unwrap().as_str(),
            "https://shared.steamstatic.com/community_assets/images/apps/480/\
             0123456789abcdef0123456789abcdef01234567.jpg"
        );
        assert!(first.locked_asset.is_some());
        assert!(steam_schema_catalog(dir.path().join("missing.bin"), "480", "english").is_err());
    }

    #[test]
    fn rate_limited_hosts_are_paused_as_asked_or_with_doubling() {
        assert_eq!(
            rate_limit_pause(Some("120"), 3),
            StdDuration::from_secs(120)
        );
        assert_eq!(rate_limit_pause(Some("0"), 0), StdDuration::from_secs(1));
        assert_eq!(rate_limit_pause(None, 0), StdDuration::from_secs(60));
        assert_eq!(
            rate_limit_pause(Some("soon"), 2),
            StdDuration::from_secs(240)
        );
        assert_eq!(rate_limit_pause(None, 30), MAX_RATE_LIMIT_PAUSE);
        assert_eq!(rate_limit_pause(Some("999999"), 0), MAX_RATE_LIMIT_PAUSE);
        let soon = httpdate::fmt_http_date(SystemTime::now() + StdDuration::from_secs(90));
        let pause = rate_limit_pause(Some(&soon), 0);
        assert!(pause > StdDuration::from_secs(80) && pause <= StdDuration::from_secs(90));
        let past = httpdate::fmt_http_date(SystemTime::now() - StdDuration::from_secs(90));
        assert_eq!(rate_limit_pause(Some(&past), 0), StdDuration::from_secs(1));
        assert!(
            host_interval("store.steampowered.com")
                > host_interval("cdn.cloudflare.steamstatic.com")
        );
    }

    #[tokio::test]
    async fn a_rate_limited_host_gets_no_request_until_its_pause_ends() {
        let fetcher = CatalogFetcher::new().unwrap();
        let url = Url::parse("https://store.steampowered.com/api/appdetails?appids=480").unwrap();
        let error = fetcher.record_rate_limit(&url, Some("30"));
        assert!(
            matches!(error, CatalogError::RateLimited { ref host, .. } if host == "store.steampowered.com")
        );
        // Refused locally, before any network request.
        assert!(matches!(
            fetcher.fetch_bytes(url.clone(), 1).await,
            Err(CatalogError::RateLimited { .. })
        ));
        let other = Url::parse("https://api.steampowered.com/x").unwrap();
        assert!(fetcher.check_rate_limit(&other).is_ok());
        fetcher.clear_rate_limit(&url);
        assert!(fetcher.check_rate_limit(&url).is_ok());
    }

    fn one_pixel_png() -> Vec<u8> {
        vec![
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1,
            8, 4, 0, 0, 0, 181, 28, 12, 2, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 100, 248, 15,
            0, 1, 5, 1, 1, 39, 24, 227, 102, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
        ]
    }

    #[test]
    fn official_response_uses_explicit_api_names_and_icons() {
        let input = r#"
        {"response":{"achievements":[
          {"internal_name":"ACH_FIRST","localized_name":"First &amp; Best","localized_desc":"desc","hidden":true,"icon":"0123456789abcdef0123456789abcdef01234567","icon_gray":"fedcba9876543210fedcba9876543210fedcba98","player_percent_unlocked":"12.5"},
          {"localized_name":"Title only"}
        ]}}
        "#;
        let catalog = parse_official_response(input, "480", "english").unwrap();
        assert_eq!(catalog.achievements.len(), 1);
        assert_eq!(catalog.achievements[0].api_name, "ACH_FIRST");
        assert_eq!(
            catalog.achievements[0].display_name.as_deref(),
            Some("First &amp; Best")
        );
        assert_eq!(catalog.achievements[0].rarity_percent, Some(12.5));
        assert_eq!(catalog.completeness, CatalogCompleteness::Partial);
        assert!(catalog.is_installable());
        assert!(
            catalog.achievements[0]
                .locked_asset
                .as_ref()
                .unwrap()
                .source_url
                .is_some()
        );
    }

    #[test]
    fn official_empty_response_means_the_game_has_no_achievements() {
        assert!(matches!(
            parse_official_response(r#"{"response":{}}"#, "2707900", "english"),
            Err(CatalogError::NoAchievements)
        ));
        assert!(matches!(
            parse_official_response(r#"{"unexpected":{}}"#, "2707900", "english"),
            Err(CatalogError::InvalidShape(_))
        ));
    }

    #[test]
    fn official_response_accepts_legacy_icon_filenames() {
        let catalog = parse_official_response(
            r#"{"response":{"achievements":[{
                "internal_name":"ACH_WIN",
                "localized_name":"Winner",
                "icon":"winner.jpg",
                "icon_gray":"winner_bw.jpg"
            }]}}"#,
            "480",
            "english",
        )
        .unwrap();
        assert!(
            catalog.achievements[0]
                .unlocked_asset
                .as_ref()
                .unwrap()
                .source_url
                .as_ref()
                .unwrap()
                .path()
                .ends_with("/winner.jpg")
        );
    }

    #[tokio::test]
    #[ignore = "requires Steam's public endpoint"]
    async fn live_keyless_schema_and_legacy_icon_smoke_test() {
        let fetcher = CatalogFetcher::new().unwrap();
        let catalog = fetcher.fetch("480", "english").await.unwrap();
        assert!(
            catalog
                .achievements
                .iter()
                .any(|entry| entry.api_name == "ACH_WIN_ONE_GAME")
        );
        let icon = fetcher.fetch_asset("480", "winner.jpg").await.unwrap();
        assert_eq!(icon.mime_type, "image/jpeg");
        assert!(icon.bytes.starts_with(b"\xff\xd8\xff"));
    }

    #[test]
    fn display_titles_are_never_used_as_api_names() {
        let input = r#"{"achievements":[{"name":"A Human Title","description":"x"}]}"#;
        assert_eq!(
            parse_steam_hunters_json(input, "480", "english")
                .unwrap_err()
                .to_string(),
            "catalog contains no trustworthy API names"
        );
    }

    #[test]
    fn hunters_map_keys_are_stable_api_names() {
        let input =
            r#"{"achievements":{"ACH_ONE":{"name":"A Human Title","icon":"0123456789abcdef"}}}"#;
        let catalog = parse_steam_hunters_json(input, "480", "english").unwrap();
        assert_eq!(catalog.achievements[0].api_name, "ACH_ONE");
    }

    #[test]
    fn hunters_root_array_uses_public_api_fields() {
        let input = r#"[{
            "apiName":"ACH_ONE",
            "name":"A Human Title",
            "description":"Do it",
            "steamPercentage":12.5
        }]"#;
        let catalog = parse_steam_hunters_json(input, "480", "english").unwrap();
        assert_eq!(catalog.achievements[0].api_name, "ACH_ONE");
        assert_eq!(catalog.achievements[0].rarity_percent, Some(12.5));
    }

    #[test]
    fn community_html_without_mapping_is_preview_only() {
        let html = r#"<div class="achieveRow"><div class="achieveName">First &amp; Best</div><div class="achieveDesc">Do it</div><img src="https://cdn.cloudflare.steamstatic.com/steamcommunity/public/images/apps/480/0123456789abcdef.jpg"></div>"#;
        let preview = parse_community_preview(html, "480", "english").unwrap();
        assert!(!preview.is_installable());
        assert_eq!(
            preview.achievements[0].display_name.as_deref(),
            Some("First & Best")
        );
        assert_eq!(
            parse_steam_community_html(html, "480", "english")
                .unwrap_err()
                .to_string(),
            "catalog contains no trustworthy API names"
        );
    }

    #[test]
    fn community_embedded_map_is_installable() {
        let html = r#"<script>g_rgAchievements = {"ACH_ONE":{"displayName":"One","description":"desc","icon":"0123456789abcdef0123456789abcdef"}};</script>"#;
        let catalog = parse_steam_community_html(html, "480", "english").unwrap();
        assert_eq!(catalog.source, CatalogSource::SteamCommunity);
        assert_eq!(catalog.achievements[0].api_name, "ACH_ONE");
    }

    #[test]
    fn community_icons_enrich_unique_hunters_titles_without_becoming_keys() {
        let mut catalog = parse_steam_hunters_json(
            r#"[{"apiName":"ACH_ONE","name":"A Human Title"}]"#,
            "480",
            "english",
        )
        .unwrap();
        let preview = parse_community_preview(
            r#"<div class="achieveRow"><div class="achieveName">A Human Title</div><img src="https://cdn.cloudflare.steamstatic.com/steamcommunity/public/images/apps/480/0123456789abcdef.jpg"></div>"#,
            "480",
            "english",
        )
        .unwrap();
        assert_eq!(
            enrich_catalog_from_community(&mut catalog, &preview).unwrap(),
            1
        );
        assert_eq!(catalog.achievements[0].api_name, "ACH_ONE");
        assert!(catalog.achievements[0].unlocked_asset.is_some());
    }

    #[test]
    fn local_import_preserves_keys_and_hashes_local_icons() {
        let directory = tempdir().unwrap();
        let image = directory.path().join("images").join("one.png");
        fs::create_dir_all(image.parent().unwrap()).unwrap();
        let image_bytes = one_pixel_png();
        fs::write(&image, &image_bytes).unwrap();
        let json = directory.path().join("achievements.json");
        fs::write(
            &json,
            r#"{"appid":480,"achievements":{"ACH_ONE":{"displayName":"One","icon":"images/one.png","earned":1}}}"#,
        )
        .unwrap();
        let catalog = import_local_achievements(&json, "480", "english").unwrap();
        let icon = catalog.achievements[0].unlocked_asset.as_ref().unwrap();
        assert_eq!(icon.local_path.as_deref(), Some(image.as_path()));
        assert_eq!(
            icon.sha256.as_deref(),
            Some(hex_digest(&image_bytes).as_str())
        );
        assert_eq!(catalog.achievements[0].api_name, "ACH_ONE");
        assert_eq!(icon.mime_type.as_deref(), Some("image/png"));

        let durable_dir = directory.path().join("durable");
        let durable = persist_local_asset(&durable_dir, &image).unwrap();
        assert!(durable.local_path.starts_with(&durable_dir));
        assert_eq!(fs::read(durable.local_path).unwrap(), image_bytes);
    }

    #[test]
    fn local_import_rejects_paths_outside_its_directory() {
        let directory = tempdir().unwrap();
        let json = directory.path().join("achievements.json");
        fs::write(&json, r#"[{"api_name":"ACH_ONE","icon":"../secret.png"}]"#).unwrap();
        assert!(
            import_local_achievements(&json, "480", "english")
                .unwrap_err()
                .to_string()
                .contains("must stay below")
        );
    }

    #[test]
    fn local_goldberg_array_uses_name_as_the_explicit_api_key() {
        let directory = tempdir().unwrap();
        let json = directory.path().join("achievements.json");
        fs::write(
            &json,
            r#"[{"name":"ACH_ONE","displayName":"One","earned":true}]"#,
        )
        .unwrap();
        let catalog = import_local_achievements(&json, "480", "english").unwrap();
        assert_eq!(catalog.achievements[0].api_name, "ACH_ONE");
    }

    #[test]
    fn truncated_image_magic_is_not_accepted() {
        assert!(validate_image_bytes(b"\x89PNG\r\n\x1a\n").is_err());
        assert!(validate_image_bytes(b"\xff\xd8\xff").is_err());
    }

    #[test]
    fn merge_is_case_insensitive_and_never_removes_entries() {
        let mut base = parse_official_response(
            r#"{"achievements":[{"apiname":"ACH_ONE","displayName":"One"},{"apiname":"ACH_OLD"}]}"#,
            "480",
            "english",
        )
        .unwrap();
        let incoming = parse_official_response(
            r#"{"achievements":[{"apiname":"ach_one","description":"Updated"}]}"#,
            "480",
            "english",
        )
        .unwrap();
        assert_eq!(base.merge(&incoming).unwrap(), 0);
        assert_eq!(base.achievements.len(), 2);
        assert_eq!(
            base.achievements
                .iter()
                .find(|entry| entry.api_name == "ACH_ONE")
                .unwrap()
                .description
                .as_deref(),
            Some("Updated")
        );
    }

    #[test]
    fn merge_takes_the_newest_rarity_and_keeps_it_when_absent() {
        let mut base = parse_official_response(
            r#"{"response":{"achievements":[{"internal_name":"FRAct1Complete","player_percent_unlocked":"24.8"}]}}"#,
            "2694490",
            "english",
        )
        .unwrap();
        let refreshed = parse_official_response(
            r#"{"response":{"achievements":[{"internal_name":"FRAct1Complete","player_percent_unlocked":"19.3"}]}}"#,
            "2694490",
            "english",
        )
        .unwrap();
        base.merge(&refreshed).unwrap();
        assert_eq!(base.achievements[0].rarity_percent, Some(19.3));

        let without_rates = parse_official_response(
            r#"{"response":{"achievements":[{"internal_name":"FRAct1Complete"}]}}"#,
            "2694490",
            "english",
        )
        .unwrap();
        base.merge(&without_rates).unwrap();
        assert_eq!(base.achievements[0].rarity_percent, Some(19.3));
    }

    #[test]
    fn urls_require_https_and_exact_allowlisted_hosts() {
        assert!(url_is_allowed(
            &Url::parse("https://api.steampowered.com/x").unwrap()
        ));
        assert!(!url_is_allowed(
            &Url::parse("http://api.steampowered.com/x").unwrap()
        ));
        assert!(!url_is_allowed(
            &Url::parse("https://evil.example/x").unwrap()
        ));
        assert!(!url_is_allowed(
            &Url::parse("https://api.steampowered.com.evil.example/x").unwrap()
        ));
        assert!(!url_is_allowed(
            &Url::parse("https://user:pass@api.steampowered.com/x").unwrap()
        ));
        assert!(url_is_allowed(
            &Url::parse("https://cdn2.steamgriddb.com/grid/asset.png").unwrap()
        ));
        assert!(url_is_allowed(
            &Url::parse("https://cdn2.steamgriddb.com/hero/asset.png").unwrap()
        ));
        assert!(url_is_allowed(
            &Url::parse("https://s3.amazonaws.com/steamgriddb/icon/asset.png").unwrap()
        ));
        assert!(!url_is_allowed(
            &Url::parse("https://s3.amazonaws.com/other-bucket/icon/asset.png").unwrap()
        ));
        assert!(!url_is_allowed(
            &Url::parse("https://cdn2.steamgriddb.com/private/asset.png").unwrap()
        ));
    }

    #[test]
    fn steamgriddb_icons_prefer_sharp_sizes_over_rank() {
        let select = |images: &[(&str, u64, u64)], kind| {
            let data: Vec<_> = images
                .iter()
                .map(|(name, width, height)| {
                    serde_json::json!({
                        "url": format!("https://cdn2.steamgriddb.com/icon/{name}"),
                        "width": width,
                        "height": height,
                    })
                })
                .collect();
            let images = parse_steamgriddb_images(&serde_json::json!({ "data": data }), kind);
            select_steamgriddb_image(&images, kind)
                .and_then(|image| image.url.path().strip_prefix("/icon/").map(str::to_owned))
        };
        let icon = SteamGridDbArtwork::Icon;
        let ranked = [
            ("small.png", 32, 32),
            ("windows.ico", 256, 256),
            ("wide.png", 512, 256),
            ("sharp.png", 256, 256),
            ("huge.png", 1024, 1024),
        ];
        assert_eq!(select(&ranked, icon).as_deref(), Some("sharp.png"));
        // Posters and heroes keep their ranking.
        for kind in [SteamGridDbArtwork::Poster, SteamGridDbArtwork::Hero] {
            assert_eq!(select(&ranked, kind).as_deref(), Some("small.png"));
        }
        let only_small = [("a.png", 32, 32), ("b.png", 64, 64), ("c.png", 64, 64)];
        assert_eq!(select(&only_small, icon).as_deref(), Some("b.png"));
        assert_eq!(select(&[("only.ico", 256, 256)], icon), None);
        assert_eq!(select(&[], icon), None);
    }

    #[test]
    fn steamgriddb_images_keep_only_allowed_urls() {
        let root = serde_json::json!({ "data": [
            {
                "url": "https://cdn2.steamgriddb.com/hero/a.png",
                "thumb": "https://cdn2.steamgriddb.com/hero_thumb/a.jpg",
                "width": 1920,
                "height": 620,
            },
            { "url": "https://evil.example/hero/b.png" },
            {
                "url": "https://cdn2.steamgriddb.com/hero/c.png",
                "thumb": "https://evil.example/c.jpg",
            },
        ]});
        let images = parse_steamgriddb_images(&root, SteamGridDbArtwork::Hero);
        let urls: Vec<_> = images
            .iter()
            .map(|image| (image.url.path(), image.thumb.as_str()))
            .collect();
        assert_eq!(
            urls,
            [
                (
                    "/hero/a.png",
                    "https://cdn2.steamgriddb.com/hero_thumb/a.jpg"
                ),
                ("/hero/c.png", "https://cdn2.steamgriddb.com/hero/c.png"),
            ]
        );
        assert_eq!((images[0].width, images[0].height), (1920, 620));
    }

    #[test]
    fn assets_are_content_addressed_and_idempotent() {
        let directory = tempdir().unwrap();
        let bytes = one_pixel_png();
        let asset = FetchedAchievementAsset {
            sha256: hex_digest(&bytes),
            mime_type: "image/png".to_owned(),
            size: bytes.len() as u64,
            source_url: Url::parse("https://cdn.cloudflare.steamstatic.com/icon.png").unwrap(),
            bytes,
        };
        let persisted = persist_asset(directory.path(), &asset).unwrap();
        let second = persist_asset(directory.path(), &asset).unwrap();
        assert_eq!(persisted, second);
        assert_eq!(fs::read(&persisted.local_path).unwrap(), asset.bytes);
        fs::write(&persisted.local_path, b"corrupt").unwrap();
        assert!(!is_valid_persisted_asset(
            &persisted.local_path,
            &asset.sha256
        ));
        persist_asset(directory.path(), &asset).unwrap();
        assert!(is_valid_persisted_asset(
            &persisted.local_path,
            &asset.sha256
        ));
    }

    #[test]
    fn goldberg_output_contains_metadata_only() {
        let catalog = parse_official_response(
            r#"{"achievements":[{"apiname":"ACH_ONE","hidden":true}]}"#,
            "480",
            "english",
        )
        .unwrap();
        let json = catalog.to_goldberg_json();
        assert_eq!(json["appid"], 480);
        assert_eq!(json["achievements"]["ACH_ONE"]["hidden"], "1");
        assert!(json["achievements"]["ACH_ONE"].get("earned").is_none());
    }

    #[test]
    fn store_metadata_accepts_validated_inner_app_id_when_outer_key_differs() {
        let response = serde_json::json!({
            "2504140": {
                "success": true,
                "data": {"steam_appid": 588650, "name": "Dead Cells"}
            }
        });
        let entry = store_app_entry(&response, "588650").unwrap();
        assert_eq!(entry["data"]["name"], "Dead Cells");
        assert!(store_app_entry(&response, "2504140").is_err());
        let ambiguous = serde_json::json!({
            "one": {"data": {"steam_appid": 588650}},
            "two": {"data": {"steam_appid": 588650}}
        });
        assert!(store_app_entry(&ambiguous, "588650").is_err());
    }
}
