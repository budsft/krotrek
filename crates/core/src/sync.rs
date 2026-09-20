use crate::catalog::{AchievementCatalog, CatalogCompleteness};
use crate::config::{validate_api_url, ConfigError};
use crate::db::{Database, DatabaseError, PendingAsset, PendingBatch, PendingCatalog};
use crate::models::GameProgressSync;
use chrono::{DateTime, Duration, Utc};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::sync::Mutex;
use std::time::Duration as StdDuration;
use thiserror::Error;
use url::Url;

const MAX_REQUEST_BYTES: usize = 240 * 1024;
const MAX_ITEMS: usize = 100;
const MAX_CATALOG_ITEMS: usize = 10_000;
const MAX_ASSET_BYTES: usize = 512 * 1024;
const MAX_RETRY_SECONDS: i64 = 15 * 60;

#[derive(Debug, Error)]
pub enum SyncError {
    #[error("sync configuration is invalid: {0}")]
    Configuration(String),
    #[error("sync transport failed: {0}")]
    Transport(String),
    #[error("sync for game {app_id} should be retried at {retry_at}: {message}")]
    Retryable {
        app_id: String,
        retry_at: DateTime<Utc>,
        message: String,
    },
    #[error("sync for game {app_id} is blocked: {message}")]
    Blocked { app_id: String, message: String },
    #[error("local sync storage failed: {0}")]
    Database(#[from] DatabaseError),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncOutcome {
    pub batches: u64,
    pub sessions: u64,
    pub achievements: u64,
    pub already_known_sessions: u64,
    pub already_known_achievements: u64,
    pub inserted_sessions: u64,
    pub updated_sessions: u64,
    pub inserted_achievements: u64,
    pub updated_achievements: u64,
    pub catalogs: u64,
    pub assets: u64,
    pub warnings: Vec<String>,
}

#[derive(Clone)]
pub struct SyncClient {
    base_url: Url,
    token: String,
    client: reqwest::Client,
}

impl std::fmt::Debug for SyncClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SyncClient")
            .field("base_url", &self.base_url)
            .field("token", &"<redacted>")
            .finish()
    }
}

