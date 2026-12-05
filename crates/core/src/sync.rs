use crate::Timestamp;
use crate::catalog::CatalogCompleteness;
use crate::config::{ConfigError, validate_api_url};
use crate::db::{Database, DatabaseError, PendingBatch, PendingCatalog};
use crate::models::GameProgressSync;
use futures_util::StreamExt;
use reqwest::StatusCode;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::time::Duration as StdDuration;
use thiserror::Error;
use url::Url;

const MAX_REQUEST_BYTES: usize = 240 * 1024;
const MAX_ITEMS: usize = 100;
const MAX_CATALOG_ITEMS: usize = 10_000;
const MAX_RETRY_SECONDS: i64 = 15 * 60;
/// Largest Krollect response body read into memory.  Real responses are a few
/// hundred bytes; the cap only bounds a misbehaving or hostile server.
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

#[derive(Debug, Error)]
pub enum SyncError {
    #[error("sync configuration is invalid: {0}")]
    Configuration(String),
    #[error("sync transport failed: {0}")]
    Transport(String),
    #[error("sync for game {app_id} should be retried at {retry_at}: {message}")]
    Retryable {
        app_id: String,
        retry_at: Timestamp,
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
            .redirect(reqwest::redirect::Policy::none())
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

    /// Authenticate with the ingest API without creating or uploading data.
    pub async fn test_connection(&self) -> Result<(), SyncError> {
        let response = self
            .client
            .post(self.route("assets/missing"))
            .bearer_auth(&self.token)
            .json(&serde_json::json!({ "hashes": [] }))
            .send()
            .await
            .map_err(|error| SyncError::Transport(error.without_url().to_string()))?;
        let status = response.status();
        if !status.is_success() {
            let message = match status {
                StatusCode::UNAUTHORIZED => "authentication failed; check the API token",
                StatusCode::FORBIDDEN => "the API token does not allow syncing",
                _ => "the Krollect connection test failed",
            };
            // Do not echo arbitrary response bodies that could contain secrets.
            return Err(SyncError::Transport(format!("{message} (HTTP {status})")));
        }
        #[derive(Deserialize)]
        struct ProbeResponse {
            #[serde(rename = "missingAssetHashes")]
            missing: Vec<String>,
        }
        let result = read_json::<ProbeResponse>(response).await.map_err(|_| {
            SyncError::Transport("the server returned an invalid Krollect response".to_owned())
        })?;
        if !result.missing.is_empty() {
            return Err(SyncError::Transport(
                "the server returned an invalid Krollect response".to_owned(),
            ));
        }
        Ok(())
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
            database.pending_game_ids(Timestamp::now())?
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
                            &batch.payload.achievements,
                        )?;
                        database
                            .record_krollect_contact(self.base_url.as_str(), Timestamp::now())?;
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
                let retry_at = Timestamp::now()
                    + time::Duration::seconds(delay.as_secs().min(MAX_RETRY_SECONDS as u64) as i64);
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
                let retry_at = Timestamp::now()
                    + time::Duration::seconds(delay.as_secs().min(MAX_RETRY_SECONDS as u64) as i64);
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
            database.pending_krollect_catalogs(Timestamp::now())?
        };
        for pending in catalogs {
            match self.upload_catalog(&pending).await {
                Ok(_) => {
                    let mut database = database.lock().map_err(|_| {
                        SyncError::Transport("database lock is poisoned".to_owned())
                    })?;
                    database.mark_krollect_catalog_succeeded(
                        &pending.app_id,
                        &pending.language,
                        &pending.digest,
                    )?;
                    database.record_krollect_contact(self.base_url.as_str(), Timestamp::now())?;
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
            database.pending_krollect_assets(Timestamp::now())?
        };
        // Krollect catalogs are URL-only. Retire queues created by older
        // Krotrek versions without negotiating or uploading local bytes.
        for asset in assets {
            let mut database = database
                .lock()
                .map_err(|_| SyncError::Transport("database lock is poisoned".to_owned()))?;
            database.mark_krollect_asset_succeeded(&asset.sha256)?;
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
                let retry_at = Timestamp::now() + time::Duration::seconds(delay.as_secs() as i64);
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
            return read_json::<ServerResult>(response).await.map_err(|error| {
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
            let result = read_json::<CatalogResult>(response)
                .await
                .map_err(|error| {
                    UploadFailure::Transport(format!("invalid Krollect catalog response: {error}"))
                })?;
            return Ok(result.missing_asset_hashes);
        }
        self.classify_response(status, response)
            .await
            .map(|_| Vec::new())
    }

    async fn classify_response(
        &self,
        status: StatusCode,
        response: reqwest::Response,
    ) -> Result<ServerResult, UploadFailure> {
        let retry_after = parse_retry_after(response.headers().get(reqwest::header::RETRY_AFTER));
        let body = read_limited(response)
            .await
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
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
    fetched_at: Timestamp,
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
        rename = "unlockedAssetSourceUrl",
        skip_serializing_if = "Option::is_none"
    )]
    unlocked_asset_source_url: Option<String>,
    #[serde(
        rename = "unlockedAssetIdentifier",
        skip_serializing_if = "Option::is_none"
    )]
    unlocked_asset_identifier: Option<String>,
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
                unlocked_asset_source_url: entry
                    .unlocked_asset
                    .as_ref()
                    .and_then(|asset| asset.source_url.as_ref())
                    .map(ToString::to_string),
                unlocked_asset_identifier: entry
                    .unlocked_asset
                    .as_ref()
                    .and_then(|asset| asset.source_url.as_ref())
                    .and_then(source_asset_identifier),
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
        }
        Ok(upload)
    }
}

