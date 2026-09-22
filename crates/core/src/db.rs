use crate::catalog::{AchievementCatalog, CatalogCompleteness};
use crate::models::{
    AchievementObservation, AchievementParserKind, AchievementUnlock, ActiveSession,
    CompletedSession, GameProfile, GameProgressSync, SteamAppId, SyncAchievement, SyncSession,
    SyncState, SyncStatus,
};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, ErrorCode, OptionalExtension, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::convert::TryFrom;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration as StdDuration, Instant};
use thiserror::Error;
use uuid::Uuid;

const SCHEMA_VERSION: i32 = 4;

#[derive(Debug, Error)]
pub enum DatabaseError {
    #[error("database operation failed: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("database directory could not be created: {0}")]
    Io(#[from] std::io::Error),
    #[error("stored timestamp is invalid: {0}")]
    Timestamp(String),
    #[error("stored UUID is invalid: {0}")]
    Uuid(String),
    #[error("stored profile is invalid: {0}")]
    Profile(String),
    #[error("value is outside SQLite's integer range")]
    IntegerRange,
}

#[derive(Debug, Clone)]
pub struct StoredProfile {
    pub profile: GameProfile,
    pub initial_scan_done: bool,
}

#[derive(Debug, Clone)]
pub struct PendingBatch {
    pub payload: GameProgressSync,
    pub session_ids: Vec<Uuid>,
    pub achievement_keys: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct PendingCatalog {
    pub app_id: SteamAppId,
    pub language: String,
    pub digest: String,
    pub attempts: u32,
    pub catalog: AchievementCatalog,
}

#[derive(Debug, Clone)]
pub struct PendingAsset {
    pub sha256: String,
    pub mime_type: String,
    pub byte_length: u64,
    pub local_path: PathBuf,
    pub attempts: u32,
}

#[derive(Debug)]
pub struct Database {
    conn: Connection,
}

impl Database {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, DatabaseError> {
        if let Some(parent) = path.as_ref().parent() {
            fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(StdDuration::from_secs(5))?;
        let mut database = Self { conn };
        database.configure()?;
        database.migrate()?;
        Ok(database)
    }

    pub fn open_in_memory() -> Result<Self, DatabaseError> {
        let conn = Connection::open_in_memory()?;
        conn.busy_timeout(StdDuration::from_secs(5))?;
        let mut database = Self { conn };
        database.configure()?;
        database.migrate()?;
        Ok(database)
    }

    fn configure(&self) -> Result<(), DatabaseError> {
        self.conn.execute_batch(
            "PRAGMA busy_timeout = 5000;
             PRAGMA foreign_keys = ON;",
        )?;
        let deadline = Instant::now() + StdDuration::from_secs(5);
        loop {
            match self.conn.pragma_update(None, "journal_mode", "WAL") {
                Ok(()) => break,
                Err(rusqlite::Error::SqliteFailure(error, _))
                    if matches!(
                        error.code,
                        ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked
                    ) && Instant::now() < deadline =>
                {
                    std::thread::sleep(StdDuration::from_millis(10));
                }
                Err(error) => return Err(error.into()),
            }
        }
        self.conn.pragma_update(None, "synchronous", "NORMAL")?;
        Ok(())
    }

    fn migrate(&mut self) -> Result<(), DatabaseError> {
        // The UI may open a short-lived connection for achievement metadata
        // while the daemon owns its normal long-lived connection. Serialize
        // migrations and re-read the version under the write lock so neither
        // process can observe or attempt a partially-created schema.
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i32 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(DatabaseError::Profile(format!(
                "database schema {version} is newer than this client supports"
            )));
        }
        if version == 0 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS profiles (
                   id TEXT PRIMARY KEY NOT NULL,
                   app_id TEXT NOT NULL UNIQUE,
                   display_name TEXT NOT NULL,
                   enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
                   notifications_enabled INTEGER NOT NULL DEFAULT 1 CHECK (notifications_enabled IN (0, 1)),
                   parser TEXT NOT NULL,
                   definition_path TEXT,
                   runtime_state_path TEXT NOT NULL,
                   initial_scan_done INTEGER NOT NULL DEFAULT 0 CHECK (initial_scan_done IN (0, 1)),
                   created_at TEXT NOT NULL,
                   updated_at TEXT NOT NULL
                 );

                 CREATE TABLE IF NOT EXISTS process_matchers (
                   id INTEGER PRIMARY KEY AUTOINCREMENT,
                   profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
                   executable TEXT NOT NULL,
                   path_prefix TEXT,
                   wine_prefix TEXT,
                   command_line_suffix TEXT
                 );
                 CREATE INDEX IF NOT EXISTS process_matchers_profile_idx
                   ON process_matchers(profile_id);

                 CREATE TABLE IF NOT EXISTS achievement_sources (
                   id INTEGER PRIMARY KEY AUTOINCREMENT,
                   profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
                   kind TEXT NOT NULL,
                   state_path TEXT NOT NULL,
                   definition_path TEXT
                 );
                 CREATE INDEX IF NOT EXISTS achievement_sources_profile_idx
                   ON achievement_sources(profile_id);

                 CREATE TABLE IF NOT EXISTS discovery_roots (
                   id INTEGER PRIMARY KEY AUTOINCREMENT,
                   profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
                   path TEXT NOT NULL
                 );
                 CREATE INDEX IF NOT EXISTS discovery_roots_profile_idx
                   ON discovery_roots(profile_id);

                 CREATE TABLE IF NOT EXISTS active_sessions (
                   session_id TEXT PRIMARY KEY NOT NULL,
                   profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
                   app_id TEXT NOT NULL,
                   started_at TEXT NOT NULL,
                   last_checkpoint_at TEXT NOT NULL,
                   duration_seconds INTEGER NOT NULL CHECK (duration_seconds >= 0)
                 );
                 CREATE INDEX IF NOT EXISTS active_sessions_profile_idx
                   ON active_sessions(profile_id);

                 CREATE TABLE IF NOT EXISTS completed_sessions (
                   session_id TEXT PRIMARY KEY NOT NULL,
                   profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
                   app_id TEXT NOT NULL,
                   duration_seconds INTEGER NOT NULL CHECK (duration_seconds >= 0),
                   ended_at TEXT NOT NULL,
                   synced INTEGER NOT NULL DEFAULT 0 CHECK (synced IN (0, 1)),
                   created_at TEXT NOT NULL
                 );
                 CREATE INDEX IF NOT EXISTS completed_sessions_pending_idx
                   ON completed_sessions(app_id, synced, ended_at);

                 CREATE TABLE IF NOT EXISTS achievement_observations (
                   profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
                   app_id TEXT NOT NULL,
                   achievement_key TEXT NOT NULL,
                   unlocked INTEGER NOT NULL DEFAULT 0 CHECK (unlocked IN (0, 1)),
                   unlocked_at TEXT,
                   first_seen_at TEXT NOT NULL,
                   notified INTEGER NOT NULL DEFAULT 0 CHECK (notified IN (0, 1)),
                   synced INTEGER NOT NULL DEFAULT 0 CHECK (synced IN (0, 1)),
                   PRIMARY KEY(profile_id, achievement_key)
                 );
                 CREATE INDEX IF NOT EXISTS achievement_observations_pending_idx
                   ON achievement_observations(app_id, unlocked, synced, achievement_key);

                 CREATE TABLE IF NOT EXISTS source_fingerprints (
                   profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
                   source_path TEXT NOT NULL,
                   fingerprint TEXT NOT NULL,
                   last_read_at TEXT NOT NULL,
                   last_error TEXT,
                   PRIMARY KEY(profile_id, source_path)
                 );

                 CREATE TABLE IF NOT EXISTS sync_state (
                   source_game_id TEXT PRIMARY KEY NOT NULL,
                   state TEXT NOT NULL DEFAULT 'idle',
                   attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
                   next_attempt_at TEXT,
                   last_error TEXT
                 );",
            )?;
        }
        if version < 2 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS achievement_assets (
                   sha256 TEXT PRIMARY KEY NOT NULL,
                   mime_type TEXT NOT NULL,
                   byte_length INTEGER NOT NULL CHECK (byte_length >= 0),
                   local_path TEXT NOT NULL,
                   source_url TEXT,
                   created_at TEXT NOT NULL
                 );

                 CREATE TABLE IF NOT EXISTS achievement_catalogs (
                   app_id TEXT NOT NULL,
                   language TEXT NOT NULL,
                   source TEXT NOT NULL,
                   completeness TEXT NOT NULL,
                   fetched_at TEXT NOT NULL,
                   last_successful_refresh_at TEXT,
                   catalog_json TEXT NOT NULL,
                   PRIMARY KEY(app_id, language)
                 );

                 CREATE TABLE IF NOT EXISTS achievement_definitions (
                   app_id TEXT NOT NULL,
                   language TEXT NOT NULL,
                   achievement_key TEXT NOT NULL,
                   display_name TEXT NOT NULL,
                   description TEXT NOT NULL,
                   hidden INTEGER NOT NULL CHECK (hidden IN (0, 1)),
                   rarity_percent REAL,
                   unlocked_asset_sha256 TEXT REFERENCES achievement_assets(sha256),
                   locked_asset_sha256 TEXT REFERENCES achievement_assets(sha256),
                   PRIMARY KEY(app_id, language, achievement_key),
                   FOREIGN KEY(app_id, language)
                     REFERENCES achievement_catalogs(app_id, language)
                     ON DELETE CASCADE
                 );
                 CREATE INDEX IF NOT EXISTS achievement_definitions_assets_idx
                   ON achievement_definitions(unlocked_asset_sha256, locked_asset_sha256);