impl SyncClient {
    pub fn new(
        endpoint: impl AsRef<str>,
        token: impl Into<String>,
        allow_insecure_http: bool,
    ) -> Result<Self, SyncError> {
        let base_url = validate_api_url(endpoint.as_ref(), allow_insecure_http)
            .map_err(config_error_to_sync)?;
        let token = token.into();
        if token.len() < 32 || token.len() > 256 || token.chars().any(char::is_whitespace) {
            return Err(SyncError::Configuration(
                "API token must be 32 to 256 characters and contain no whitespace".to_owned(),
            ));
        }
        let client = reqwest::Client::builder()
            .connect_timeout(StdDuration::from_secs(10))
            .timeout(StdDuration::from_secs(30))
            .user_agent(concat!("krotrek/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|error| SyncError::Configuration(error.to_string()))?;
        Ok(Self {
            base_url,
            token,
            client,
        })
    }

    pub fn endpoint(&self) -> &Url {
        &self.base_url
    }

    fn route(&self, suffix: &str) -> Url {
        let mut url = self.base_url.clone();
        let base = url.path().trim_end_matches('/');
        url.set_path(&format!("{base}/api/v1/{suffix}"));
        url
    }

    /// Upload all currently eligible local rows. Progress is authoritative and
    /// is handled first. Catalog and asset queues are intentionally additive:
    /// failures there are reported after progress has been acknowledged and do
    /// not roll progress rows back into the queue.
    pub async fn sync_pending(&self, database: &Mutex<Database>) -> Result<SyncOutcome, SyncError> {
        let game_ids = {
            let database = database
                .lock()
                .map_err(|_| SyncError::Transport("database lock is poisoned".to_owned()))?;
            database.pending_game_ids(Utc::now())?
        };
        let mut outcome = SyncOutcome::default();

        for app_id in game_ids {
            loop {
                let batch = {
                    let database = database.lock().map_err(|_| {
                        SyncError::Transport("database lock is poisoned".to_owned())
                    })?;
                    database.pending_batch(&app_id, MAX_ITEMS, MAX_ITEMS)?
                };
                let Some(batch) = batch else { break };
                let batch = fit_batch(batch)?;
                match self.upload_progress(&batch.payload).await {
                    Ok(result) => {
                        let (session_count, achievement_count) = (
                            batch.session_ids.len() as u64,
                            batch.achievement_keys.len() as u64,
                        );
                        let mut database = database.lock().map_err(|_| {
                            SyncError::Transport("database lock is poisoned".to_owned())
                        })?;
                        database.mark_sync_succeeded(
                            &app_id,
                            &batch.session_ids,
                            &batch.achievement_keys,
                        )?;
                        drop(database);
                        outcome.batches += 1;
                        outcome.sessions += session_count;
                        outcome.achievements += achievement_count;
                        outcome.already_known_sessions += result.sessions.unchanged;
                        outcome.already_known_achievements += result.achievements.unchanged;
                        outcome.inserted_sessions += result.sessions.inserted;
                        outcome.updated_sessions += result.sessions.updated;
                        outcome.inserted_achievements += result.achievements.inserted;
                        outcome.updated_achievements += result.achievements.updated;
                    }
                    Err(failure) => {
                        return Err(self.record_progress_failure(database, &app_id, failure)?);
                    }
                }
            }
        }

        self.sync_catalogs_and_assets(database, &mut outcome)
            .await?;
        Ok(outcome)
    }

    fn record_progress_failure(
        &self,
        database: &Mutex<Database>,
        app_id: &str,
        failure: UploadFailure,
    ) -> Result<SyncError, SyncError> {
        match failure {
            UploadFailure::Retryable {
                message,
                retry_after,
            } => {
                let attempts = {
                    let database = database.lock().map_err(|_| {
                        SyncError::Transport("database lock is poisoned".to_owned())
                    })?;
                    database.sync_attempts(app_id)?
                };
                let delay = retry_after.unwrap_or_else(|| retry_delay(app_id, attempts));
                let retry_at = Utc::now()
                    + Duration::seconds(delay.as_secs().min(MAX_RETRY_SECONDS as u64) as i64);
                let mut database = database
                    .lock()
                    .map_err(|_| SyncError::Transport("database lock is poisoned".to_owned()))?;
                database.mark_sync_retry(app_id, retry_at, &message)?;
                Ok(SyncError::Retryable {
                    app_id: app_id.to_owned(),
                    retry_at,
                    message,
                })
            }
            UploadFailure::Blocked(message) => {
                let mut database = database
                    .lock()
                    .map_err(|_| SyncError::Transport("database lock is poisoned".to_owned()))?;
                database.block_sync(app_id, &message)?;
                Ok(SyncError::Blocked {
                    app_id: app_id.to_owned(),
                    message,
                })
            }
            UploadFailure::Transport(message) => {
                let attempts = {
                    let database = database.lock().map_err(|_| {
                        SyncError::Transport("database lock is poisoned".to_owned())
                    })?;
                    database.sync_attempts(app_id)?
                };
                let delay = retry_delay(app_id, attempts);
                let retry_at = Utc::now()
                    + Duration::seconds(delay.as_secs().min(MAX_RETRY_SECONDS as u64) as i64);
                let mut database = database
                    .lock()
                    .map_err(|_| SyncError::Transport("database lock is poisoned".to_owned()))?;
                database.mark_sync_retry(app_id, retry_at, &message)?;
                Ok(SyncError::Retryable {
                    app_id: app_id.to_owned(),
                    retry_at,
                    message,
                })
            }
        }
    }

    async fn sync_catalogs_and_assets(
        &self,
        database: &Mutex<Database>,
        outcome: &mut SyncOutcome,
    ) -> Result<(), SyncError> {
        let catalogs = {
            let database = database
                .lock()
                .map_err(|_| SyncError::Transport("database lock is poisoned".to_owned()))?;
            database.pending_krollect_catalogs(Utc::now())?
        };
        let mut requested_assets = std::collections::BTreeSet::new();
        for pending in catalogs {
            let hashes = catalog_asset_hashes(&pending.catalog);
            match self.upload_catalog(&pending).await {
                Ok(missing) => {
                    requested_assets.extend(hashes);
                    requested_assets.extend(missing);
                    let mut database = database.lock().map_err(|_| {
                        SyncError::Transport("database lock is poisoned".to_owned())
                    })?;
                    database.mark_krollect_catalog_succeeded(
                        &pending.app_id,
                        &pending.language,
                        &pending.digest,
                    )?;
                    outcome.catalogs += 1;
                }
                Err(failure) => {
                    let message = Self::record_catalog_failure(database, &pending, failure)?;
                    outcome.warnings.push(message);
                }
            }
        }

        let assets = {
            let database = database
                .lock()
                .map_err(|_| SyncError::Transport("database lock is poisoned".to_owned()))?;
            database.pending_krollect_assets(Utc::now())?
        };
        // Include independently queued images as well as hashes returned by a
        // catalog PUT. This lets a retry repair an interrupted catalog-first
        // upload even after the catalog itself was acknowledged.
        requested_assets.extend(assets.iter().map(|asset| asset.sha256.clone()));

        let mut negotiation_succeeded = false;
        if !requested_assets.is_empty() {
            match self.negotiate_missing(&requested_assets).await {
                Ok(missing) => {
                    requested_assets = missing.into_iter().collect();
                    negotiation_succeeded = true;
                }
                Err(error) => {
                    let message = error.message();
                    let mut database = database.lock().map_err(|_| {
                        SyncError::Transport("database lock is poisoned".to_owned())
                    })?;
                    for asset in &assets {
                        let result = match &error {
                            UploadFailure::Blocked(_) => {
                                database.block_krollect_asset(&asset.sha256, &message)
                            }
                            UploadFailure::Retryable { .. } | UploadFailure::Transport(_) => {
                                let delay =
                                    retry_delay_for_failure(&error, &asset.sha256, asset.attempts);
                                let retry_at =
                                    Utc::now() + Duration::seconds(delay.as_secs() as i64);
                                database.mark_krollect_asset_retry(
                                    &asset.sha256,
                                    retry_at,
                                    &message,
                                )
                            }
                        };
                        result?;
                    }
                    outcome
                        .warnings
                        .push(format!("Krollect asset negotiation deferred: {message}"));
                }
            }
        }

        if negotiation_succeeded {
            for asset in &assets {
                if !requested_assets.contains(&asset.sha256) {
                    let mut database = database.lock().map_err(|_| {
                        SyncError::Transport("database lock is poisoned".to_owned())
                    })?;
                    database.mark_krollect_asset_succeeded(&asset.sha256)?;
                    outcome.assets += 1;
                }
            }
        }
        for asset in assets {
            if !negotiation_succeeded || !requested_assets.contains(&asset.sha256) {
                continue;
            }
            match self.upload_asset(&asset).await {
                Ok(()) => {
                    let mut database = database.lock().map_err(|_| {
                        SyncError::Transport("database lock is poisoned".to_owned())
                    })?;
                    database.mark_krollect_asset_succeeded(&asset.sha256)?;
                    outcome.assets += 1;
                }
                Err(failure) => {
                    let message = Self::record_asset_failure(database, &asset, failure)?;
                    outcome.warnings.push(message);
                }
            }
        }
        Ok(())
    }

    fn record_catalog_failure(
        database: &Mutex<Database>,
        pending: &PendingCatalog,
        failure: UploadFailure,
    ) -> Result<String, SyncError> {
        let message = failure.message();
        let delay = retry_delay_for_failure(&failure, &pending.app_id, pending.attempts);
        let mut database = database
            .lock()
            .map_err(|_| SyncError::Transport("database lock is poisoned".to_owned()))?;
        match failure {
            UploadFailure::Blocked(_) => {
                database.block_krollect_catalog(&pending.app_id, &pending.language, &message)?
            }
            UploadFailure::Retryable { .. } | UploadFailure::Transport(_) => {
                let retry_at = Utc::now() + Duration::seconds(delay.as_secs() as i64);
                database.mark_krollect_catalog_retry(
                    &pending.app_id,
                    &pending.language,
                    retry_at,
                    &message,
                )?;
            }
        }
        Ok(format!(
            "Krollect catalog {} / {} was not uploaded: {message}",
            pending.app_id, pending.language
        ))
    }

    fn record_asset_failure(
        database: &Mutex<Database>,
        asset: &PendingAsset,
        failure: UploadFailure,
    ) -> Result<String, SyncError> {
        let message = failure.message();
        let delay = retry_delay_for_failure(&failure, &asset.sha256, asset.attempts);
        let mut database = database
            .lock()
            .map_err(|_| SyncError::Transport("database lock is poisoned".to_owned()))?;
        match failure {
            UploadFailure::Blocked(_) => database.block_krollect_asset(&asset.sha256, &message)?,
            UploadFailure::Retryable { .. } | UploadFailure::Transport(_) => {
                let retry_at = Utc::now() + Duration::seconds(delay.as_secs() as i64);
                database.mark_krollect_asset_retry(&asset.sha256, retry_at, &message)?;
            }
        }
        Ok(format!(
            "Krollect asset {} was not uploaded: {message}",
            asset.sha256
        ))
    }

    async fn upload_progress(
        &self,
        payload: &GameProgressSync,
    ) -> Result<ServerResult, UploadFailure> {
        let body = serde_json::to_vec(payload).map_err(|error| {
            UploadFailure::Transport(format!("could not encode progress payload: {error}"))
        })?;
        if body.len() > MAX_REQUEST_BYTES {
            return Err(UploadFailure::Blocked(
                "sync batch exceeds the 240 KiB client safety limit".to_owned(),
            ));
        }
        let response = self
            .client
            .post(self.route("sync/progress"))
            .bearer_auth(&self.token)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(reqwest::header::CONTENT_ENCODING, "identity")
            .body(body)
            .send()
            .await
            .map_err(|error| UploadFailure::Transport(error.to_string()))?;
        let status = response.status();
        if status.is_success() {
            return response.json::<ServerResult>().await.map_err(|error| {
                UploadFailure::Transport(format!("invalid Krollect progress response: {error}"))
            });
        }
        self.classify_response(status, response).await
    }

    async fn upload_catalog(&self, pending: &PendingCatalog) -> Result<Vec<String>, UploadFailure> {
        if pending.catalog.achievements.len() > MAX_CATALOG_ITEMS {
            return Err(UploadFailure::Blocked(
                "achievement catalog exceeds the 10,000 item limit".to_owned(),
            ));
        }
        let upload = CatalogUpload::from_pending(pending)?;
        let body = serde_json::to_vec(&upload).map_err(|error| {
            UploadFailure::Transport(format!("could not encode catalog payload: {error}"))
        })?;
        if body.len() > 4 * 1024 * 1024 {
            return Err(UploadFailure::Blocked(
                "achievement catalog exceeds the 4 MiB client safety limit".to_owned(),
            ));
        }
        let response = self
            .client
            .put(self.route(&format!(
                "games/{}/{}/catalogs/{}",
                upload.source, pending.app_id, pending.language
            )))
            .bearer_auth(&self.token)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .await
            .map_err(|error| UploadFailure::Transport(error.to_string()))?;
        let status = response.status();
        if status.is_success() {
            let result = response.json::<CatalogResult>().await.map_err(|error| {
                UploadFailure::Transport(format!("invalid Krollect catalog response: {error}"))
            })?;
            return Ok(result.missing_asset_hashes);
        }
        self.classify_response(status, response)
            .await
            .map(|_| Vec::new())
    }

    async fn negotiate_missing(
        &self,
        hashes: &std::collections::BTreeSet<String>,
    ) -> Result<Vec<String>, UploadFailure> {
        let request = MissingAssetsRequest {
            hashes: hashes.iter().cloned().collect(),
        };
        let body = serde_json::to_vec(&request).map_err(|error| {
            UploadFailure::Transport(format!("could not encode asset negotiation: {error}"))
        })?;
        let response = self
            .client
            .post(self.route("assets/missing"))
            .bearer_auth(&self.token)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .await
            .map_err(|error| UploadFailure::Transport(error.to_string()))?;
        let status = response.status();
        if status.is_success() {
            let result = response
                .json::<MissingAssetsResponse>()
                .await
                .map_err(|error| {
                    UploadFailure::Transport(format!("invalid Krollect asset response: {error}"))
                })?;
            return Ok(result.missing_asset_hashes);
        }
        self.classify_response(status, response)
            .await
            .map(|_| Vec::new())
    }

    async fn upload_asset(&self, asset: &PendingAsset) -> Result<(), UploadFailure> {
        let asset_for_read = asset.clone();
        let bytes = tokio::task::spawn_blocking(move || read_validated_asset(&asset_for_read))
            .await
            .map_err(|error| {
                UploadFailure::Transport(format!("asset validation task failed: {error}"))
            })?;
        let bytes = bytes?;
        let response = self
            .client
            .put(self.route(&format!("assets/{}", asset.sha256)))
            .bearer_auth(&self.token)
            .header(reqwest::header::CONTENT_TYPE, &asset.mime_type)
            .body(bytes)
            .send()
            .await
            .map_err(|error| UploadFailure::Transport(error.to_string()))?;
        let status = response.status();
        if status.is_success() {
            return Ok(());
        }
        self.classify_response(status, response).await.map(|_| ())
    }

    async fn classify_response(
        &self,
        status: StatusCode,
        response: reqwest::Response,
    ) -> Result<ServerResult, UploadFailure> {
        let retry_after = parse_retry_after(response.headers().get(reqwest::header::RETRY_AFTER));
        let body = response
            .text()
            .await
            .unwrap_or_else(|_| format!("Krollect returned HTTP {status}"));
        let message = summarize_server_error(status, &body);
        if matches!(
            status,
            StatusCode::TOO_MANY_REQUESTS
                | StatusCode::REQUEST_TIMEOUT
                | StatusCode::BAD_GATEWAY
                | StatusCode::SERVICE_UNAVAILABLE
                | StatusCode::GATEWAY_TIMEOUT
        ) {
            return Err(UploadFailure::Retryable {
                message,
                retry_after,
            });
        }
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(UploadFailure::Blocked(format!(
                "authentication failed (HTTP {status}); update the Krollect token"
            )));
        }
        Err(UploadFailure::Blocked(message))
    }
}

#[derive(Debug, Serialize)]
struct CatalogUpload {
    source: String,
    #[serde(rename = "sourceGameId")]
    source_game_id: String,
    language: String,
    provider: String,
    #[serde(rename = "fetchedAt")]
    fetched_at: DateTime<Utc>,
    completeness: CatalogCompleteness,
    complete: bool,
    #[serde(rename = "contentDigest", skip_serializing_if = "Option::is_none")]
    content_digest: Option<String>,
    achievements: Vec<CatalogAchievementUpload>,
}

#[derive(Debug, Serialize)]
struct CatalogAchievementUpload {
    #[serde(rename = "apiName")]
    api_name: String,
    #[serde(rename = "displayName", skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    hidden: bool,
    #[serde(rename = "rarityPercent", skip_serializing_if = "Option::is_none")]
    rarity_percent: Option<f64>,
    #[serde(
        rename = "unlockedAssetSha256",
        skip_serializing_if = "Option::is_none"
    )]
    unlocked_asset_sha256: Option<String>,
    #[serde(
        rename = "unlockedAssetMimeType",
        skip_serializing_if = "Option::is_none"
    )]
    unlocked_asset_mime_type: Option<String>,
    #[serde(
        rename = "unlockedAssetSourceUrl",
        skip_serializing_if = "Option::is_none"
    )]
    unlocked_asset_source_url: Option<String>,
    #[serde(rename = "lockedAssetSha256", skip_serializing_if = "Option::is_none")]
    locked_asset_sha256: Option<String>,
    #[serde(
        rename = "lockedAssetMimeType",
        skip_serializing_if = "Option::is_none"
    )]
    locked_asset_mime_type: Option<String>,
    #[serde(
        rename = "lockedAssetSourceUrl",
        skip_serializing_if = "Option::is_none"
    )]
    locked_asset_source_url: Option<String>,
}

