use crate::config::{validate_api_url, ConfigError};
use crate::db::{Database, DatabaseError, PendingBatch};
use crate::models::GameProgressSync;
use chrono::{DateTime, Duration, Utc};
use reqwest::StatusCode;
use serde::Deserialize;
use std::sync::Mutex;
use std::time::Duration as StdDuration;
use thiserror::Error;
use url::Url;

const MAX_REQUEST_BYTES: usize = 240 * 1024;
const MAX_ITEMS: usize = 100;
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
}

#[derive(Clone)]
pub struct SyncClient {
    endpoint: Url,
    token: String,
    client: reqwest::Client,
}

impl std::fmt::Debug for SyncClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SyncClient")
            .field("endpoint", &self.endpoint)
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
        let endpoint = validate_api_url(endpoint.as_ref(), allow_insecure_http)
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
            endpoint,
            token,
            client,
        })
    }

    pub fn endpoint(&self) -> &Url {
        &self.endpoint
    }

    /// Upload all currently eligible local rows.  Rows are written before
    /// this method is called, and successful acknowledgement is persisted
    /// only after the exact payload is accepted by Kronoir, making retries
    /// safe across process crashes.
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
                let response = self.upload(&batch.payload).await;
                match response {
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
                        outcome.already_known_sessions += result.sessions.already_known;
                        outcome.already_known_achievements += result.achievements.already_known;
                    }
                    Err(failure) => {
                        let error = match failure {
                            UploadFailure::Retryable {
                                message,
                                retry_after,
                            } => {
                                let attempts = {
                                    let database = database.lock().map_err(|_| {
                                        SyncError::Transport("database lock is poisoned".to_owned())
                                    })?;
                                    database.sync_attempts(&app_id)?
                                };
                                let delay =
                                    retry_after.unwrap_or_else(|| retry_delay(&app_id, attempts));
                                let retry_at = Utc::now()
                                    + Duration::seconds(
                                        delay.as_secs().min(MAX_RETRY_SECONDS as u64) as i64,
                                    );
                                let mut database = database.lock().map_err(|_| {
                                    SyncError::Transport("database lock is poisoned".to_owned())
                                })?;
                                database.mark_sync_retry(&app_id, retry_at, &message)?;
                                SyncError::Retryable {
                                    app_id: app_id.clone(),
                                    retry_at,
                                    message,
                                }
                            }
                            UploadFailure::Blocked(message) => {
                                let mut database = database.lock().map_err(|_| {
                                    SyncError::Transport("database lock is poisoned".to_owned())
                                })?;
                                database.block_sync(&app_id, &message)?;
                                SyncError::Blocked {
                                    app_id: app_id.clone(),
                                    message,
                                }
                            }
                            UploadFailure::Transport(message) => {
                                let attempts = {
                                    let database = database.lock().map_err(|_| {
                                        SyncError::Transport("database lock is poisoned".to_owned())
                                    })?;
                                    database.sync_attempts(&app_id)?
                                };
                                let delay = retry_delay(&app_id, attempts);
                                let retry_at = Utc::now()
                                    + Duration::seconds(
                                        delay.as_secs().min(MAX_RETRY_SECONDS as u64) as i64,
                                    );
                                let mut database = database.lock().map_err(|_| {
                                    SyncError::Transport("database lock is poisoned".to_owned())
                                })?;
                                database.mark_sync_retry(&app_id, retry_at, &message)?;
                                SyncError::Retryable {
                                    app_id: app_id.clone(),
                                    retry_at,
                                    message,
                                }
                            }
                        };
                        return Err(error);
                    }
                }
            }
        }
        Ok(outcome)
    }

    async fn upload(&self, payload: &GameProgressSync) -> Result<ServerResult, UploadFailure> {
        let body = serde_json::to_vec(payload).map_err(|error| {
            UploadFailure::Transport(format!("could not encode payload: {error}"))
        })?;
        if body.len() > MAX_REQUEST_BYTES {
            return Err(UploadFailure::Blocked(
                "sync batch exceeds the 240 KiB client safety limit".to_owned(),
            ));
        }
        let response = self
            .client
            .post(self.endpoint.clone())
            .bearer_auth(&self.token)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(reqwest::header::CONTENT_ENCODING, "identity")
            .body(body)
            .send()
            .await
            .map_err(|error| UploadFailure::Transport(error.to_string()))?;
        let status = response.status();
        if status == StatusCode::OK {
            return response.json::<ServerResult>().await.map_err(|error| {
                UploadFailure::Transport(format!("invalid sync response: {error}"))
            });
        }
        let retry_after = parse_retry_after(response.headers().get(reqwest::header::RETRY_AFTER));
        let message = response
            .text()
            .await
            .unwrap_or_else(|_| format!("Kronoir returned HTTP {status}"));
        if matches!(
            status,
            StatusCode::TOO_MANY_REQUESTS
                | StatusCode::REQUEST_TIMEOUT
                | StatusCode::BAD_GATEWAY
                | StatusCode::SERVICE_UNAVAILABLE
                | StatusCode::GATEWAY_TIMEOUT
        ) {
            return Err(UploadFailure::Retryable {
                message: summarize_server_error(status, &message),
                retry_after,
            });
        }
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(UploadFailure::Blocked(format!(
                "authentication failed (HTTP {status}); update the Kronoir token"
            )));
        }
        Err(UploadFailure::Blocked(summarize_server_error(
            status, &message,
        )))
    }
}

#[derive(Debug, Deserialize)]
struct ServerCounts {
    #[serde(rename = "inserted")]
    _inserted: u64,
    #[serde(rename = "alreadyKnown")]
    already_known: u64,
}

#[derive(Debug, Deserialize)]
struct ServerResult {
    sessions: ServerCounts,
    achievements: ServerCounts,
}

enum UploadFailure {
    Retryable {
        message: String,
        retry_after: Option<StdDuration>,
    },
    Blocked(String),
    Transport(String),
}

fn config_error_to_sync(error: ConfigError) -> SyncError {
    SyncError::Configuration(error.to_string())
}

fn summarize_server_error(status: StatusCode, body: &str) -> String {
    let body = body.trim();
    let body = if body.len() > 512 { &body[..512] } else { body };
    if body.is_empty() {
        format!("Kronoir returned HTTP {status}")
    } else {
        format!("Kronoir returned HTTP {status}: {body}")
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
    // A tiny stable per-game spread prevents several games failing together
    // from retrying on exactly the same second without adding a PRNG.
    let spread = app_id
        .bytes()
        .fold(0u64, |sum, value| sum + u64::from(value))
        % 3;
    StdDuration::from_secs((base + spread).min(MAX_RETRY_SECONDS as u64))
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
    fn client_debug_never_prints_token() {
        let client = SyncClient::new(
            "https://kronoir.example/api/v1/game-sync",
            "super-secret-token-that-is-at-least-32-chars",
            false,
        )
        .unwrap();
        let debug = format!("{client:?}");
        assert!(!debug.contains("super-secret-token-that-is-at-least-32-chars"));
        assert!(debug.contains("<redacted>"));
    }
}