                 CREATE TABLE IF NOT EXISTS achievement_generation_history (
                   id TEXT PRIMARY KEY NOT NULL,
                   app_id TEXT NOT NULL,
                   emulator_family TEXT NOT NULL,
                   target_path TEXT NOT NULL,
                   backup_path TEXT,
                   report_json TEXT NOT NULL,
                   created_at TEXT NOT NULL
                 );
                 CREATE INDEX IF NOT EXISTS achievement_generation_history_app_idx
                   ON achievement_generation_history(app_id, created_at);",
            )?;
        }
        if version < 3 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS krollect_catalog_sync (
                   app_id TEXT NOT NULL,
                   language TEXT NOT NULL,
                   digest TEXT NOT NULL,
                   state TEXT NOT NULL DEFAULT 'idle',
                   attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
                   next_attempt_at TEXT,
                   last_error TEXT,
                   PRIMARY KEY(app_id, language),
                   FOREIGN KEY(app_id, language)
                     REFERENCES achievement_catalogs(app_id, language)
                     ON DELETE CASCADE
                 );

                 CREATE TABLE IF NOT EXISTS krollect_asset_sync (
                   sha256 TEXT PRIMARY KEY NOT NULL,
                   state TEXT NOT NULL DEFAULT 'idle',
                   attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
                   next_attempt_at TEXT,
                   last_error TEXT,
                   FOREIGN KEY(sha256) REFERENCES achievement_assets(sha256)
                     ON DELETE CASCADE
                 );
                 CREATE INDEX IF NOT EXISTS krollect_catalog_sync_due_idx
                   ON krollect_catalog_sync(state, next_attempt_at);
                 CREATE INDEX IF NOT EXISTS krollect_asset_sync_due_idx
                   ON krollect_asset_sync(state, next_attempt_at);",
            )?;
        }
        if version < 4 {
            // Version 3 introduced the independent Krollect queues but did
            // not enqueue catalogs and assets that were already stored. Keep
            // the migration transactional so the scheduler never observes a
            // partially backfilled queue.
            let catalogs = {
                let mut statement = tx.prepare(
                    "SELECT app_id, language, catalog_json
                       FROM achievement_catalogs
                      ORDER BY app_id, language",
                )?;
                let rows = statement
                    .query_map([], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                rows
            };
            for (app_id, language, json) in catalogs {
                tx.execute(
                    "INSERT INTO krollect_catalog_sync
                       (app_id, language, digest, state, attempts, next_attempt_at, last_error)
                     VALUES (?1, ?2, ?3, 'pending', 0, NULL, NULL)
                     ON CONFLICT(app_id, language) DO NOTHING",
                    params![app_id, language, digest_bytes(json.as_bytes())],
                )?;
            }
            tx.execute_batch(
                "INSERT INTO krollect_asset_sync
                   (sha256, state, attempts, next_attempt_at, last_error)
                 SELECT sha256, 'pending', 0, NULL, NULL
                   FROM achievement_assets
                  WHERE true
                 ON CONFLICT(sha256) DO NOTHING;",
            )?;
        }
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        tx.commit()?;
        Ok(())
    }

    pub fn schema_version(&self) -> Result<i32, DatabaseError> {
        Ok(self
            .conn
            .pragma_query_value(None, "user_version", |row| row.get(0))?)
    }

    /// Record a completed or failed on-demand emulator installation without
    /// coupling the existing progress-sync payload to local filesystem data.
    pub fn record_achievement_generation(
        &mut self,
        app_id: &str,
        emulator_family: &str,
        target_path: &Path,
        backup_path: Option<&Path>,
        report_json: &str,
    ) -> Result<Uuid, DatabaseError> {
        crate::models::canonical_steam_app_id(app_id)
            .map_err(|error| DatabaseError::Profile(error.to_string()))?;
        let id = Uuid::new_v4();
        self.conn.execute(
            "INSERT INTO achievement_generation_history
               (id, app_id, emulator_family, target_path, backup_path, report_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                id.to_string(),
                app_id,
                emulator_family,
                path_string(target_path),
                backup_path.map(path_string),
                report_json,
                Utc::now().to_rfc3339(),
            ],
        )?;
        Ok(id)
    }

    /// Load the last durable catalog revision for offline regeneration.
    pub fn achievement_catalog(
        &self,
        app_id: &str,
        language: &str,
    ) -> Result<Option<AchievementCatalog>, DatabaseError> {
        let json = self
            .conn
            .query_row(
                "SELECT catalog_json FROM achievement_catalogs
                   WHERE app_id = ?1 AND language = ?2",
                params![app_id, language],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        json.map(|json| {
            serde_json::from_str(&json).map_err(|error| {
                DatabaseError::Profile(format!("stored catalog is invalid: {error}"))
            })
        })
        .transpose()
    }

    /// Locate the durable unlocked image and its retained public source for
    /// notifications. The URL remains available even when the cached file was
    /// removed, allowing the daemon to rebuild the local cache on demand.
    pub fn achievement_notification_asset(
        &self,
        app_id: &str,
        achievement_key: &str,
    ) -> Result<Option<(String, PathBuf, Option<String>)>, DatabaseError> {
        self.conn
            .query_row(
                "SELECT a.sha256, a.local_path, a.source_url
                   FROM achievement_definitions d
                   JOIN achievement_assets a ON a.sha256 = d.unlocked_asset_sha256
                  WHERE d.app_id = ?1 AND d.achievement_key = ?2
                  ORDER BY CASE WHEN d.language = 'english' THEN 0 ELSE 1 END, d.language
                  LIMIT 1",
                params![app_id, achievement_key],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        PathBuf::from(row.get::<_, String>(1)?),
                        row.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .optional()
            .map_err(Into::into)
    }

    /// Merge and atomically persist a fetched catalog. Network and asset work
    /// must be completed before calling this method so the transaction stays
    /// short and never blocks the daemon across an await.
    pub fn upsert_achievement_catalog(
        &mut self,
        incoming: &AchievementCatalog,
    ) -> Result<AchievementCatalog, DatabaseError> {
        crate::models::canonical_steam_app_id(&incoming.app_id)
            .map_err(|error| DatabaseError::Profile(error.to_string()))?;
        if !incoming.is_installable() {
            return Err(DatabaseError::Profile(
                "preview-only or empty achievement catalogs cannot replace durable data".to_owned(),
            ));
        }
        // Serialize the read/merge/write sequence across UI processes. A
        // read before this lock would let two refreshes both merge against an
        // old revision and whichever commits last would discard the other.
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing_json = tx
            .query_row(
                "SELECT catalog_json FROM achievement_catalogs
                   WHERE app_id = ?1 AND language = ?2",
                params![incoming.app_id, incoming.language],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        let existing: Option<AchievementCatalog> = existing_json
            .map(|json| {
                serde_json::from_str(&json).map_err(|error| {
                    DatabaseError::Profile(format!("stored catalog is invalid: {error}"))
                })
            })
            .transpose()?;
        let mut catalog = incoming.clone();
        if let Some(mut stored) = existing {
            stored
                .merge(incoming)
                .map_err(|error| DatabaseError::Profile(error.to_string()))?;
            catalog = stored;
        } else {
            catalog
                .achievements
                .sort_by(|left, right| left.api_name.cmp(&right.api_name));
        }

        let json = serde_json::to_string(&catalog)
            .map_err(|error| DatabaseError::Profile(error.to_string()))?;
        let completeness = catalog_completeness_name(catalog.completeness);
        let now = Utc::now().to_rfc3339();
        let mut stored_assets = HashSet::new();
        for entry in &catalog.achievements {
            for asset in [&entry.unlocked_asset, &entry.locked_asset]
                .into_iter()
                .flatten()
            {
                let (Some(sha256), Some(local_path)) = (&asset.sha256, &asset.local_path) else {
                    continue;
                };
                if sha256.len() != 64 || !sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                    continue;
                }
                let Ok(metadata) = fs::metadata(local_path) else {
                    continue;
                };
                if !metadata.is_file() {
                    continue;
                }
                tx.execute(
                    "INSERT INTO achievement_assets
                       (sha256, mime_type, byte_length, local_path, source_url, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(sha256) DO UPDATE SET
                       mime_type = excluded.mime_type,
                       byte_length = excluded.byte_length,
                       local_path = excluded.local_path,
                       source_url = COALESCE(excluded.source_url, achievement_assets.source_url)",
                    params![
                        sha256,
                        asset
                            .mime_type
                            .as_deref()
                            .unwrap_or("application/octet-stream"),
                        sqlite_i64(metadata.len())?,
                        path_string(local_path),
                        asset.source_url.as_ref().map(ToString::to_string),
                        now,
                    ],
                )?;
                stored_assets.insert(sha256.clone());
            }
        }
        tx.execute(
            "INSERT INTO achievement_catalogs
               (app_id, language, source, completeness, fetched_at,
                last_successful_refresh_at, catalog_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6)
             ON CONFLICT(app_id, language) DO UPDATE SET
               source = excluded.source,
               completeness = excluded.completeness,
               fetched_at = excluded.fetched_at,
               last_successful_refresh_at = excluded.last_successful_refresh_at,
               catalog_json = excluded.catalog_json",
            params![
                catalog.app_id,
                catalog.language,
                catalog.source.as_str(),
                completeness,
                catalog.fetched_at.to_rfc3339(),
                json,
            ],
        )?;
        let digest = digest_bytes(json.as_bytes());
        tx.execute(
            "INSERT INTO krollect_catalog_sync
               (app_id, language, digest, state, attempts, next_attempt_at, last_error)
             VALUES (?1, ?2, ?3, 'pending', 0, NULL, NULL)
             ON CONFLICT(app_id, language) DO UPDATE SET
               digest = CASE WHEN krollect_catalog_sync.digest = excluded.digest
                              THEN krollect_catalog_sync.digest ELSE excluded.digest END,
               state = CASE WHEN krollect_catalog_sync.digest = excluded.digest
                            THEN krollect_catalog_sync.state ELSE 'pending' END,
               attempts = CASE WHEN krollect_catalog_sync.digest = excluded.digest
                               THEN krollect_catalog_sync.attempts ELSE 0 END,
               next_attempt_at = CASE WHEN krollect_catalog_sync.digest = excluded.digest
                                      THEN krollect_catalog_sync.next_attempt_at ELSE NULL END,
               last_error = CASE WHEN krollect_catalog_sync.digest = excluded.digest
                                 THEN krollect_catalog_sync.last_error ELSE NULL END",
            params![catalog.app_id, catalog.language, digest],
        )?;
        // Krollect catalogs carry public source URLs and identifiers only.
        // Local asset bytes remain private to Krotrek for emulators and
        // notifications, so new catalogs never enqueue image uploads.
        tx.execute(
            "DELETE FROM achievement_definitions WHERE app_id = ?1 AND language = ?2",
            params![catalog.app_id, catalog.language],
        )?;
        for entry in &catalog.achievements {
            let unlocked = entry
                .unlocked_asset
                .as_ref()
                .and_then(|asset| asset.sha256.as_ref())
                .filter(|hash| stored_assets.contains(*hash));
            let locked = entry
                .locked_asset
                .as_ref()
                .and_then(|asset| asset.sha256.as_ref())
                .filter(|hash| stored_assets.contains(*hash));
            tx.execute(
                "INSERT INTO achievement_definitions
                   (app_id, language, achievement_key, display_name, description, hidden,
                    rarity_percent, unlocked_asset_sha256, locked_asset_sha256)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    catalog.app_id,
                    catalog.language,
                    entry.api_name,
                    entry.display_name.as_deref().unwrap_or(&entry.api_name),
                    entry.description.as_deref().unwrap_or(""),
                    bool_int(entry.hidden),
                    entry.rarity_percent,
                    unlocked,
                    locked,
                ],
            )?;
        }
        tx.commit()?;
        Ok(catalog)
    }

    /// Mark one persisted catalog for an independent Krollect upload.  This
    /// queue deliberately has no relationship with progress rows: a failed
    /// catalog or icon upload must never block playtime acknowledgements.
    pub fn mark_krollect_catalog_pending(
        &mut self,
        app_id: &str,
        language: &str,
    ) -> Result<(), DatabaseError> {
        let json: Option<String> = self
            .conn
            .query_row(
                "SELECT catalog_json FROM achievement_catalogs
                   WHERE app_id = ?1 AND language = ?2",
                params![app_id, language],
                |row| row.get(0),
            )
            .optional()?;
        let Some(json) = json else {
            return Ok(());
        };
        let digest = digest_bytes(json.as_bytes());
        self.conn.execute(
            "INSERT INTO krollect_catalog_sync
               (app_id, language, digest, state, attempts, next_attempt_at, last_error)
             VALUES (?1, ?2, ?3, 'pending', 0, NULL, NULL)
             ON CONFLICT(app_id, language) DO UPDATE SET
               digest = excluded.digest, state = 'pending', attempts = 0,
               next_attempt_at = NULL, last_error = NULL",
            params![app_id, language, digest],
        )?;
        Ok(())
    }

    /// Mark a durable image for Krollect upload. Missing files are left in
    /// the queue and reported by the sync worker as a retryable local error.
    pub fn mark_krollect_asset_pending(&mut self, sha256: &str) -> Result<(), DatabaseError> {
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM achievement_assets WHERE sha256 = ?1)",
            [sha256],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(());
        }
        self.conn.execute(
            "INSERT INTO krollect_asset_sync
               (sha256, state, attempts, next_attempt_at, last_error)
             VALUES (?1, 'pending', 0, NULL, NULL)
             ON CONFLICT(sha256) DO UPDATE SET
               state = 'pending', attempts = 0, next_attempt_at = NULL, last_error = NULL",
            [sha256],
        )?;
        Ok(())
    }

    pub fn pending_krollect_catalogs(
        &self,
        now: DateTime<Utc>,
    ) -> Result<Vec<PendingCatalog>, DatabaseError> {
        let mut statement = self.conn.prepare(
            "SELECT c.app_id, c.language, c.catalog_json,
                    q.digest, COALESCE(q.state, 'pending'), q.next_attempt_at,
                    COALESCE(q.attempts, 0)
               FROM achievement_catalogs c
               LEFT JOIN krollect_catalog_sync q
                 ON q.app_id = c.app_id AND q.language = c.language
              ORDER BY c.app_id, c.language",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, i64>(6)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut pending = Vec::new();
        for (app_id, language, json, digest, state, next_attempt_at, attempts) in rows {
            if state == "blocked" || state == "synced" {
                continue;
            }
            if let Some(next_attempt_at) = next_attempt_at {
                if parse_timestamp(&next_attempt_at)? > now {
                    continue;
                }
            }
            let catalog: AchievementCatalog = serde_json::from_str(&json).map_err(|error| {
                DatabaseError::Profile(format!("stored catalog is invalid: {error}"))
            })?;
            let digest = digest.unwrap_or_else(|| digest_bytes(json.as_bytes()));
            pending.push(PendingCatalog {
                app_id,
                language,
                digest,
                attempts: u32::try_from(attempts).map_err(|_| DatabaseError::IntegerRange)?,
                catalog,
            });
        }
        Ok(pending)
    }

    pub fn pending_krollect_assets(
        &self,
        now: DateTime<Utc>,
    ) -> Result<Vec<PendingAsset>, DatabaseError> {
        let mut statement = self.conn.prepare(
            "SELECT a.sha256, a.mime_type, a.byte_length, a.local_path,
                    COALESCE(q.state, 'pending'), q.next_attempt_at,
                    COALESCE(q.attempts, 0)
               FROM achievement_assets a
               LEFT JOIN krollect_asset_sync q ON q.sha256 = a.sha256
              ORDER BY a.sha256",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, i64>(6)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut pending = Vec::new();
        for (sha256, mime_type, byte_length, local_path, state, next_attempt_at, attempts) in rows {
            if state == "blocked" || state == "synced" {
                continue;
            }
            if let Some(next_attempt_at) = next_attempt_at {
                if parse_timestamp(&next_attempt_at)? > now {
                    continue;
                }
            }
            pending.push(PendingAsset {
                sha256,
                mime_type,
                byte_length: u64::try_from(byte_length).map_err(|_| DatabaseError::IntegerRange)?,
                local_path: PathBuf::from(local_path),
                attempts: u32::try_from(attempts).map_err(|_| DatabaseError::IntegerRange)?,
            });
        }
        Ok(pending)
    }

    pub fn mark_krollect_catalog_succeeded(
        &mut self,
        app_id: &str,
        language: &str,
        digest: &str,
    ) -> Result<(), DatabaseError> {
        self.conn.execute(
            "INSERT INTO krollect_catalog_sync
               (app_id, language, digest, state, attempts, next_attempt_at, last_error)
             VALUES (?1, ?2, ?3, 'synced', 0, NULL, NULL)
             ON CONFLICT(app_id, language) DO UPDATE SET
               digest = excluded.digest, state = 'synced', attempts = 0,
               next_attempt_at = NULL, last_error = NULL",
            params![app_id, language, digest],
        )?;
        Ok(())
    }

    pub fn mark_krollect_asset_succeeded(&mut self, sha256: &str) -> Result<(), DatabaseError> {
        self.conn.execute(
            "INSERT INTO krollect_asset_sync
               (sha256, state, attempts, next_attempt_at, last_error)
             VALUES (?1, 'synced', 0, NULL, NULL)
             ON CONFLICT(sha256) DO UPDATE SET
               state = 'synced', attempts = 0,
               next_attempt_at = NULL, last_error = NULL",
            [sha256],
        )?;
        Ok(())
    }

    pub fn mark_krollect_catalog_retry(
        &mut self,
        app_id: &str,
        language: &str,
        next_attempt_at: DateTime<Utc>,
        error: &str,
    ) -> Result<(), DatabaseError> {
        self.conn.execute(
            "UPDATE krollect_catalog_sync
                SET state = 'retrying', attempts = attempts + 1,
                    next_attempt_at = ?3, last_error = ?4
              WHERE app_id = ?1 AND language = ?2",
            params![
                app_id,
                language,
                next_attempt_at.to_rfc3339(),
                truncate_error(error)
            ],
        )?;
        Ok(())
    }

    pub fn mark_krollect_asset_retry(
        &mut self,
        sha256: &str,
        next_attempt_at: DateTime<Utc>,
        error: &str,
    ) -> Result<(), DatabaseError> {
        self.conn.execute(
            "UPDATE krollect_asset_sync
                SET state = 'retrying', attempts = attempts + 1,
                    next_attempt_at = ?2, last_error = ?3
              WHERE sha256 = ?1",
            params![sha256, next_attempt_at.to_rfc3339(), truncate_error(error)],
        )?;
        Ok(())
    }

    pub fn block_krollect_catalog(
        &mut self,
        app_id: &str,
        language: &str,
        error: &str,
    ) -> Result<(), DatabaseError> {
        self.conn.execute(
            "UPDATE krollect_catalog_sync
                SET state = 'blocked', next_attempt_at = NULL, last_error = ?3
              WHERE app_id = ?1 AND language = ?2",
            params![app_id, language, truncate_error(error)],
        )?;
        Ok(())
    }

    pub fn block_krollect_asset(&mut self, sha256: &str, error: &str) -> Result<(), DatabaseError> {
        self.conn.execute(
            "UPDATE krollect_asset_sync
                SET state = 'blocked', next_attempt_at = NULL, last_error = ?2
              WHERE sha256 = ?1",
            params![sha256, truncate_error(error)],
        )?;
        Ok(())
    }

    pub fn krollect_next_attempt_at(
        &self,
        now: DateTime<Utc>,
    ) -> Result<Option<DateTime<Utc>>, DatabaseError> {
        let catalog: Option<String> = self.conn.query_row(
            "SELECT MIN(next_attempt_at) FROM krollect_catalog_sync
              WHERE state = 'retrying' AND next_attempt_at IS NOT NULL",
            [],
            |row| row.get(0),
        )?;
        let asset: Option<String> = self.conn.query_row(
            "SELECT MIN(next_attempt_at) FROM krollect_asset_sync
              WHERE state = 'retrying' AND next_attempt_at IS NOT NULL",
            [],
            |row| row.get(0),
        )?;
        let mut values = [catalog, asset]
            .into_iter()
            .flatten()
            .map(|value| parse_timestamp(&value))
            .collect::<Result<Vec<_>, _>>()?;
        values.retain(|value| *value > now);
        Ok(values.into_iter().min())
    }

    pub fn krollect_pending_counts(&self) -> Result<(u64, u64), DatabaseError> {
        let catalogs: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM achievement_catalogs c
              LEFT JOIN krollect_catalog_sync q
                ON q.app_id = c.app_id AND q.language = c.language
             WHERE q.state IS NULL OR q.state NOT IN ('blocked', 'synced')",
            [],
            |row| row.get(0),
        )?;
        let assets: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM achievement_assets a
              LEFT JOIN krollect_asset_sync q ON q.sha256 = a.sha256
             WHERE q.state IS NULL OR q.state NOT IN ('blocked', 'synced')",
            [],
            |row| row.get(0),
        )?;
        Ok((
            u64::try_from(catalogs).map_err(|_| DatabaseError::IntegerRange)?,
            u64::try_from(assets).map_err(|_| DatabaseError::IntegerRange)?,
        ))
    }

    pub fn list_profiles(&self) -> Result<Vec<StoredProfile>, DatabaseError> {
        let mut statement = self.conn.prepare(
            "SELECT id, app_id, display_name, enabled, notifications_enabled, parser,
                    definition_path, runtime_state_path, initial_scan_done
               FROM profiles ORDER BY display_name COLLATE NOCASE, app_id",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok(ProfileRow {
                    id: row.get(0)?,
                    app_id: row.get(1)?,
                    display_name: row.get(2)?,
                    enabled: row.get::<_, i64>(3)? != 0,
                    notifications_enabled: row.get::<_, i64>(4)? != 0,
                    parser: row.get(5)?,
                    definition_path: row.get(6)?,
                    runtime_state_path: row.get(7)?,
                    initial_scan_done: row.get::<_, i64>(8)? != 0,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|row| self.materialize_profile(row))
            .collect()
    }

    pub fn profile(&self, profile_id: Uuid) -> Result<Option<StoredProfile>, DatabaseError> {
        let row = self
            .conn
            .query_row(
                "SELECT id, app_id, display_name, enabled, notifications_enabled, parser,
                        definition_path, runtime_state_path, initial_scan_done
                   FROM profiles WHERE id = ?1",
                [profile_id.to_string()],
                |row| {
                    Ok(ProfileRow {
                        id: row.get(0)?,
                        app_id: row.get(1)?,
                        display_name: row.get(2)?,
                        enabled: row.get::<_, i64>(3)? != 0,
                        notifications_enabled: row.get::<_, i64>(4)? != 0,
                        parser: row.get(5)?,
                        definition_path: row.get(6)?,
                        runtime_state_path: row.get(7)?,
                        initial_scan_done: row.get::<_, i64>(8)? != 0,
                    })
                },
            )
            .optional()?;
        row.map(|row| self.materialize_profile(row)).transpose()
    }

    fn materialize_profile(&self, row: ProfileRow) -> Result<StoredProfile, DatabaseError> {
        let id = parse_uuid(&row.id)?;
        let app_id = crate::models::canonical_steam_app_id(&row.app_id)
            .map_err(|error| DatabaseError::Profile(error.to_string()))?;
        let parser = row
            .parser
            .parse::<AchievementParserKind>()
            .map_err(DatabaseError::Profile)?;
        let mut matchers_statement = self.conn.prepare(
            "SELECT executable, path_prefix, wine_prefix, command_line_suffix
               FROM process_matchers WHERE profile_id = ?1 ORDER BY id",
        )?;
        let matchers = matchers_statement
            .query_map([&row.id], |row| {
                Ok(crate::models::ProcessMatcher {
                    executable: row.get(0)?,
                    path_prefix: row.get::<_, Option<String>>(1)?.map(PathBuf::from),
                    wine_prefix: row.get::<_, Option<String>>(2)?.map(PathBuf::from),
                    command_line_suffix: row.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut sources_statement = self.conn.prepare(
            "SELECT kind, state_path, definition_path
               FROM achievement_sources WHERE profile_id = ?1 ORDER BY id",
        )?;
        let sources = sources_statement
            .query_map([&row.id], |row| {
                let kind: String = row.get(0)?;
                Ok((
                    kind,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .map(|(kind, state_path, definition_path)| {
                let kind = kind.parse().map_err(DatabaseError::Profile)?;
                Ok(crate::models::AchievementSource {
                    kind,
                    state_path: PathBuf::from(state_path),
                    definition_path: definition_path.map(PathBuf::from),
                })
            })
            .collect::<Result<Vec<_>, DatabaseError>>()?;

        let mut roots_statement = self
            .conn
            .prepare("SELECT path FROM discovery_roots WHERE profile_id = ?1 ORDER BY id")?;
        let discovery_roots = roots_statement
            .query_map([&row.id], |row| Ok(PathBuf::from(row.get::<_, String>(0)?)))?
            .collect::<Result<Vec<_>, _>>()?;

        let profile = GameProfile {
            id,
            app_id,
            display_name: row.display_name,
            enabled: row.enabled,
            notifications_enabled: row.notifications_enabled,
            parser,
            definition_path: row.definition_path.map(PathBuf::from),
            runtime_state_path: PathBuf::from(row.runtime_state_path),
            matchers,
            sources,
            discovery_roots,
        };
        Ok(StoredProfile {
            profile,
            initial_scan_done: row.initial_scan_done,
        })
    }

    pub fn upsert_profile(&mut self, profile: &GameProfile) -> Result<(), DatabaseError> {
        crate::models::canonical_steam_app_id(&profile.app_id)
            .map_err(|error| DatabaseError::Profile(error.to_string()))?;
        if profile.display_name.trim().is_empty() {
            return Err(DatabaseError::Profile(
                "display name cannot be empty".to_owned(),
            ));
        }
        if profile.runtime_state_path.as_os_str().is_empty() {
            return Err(DatabaseError::Profile(
                "runtime state path cannot be empty".to_owned(),
            ));
        }
        let id = profile.id.to_string();
        let now = Utc::now().to_rfc3339();
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO profiles (
                id, app_id, display_name, enabled, notifications_enabled, parser,
                definition_path, runtime_state_path, initial_scan_done, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9, ?9)
             ON CONFLICT(id) DO UPDATE SET
                app_id = excluded.app_id,
                display_name = excluded.display_name,
                enabled = excluded.enabled,
                notifications_enabled = excluded.notifications_enabled,
                parser = excluded.parser,
                definition_path = excluded.definition_path,
                runtime_state_path = excluded.runtime_state_path,
                updated_at = excluded.updated_at",
            params![
                id,
                profile.app_id,
                profile.display_name,
                bool_int(profile.enabled),
                bool_int(profile.notifications_enabled),
                profile.parser.as_str(),
                profile
                    .definition_path
                    .as_ref()
                    .map(|path| path_string(path)),
                path_string(&profile.runtime_state_path),
                now,
            ],
        )?;
        tx.execute("DELETE FROM process_matchers WHERE profile_id = ?1", [&id])?;
        for matcher in &profile.matchers {
            if matcher.executable.trim().is_empty() {
                return Err(DatabaseError::Profile(
                    "process executable cannot be empty".to_owned(),
                ));
            }
            tx.execute(
                "INSERT INTO process_matchers
                   (profile_id, executable, path_prefix, wine_prefix, command_line_suffix)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    id,
                    matcher.executable,
                    matcher.path_prefix.as_ref().map(|path| path_string(path)),
                    matcher.wine_prefix.as_ref().map(|path| path_string(path)),
                    matcher.command_line_suffix,
                ],
            )?;
        }
        tx.execute(
            "DELETE FROM achievement_sources WHERE profile_id = ?1",
            [&id],
        )?;
        for source in profile.effective_sources() {
            tx.execute(
                "INSERT INTO achievement_sources (profile_id, kind, state_path, definition_path)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    id,
                    source.kind.as_str(),
                    path_string(&source.state_path),
                    source
                        .definition_path
                        .as_ref()
                        .map(|path| path_string(path)),
                ],
            )?;
        }
        tx.execute("DELETE FROM discovery_roots WHERE profile_id = ?1", [&id])?;
        for root in &profile.discovery_roots {
            tx.execute(
                "INSERT INTO discovery_roots (profile_id, path) VALUES (?1, ?2)",
                params![id, path_string(root)],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn remove_profile(&mut self, profile_id: Uuid) -> Result<bool, DatabaseError> {
        Ok(self.conn.execute(
            "DELETE FROM profiles WHERE id = ?1",
            [profile_id.to_string()],
        )? > 0)
    }

    pub fn mark_initial_scan_done(&mut self, profile_id: Uuid) -> Result<(), DatabaseError> {
        self.conn.execute(
            "UPDATE profiles SET initial_scan_done = 1, updated_at = ?2 WHERE id = ?1",
            params![profile_id.to_string(), Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn begin_session(
        &mut self,
        profile_id: Uuid,
        app_id: &str,
        started_at: DateTime<Utc>,
    ) -> Result<ActiveSession, DatabaseError> {
        self.begin_session_with_id(Uuid::new_v4(), profile_id, app_id, started_at)
    }

    pub fn begin_session_with_id(
        &mut self,
        session_id: Uuid,
        profile_id: Uuid,
        app_id: &str,
        started_at: DateTime<Utc>,
    ) -> Result<ActiveSession, DatabaseError> {
        crate::models::canonical_steam_app_id(app_id)
            .map_err(|error| DatabaseError::Profile(error.to_string()))?;
        let session = ActiveSession {
            session_id,
            profile_id,
            app_id: app_id.to_owned(),
            started_at,
            last_checkpoint_at: started_at,
            duration_seconds: 0,
        };
        self.conn.execute(
            "INSERT INTO active_sessions
               (session_id, profile_id, app_id, started_at, last_checkpoint_at, duration_seconds)
             VALUES (?1, ?2, ?3, ?4, ?4, 0)",
            params![
                session.session_id.to_string(),
                profile_id.to_string(),
                app_id,
                started_at.to_rfc3339(),
            ],
        )?;
        Ok(session)
    }

    pub fn active_sessions(&self) -> Result<Vec<ActiveSession>, DatabaseError> {
        let mut statement = self.conn.prepare(
            "SELECT session_id, profile_id, app_id, started_at, last_checkpoint_at,
                    duration_seconds
               FROM active_sessions ORDER BY started_at",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok(ActiveRow {
                    session_id: row.get(0)?,
                    profile_id: row.get(1)?,
                    app_id: row.get(2)?,
                    started_at: row.get(3)?,
                    last_checkpoint_at: row.get(4)?,
                    duration_seconds: row.get(5)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter().map(active_from_row).collect()
    }

    pub fn checkpoint_session(
        &mut self,
        session_id: Uuid,
        duration_seconds: u64,
        checkpoint_at: DateTime<Utc>,
    ) -> Result<Option<ActiveSession>, DatabaseError> {
        let duration_seconds = sqlite_i64(duration_seconds)?;
        self.conn.execute(
            "UPDATE active_sessions
                SET duration_seconds = MAX(duration_seconds, ?2), last_checkpoint_at = ?3
              WHERE session_id = ?1",
            params![
                session_id.to_string(),
                duration_seconds,
                checkpoint_at.to_rfc3339()
            ],
        )?;
        self.conn
            .query_row(
                "SELECT session_id, profile_id, app_id, started_at, last_checkpoint_at,
                        duration_seconds
                   FROM active_sessions WHERE session_id = ?1",
                [session_id.to_string()],
                |row| {
                    Ok(ActiveRow {
                        session_id: row.get(0)?,
                        profile_id: row.get(1)?,
                        app_id: row.get(2)?,
                        started_at: row.get(3)?,
                        last_checkpoint_at: row.get(4)?,
                        duration_seconds: row.get(5)?,
                    })
                },
            )
            .optional()?
            .map(active_from_row)
            .transpose()
    }

    pub fn close_session(
        &mut self,
        session_id: Uuid,
        duration_seconds: u64,
        ended_at: DateTime<Utc>,
    ) -> Result<Option<CompletedSession>, DatabaseError> {
        let duration_seconds = sqlite_i64(duration_seconds)?;
        let tx = self.conn.transaction()?;
        let active: Option<ActiveRow> = tx
            .query_row(
                "SELECT session_id, profile_id, app_id, started_at, last_checkpoint_at,
                        duration_seconds
                   FROM active_sessions WHERE session_id = ?1",
                [session_id.to_string()],
                |row| {
                    Ok(ActiveRow {
                        session_id: row.get(0)?,
                        profile_id: row.get(1)?,
                        app_id: row.get(2)?,
                        started_at: row.get(3)?,
                        last_checkpoint_at: row.get(4)?,
                        duration_seconds: row.get(5)?,
                    })
                },
            )
            .optional()?;
        let Some(active) = active else {
            tx.commit()?;
            return Ok(None);
        };
        let total = duration_seconds.max(active.duration_seconds);
        tx.execute(
            "DELETE FROM active_sessions WHERE session_id = ?1",
            [session_id.to_string()],
        )?;
        if total == 0 {
            tx.commit()?;
            return Ok(None);
        }
        let ended_at = ended_at.to_rfc3339();
        tx.execute(
            "INSERT INTO completed_sessions
               (session_id, profile_id, app_id, duration_seconds, ended_at, synced, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, ?5)
             ON CONFLICT(session_id) DO NOTHING",
            params![
                session_id.to_string(),
                active.profile_id,
                active.app_id,
                total,
                ended_at,
            ],
        )?;
        tx.commit()?;
        Ok(Some(CompletedSession {
            session_id,
            profile_id: parse_uuid(&active.profile_id)?,
            app_id: active.app_id,
            duration_seconds: u64::try_from(total).map_err(|_| DatabaseError::IntegerRange)?,
            ended_at: parse_timestamp(&ended_at)?,
            synced: false,
        }))
    }

    /// Recover sessions left active by a daemon crash or reboot.  Only the
    /// last durable checkpoint is retained; wall-clock time is never used to
    /// invent playtime after a restart.
    pub fn recover_active_sessions(
        &mut self,
        _ended_at: DateTime<Utc>,
    ) -> Result<Vec<CompletedSession>, DatabaseError> {
        let active = self.active_sessions()?;
        let mut recovered = Vec::new();
        for session in active {
            if let Some(done) = self.close_session(
                session.session_id,
                session.duration_seconds,
                session.last_checkpoint_at,
            )? {
                recovered.push(done);
            }
        }
        Ok(recovered)
    }

    /// Merge a parser snapshot transactionally.  Locked observations never
    /// relock an already unlocked achievement, and a first successful scan is
    /// silent by design.
    pub fn record_achievement_snapshot(
        &mut self,
        profile_id: Uuid,
        observations: &[AchievementObservation],
    ) -> Result<Vec<AchievementUnlock>, DatabaseError> {
        let profile: Option<(String, bool, bool)> = self
            .conn
            .query_row(
                "SELECT app_id, initial_scan_done, notifications_enabled
                   FROM profiles WHERE id = ?1",
                [profile_id.to_string()],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get::<_, i64>(1)? != 0,
                        row.get::<_, i64>(2)? != 0,
                    ))
                },
            )
            .optional()?;
        let Some((app_id, initial_scan_done, notifications_enabled)) = profile else {
            return Err(DatabaseError::Profile(format!(
                "profile {profile_id} does not exist"
            )));
        };

        // Multiple source files can contain the same key.  Merge in memory
        // before the transaction so a contradictory snapshot is deterministic.
        let mut merged = std::collections::BTreeMap::<String, AchievementObservation>::new();
        for observation in observations {
            if observation.achievement_key.is_empty()
                || observation.achievement_key.len() > 256
                || observation.achievement_key.trim() != observation.achievement_key
            {
                return Err(DatabaseError::Profile(
                    "achievement key must be nonempty, trimmed, and at most 256 characters"
                        .to_owned(),
                ));
            }
            merged
                .entry(observation.achievement_key.clone())
                .and_modify(|current| {
                    current.unlocked |= observation.unlocked;
                    if current.unlocked_at.is_none()
                        || observation
                            .unlocked_at
                            .zip(current.unlocked_at)
                            .is_some_and(|(new, old)| new < old)
                    {
                        current.unlocked_at = observation.unlocked_at;
                    }
                })
                .or_insert_with(|| observation.clone());
        }

        let now = Utc::now();
        let tx = self.conn.transaction()?;
        let mut unlocks = Vec::new();
        for observation in merged.values() {
            let existing: Option<(bool, Option<String>, bool)> = tx
                .query_row(
                    "SELECT unlocked, unlocked_at, notified
                       FROM achievement_observations
                      WHERE profile_id = ?1 AND achievement_key = ?2",
                    params![profile_id.to_string(), observation.achievement_key],
                    |row| {
                        Ok((
                            row.get::<_, i64>(0)? != 0,
                            row.get(1)?,
                            row.get::<_, i64>(2)? != 0,
                        ))
                    },
                )
                .optional()?;
            match existing {
                None => {
                    // The first complete source snapshot establishes the
                    // baseline silently.  Later transitions are user-facing.
                    let notify = observation.unlocked && initial_scan_done && notifications_enabled;
                    tx.execute(
                        "INSERT INTO achievement_observations
                           (profile_id, app_id, achievement_key, unlocked, unlocked_at,
                            first_seen_at, notified, synced)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0)",
                        params![
                            profile_id.to_string(),
                            app_id,
                            observation.achievement_key,
                            bool_int(observation.unlocked),
                            observation.unlocked_at.map(|value| value.to_rfc3339()),
                            now.to_rfc3339(),
                            bool_int(notify),
                        ],
                    )?;
                    if notify {
                        unlocks.push(AchievementUnlock {
                            profile_id,
                            app_id: app_id.clone(),
                            achievement_key: observation.achievement_key.clone(),
                            unlocked_at: observation.unlocked_at,
                        });
                    }
                }
                Some((was_unlocked, old_time, was_notified)) => {
                    let old_time = old_time.map(|value| parse_timestamp(&value)).transpose()?;
                    let merged_time = earliest_time(old_time, observation.unlocked_at);
                    let became_unlocked = !was_unlocked && observation.unlocked;
                    let should_notify = became_unlocked
                        && initial_scan_done
                        && notifications_enabled
                        && !was_notified;
                    if became_unlocked || merged_time != old_time || should_notify {
                        tx.execute(
                            "UPDATE achievement_observations
                                SET unlocked = CASE WHEN ?3 = 1 THEN 1 ELSE unlocked END,
                                    unlocked_at = ?4,
                                    notified = CASE WHEN ?5 = 1 THEN 1 ELSE notified END,
                                    synced = CASE WHEN ?3 = 1 THEN 0 ELSE synced END
                              WHERE profile_id = ?1 AND achievement_key = ?2",
                            params![
                                profile_id.to_string(),
                                observation.achievement_key,
                                bool_int(observation.unlocked),
                                merged_time.map(|value| value.to_rfc3339()),
                                bool_int(should_notify),
                            ],
                        )?;
                    }
                    if should_notify {
                        unlocks.push(AchievementUnlock {
                            profile_id,
                            app_id: app_id.clone(),
                            achievement_key: observation.achievement_key.clone(),
                            unlocked_at: merged_time,
                        });
                    }
                }
            }
        }
        tx.execute(
            "UPDATE profiles SET initial_scan_done = 1, updated_at = ?2 WHERE id = ?1",
            params![profile_id.to_string(), now.to_rfc3339()],
        )?;
        tx.commit()?;
        Ok(unlocks)
    }

    pub fn record_source_fingerprint(
        &mut self,
        profile_id: Uuid,
        source_path: &Path,
        fingerprint: &str,
        last_error: Option<&str>,
    ) -> Result<(), DatabaseError> {
        self.conn.execute(
            "INSERT INTO source_fingerprints
               (profile_id, source_path, fingerprint, last_read_at, last_error)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(profile_id, source_path) DO UPDATE SET
               fingerprint = excluded.fingerprint,
               last_read_at = excluded.last_read_at,
               last_error = excluded.last_error",
            params![
                profile_id.to_string(),
                path_string(source_path),
                fingerprint,
                Utc::now().to_rfc3339(),
                last_error,
            ],
        )?;
        Ok(())
    }

    pub fn pending_game_ids(&self, now: DateTime<Utc>) -> Result<Vec<SteamAppId>, DatabaseError> {
        let mut statement = self.conn.prepare(
            "SELECT app_id FROM completed_sessions WHERE synced = 0
             UNION
             SELECT app_id FROM achievement_observations WHERE unlocked = 1 AND synced = 0
             ORDER BY app_id",
        )?;
        let candidates = statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let mut ready = Vec::new();
        for app_id in candidates {
            let state: Option<(String, Option<String>)> = self
                .conn
                .query_row(
                    "SELECT state, next_attempt_at FROM sync_state WHERE source_game_id = ?1",
                    [&app_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let eligible = match state {
                Some((state, _next)) if state == "blocked" => false,
                Some((_, Some(next))) => parse_timestamp(&next)? <= now,
                _ => true,
            };
            if eligible {
                ready.push(app_id);
            }
        }
        Ok(ready)
    }

    pub fn pending_batch(
        &self,
        app_id: &str,
        max_sessions: usize,
        max_achievements: usize,
    ) -> Result<Option<PendingBatch>, DatabaseError> {
        let mut payload = GameProgressSync::new(app_id.to_owned());
        let mut session_ids = Vec::new();
        let max_sessions = max_sessions.min(100);
        let max_achievements = max_achievements.min(100);
        let mut sessions_statement = self.conn.prepare(
            "SELECT session_id, duration_seconds, ended_at
               FROM completed_sessions
              WHERE app_id = ?1 AND synced = 0
              ORDER BY ended_at, session_id LIMIT ?2",
        )?;
        let sessions = sessions_statement
            .query_map(params![app_id, max_sessions as i64], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for (session_id, duration, ended_at) in sessions {
            let session_id = parse_uuid(&session_id)?;
            let duration_seconds =
                u64::try_from(duration).map_err(|_| DatabaseError::IntegerRange)?;
            payload.sessions.push(SyncSession {
                session_id,
                duration_seconds,
                ended_at: parse_timestamp(&ended_at)?,
            });
            session_ids.push(session_id);
        }

        let mut achievements_statement = self.conn.prepare(
            "SELECT achievement_key, unlocked_at
               FROM achievement_observations
              WHERE app_id = ?1 AND unlocked = 1 AND synced = 0
              ORDER BY achievement_key LIMIT ?2",
        )?;
        let achievements = achievements_statement
            .query_map(params![app_id, max_achievements as i64], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for (achievement_key, unlocked_at) in achievements {
            payload.achievements.push(SyncAchievement {
                achievement_key: achievement_key.clone(),
                unlocked_at: unlocked_at
                    .map(|value| parse_timestamp(&value))
                    .transpose()?,
            });
        }
        let achievement_keys = payload
            .achievements
            .iter()
            .map(|achievement| achievement.achievement_key.clone())
            .collect::<Vec<_>>();
        if payload.sessions.is_empty() && payload.achievements.is_empty() {
            return Ok(None);
        }
        Ok(Some(PendingBatch {
            payload,
            session_ids,
            achievement_keys,
        }))
    }

    pub fn mark_sync_succeeded(
        &mut self,
        app_id: &str,
        session_ids: &[Uuid],
        achievement_keys: &[String],
    ) -> Result<(), DatabaseError> {
        let tx = self.conn.transaction()?;
        for session_id in session_ids {
            tx.execute(
                "UPDATE completed_sessions SET synced = 1
                  WHERE app_id = ?1 AND session_id = ?2",
                params![app_id, session_id.to_string()],
            )?;
        }
        for key in achievement_keys {
            tx.execute(
                "UPDATE achievement_observations SET synced = 1
                  WHERE app_id = ?1 AND achievement_key = ?2",
                params![app_id, key],
            )?;
        }
        tx.execute(
            "INSERT INTO sync_state (source_game_id, state, attempts, next_attempt_at, last_error)
             VALUES (?1, 'idle', 0, NULL, NULL)
             ON CONFLICT(source_game_id) DO UPDATE SET
               state = 'idle', attempts = 0, next_attempt_at = NULL, last_error = NULL",
            [app_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn mark_sync_retry(
        &mut self,
        app_id: &str,
        next_attempt_at: DateTime<Utc>,
        error: &str,
    ) -> Result<(), DatabaseError> {
        self.conn.execute(
            "INSERT INTO sync_state
               (source_game_id, state, attempts, next_attempt_at, last_error)
             VALUES (?1, 'retrying', 1, ?2, ?3)
             ON CONFLICT(source_game_id) DO UPDATE SET
               state = 'retrying', attempts = attempts + 1,
               next_attempt_at = excluded.next_attempt_at, last_error = excluded.last_error",
            params![app_id, next_attempt_at.to_rfc3339(), truncate_error(error)],
        )?;
        Ok(())
    }

    pub fn sync_attempts(&self, app_id: &str) -> Result<u32, DatabaseError> {
        let attempts: Option<i64> = self
            .conn
            .query_row(
                "SELECT attempts FROM sync_state WHERE source_game_id = ?1",
                [app_id],
                |row| row.get(0),
            )
            .optional()?;
        attempts
            .unwrap_or(0)
            .try_into()
            .map_err(|_| DatabaseError::IntegerRange)
    }

    pub fn block_sync(&mut self, app_id: &str, error: &str) -> Result<(), DatabaseError> {
        self.conn.execute(
            "INSERT INTO sync_state
               (source_game_id, state, attempts, next_attempt_at, last_error)
             VALUES (?1, 'blocked', 0, NULL, ?2)
             ON CONFLICT(source_game_id) DO UPDATE SET
               state = 'blocked', next_attempt_at = NULL, last_error = excluded.last_error",
            params![app_id, truncate_error(error)],
        )?;
        Ok(())
    }

    pub fn resume_sync(&mut self, app_id: Option<&str>) -> Result<(), DatabaseError> {
        match app_id {
            Some(app_id) => {
                self.conn.execute(
                    "INSERT INTO sync_state
                       (source_game_id, state, attempts, next_attempt_at, last_error)
                     VALUES (?1, 'idle', 0, NULL, NULL)
                     ON CONFLICT(source_game_id) DO UPDATE SET
                       state = 'idle', attempts = 0, next_attempt_at = NULL, last_error = NULL",
                    [app_id],
                )?;
            }
            None => {
                self.conn.execute(
                    "UPDATE sync_state SET state = 'idle', attempts = 0,
                            next_attempt_at = NULL, last_error = NULL WHERE state = 'blocked'",
                    [],
                )?;
                self.conn.execute(
                    "UPDATE krollect_catalog_sync SET state = 'pending', attempts = 0,
                            next_attempt_at = NULL, last_error = NULL WHERE state = 'blocked'",
                    [],
                )?;
                self.conn.execute(
                    "UPDATE krollect_asset_sync SET state = 'pending', attempts = 0,
                            next_attempt_at = NULL, last_error = NULL WHERE state = 'blocked'",
                    [],
                )?;
            }
        }
        Ok(())
    }

    pub fn sync_status(&self, now: DateTime<Utc>) -> Result<SyncStatus, DatabaseError> {
        let pending_sessions: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM completed_sessions WHERE synced = 0",
            [],
            |row| row.get(0),
        )?;
        let pending_achievements: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM achievement_observations WHERE unlocked = 1 AND synced = 0",
            [],
            |row| row.get(0),
        )?;
        let (pending_catalogs, pending_assets) = self.krollect_pending_counts()?;
        let blocked: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sync_state WHERE state = 'blocked')",
            [],
            |row| row.get(0),
        )?;
        let retrying: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sync_state WHERE state = 'retrying')",
            [],
            |row| row.get(0),
        )?;
        let next_attempt_at: Option<String> = self.conn.query_row(
            "SELECT MIN(next_attempt_at) FROM sync_state
              WHERE state = 'retrying' AND next_attempt_at IS NOT NULL",
            [],
            |row| row.get(0),
        )?;
        let last_error: Option<String> = self
            .conn
            .query_row(
                "SELECT last_error FROM sync_state WHERE last_error IS NOT NULL
              ORDER BY CASE state WHEN 'blocked' THEN 0 ELSE 1 END, next_attempt_at DESC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        let next_attempt_at = next_attempt_at
            .map(|value| parse_timestamp(&value))
            .transpose()?;
        let next_attempt_at = match (next_attempt_at, self.krollect_next_attempt_at(now)?) {
            (Some(progress), Some(krollect)) => Some(progress.min(krollect)),
            (Some(progress), None) => Some(progress),
            (None, Some(krollect)) => Some(krollect),
            (None, None) => None,
        };
        let state = if blocked {
            SyncState::Blocked
        } else if (retrying && next_attempt_at.is_some_and(|value| value > now))
            || pending_sessions > 0
            || pending_achievements > 0
            || pending_catalogs > 0
            || pending_assets > 0
        {
            SyncState::Retrying
        } else {
            SyncState::Idle
        };
        Ok(SyncStatus {
            state,
            pending_sessions: u64::try_from(pending_sessions)
                .map_err(|_| DatabaseError::IntegerRange)?,
            pending_achievements: u64::try_from(pending_achievements)
                .map_err(|_| DatabaseError::IntegerRange)?,
            pending_catalogs,
            pending_assets,
            next_attempt_at,
            last_error,
        })
    }

    #[cfg(test)]
    pub fn raw_connection(&self) -> &Connection {
        &self.conn
    }
}

#[derive(Debug)]
struct ProfileRow {
    id: String,
    app_id: String,
    display_name: String,
    enabled: bool,
    notifications_enabled: bool,
    parser: String,
    definition_path: Option<String>,
    runtime_state_path: String,
    initial_scan_done: bool,
}

#[derive(Debug)]
struct ActiveRow {
    session_id: String,
    profile_id: String,
    app_id: String,
    started_at: String,
    last_checkpoint_at: String,
    duration_seconds: i64,
}

fn active_from_row(row: ActiveRow) -> Result<ActiveSession, DatabaseError> {
    Ok(ActiveSession {
        session_id: parse_uuid(&row.session_id)?,
        profile_id: parse_uuid(&row.profile_id)?,
        app_id: row.app_id,
        started_at: parse_timestamp(&row.started_at)?,
        last_checkpoint_at: parse_timestamp(&row.last_checkpoint_at)?,
        duration_seconds: u64::try_from(row.duration_seconds)
            .map_err(|_| DatabaseError::IntegerRange)?,
    })
}

fn parse_uuid(value: &str) -> Result<Uuid, DatabaseError> {
    Uuid::parse_str(value).map_err(|error| DatabaseError::Uuid(error.to_string()))
}

fn parse_timestamp(value: &str) -> Result<DateTime<Utc>, DatabaseError> {
    DateTime::parse_from_rfc3339(value)
        .map(|value| value.with_timezone(&Utc))
        .map_err(|error| DatabaseError::Timestamp(error.to_string()))
}

fn earliest_time(
    first: Option<DateTime<Utc>>,
    second: Option<DateTime<Utc>>,
) -> Option<DateTime<Utc>> {
    match (first, second) {
        (None, value) | (value, None) => value,
        (Some(first), Some(second)) => Some(first.min(second)),
    }
}

fn bool_int(value: bool) -> i64 {
    i64::from(value)
}

fn catalog_completeness_name(value: CatalogCompleteness) -> &'static str {
    match value {
        CatalogCompleteness::Complete => "complete",
        CatalogCompleteness::Partial => "partial",
        CatalogCompleteness::Degraded => "degraded",
        CatalogCompleteness::PreviewOnly => "preview_only",
    }
}

fn sqlite_i64(value: u64) -> Result<i64, DatabaseError> {
    i64::try_from(value).map_err(|_| DatabaseError::IntegerRange)
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn truncate_error(value: &str) -> String {
    value.chars().take(512).collect()
}

fn digest_bytes(value: &[u8]) -> String {
    let mut digest = Sha256::new();
    digest.update(value);
    digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{AchievementMetadata, CatalogSource};
    use crate::models::{AchievementParserKind, ProcessMatcher};

    fn profile() -> GameProfile {
        let mut profile = GameProfile::new(
            "480",
            "Spacewar",
            AchievementParserKind::GoldbergJson,
            "/games/spacewar/achievements.json",
        )
        .unwrap();
        profile.matchers.push(ProcessMatcher::new("spacewar.exe"));
        profile
    }

    fn catalog(key: &str, fetched_at: DateTime<Utc>) -> AchievementCatalog {
        AchievementCatalog {
            app_id: "480".to_owned(),
            language: "english".to_owned(),
            source: CatalogSource::OfficialSteam,
            fetched_at,
            completeness: CatalogCompleteness::Partial,
            achievements: vec![AchievementMetadata {
                api_name: key.to_owned(),
                display_name: Some(key.to_owned()),
                description: None,
                hidden: false,
                rarity_percent: None,
                unlocked_asset: None,
                locked_asset: None,
            }],
        }
    }

    #[test]
    fn migrations_create_schema_and_round_trip_profiles() {
        let mut db = Database::open_in_memory().unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        let profile = profile();
        db.upsert_profile(&profile).unwrap();
        let stored = db.list_profiles().unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].profile.id, profile.id);
        assert_eq!(stored[0].profile.app_id, profile.app_id);
        assert_eq!(stored[0].profile.matchers, profile.matchers);
        assert_eq!(
            stored[0].profile.effective_sources(),
            profile.effective_sources()
        );
        assert!(!stored[0].initial_scan_done);
    }

    #[test]
    fn version_one_data_survives_catalog_migration() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("state.sqlite3");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE profiles (
               id TEXT PRIMARY KEY NOT NULL,
               app_id TEXT NOT NULL UNIQUE,
               display_name TEXT NOT NULL,
               enabled INTEGER NOT NULL,
               notifications_enabled INTEGER NOT NULL,
               parser TEXT NOT NULL,
               definition_path TEXT,
               runtime_state_path TEXT NOT NULL,
               initial_scan_done INTEGER NOT NULL,
               created_at TEXT NOT NULL,
               updated_at TEXT NOT NULL
             );
             INSERT INTO profiles VALUES (
               '00000000-0000-0000-0000-000000000001', '480', 'Spacewar',
               1, 1, 'goldberg_json', NULL, '/tmp/achievements.json', 1,
               '2026-09-09T00:00:00Z', '2026-09-09T00:00:00Z'
             );
             PRAGMA user_version = 1;",
        )
        .unwrap();
        drop(conn);

        let db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        let name: String = db
            .raw_connection()
            .query_row(
                "SELECT display_name FROM profiles WHERE app_id = '480'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(name, "Spacewar");
        let table: String = db
            .raw_connection()
            .query_row(
                "SELECT name FROM sqlite_master WHERE type='table' AND name='achievement_catalogs'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(table, "achievement_catalogs");
    }

    #[test]
    fn version_three_data_backfills_and_missing_queue_rows_can_be_acknowledged() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("state.sqlite3");
        let now = Utc::now();
        let mut db = Database::open(&path).unwrap();
        db.upsert_achievement_catalog(&catalog("LEGACY", now))
            .unwrap();
        let asset_hash = "a".repeat(64);
        db.raw_connection()
            .execute(
                "INSERT INTO achievement_assets
                   (sha256, mime_type, byte_length, local_path, source_url, created_at)
                 VALUES (?1, 'image/png', 4, '/tmp/legacy.png', NULL, ?2)",
                params![asset_hash, now.to_rfc3339()],
            )
            .unwrap();
        db.raw_connection()
            .execute("DELETE FROM krollect_catalog_sync", [])
            .unwrap();
        db.raw_connection()
            .execute("DELETE FROM krollect_asset_sync", [])
            .unwrap();
        db.raw_connection()
            .pragma_update(None, "user_version", 3)
            .unwrap();
        drop(db);

        let mut db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        assert_eq!(db.krollect_pending_counts().unwrap(), (1, 1));
        let pending_catalog = db.pending_krollect_catalogs(now).unwrap().remove(0);
        let pending_asset = db.pending_krollect_assets(now).unwrap().remove(0);

        // A missing queue row is still recoverable if a future migration or
        // manual database repair leaves durable content without queue state.
        db.raw_connection()
            .execute("DELETE FROM krollect_catalog_sync", [])
            .unwrap();
        db.raw_connection()
            .execute("DELETE FROM krollect_asset_sync", [])
            .unwrap();
        db.mark_krollect_catalog_succeeded(
            &pending_catalog.app_id,
            &pending_catalog.language,
            &pending_catalog.digest,
        )
        .unwrap();
        db.mark_krollect_asset_succeeded(&pending_asset.sha256)
            .unwrap();
        assert_eq!(db.krollect_pending_counts().unwrap(), (0, 0));
        assert!(db.pending_krollect_catalogs(now).unwrap().is_empty());
        assert!(db.pending_krollect_assets(now).unwrap().is_empty());
    }

    #[test]
    fn concurrent_database_opens_serialize_migrations() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("concurrent.sqlite3");
        let handles = (0..4)
            .map(|_| {
                let path = path.clone();
                std::thread::spawn(move || Database::open(path).unwrap().schema_version().unwrap())
            })
            .collect::<Vec<_>>();
        for handle in handles {
            assert_eq!(handle.join().unwrap(), SCHEMA_VERSION);
        }
    }

    #[test]
    fn concurrent_catalog_refreshes_merge_under_the_write_lock() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("catalogs.sqlite3");
        let now = Utc::now();
        Database::open(&path)
            .unwrap()
            .upsert_achievement_catalog(&catalog("BASE", now))
            .unwrap();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let handles = ["FIRST", "SECOND"]
            .into_iter()
            .enumerate()
            .map(|(index, key)| {
                let path = path.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let mut db = Database::open(path).unwrap();
                    barrier.wait();
                    db.upsert_achievement_catalog(&catalog(
                        key,
                        now + chrono::Duration::seconds(index as i64 + 1),
                    ))
                    .unwrap();
                })
            })
            .collect::<Vec<_>>();
        for handle in handles {
            handle.join().unwrap();
        }
        let stored = Database::open(&path)
            .unwrap()
            .achievement_catalog("480", "english")
            .unwrap()
            .unwrap();
        let keys = stored
            .achievements
            .iter()
            .map(|entry| entry.api_name.as_str())
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(
            keys,
            std::collections::HashSet::from(["BASE", "FIRST", "SECOND"])
        );
    }

    #[test]
    fn records_local_generation_history_separately_from_sync() {
        let mut db = Database::open_in_memory().unwrap();
        let id = db
            .record_achievement_generation(
                "480",
                "goldberg",
                Path::new("/games/spacewar/steam_settings"),
                Some(Path::new(
                    "/games/spacewar/steam_settings/.krotrek-backups/one",
                )),
                r#"{"installed":true}"#,
            )
            .unwrap();
        let stored: (String, String) = db
            .raw_connection()
            .query_row(
                "SELECT emulator_family, report_json
                   FROM achievement_generation_history WHERE id = ?1",
                [id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(stored.0, "goldberg");
        assert_eq!(stored.1, r#"{"installed":true}"#);
    }

    #[test]
    fn sessions_checkpoint_and_recover_at_last_durable_duration() {
        let mut db = Database::open_in_memory().unwrap();
        let profile = profile();
        db.upsert_profile(&profile).unwrap();
        let start = DateTime::parse_from_rfc3339("2026-09-09T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let active = db.begin_session(profile.id, "480", start).unwrap();
        let checkpoint = start + chrono::Duration::seconds(20);
        db.checkpoint_session(active.session_id, 20, checkpoint)
            .unwrap();
        let recovered = db
            .recover_active_sessions(start + chrono::Duration::hours(2))
            .unwrap();
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].duration_seconds, 20);
        assert_eq!(recovered[0].ended_at, checkpoint);
        assert_eq!(db.active_sessions().unwrap().len(), 0);
        let batch = db.pending_batch("480", 100, 100).unwrap().unwrap();
        assert_eq!(batch.payload.sessions[0].duration_seconds, 20);
    }

    #[test]
    fn later_locked_to_unlocked_transition_notifies_and_zero_sessions_are_discarded() {
        let mut db = Database::open_in_memory().unwrap();
        let profile = profile();
        db.upsert_profile(&profile).unwrap();
        let now = Utc::now();
        assert!(db
            .record_achievement_snapshot(
                profile.id,
                &[AchievementObservation {
                    achievement_key: "LATER".into(),
                    unlocked: false,
                    unlocked_at: None,
                }],
            )
            .unwrap()
            .is_empty());
        let unlocks = db
            .record_achievement_snapshot(
                profile.id,
                &[AchievementObservation::unlocked("LATER", Some(now))],
            )
            .unwrap();
        assert_eq!(unlocks.len(), 1);

        let active = db.begin_session(profile.id, "480", now).unwrap();
        assert!(db
            .close_session(active.session_id, 0, now)
            .unwrap()
            .is_none());
        assert!(db.active_sessions().unwrap().is_empty());
    }

    #[test]
    fn achievement_snapshots_are_additive_and_first_scan_is_silent() {
        let mut db = Database::open_in_memory().unwrap();
        let profile = profile();
        db.upsert_profile(&profile).unwrap();
        let unlock_time = DateTime::parse_from_rfc3339("2026-09-09T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        assert!(db
            .record_achievement_snapshot(
                profile.id,
                &[AchievementObservation::unlocked("FIRST", Some(unlock_time))],
            )
            .unwrap()
            .is_empty());
        let later = unlock_time + chrono::Duration::hours(1);
        assert_eq!(
            db.record_achievement_snapshot(
                profile.id,
                &[AchievementObservation::unlocked("SECOND", Some(later))],
            )
            .unwrap()
            .len(),
            1
        );
        // A locked parser snapshot cannot relock FIRST, and an older unlock
        // timestamp wins when the source learns it later.
        assert!(db
            .record_achievement_snapshot(
                profile.id,
                &[
                    AchievementObservation {
                        achievement_key: "FIRST".into(),
                        unlocked: false,
                        unlocked_at: None,
                    },
                    AchievementObservation::unlocked(
                        "FIRST",
                        Some(unlock_time - chrono::Duration::days(1))
                    ),
                ],
            )
            .unwrap()
            .is_empty());
        let batch = db.pending_batch("480", 100, 100).unwrap().unwrap();
        assert_eq!(batch.payload.achievements.len(), 2);
        assert_eq!(batch.payload.achievements[0].achievement_key, "FIRST");
        assert_eq!(
            batch.payload.achievements[0].unlocked_at,
            Some(unlock_time - chrono::Duration::days(1))
        );
    }

    #[test]
    fn sync_success_is_idempotent_and_retry_state_is_visible() {
        let mut db = Database::open_in_memory().unwrap();
        let profile = profile();
        db.upsert_profile(&profile).unwrap();
        let now = Utc::now();
        let active = db.begin_session(profile.id, "480", now).unwrap();
        db.close_session(active.session_id, 1, now).unwrap();
        let batch = db.pending_batch("480", 100, 100).unwrap().unwrap();
        db.mark_sync_retry("480", now + chrono::Duration::seconds(30), "offline")
            .unwrap();
        assert_eq!(db.pending_game_ids(now).unwrap(), Vec::<String>::new());
        assert_eq!(db.sync_status(now).unwrap().state, SyncState::Retrying);
        db.mark_sync_succeeded("480", &batch.session_ids, &batch.achievement_keys)
            .unwrap();
        assert!(db.pending_batch("480", 100, 100).unwrap().is_none());
        assert_eq!(db.sync_status(now).unwrap().state, SyncState::Idle);
    }

    #[test]
    fn krollect_catalog_queue_is_independent_and_idempotent() {
        let mut db = Database::open_in_memory().unwrap();
        let now = Utc::now();
        db.upsert_achievement_catalog(&catalog("KROLLECT", now))
            .unwrap();
        let pending = db.pending_krollect_catalogs(now).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(db.krollect_pending_counts().unwrap().0, 1);
        db.mark_krollect_catalog_succeeded(
            &pending[0].app_id,
            &pending[0].language,
            &pending[0].digest,
        )
        .unwrap();
        assert!(db.pending_krollect_catalogs(now).unwrap().is_empty());
        assert_eq!(db.krollect_pending_counts().unwrap().0, 0);
    }

    #[test]
    fn conflicting_profile_or_session_data_is_not_silently_accepted() {
        let mut db = Database::open_in_memory().unwrap();
        let profile = profile();
        db.upsert_profile(&profile).unwrap();
        let mut other = profile.clone();
        other.id = Uuid::new_v4();
        other.app_id = "481".into();
        db.upsert_profile(&other).unwrap();
        assert_eq!(db.list_profiles().unwrap().len(), 2);
        let duplicate_app = GameProfile::new(
            "480",
            "Duplicate",
            AchievementParserKind::GoldbergJson,
            "/tmp/a",
        )
        .unwrap();
        assert!(db.upsert_profile(&duplicate_app).is_err());
    }

    #[test]
    fn foreign_keys_prevent_orphaned_rows() {
        let db = Database::open_in_memory().unwrap();
        let error = db
            .raw_connection()
            .execute(
                "INSERT INTO completed_sessions
                   (session_id, profile_id, app_id, duration_seconds, ended_at, created_at)
                 VALUES ('11111111-1111-4111-8111-111111111111', 'nope', '480', 1, ?1, ?1)",
                [Utc::now().to_rfc3339()],
            )
            .unwrap_err();
        assert!(error.to_string().to_lowercase().contains("foreign key"));
    }
}