impl CatalogUpload {
    fn from_pending(pending: &PendingCatalog) -> Result<Self, UploadFailure> {
        if pending.catalog.app_id != pending.app_id || pending.catalog.language != pending.language
        {
            return Err(UploadFailure::Blocked(
                "stored catalog identity does not match its queue entry".to_owned(),
            ));
        }
        let achievements = pending
            .catalog
            .achievements
            .iter()
            .map(|entry| CatalogAchievementUpload {
                api_name: entry.api_name.clone(),
                display_name: entry.display_name.clone(),
                description: entry.description.clone(),
                hidden: entry.hidden,
                rarity_percent: entry.rarity_percent,
                unlocked_asset_sha256: entry
                    .unlocked_asset
                    .as_ref()
                    .and_then(|asset| asset.sha256.clone()),
                unlocked_asset_mime_type: entry
                    .unlocked_asset
                    .as_ref()
                    .and_then(|asset| asset.mime_type.clone()),
                unlocked_asset_source_url: entry
                    .unlocked_asset
                    .as_ref()
                    .and_then(|asset| asset.source_url.as_ref())
                    .map(ToString::to_string),
                locked_asset_sha256: entry
                    .locked_asset
                    .as_ref()
                    .and_then(|asset| asset.sha256.clone()),
                locked_asset_mime_type: entry
                    .locked_asset
                    .as_ref()
                    .and_then(|asset| asset.mime_type.clone()),
                locked_asset_source_url: entry
                    .locked_asset
                    .as_ref()
                    .and_then(|asset| asset.source_url.as_ref())
                    .map(ToString::to_string),
            })
            .collect();
        let upload = Self {
            source: "steam".to_owned(),
            source_game_id: pending.app_id.clone(),
            language: pending.language.clone(),
            provider: pending.catalog.source.as_str().to_owned(),
            fetched_at: pending.catalog.fetched_at,
            complete: pending.catalog.completeness == CatalogCompleteness::Complete,
            completeness: pending.catalog.completeness,
            // Krollect computes the canonical digest from normalized fields.
            // The local queue digest is not sent because it may include paths.
            content_digest: None,
            achievements,
        };
        for entry in &upload.achievements {
            if entry.api_name.is_empty()
                || entry.api_name.len() > 256
                || entry.api_name.chars().any(char::is_control)
            {
                return Err(UploadFailure::Blocked(
                    "catalog contains an invalid achievement key".to_owned(),
                ));
            }
            if entry
                .rarity_percent
                .is_some_and(|rarity| !rarity.is_finite() || !(0.0..=100.0).contains(&rarity))
            {
                return Err(UploadFailure::Blocked(
                    "catalog contains an invalid rarity value".to_owned(),
                ));
            }
            for (hash, mime) in [
                (
                    &entry.unlocked_asset_sha256,
                    &entry.unlocked_asset_mime_type,
                ),
                (&entry.locked_asset_sha256, &entry.locked_asset_mime_type),
            ] {
                match (hash, mime) {
                    (None, None) => {}
                    (Some(hash), Some(mime))
                        if hash.len() == 64
                            && hash.bytes().all(|byte| {
                                byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
                            })
                            && matches!(
                                mime.as_str(),
                                "image/png"
                                    | "image/jpeg"
                                    | "image/webp"
                                    | "image/gif"
                                    | "image/avif"
                            ) => {}
                    _ => {
                        return Err(UploadFailure::Blocked(
                            "catalog contains an invalid achievement asset reference".to_owned(),
                        ))
                    }
                }
            }
        }
        Ok(upload)
    }
}