fn source_asset_identifier(url: &Url) -> Option<String> {
    let value = url.path_segments()?.next_back()?;
    let (stem, extension) = value.rsplit_once('.')?;
    let valid = !stem.is_empty()
        && stem.len() <= 128
        && stem
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        && matches!(
            extension.to_ascii_lowercase().as_str(),
            "jpg" | "jpeg" | "png"
        );
    valid.then(|| value.to_owned())
}

#[derive(Debug, Default, Deserialize)]
struct CatalogResult {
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

/// Read a response body, refusing more than [`MAX_RESPONSE_BYTES`].
async fn read_limited(response: reqwest::Response) -> Result<Vec<u8>, String> {
    let too_large = || format!("response exceeds {MAX_RESPONSE_BYTES} bytes");
    if response
        .content_length()
        .is_some_and(|length| length > MAX_RESPONSE_BYTES as u64)
    {
        return Err(too_large());
    }
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| error.without_url().to_string())?;
        if body.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            return Err(too_large());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

async fn read_json<T: DeserializeOwned>(response: reqwest::Response) -> Result<T, String> {
    let body = read_limited(response).await?;
    serde_json::from_slice(&body).map_err(|error| error.to_string())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::AchievementCatalog;
    use crate::models::{SyncAchievement, SyncSession};
    use uuid::Uuid;

    async fn probe_server(
        status: &'static str,
        body: &'static str,
        extra_headers: &'static str,
    ) -> (String, tokio::task::JoinHandle<String>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/root", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            loop {
                let count = stream.read(&mut buffer).await.unwrap();
                assert!(count > 0);
                request.extend_from_slice(&buffer[..count]);
                let text = String::from_utf8_lossy(&request);
                if let Some((headers, body)) = text.split_once("\r\n\r\n") {
                    let length = headers
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length: ")
                                .and_then(|length| length.parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if body.len() >= length {
                        break;
                    }
                }
            }
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{extra_headers}\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
            String::from_utf8(request).unwrap()
        });
        (endpoint, task)
    }

    #[tokio::test]
    async fn oversized_responses_are_refused_with_or_without_length() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for declare_length in [true, false] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut buffer = [0; 1024];
                let _ = stream.read(&mut buffer).await.unwrap();
                let body = vec![b' '; MAX_RESPONSE_BYTES + 1];
                let length = if declare_length {
                    format!("Content-Length: {}\r\n", body.len())
                } else {
                    String::new()
                };
                let head = format!("HTTP/1.1 200 OK\r\n{length}Connection: close\r\n\r\n");
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(&body).await;
            });
            let response = reqwest::get(&url).await.unwrap();
            let error = read_limited(response).await.unwrap_err();
            assert!(error.contains("exceeds"), "{error}");
            server.abort();
        }
    }

    #[tokio::test]
    async fn connection_probe_authenticates_without_uploading_progress() {
        let (endpoint, server) = probe_server("200 OK", r#"{"missingAssetHashes":[]}"#, "").await;
        let client =
            SyncClient::new(&endpoint, "test-token-with-at-least-32-characters", true).unwrap();
        client.test_connection().await.unwrap();
        let request = server.await.unwrap();
        assert!(request.starts_with("POST /root/api/v1/assets/missing HTTP/1.1"));
        assert!(request.contains("authorization: Bearer test-token-with-at-least-32-characters"));
        assert!(request.ends_with(r#"{"hashes":[]}"#));
    }

    #[tokio::test]
    async fn connection_probe_rejects_auth_errors_redirects_and_non_krollect_responses() {
        for (status, body, headers, expected) in [
            (
                "401 Unauthorized",
                "echoed-secret",
                "",
                "authentication failed",
            ),
            (
                "403 Forbidden",
                "echoed-secret",
                "",
                "does not allow syncing",
            ),
            ("500 Internal Server Error", "echoed-secret", "", "HTTP 500"),
            (
                "302 Found",
                "echoed-secret",
                "Location: /login\r\n",
                "HTTP 302",
            ),
            (
                "200 OK",
                r#"{"missing":[]}"#,
                "",
                "invalid Krollect response",
            ),
            (
                "200 OK",
                "<html>login</html>",
                "",
                "invalid Krollect response",
            ),
            (
                "200 OK",
                r#"{"missingAssetHashes":["unexpected"]}"#,
                "",
                "invalid Krollect response",
            ),
        ] {
            let (endpoint, server) = probe_server(status, body, headers).await;
            let client =
                SyncClient::new(endpoint, "test-token-with-at-least-32-characters", true).unwrap();
            let error = client.test_connection().await.unwrap_err().to_string();
            assert!(error.contains(expected), "{error}");
            assert!(!error.contains("echoed-secret"));
            server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn idle_sync_does_not_record_a_successful_connection() {
        let client = SyncClient::new(
            "http://127.0.0.1:1",
            "test-token-with-at-least-32-characters",
            true,
        )
        .unwrap();
        let database = Mutex::new(Database::open_in_memory().unwrap());
        assert_eq!(
            client.sync_pending(&database).await.unwrap(),
            SyncOutcome::default()
        );
        assert!(
            database
                .lock()
                .unwrap()
                .last_krollect_contact(client.endpoint().as_str())
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn only_acknowledged_catalog_uploads_record_contact() {
        for (status, body, succeeded) in [
            ("401 Unauthorized", "", false),
            ("200 OK", r#"{"missingAssetHashes":[]}"#, true),
        ] {
            let (endpoint, server) = probe_server(status, body, "").await;
            let client =
                SyncClient::new(endpoint, "test-token-with-at-least-32-characters", true).unwrap();
            let mut db = Database::open_in_memory().unwrap();
            db.upsert_achievement_catalog(&AchievementCatalog {
                app_id: "480".to_owned(),
                language: "english".to_owned(),
                source: crate::catalog::CatalogSource::OfficialSteam,
                fetched_at: Timestamp::now(),
                completeness: CatalogCompleteness::Partial,
                achievements: vec![crate::catalog::AchievementMetadata {
                    api_name: "ONE".to_owned(),
                    display_name: None,
                    description: None,
                    hidden: false,
                    rarity_percent: None,
                    unlocked_asset: None,
                    locked_asset: None,
                }],
            })
            .unwrap();
            let database = Mutex::new(db);
            let outcome = client.sync_pending(&database).await.unwrap();
            assert_eq!(outcome.catalogs, u64::from(succeeded));
            assert_eq!(
                database
                    .lock()
                    .unwrap()
                    .last_krollect_contact(client.endpoint().as_str())
                    .unwrap()
                    .is_some(),
                succeeded
            );
            let request = server.await.unwrap();
            assert!(
                request.starts_with("PUT /root/api/v1/games/steam/480/catalogs/english HTTP/1.1")
            );
        }
    }

    #[tokio::test]
    async fn connection_probe_reports_an_unreachable_server() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let client =
            SyncClient::new(endpoint, "test-token-with-at-least-32-characters", true).unwrap();
        assert!(matches!(
            client.test_connection().await,
            Err(SyncError::Transport(_))
        ));
    }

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
            ended_at: Timestamp::parse_rfc3339("2026-09-09T00:00:00Z").unwrap(),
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
            fetched_at: Timestamp::now(),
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
                    source_url: Some(
                        "https://cdn.cloudflare.steamstatic.com/steamcommunity/public/images/apps/480/winner.jpg"
                            .parse()
                            .unwrap(),
                    ),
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
        assert!(!json.contains("unlockedAssetSha256"));
        assert!(!json.contains("unlockedAssetMimeType"));
        assert!(json.contains("unlockedAssetSourceUrl"));
        assert!(json.contains("unlockedAssetIdentifier"));
        assert!(json.contains("winner.jpg"));
    }
}