#[derive(Debug, Default, Deserialize)]
struct CatalogResult {
    #[serde(rename = "missingAssetHashes", default)]
    missing_asset_hashes: Vec<String>,
}

#[derive(Debug, Serialize)]
struct MissingAssetsRequest {
    hashes: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
struct MissingAssetsResponse {
    #[serde(rename = "missingAssetHashes", default)]
    missing_asset_hashes: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
struct ServerCounts {
    #[serde(default)]
    inserted: u64,
    #[serde(default)]
    updated: u64,
    #[serde(default, alias = "alreadyKnown")]
    unchanged: u64,
}

#[derive(Debug, Default, Deserialize)]
struct ServerResult {
    #[serde(default)]
    sessions: ServerCounts,
    #[serde(default)]
    achievements: ServerCounts,
}

#[derive(Debug)]
enum UploadFailure {
    Retryable {
        message: String,
        retry_after: Option<StdDuration>,
    },
    Blocked(String),
    Transport(String),
}

impl UploadFailure {
    fn message(&self) -> String {
        match self {
            Self::Retryable { message, .. } | Self::Blocked(message) | Self::Transport(message) => {
                message.clone()
            }
        }
    }
}

fn config_error_to_sync(error: ConfigError) -> SyncError {
    SyncError::Configuration(error.to_string())
}

fn summarize_server_error(status: StatusCode, body: &str) -> String {
    let body = body.trim();
    let body = if body.len() > 512 { &body[..512] } else { body };
    if body.is_empty() {
        format!("Krollect returned HTTP {status}")
    } else {
        format!("Krollect returned HTTP {status}: {body}")
    }
}

fn parse_retry_after(value: Option<&reqwest::header::HeaderValue>) -> Option<StdDuration> {
    let value = value?.to_str().ok()?.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(StdDuration::from_secs(
            seconds.min(MAX_RETRY_SECONDS as u64),
        ));
    }
    let date = httpdate::parse_http_date(value).ok()?;
    let now = std::time::SystemTime::now();
    Some(
        date.duration_since(now)
            .unwrap_or_default()
            .min(StdDuration::from_secs(MAX_RETRY_SECONDS as u64)),
    )
}

fn retry_delay(app_id: &str, attempts: u32) -> StdDuration {
    let exponent = attempts.min(8);
    let base = 2u64.saturating_pow(exponent + 1);
    let spread = app_id
        .bytes()
        .fold(0u64, |sum, value| sum + u64::from(value))
        % 3;
    StdDuration::from_secs((base + spread).min(MAX_RETRY_SECONDS as u64))
}

fn retry_delay_for_failure(failure: &UploadFailure, key: &str, attempts: u32) -> StdDuration {
    match failure {
        UploadFailure::Retryable {
            retry_after: Some(delay),
            ..
        } => *delay,
        UploadFailure::Retryable {
            retry_after: None, ..
        }
        | UploadFailure::Transport(_) => retry_delay(key, attempts),
        UploadFailure::Blocked(_) => StdDuration::ZERO,
    }
}

fn fit_batch(mut batch: PendingBatch) -> Result<PendingBatch, SyncError> {
    loop {
        let encoded = serde_json::to_vec(&batch.payload).map_err(|error| {
            SyncError::Transport(format!("could not encode sync payload: {error}"))
        })?;
        if encoded.len() <= MAX_REQUEST_BYTES {
            return Ok(batch);
        }
        if batch.payload.sessions.len() >= batch.payload.achievements.len()
            && !batch.payload.sessions.is_empty()
        {
            batch.payload.sessions.pop();
            batch.session_ids.pop();
        } else if !batch.payload.achievements.is_empty() {
            batch.payload.achievements.pop();
            batch.achievement_keys.pop();
        } else {
            return Err(SyncError::Blocked {
                app_id: batch.payload.source_game_id,
                message: "one sync record exceeds the 240 KiB client safety limit".to_owned(),
            });
        }
    }
}

fn catalog_asset_hashes(catalog: &AchievementCatalog) -> std::collections::BTreeSet<String> {
    catalog
        .achievements
        .iter()
        .flat_map(|entry| [&entry.unlocked_asset, &entry.locked_asset])
        .flatten()
        .filter_map(|asset| asset.sha256.clone())
        .collect()
}

fn read_validated_asset(asset: &PendingAsset) -> Result<Vec<u8>, UploadFailure> {
    let metadata =
        fs::symlink_metadata(&asset.local_path).map_err(|error| UploadFailure::Retryable {
            message: format!("could not inspect achievement asset: {error}"),
            retry_after: None,
        })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(UploadFailure::Blocked(
            "achievement asset is not a regular file".to_owned(),
        ));
    }
    if metadata.len() > MAX_ASSET_BYTES as u64 || metadata.len() != asset.byte_length {
        return Err(UploadFailure::Blocked(format!(
            "achievement asset length {} does not match the stored length {}",
            metadata.len(),
            asset.byte_length
        )));
    }
    let bytes = fs::read(&asset.local_path).map_err(|error| UploadFailure::Retryable {
        message: format!("could not read achievement asset: {error}"),
        retry_after: None,
    })?;
    if bytes.len() > MAX_ASSET_BYTES {
        return Err(UploadFailure::Blocked(
            "achievement asset exceeds the 512 KiB limit".to_owned(),
        ));
    }
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let digest = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    if digest != asset.sha256 {
        return Err(UploadFailure::Blocked(
            "achievement asset changed since it was catalogued".to_owned(),
        ));
    }
    let detected = detect_image_mime(&bytes).ok_or_else(|| {
        UploadFailure::Blocked("achievement asset is not a supported image".to_owned())
    })?;
    let supplied = asset.mime_type.split(';').next().unwrap_or_default().trim();
    if supplied != detected {
        return Err(UploadFailure::Blocked(format!(
            "achievement asset MIME type {supplied} does not match {detected} bytes"
        )));
    }
    Ok(bytes)
}

fn detect_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{SyncAchievement, SyncSession};
    use chrono::TimeZone;
    use uuid::Uuid;

    #[test]
    fn retry_after_accepts_seconds_and_caps_extreme_values() {
        let short = reqwest::header::HeaderValue::from_static("12");
        assert_eq!(
            parse_retry_after(Some(&short)),
            Some(StdDuration::from_secs(12))
        );
        let huge = reqwest::header::HeaderValue::from_static("999999");
        assert_eq!(
            parse_retry_after(Some(&huge)),
            Some(StdDuration::from_secs(MAX_RETRY_SECONDS as u64))
        );
    }

    #[test]
    fn retry_backoff_is_bounded_and_spread() {
        assert_eq!(retry_delay("480", 0).as_secs(), 2);
        assert!(retry_delay("480", 99).as_secs() <= MAX_RETRY_SECONDS as u64);
        assert_ne!(retry_delay("480", 1), retry_delay("481", 1));
    }

    #[test]
    fn oversized_batches_are_trimmed_without_losing_alignment() {
        let mut payload = GameProgressSync::new("480".to_owned());
        let session_id = Uuid::new_v4();
        payload.sessions.push(SyncSession {
            session_id,
            duration_seconds: 1,
            ended_at: Utc.with_ymd_and_hms(2026, 9, 9, 0, 0, 0).unwrap(),
        });
        payload.achievements.push(SyncAchievement {
            achievement_key: "A".repeat(MAX_REQUEST_BYTES),
            unlocked_at: None,
        });
        let batch = PendingBatch {
            payload,
            session_ids: vec![session_id],
            achievement_keys: vec!["A".repeat(MAX_REQUEST_BYTES)],
        };
        let fitted = fit_batch(batch).unwrap();
        assert!(fitted.payload.sessions.is_empty());
        assert!(fitted.payload.achievements.is_empty());
        assert!(fitted.session_ids.is_empty());
        assert!(fitted.achievement_keys.is_empty());
    }

    #[test]
    fn client_derives_versioned_krollect_routes() {
        let client = SyncClient::new(
            "https://krollect.example/root/",
            "super-secret-token-that-is-at-least-32-chars",
            false,
        )
        .unwrap();
        assert_eq!(
            client.route("sync/progress").as_str(),
            "https://krollect.example/root/api/v1/sync/progress"
        );
        assert!(!format!("{client:?}").contains("super-secret-token-that-is-at-least-32-chars"));
    }

    #[test]
    fn catalog_payload_never_contains_local_paths() {
        let catalog = AchievementCatalog {
            app_id: "480".to_owned(),
            language: "english".to_owned(),
            source: crate::catalog::CatalogSource::OfficialSteam,
            fetched_at: Utc::now(),
            completeness: CatalogCompleteness::Partial,
            achievements: vec![crate::catalog::AchievementMetadata {
                api_name: "ONE".to_owned(),
                display_name: Some("One".to_owned()),
                description: None,
                hidden: false,
                rarity_percent: None,
                unlocked_asset: Some(crate::catalog::AchievementAssetRef {
                    sha256: Some("a".repeat(64)),
                    mime_type: Some("image/png".to_owned()),
                    source_url: None,
                    local_path: Some("/secret/path/image.png".into()),
                }),
                locked_asset: None,
            }],
        };
        let pending = PendingCatalog {
            app_id: "480".to_owned(),
            language: "english".to_owned(),
            digest: "b".repeat(64),
            attempts: 0,
            catalog,
        };
        let json = serde_json::to_string(&CatalogUpload::from_pending(&pending).unwrap()).unwrap();
        assert!(!json.contains("/secret/path"));
        assert!(json.contains("unlockedAssetSha256"));
    }
}
