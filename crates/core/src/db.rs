use crate::Timestamp;
use crate::catalog::{AchievementCatalog, CatalogCompleteness};
use crate::models::{
    AchievementObservation, AchievementParserKind, AchievementUnlock, ActiveSession, AvailableGame,
    BindingMethod, CompletedSession, DiscoveryScanStatus, GameProfile, GameProgressSync,
    LibraryAchievement, LibraryGameDetail, LibraryGameSummary, LibrarySourceStatus, SourceHealth,
    SteamAppId, SyncAchievement, SyncSession, SyncState, SyncStatus,
};
use crate::transfer::{
    ExportAchievement, ExportGame, ExportOrigin, ExportRequest, ExportSession, ImportGameReport,
    ImportReport, SessionExport, TransferSession,
};
use rusqlite::{
    Connection, ErrorCode, OptionalExtension, Transaction, TransactionBehavior, params,
    params_from_iter,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::convert::TryFrom;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration as StdDuration, Instant};
use thiserror::Error;
use uuid::Uuid;

const SCHEMA_VERSION: i32 = 10;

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

pub type CleanupStatusEntry = (Uuid, PathBuf, String, Option<String>);

/// App id, title, duration, end time, origin instance id, and origin label.
type ExportSessionRow = (String, String, i64, String, Option<String>, Option<String>);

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
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i32 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if !matches!(version, 0 | 6 | 7 | 8 | 9 | SCHEMA_VERSION) {
            return Err(DatabaseError::Profile(format!(
                "database schema {version} is incompatible with this clean-start build; move or delete the Krotrek data directory and start again"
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
                   game_install_path TEXT,
                   binding_method TEXT,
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
                 CREATE UNIQUE INDEX IF NOT EXISTS achievement_sources_path_idx
                   ON achievement_sources(profile_id, state_path);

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
                 );

                 CREATE TABLE IF NOT EXISTS achievement_assets (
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

                 -- The krollect_ tables are named after the server that
                 -- became part of Kronoir.  Existing databases have them.
                 CREATE TABLE IF NOT EXISTS krollect_catalog_sync (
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

                 -- No longer used: images are never uploaded.  Kept because
                 -- older builds with this schema version query it.
                 CREATE TABLE IF NOT EXISTS krollect_asset_sync (
                   sha256 TEXT PRIMARY KEY NOT NULL,
                   state TEXT NOT NULL DEFAULT 'idle',
                   attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
                   next_attempt_at TEXT,
                   last_error TEXT,
                   FOREIGN KEY(sha256) REFERENCES achievement_assets(sha256)
                     ON DELETE CASCADE
                 );
                 CREATE INDEX IF NOT EXISTS kronoir_catalog_sync_due_idx
                   ON krollect_catalog_sync(state, next_attempt_at);
                 CREATE INDEX IF NOT EXISTS kronoir_asset_sync_due_idx
                   ON krollect_asset_sync(state, next_attempt_at);

                 CREATE TABLE IF NOT EXISTS discovery_source_state (
                   profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
                   source_path TEXT NOT NULL,
                   location_id TEXT NOT NULL,
                   prefix_path TEXT,
                   detection TEXT NOT NULL,
                   health TEXT NOT NULL,
                   runtime_exists INTEGER NOT NULL CHECK (runtime_exists IN (0, 1)),
                   first_seen_at TEXT NOT NULL,
                   last_seen_at TEXT NOT NULL,
                   last_error TEXT,
                   PRIMARY KEY(profile_id, source_path, location_id)
                 );
                 CREATE INDEX IF NOT EXISTS discovery_source_location_idx
                   ON discovery_source_state(location_id, profile_id);

                 CREATE TABLE IF NOT EXISTS discovery_scan_status (
                   location_id TEXT PRIMARY KEY NOT NULL,
                   state TEXT NOT NULL,
                   started_at TEXT,
                   completed_at TEXT,
                   duration_ms INTEGER,
                   directories_examined INTEGER NOT NULL DEFAULT 0,
                   results_found INTEGER NOT NULL DEFAULT 0,
                   truncated INTEGER NOT NULL DEFAULT 0 CHECK (truncated IN (0, 1)),
                   error TEXT
                 );

                 CREATE TABLE IF NOT EXISTS game_metadata (
                   app_id TEXT PRIMARY KEY NOT NULL,
                   title TEXT,
                   cover_url TEXT,
                   cover_path TEXT,
                   state TEXT NOT NULL DEFAULT 'pending',
                   attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
                   fetched_at TEXT,
                   next_attempt_at TEXT,
                   last_error TEXT
                 );

                 CREATE TABLE IF NOT EXISTS cleanup_queue (
                   id TEXT PRIMARY KEY NOT NULL,
                   path TEXT NOT NULL UNIQUE,
                   kind TEXT NOT NULL,
                   created_at TEXT NOT NULL,
                   last_error TEXT
                 );",
            )?;
        }
        if version == 0 || version == 6 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS binding_watches (
                   profile_id TEXT PRIMARY KEY NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
                   deadline_at TEXT NOT NULL,
                   completed INTEGER NOT NULL DEFAULT 0 CHECK (completed IN (0, 1))
                 );
                 CREATE TABLE IF NOT EXISTS binding_folder_attempts (
                   profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
                   folder_path TEXT NOT NULL,
                   completed_at TEXT NOT NULL,
                   PRIMARY KEY(profile_id, folder_path)
                 );",
            )?;
        }
        if version == 6 || version == 7 {
            let has_method: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('profiles') WHERE name = 'binding_method')",
                [],
                |row| row.get(0),
            )?;
            if !has_method {
                tx.execute_batch("ALTER TABLE profiles ADD COLUMN binding_method TEXT;")?;
            }
        }
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS krollect_contact (
               endpoint TEXT PRIMARY KEY NOT NULL,
               connected_at TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS local_instance (
               id TEXT PRIMARY KEY NOT NULL
             );
             -- Steam games a location found but has not imported.  Added
             -- without a version bump: older builds ignore the table.
             CREATE TABLE IF NOT EXISTS available_games (
               location_id TEXT NOT NULL,
               app_id TEXT NOT NULL,
               title TEXT,
               stats_path TEXT NOT NULL,
               fingerprint TEXT NOT NULL,
               unlocked_keys TEXT NOT NULL,
               total_achievements INTEGER NOT NULL CHECK (total_achievements >= 0),
               last_played TEXT,
               PRIMARY KEY(location_id, app_id)
             );",
        )?;
        // Version 10: play-history transfer.  NULL origin columns mean the
        // session was recorded on this machine.
        for column in [
            "origin_instance_id",
            "origin_label",
            "imported_at",
            "exported_at",
        ] {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('completed_sessions') WHERE name = ?1)",
                [column],
                |row| row.get(0),
            )?;
            if !exists {
                tx.execute_batch(&format!(
                    "ALTER TABLE completed_sessions ADD COLUMN {column} TEXT;"
                ))?;
            }
        }
        tx.execute(
            "INSERT INTO local_instance (id)
             SELECT ?1 WHERE NOT EXISTS (SELECT 1 FROM local_instance)",
            [Uuid::new_v4().to_string()],
        )?;
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        tx.commit()?;
        Ok(())
    }

    pub fn schema_version(&self) -> Result<i32, DatabaseError> {
        Ok(self
            .conn
            .pragma_query_value(None, "user_version", |row| row.get(0))?)
    }

    pub fn record_kronoir_contact(
        &mut self,
        endpoint: &str,
        connected_at: Timestamp,
    ) -> Result<(), DatabaseError> {
        self.conn.execute(
            "INSERT INTO krollect_contact (endpoint, connected_at) VALUES (?1, ?2)
             ON CONFLICT(endpoint) DO UPDATE SET connected_at = excluded.connected_at",
            params![endpoint, connected_at.to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn last_kronoir_contact(&self, endpoint: &str) -> Result<Option<Timestamp>, DatabaseError> {
        let value: Option<String> = self
            .conn
            .query_row(
                "SELECT connected_at FROM krollect_contact WHERE endpoint = ?1",
                [endpoint],
                |row| row.get(0),
            )
            .optional()?;
        value.map(|value| parse_timestamp(&value)).transpose()
    }

    /// Load the last durable catalog revision for tracking and notifications.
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

    /// Games whose catalog in `language` has an achievement without a
    /// downloaded icon.
    pub fn apps_with_missing_icons(&self, language: &str) -> Result<Vec<String>, DatabaseError> {
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT app_id FROM achievement_definitions
              WHERE language = ?1
                AND (unlocked_asset_sha256 IS NULL OR locked_asset_sha256 IS NULL)
              ORDER BY app_id",
        )?;
        let rows = statement
            .query_map([language], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// API names of the achievements unlocked in a game.
    pub fn unlocked_achievement_keys(
        &self,
        app_id: &str,
    ) -> Result<HashSet<String>, DatabaseError> {
        let mut statement = self.conn.prepare(
            "SELECT achievement_key FROM achievement_observations
              WHERE app_id = ?1 AND unlocked = 1",
        )?;
        let rows = statement
            .query_map([app_id], |row| row.get(0))?
            .collect::<Result<HashSet<_>, _>>()?;
        Ok(rows)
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
        let now = Timestamp::now().to_rfc3339();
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
        let digest = kronoir_digest(&catalog)?;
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
        // Kronoir catalogs carry public source URLs and identifiers only.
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

    pub fn pending_kronoir_catalogs(
        &self,
        now: Timestamp,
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
            if let Some(next_attempt_at) = next_attempt_at
                && parse_timestamp(&next_attempt_at)? > now
            {
                continue;
            }
            let catalog: AchievementCatalog = serde_json::from_str(&json).map_err(|error| {
                DatabaseError::Profile(format!("stored catalog is invalid: {error}"))
            })?;
            let digest = match digest {
                Some(digest) => digest,
                None => kronoir_digest(&catalog)?,
            };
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

    pub fn mark_kronoir_catalog_succeeded(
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

    pub fn mark_kronoir_catalog_retry(
        &mut self,
        app_id: &str,
        language: &str,
        next_attempt_at: Timestamp,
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

    pub fn block_kronoir_catalog(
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

    pub fn kronoir_next_attempt_at(
        &self,
        now: Timestamp,
    ) -> Result<Option<Timestamp>, DatabaseError> {
        let catalog: Option<String> = self.conn.query_row(
            "SELECT MIN(next_attempt_at) FROM krollect_catalog_sync
              WHERE state = 'retrying' AND next_attempt_at IS NOT NULL",
            [],
            |row| row.get(0),
        )?;
        let next = catalog.map(|value| parse_timestamp(&value)).transpose()?;
        Ok(next.filter(|value| *value > now))
    }

    pub fn kronoir_pending_catalog_count(&self) -> Result<u64, DatabaseError> {
        let catalogs: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM achievement_catalogs c
              LEFT JOIN krollect_catalog_sync q
                ON q.app_id = c.app_id AND q.language = c.language
             WHERE q.state IS NULL OR q.state NOT IN ('blocked', 'synced')",
            [],
            |row| row.get(0),
        )?;
        u64::try_from(catalogs).map_err(|_| DatabaseError::IntegerRange)
    }

    pub fn list_profiles(&self) -> Result<Vec<StoredProfile>, DatabaseError> {
        let mut statement = self.conn.prepare(
            "SELECT id, app_id, display_name, enabled, notifications_enabled, parser,
                    definition_path, runtime_state_path, game_install_path, initial_scan_done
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
                    game_install_path: row.get(8)?,
                    initial_scan_done: row.get::<_, i64>(9)? != 0,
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
                        definition_path, runtime_state_path, game_install_path, initial_scan_done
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
                        game_install_path: row.get(8)?,
                        initial_scan_done: row.get::<_, i64>(9)? != 0,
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
            game_install_path: row.game_install_path.map(PathBuf::from),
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
        if profile
            .game_install_path
            .as_ref()
            .is_some_and(|path| !path.is_absolute())
        {
            return Err(DatabaseError::Profile(
                "game install path must be absolute".to_owned(),
            ));
        }
        // An empty runtime path is allowed: it marks a game without a local
        // achievement source, such as one added by importing play history.
        let id = profile.id.to_string();
        let method_changed = self
            .profile(profile.id)?
            .is_none_or(|stored| stored.profile.matchers != profile.matchers);
        let now = Timestamp::now().to_rfc3339();
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO profiles (
                id, app_id, display_name, enabled, notifications_enabled, parser,
                definition_path, runtime_state_path, game_install_path, initial_scan_done,
                created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, ?10, ?10)
             ON CONFLICT(id) DO UPDATE SET
                app_id = excluded.app_id,
                display_name = excluded.display_name,
                enabled = excluded.enabled,
                game_install_path = COALESCE(excluded.game_install_path, profiles.game_install_path),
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
                profile
                    .game_install_path
                    .as_ref()
                    .map(|path| path_string(path)),
                now,
            ],
        )?;
        if method_changed {
            tx.execute(
                "UPDATE profiles SET binding_method = ?2 WHERE id = ?1",
                params![
                    id,
                    (!profile.matchers.is_empty()).then_some(BindingMethod::ProfileEditor.as_str())
                ],
            )?;
        }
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

    pub fn set_game_install_path(
        &mut self,
        profile_id: Uuid,
        path: Option<&Path>,
    ) -> Result<(), DatabaseError> {
        if path.is_some_and(|path| path.as_os_str().is_empty() || !path.is_absolute()) {
            return Err(DatabaseError::Profile(
                "game install path must be absolute and nonempty".to_owned(),
            ));
        }
        let changed = self.conn.execute(
            "UPDATE profiles SET game_install_path = ?2, updated_at = ?3 WHERE id = ?1",
            params![
                profile_id.to_string(),
                path.map(path_string),
                Timestamp::now().to_rfc3339(),
            ],
        )?;
        if changed == 0 {
            return Err(DatabaseError::Profile(
                "library game does not exist".to_owned(),
            ));
        }
        Ok(())
    }

    pub fn binding_watches(&self) -> Result<Vec<(Uuid, Timestamp, bool)>, DatabaseError> {
        let mut statement = self
            .conn
            .prepare("SELECT profile_id, deadline_at, completed FROM binding_watches")?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)? != 0,
            ))
        })?;
        rows.map(|row| {
            let (id, deadline, completed) = row?;
            let deadline = Timestamp::parse_rfc3339(&deadline)
                .map_err(|_| DatabaseError::Timestamp(deadline))?;
            Ok((parse_uuid(&id)?, deadline, completed))
        })
        .collect()
    }

    pub fn complete_binding_watch(&mut self, profile_id: Uuid) -> Result<(), DatabaseError> {
        self.conn.execute(
            "UPDATE binding_watches SET completed = 1 WHERE profile_id = ?1",
            [profile_id.to_string()],
        )?;
        Ok(())
    }

    pub fn folder_binding_attempted(
        &self,
        profile_id: Uuid,
        folder: &Path,
    ) -> Result<bool, DatabaseError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM binding_folder_attempts
              WHERE profile_id = ?1 AND folder_path = ?2)",
            params![profile_id.to_string(), path_string(folder)],
            |row| row.get::<_, i64>(0),
        )? != 0)
    }

    pub fn record_folder_binding_attempt(
        &mut self,
        profile_id: Uuid,
        folder: &Path,
    ) -> Result<(), DatabaseError> {
        self.conn.execute(
            "INSERT OR IGNORE INTO binding_folder_attempts
             (profile_id, folder_path, completed_at) VALUES (?1, ?2, ?3)",
            params![
                profile_id.to_string(),
                path_string(folder),
                Timestamp::now().to_rfc3339()
            ],
        )?;
        Ok(())
    }

    pub fn bind_profile_if_unbound(
        &mut self,
        profile_id: Uuid,
        matcher: &crate::models::ProcessMatcher,
        method: BindingMethod,
    ) -> Result<bool, DatabaseError> {
        if matcher.executable.trim().is_empty() {
            return Err(DatabaseError::Profile(
                "process executable cannot be empty".to_owned(),
            ));
        }
        let tx = self.conn.transaction()?;
        let changed = tx.execute(
            "INSERT INTO process_matchers
             (profile_id, executable, path_prefix, wine_prefix, command_line_suffix)
             SELECT ?1, ?2, ?3, ?4, ?5
             WHERE EXISTS(SELECT 1 FROM profiles WHERE id = ?1)
               AND NOT EXISTS(SELECT 1 FROM process_matchers WHERE profile_id = ?1)",
            params![
                profile_id.to_string(),
                matcher.executable,
                matcher.path_prefix.as_ref().map(|p| path_string(p)),
                matcher.wine_prefix.as_ref().map(|p| path_string(p)),
                matcher.command_line_suffix,
            ],
        )?;
        if changed != 0 {
            tx.execute(
                "UPDATE profiles SET binding_method = ?2 WHERE id = ?1",
                params![profile_id.to_string(), method.as_str()],
            )?;
        }
        tx.commit()?;
        Ok(changed != 0)
    }

    pub fn replace_profile_matcher(
        &mut self,
        profile_id: Uuid,
        matcher: &crate::models::ProcessMatcher,
        method: BindingMethod,
    ) -> Result<(), DatabaseError> {
        if matcher.executable.trim().is_empty() {
            return Err(DatabaseError::Profile(
                "process executable cannot be empty".to_owned(),
            ));
        }
        let tx = self.conn.transaction()?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM profiles WHERE id = ?1)",
            [profile_id.to_string()],
            |row| row.get::<_, i64>(0),
        )? != 0;
        if !exists {
            return Err(DatabaseError::Profile(
                "library game does not exist".to_owned(),
            ));
        }
        tx.execute(
            "DELETE FROM process_matchers WHERE profile_id = ?1",
            [profile_id.to_string()],
        )?;
        tx.execute(
            "INSERT INTO process_matchers
             (profile_id, executable, path_prefix, wine_prefix, command_line_suffix)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                profile_id.to_string(),
                matcher.executable,
                matcher.path_prefix.as_ref().map(|p| path_string(p)),
                matcher.wine_prefix.as_ref().map(|p| path_string(p)),
                matcher.command_line_suffix,
            ],
        )?;
        tx.execute(
            "UPDATE profiles SET binding_method = ?2 WHERE id = ?1",
            params![profile_id.to_string(), method.as_str()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Add a game the Steam client launched to the Library, with no sources
    /// or matchers; it is tracked by AppID.  Returns false when the AppID is
    /// already in the Library.
    /// Add a game the Steam client launched.  Without a local `title` it is
    /// named `Steam <appid>` until its metadata arrives.
    pub fn add_launched_game(
        &mut self,
        app_id: &str,
        title: Option<&str>,
    ) -> Result<bool, DatabaseError> {
        crate::models::canonical_steam_app_id(app_id)
            .map_err(|error| DatabaseError::Profile(error.to_string()))?;
        let now = Timestamp::now().to_rfc3339();
        let tx = self.conn.transaction()?;
        let inserted = tx.execute(
            "INSERT INTO profiles
               (id, app_id, display_name, enabled, notifications_enabled, parser,
                definition_path, runtime_state_path, initial_scan_done, created_at, updated_at)
             SELECT ?1, ?2, ?3, 1, 1, ?4, NULL, '', 0, ?5, ?5
              WHERE NOT EXISTS (SELECT 1 FROM profiles WHERE app_id = ?2)",
            params![
                Uuid::new_v4().to_string(),
                app_id,
                title
                    .map(str::trim)
                    .filter(|title| !title.is_empty())
                    .map_or_else(|| format!("Steam {app_id}"), ToOwned::to_owned),
                AchievementParserKind::GoldbergJson.as_str(),
                now,
            ],
        )? > 0;
        if inserted {
            tx.execute(
                "INSERT INTO game_metadata (app_id, state, attempts)
                 VALUES (?1, 'pending', 0) ON CONFLICT(app_id) DO NOTHING",
                [app_id],
            )?;
        }
        tx.commit()?;
        Ok(inserted)
    }

    /// Merge one daemon-discovered runtime source without replacing any
    /// user-managed matcher, toggle, name, or existing source.
    #[allow(clippy::too_many_arguments)]
    pub fn merge_discovered_source(
        &mut self,
        app_id: &str,
        kind: AchievementParserKind,
        state_path: &Path,
        definition_path: Option<&Path>,
        location_id: Uuid,
        prefix_path: Option<&Path>,
        detection: &str,
        runtime_exists: bool,
    ) -> Result<(Uuid, bool), DatabaseError> {
        crate::models::canonical_steam_app_id(app_id)
            .map_err(|error| DatabaseError::Profile(error.to_string()))?;
        let now = Timestamp::now().to_rfc3339();
        let tx = self.conn.transaction()?;
        let existing: Option<String> = tx
            .query_row(
                "SELECT id FROM profiles WHERE app_id = ?1",
                [app_id],
                |row| row.get(0),
            )
            .optional()?;
        let created = existing.is_none();
        let profile_id = existing.unwrap_or_else(|| Uuid::new_v4().to_string());
        if created {
            tx.execute(
                "INSERT INTO profiles
                   (id, app_id, display_name, enabled, notifications_enabled, parser,
                    definition_path, runtime_state_path, initial_scan_done, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 1, 1, ?4, ?5, ?6, 0, ?7, ?7)",
                params![
                    profile_id,
                    app_id,
                    format!("Steam {app_id}"),
                    kind.as_str(),
                    definition_path.map(path_string),
                    path_string(state_path),
                    now,
                ],
            )?;
        }
        let inserted = tx.execute(
            "INSERT INTO achievement_sources (profile_id, kind, state_path, definition_path)
             VALUES (?1, ?2, ?3,
                     COALESCE(?4, (SELECT definition_path FROM profiles WHERE id = ?1)))
             ON CONFLICT(profile_id, state_path) DO NOTHING",
            params![
                profile_id,
                kind.as_str(),
                path_string(state_path),
                definition_path.map(path_string),
            ],
        )? > 0;
        if inserted && !created {
            // A newly attached historical source must establish a silent
            // combined baseline before it can generate transitions.
            tx.execute(
                "UPDATE profiles SET initial_scan_done = 0, updated_at = ?2 WHERE id = ?1",
                params![profile_id, now],
            )?;
        }
        if let Some(prefix) = prefix_path {
            tx.execute(
                "INSERT INTO discovery_roots (profile_id, path)
                 SELECT ?1, ?2 WHERE NOT EXISTS (
                   SELECT 1 FROM discovery_roots WHERE profile_id = ?1 AND path = ?2
                 )",
                params![profile_id, path_string(prefix)],
            )?;
        }
        tx.execute(
            "INSERT INTO discovery_source_state
               (profile_id, source_path, location_id, prefix_path, detection, health,
                runtime_exists, first_seen_at, last_seen_at, last_error)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, NULL)
             ON CONFLICT(profile_id, source_path, location_id) DO UPDATE SET
               prefix_path = excluded.prefix_path,
               detection = excluded.detection,
               health = excluded.health,
               runtime_exists = excluded.runtime_exists,
               last_seen_at = excluded.last_seen_at,
               last_error = NULL",
            params![
                profile_id,
                path_string(state_path),
                location_id.to_string(),
                prefix_path.map(path_string),
                detection,
                if runtime_exists { "healthy" } else { "waiting" },
                bool_int(runtime_exists),
                now,
            ],
        )?;
        tx.execute(
            "INSERT INTO game_metadata (app_id, state, attempts)
             VALUES (?1, 'pending', 0) ON CONFLICT(app_id) DO NOTHING",
            [app_id],
        )?;
        if created && prefix_path.is_some() {
            tx.execute(
                "INSERT INTO binding_watches (profile_id, deadline_at)
                 VALUES (?1, ?2)",
                params![
                    profile_id,
                    (Timestamp::now() + time::Duration::seconds(60)).to_rfc3339(),
                ],
            )?;
        }
        tx.commit()?;
        Ok((parse_uuid(&profile_id)?, created))
    }

    /// Forget what a location found outside `root`, the folder it points at
    /// now.  Sources another location also found stay.  Returns each affected
    /// game with the prefix its forgotten source was in.
    pub fn forget_location_sources_outside(
        &mut self,
        location_id: Uuid,
        root: &Path,
    ) -> Result<Vec<(Uuid, Option<PathBuf>)>, DatabaseError> {
        let location = location_id.to_string();
        let tx = self.conn.transaction()?;
        let outside = |path: &String| !Path::new(path).starts_with(root);
        let stale = tx
            .prepare(
                "SELECT profile_id, source_path, prefix_path FROM discovery_source_state
                  WHERE location_id = ?1",
            )?
            .query_map([&location], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter(|(_, source_path, _)| outside(source_path))
            .collect::<Vec<_>>();
        let mut affected = Vec::new();
        for (profile_id, source_path, prefix_path) in stale {
            tx.execute(
                "DELETE FROM discovery_source_state
                  WHERE profile_id = ?1 AND source_path = ?2 AND location_id = ?3",
                params![profile_id, source_path, location],
            )?;
            let found_elsewhere: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM discovery_source_state
                                WHERE profile_id = ?1 AND source_path = ?2)",
                params![profile_id, source_path],
                |row| row.get(0),
            )?;
            if !found_elsewhere {
                delete_source(&tx, &profile_id, &source_path, prefix_path.as_slice())?;
                affected.push((parse_uuid(&profile_id)?, prefix_path.map(PathBuf::from)));
            }
        }
        let available = tx
            .prepare("SELECT app_id, stats_path FROM available_games WHERE location_id = ?1")?
            .query_map([&location], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for (app_id, _) in available.iter().filter(|(_, path)| outside(path)) {
            tx.execute(
                "DELETE FROM available_games WHERE location_id = ?1 AND app_id = ?2",
                params![location, app_id],
            )?;
        }
        tx.commit()?;
        Ok(affected)
    }

    /// Detach one achievement source from a game.  Recorded unlocks stay.
    pub fn remove_achievement_source(
        &mut self,
        profile_id: Uuid,
        source_path: &Path,
    ) -> Result<bool, DatabaseError> {
        let profile_id = profile_id.to_string();
        let source_path = path_string(source_path);
        let tx = self.conn.transaction()?;
        let prefixes = tx
            .prepare(
                "SELECT DISTINCT prefix_path FROM discovery_source_state
                  WHERE profile_id = ?1 AND source_path = ?2 AND prefix_path IS NOT NULL",
            )?
            .query_map(params![profile_id, source_path], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<Result<Vec<_>, _>>()?;
        tx.execute(
            "DELETE FROM discovery_source_state WHERE profile_id = ?1 AND source_path = ?2",
            params![profile_id, source_path],
        )?;
        let removed = delete_source(&tx, &profile_id, &source_path, &prefixes)?;
        tx.commit()?;
        Ok(removed)
    }

    /// Point a game's executable binding and install folder at `new` where
    /// they were inside the prefix `old`.
    pub fn move_profile_prefix(
        &mut self,
        profile_id: Uuid,
        old: &Path,
        new: &Path,
    ) -> Result<(), DatabaseError> {
        let Some(stored) = self.profile(profile_id)? else {
            return Ok(());
        };
        let moved = |path: &Option<PathBuf>| {
            let rest = path.as_ref()?.strip_prefix(old).ok()?;
            // Joining an empty path would add a trailing slash.
            Some(path_string(&if rest.as_os_str().is_empty() {
                new.to_path_buf()
            } else {
                new.join(rest)
            }))
        };
        let id = profile_id.to_string();
        let tx = self.conn.transaction()?;
        for matcher in &stored.profile.matchers {
            for (column, path) in [
                ("wine_prefix", &matcher.wine_prefix),
                ("path_prefix", &matcher.path_prefix),
            ] {
                if let Some(moved) = moved(path) {
                    tx.execute(
                        &format!(
                            "UPDATE process_matchers SET {column} = ?2
                              WHERE profile_id = ?1 AND {column} = ?3"
                        ),
                        params![id, moved, path.as_deref().map(path_string)],
                    )?;
                }
            }
        }
        if let Some(moved) = moved(&stored.profile.game_install_path) {
            tx.execute(
                "UPDATE profiles SET game_install_path = ?2 WHERE id = ?1",
                params![id, moved],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Whether a game has no achievement source and nothing a user would
    /// miss: no play time, unlock, executable, install folder, or changed
    /// switch.
    pub fn is_empty_game(&self, profile_id: Uuid) -> Result<bool, DatabaseError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(
               SELECT 1 FROM profiles p
                WHERE p.id = ?1 AND p.runtime_state_path = '' AND p.game_install_path IS NULL
                  AND p.enabled = 1 AND p.notifications_enabled = 1
                  AND NOT EXISTS(SELECT 1 FROM achievement_sources WHERE profile_id = p.id)
                  AND NOT EXISTS(SELECT 1 FROM process_matchers WHERE profile_id = p.id)
                  AND NOT EXISTS(SELECT 1 FROM active_sessions WHERE profile_id = p.id)
                  AND NOT EXISTS(SELECT 1 FROM completed_sessions WHERE profile_id = p.id)
                  AND NOT EXISTS(SELECT 1 FROM achievement_observations
                                  WHERE profile_id = p.id AND unlocked = 1))",
            [profile_id.to_string()],
            |row| row.get(0),
        )?)
    }

    pub fn mark_location_sources_missing(
        &mut self,
        location_id: Uuid,
    ) -> Result<(), DatabaseError> {
        self.conn.execute(
            "UPDATE discovery_source_state
                SET health = 'missing', runtime_exists = 0
              WHERE location_id = ?1",
            [location_id.to_string()],
        )?;
        Ok(())
    }

    pub fn mark_location_sources_unreadable(
        &mut self,
        location_id: Uuid,
        error: &str,
    ) -> Result<(), DatabaseError> {
        self.conn.execute(
            "UPDATE discovery_source_state
                SET health = 'unreadable', last_error = ?2
              WHERE location_id = ?1",
            params![location_id.to_string(), error],
        )?;
        Ok(())
    }

    /// Prefixes recognized during earlier scans are cheap, high-value roots.
    /// The daemon inspects them before walking a possibly large container.
    pub fn known_prefix_roots(&self, location_id: Uuid) -> Result<Vec<PathBuf>, DatabaseError> {
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT prefix_path FROM discovery_source_state
              WHERE location_id = ?1 AND prefix_path IS NOT NULL
              ORDER BY prefix_path",
        )?;
        let roots = statement
            .query_map([location_id.to_string()], |row| {
                row.get::<_, String>(0).map(PathBuf::from)
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(roots)
    }

    pub fn record_discovery_scan(
        &mut self,
        status: &DiscoveryScanStatus,
    ) -> Result<(), DatabaseError> {
        self.conn.execute(
            "INSERT INTO discovery_scan_status
               (location_id, state, started_at, completed_at, duration_ms,
                directories_examined, results_found, truncated, error)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(location_id) DO UPDATE SET
               state = excluded.state, started_at = excluded.started_at,
               completed_at = excluded.completed_at, duration_ms = excluded.duration_ms,
               directories_examined = excluded.directories_examined,
               results_found = excluded.results_found, truncated = excluded.truncated,
               error = excluded.error",
            params![
                status.location_id.to_string(),
                status.state,
                status.started_at.map(|value| value.to_rfc3339()),
                status.completed_at.map(|value| value.to_rfc3339()),
                status.duration_ms.map(sqlite_i64).transpose()?,
                sqlite_i64(status.directories_examined)?,
                sqlite_i64(status.results_found)?,
                bool_int(status.truncated),
                status.error,
            ],
        )?;
        Ok(())
    }

    pub fn discovery_scan_statuses(&self) -> Result<Vec<DiscoveryScanStatus>, DatabaseError> {
        let mut statement = self.conn.prepare(
            "SELECT location_id, state, started_at, completed_at, duration_ms,
                    directories_examined, results_found, truncated, error
               FROM discovery_scan_status ORDER BY location_id",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, i64>(6)?,
                    row.get::<_, i64>(7)? != 0,
                    row.get::<_, Option<String>>(8)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|row| {
                Ok(DiscoveryScanStatus {
                    location_id: parse_uuid(&row.0)?,
                    state: row.1,
                    started_at: row.2.map(|value| parse_timestamp(&value)).transpose()?,
                    completed_at: row.3.map(|value| parse_timestamp(&value)).transpose()?,
                    duration_ms: row
                        .4
                        .map(|value| u64::try_from(value).map_err(|_| DatabaseError::IntegerRange))
                        .transpose()?,
                    directories_examined: u64::try_from(row.5)
                        .map_err(|_| DatabaseError::IntegerRange)?,
                    results_found: u64::try_from(row.6).map_err(|_| DatabaseError::IntegerRange)?,
                    truncated: row.7,
                    error: row.8,
                })
            })
            .collect()
    }

    pub fn profile_discovery_locations(
        &self,
        profile_id: Uuid,
    ) -> Result<Vec<Uuid>, DatabaseError> {
        let mut statement = self.conn.prepare(
            "SELECT DISTINCT location_id FROM discovery_source_state
              WHERE profile_id = ?1 ORDER BY location_id",
        )?;
        let ids = statement
            .query_map([profile_id.to_string()], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        ids.into_iter().map(|id| parse_uuid(&id)).collect()
    }

    /// Remove discovery state for locations that are no longer configured.
    /// Runtime sources and profiles are user data and remain untouched.
    pub fn retain_discovery_locations(
        &mut self,
        location_ids: &[Uuid],
    ) -> Result<(), DatabaseError> {
        let tx = self.conn.transaction()?;
        if location_ids.is_empty() {
            tx.execute("DELETE FROM discovery_source_state", [])?;
            tx.execute("DELETE FROM discovery_scan_status", [])?;
            tx.execute("DELETE FROM available_games", [])?;
        } else {
            let values = location_ids.iter().map(Uuid::to_string).collect::<Vec<_>>();
            let placeholders = (1..=values.len())
                .map(|index| format!("?{index}"))
                .collect::<Vec<_>>()
                .join(", ");
            for table in [
                "discovery_source_state",
                "discovery_scan_status",
                "available_games",
            ] {
                tx.execute(
                    &format!("DELETE FROM {table} WHERE location_id NOT IN ({placeholders})"),
                    params_from_iter(values.iter()),
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Every Steam game a location has recorded, in or out of the Library.
    pub fn available_games(&self, location_id: Uuid) -> Result<Vec<AvailableGame>, DatabaseError> {
        let mut statement = self.conn.prepare(
            "SELECT app_id, title, stats_path, fingerprint, unlocked_keys,
                    total_achievements, last_played
               FROM available_games WHERE location_id = ?1
              ORDER BY last_played DESC, app_id",
        )?;
        let rows = statement
            .query_map([location_id.to_string()], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, Option<String>>(6)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(
                |(app_id, title, stats_path, fingerprint, keys, total, last_played)| {
                    Ok(AvailableGame {
                        location_id,
                        app_id,
                        title,
                        stats_path: PathBuf::from(stats_path),
                        fingerprint,
                        unlocked_keys: serde_json::from_str(&keys).map_err(|error| {
                            DatabaseError::Profile(format!("stored unlocks are invalid: {error}"))
                        })?,
                        total_achievements: u64::try_from(total)
                            .map_err(|_| DatabaseError::IntegerRange)?,
                        last_played: last_played
                            .as_deref()
                            .and_then(|value| Timestamp::parse_rfc3339(value).ok()),
                    })
                },
            )
            .collect()
    }

    pub fn record_available_game(&mut self, game: &AvailableGame) -> Result<(), DatabaseError> {
        crate::models::canonical_steam_app_id(&game.app_id)
            .map_err(|error| DatabaseError::Profile(error.to_string()))?;
        let keys = serde_json::to_string(&game.unlocked_keys)
            .map_err(|error| DatabaseError::Profile(error.to_string()))?;
        self.conn.execute(
            "INSERT INTO available_games
               (location_id, app_id, title, stats_path, fingerprint, unlocked_keys,
                total_achievements, last_played)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(location_id, app_id) DO UPDATE SET
               title = COALESCE(excluded.title, available_games.title),
               stats_path = excluded.stats_path,
               fingerprint = excluded.fingerprint,
               unlocked_keys = excluded.unlocked_keys,
               total_achievements = excluded.total_achievements,
               last_played = excluded.last_played",
            params![
                game.location_id.to_string(),
                game.app_id,
                game.title,
                path_string(&game.stats_path),
                game.fingerprint,
                keys,
                i64::try_from(game.total_achievements).map_err(|_| DatabaseError::IntegerRange)?,
                game.last_played.map(|time| time.to_rfc3339()),
            ],
        )?;
        Ok(())
    }

    pub fn metadata_due_app_ids(
        &self,
        now: Timestamp,
        limit: usize,
    ) -> Result<Vec<String>, DatabaseError> {
        let mut statement = self.conn.prepare(
            "SELECT app_id FROM game_metadata
              WHERE state IN ('pending', 'retrying')
                AND (next_attempt_at IS NULL OR next_attempt_at <= ?1)
              ORDER BY app_id LIMIT ?2",
        )?;
        let rows = statement
            .query_map(
                params![
                    now.to_rfc3339(),
                    i64::try_from(limit).map_err(|_| DatabaseError::IntegerRange)?
                ],
                |row| row.get(0),
            )?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// When the stored catalog of a game was last fetched, if there is one.
    pub fn catalog_refreshed_at(
        &self,
        app_id: &str,
        language: &str,
    ) -> Result<Option<Timestamp>, DatabaseError> {
        let value: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT last_successful_refresh_at FROM achievement_catalogs
                  WHERE app_id = ?1 AND language = ?2",
                params![app_id, language],
                |row| row.get(0),
            )
            .optional()?;
        Ok(value
            .flatten()
            .and_then(|value| Timestamp::parse_rfc3339(&value).ok()))
    }

    pub fn metadata_attempts(&self, app_id: &str) -> Result<u32, DatabaseError> {
        let attempts: i64 = self
            .conn
            .query_row(
                "SELECT attempts FROM game_metadata WHERE app_id = ?1",
                [app_id],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(0);
        u32::try_from(attempts).map_err(|_| DatabaseError::IntegerRange)
    }

    pub fn record_game_metadata_success(
        &mut self,
        app_id: &str,
        title: Option<&str>,
        cover_url: Option<&str>,
        cover_path: Option<&Path>,
    ) -> Result<(), DatabaseError> {
        let now = Timestamp::now().to_rfc3339();
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE game_metadata SET title = ?2, cover_url = ?3, cover_path = ?4,
                    state = 'ready', attempts = 0, fetched_at = ?5,
                    next_attempt_at = NULL, last_error = NULL WHERE app_id = ?1",
            params![app_id, title, cover_url, cover_path.map(path_string), now],
        )?;
        if let Some(title) = title.filter(|value| !value.trim().is_empty()) {
            tx.execute(
                "UPDATE profiles SET display_name = ?2, updated_at = ?3
                  WHERE app_id = ?1 AND display_name = ('Steam ' || app_id)",
                params![app_id, title, now],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn record_game_metadata_retry(
        &mut self,
        app_id: &str,
        error: &str,
        next_attempt_at: Timestamp,
    ) -> Result<(), DatabaseError> {
        self.conn.execute(
            "UPDATE game_metadata SET state = 'retrying', attempts = attempts + 1,
                    next_attempt_at = ?2, last_error = ?3 WHERE app_id = ?1",
            params![app_id, next_attempt_at.to_rfc3339(), error],
        )?;
        Ok(())
    }

    pub fn request_metadata_refresh(&mut self, app_id: &str) -> Result<(), DatabaseError> {
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM profiles WHERE app_id = ?1)",
            [app_id],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(DatabaseError::Profile(
                "library game does not exist".to_owned(),
            ));
        }
        self.conn.execute(
            "INSERT INTO game_metadata (app_id, state, attempts) VALUES (?1, 'pending', 0)
             ON CONFLICT(app_id) DO UPDATE SET state = 'pending', attempts = 0,
               next_attempt_at = NULL, last_error = NULL",
            [app_id],
        )?;
        Ok(())
    }

    pub fn attach_definition_to_app(
        &mut self,
        app_id: &str,
        definition_path: &Path,
    ) -> Result<(), DatabaseError> {
        let tx = self.conn.transaction()?;
        let profile_id: Option<String> = tx
            .query_row(
                "SELECT id FROM profiles WHERE app_id = ?1",
                [app_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(profile_id) = profile_id else {
            return Ok(());
        };
        tx.execute(
            "UPDATE profiles SET definition_path = COALESCE(definition_path, ?2), updated_at = ?3
              WHERE id = ?1",
            params![
                profile_id,
                path_string(definition_path),
                Timestamp::now().to_rfc3339()
            ],
        )?;
        tx.execute(
            "UPDATE achievement_sources SET definition_path = COALESCE(definition_path, ?2)
              WHERE profile_id = ?1",
            params![profile_id, path_string(definition_path)],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn known_game_ids(&self) -> Result<HashSet<String>, DatabaseError> {
        let mut statement = self.conn.prepare("SELECT app_id FROM profiles")?;
        let rows = statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<HashSet<_>, _>>()?;
        Ok(rows)
    }

    pub fn known_asset_paths(&self) -> Result<HashSet<PathBuf>, DatabaseError> {
        let mut statement = self
            .conn
            .prepare("SELECT local_path FROM achievement_assets")?;
        let rows = statement
            .query_map([], |row| Ok(PathBuf::from(row.get::<_, String>(0)?)))?
            .collect::<Result<HashSet<_>, _>>()?;
        Ok(rows)
    }

    pub fn library_summaries(&self) -> Result<Vec<LibraryGameSummary>, DatabaseError> {
        let profiles = self.list_profiles()?;
        profiles
            .into_iter()
            .map(|stored| self.library_summary(&stored))
            .collect()
    }

    fn library_summary(&self, stored: &StoredProfile) -> Result<LibraryGameSummary, DatabaseError> {
        let profile = &stored.profile;
        let metadata: Option<(Option<String>, Option<String>, String)> = self
            .conn
            .query_row(
                "SELECT title, cover_path, state FROM game_metadata WHERE app_id = ?1",
                [&profile.app_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let (title, cover_path, metadata_state) =
            metadata.unwrap_or((None, None, "pending".to_owned()));
        let unlocked: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM achievement_observations WHERE profile_id = ?1 AND unlocked = 1",
            [profile.id.to_string()],
            |row| row.get(0),
        )?;
        let total: i64 = self.conn.query_row(
            "SELECT COUNT(DISTINCT achievement_key) FROM achievement_definitions WHERE app_id = ?1",
            [&profile.app_id],
            |row| row.get(0),
        )?;
        let (cached_catalog, catalog_refreshed_at): (bool, Option<String>) = self.conn.query_row(
            "SELECT COUNT(*) > 0, MAX(last_successful_refresh_at)
               FROM achievement_catalogs WHERE app_id = ?1",
            [&profile.app_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let playtime: i64 = self.conn.query_row(
            "SELECT COALESCE(SUM(duration_seconds), 0) FROM completed_sessions WHERE profile_id = ?1",
            [profile.id.to_string()], |row| row.get(0))?;
        let running: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM active_sessions WHERE profile_id = ?1)",
            [profile.id.to_string()],
            |row| row.get(0),
        )?;
        let health_values = self.source_health_rows(profile.id)?;
        let source_health = health_values
            .iter()
            .map(|source| source.health)
            .max_by_key(|health| match health {
                SourceHealth::Healthy => 0,
                SourceHealth::Waiting => 1,
                SourceHealth::Missing => 2,
                SourceHealth::Unreadable => 3,
                SourceHealth::ParseError => 4,
            })
            .unwrap_or(SourceHealth::Waiting);
        let mut evidence = profile
            .effective_sources()
            .into_iter()
            .map(|source| source.kind)
            .collect::<Vec<_>>();
        evidence.sort_by_key(|kind| kind.as_str());
        evidence.dedup();
        Ok(LibraryGameSummary {
            profile_id: profile.id,
            app_id: profile.app_id.clone(),
            title: title.unwrap_or_else(|| profile.display_name.clone()),
            enabled: profile.enabled,
            notifications_enabled: profile.notifications_enabled,
            running,
            playtime_configured: !profile.matchers.is_empty(),
            total_playtime_seconds: u64::try_from(playtime)
                .map_err(|_| DatabaseError::IntegerRange)?,
            last_played_at: self.last_played_at(profile.id)?,
            unlocked_achievements: u64::try_from(unlocked)
                .map_err(|_| DatabaseError::IntegerRange)?,
            total_achievements: u64::try_from(total).map_err(|_| DatabaseError::IntegerRange)?,
            source_health,
            emulator_evidence: evidence,
            cover_path: cover_path.map(PathBuf::from),
            poster_path: None,
            icon_path: None,
            hero_path: None,
            artwork_version: 0,
            metadata_state,
            cached_catalog,
            catalog_refreshed_at: catalog_refreshed_at
                .and_then(|value| Timestamp::parse_rfc3339(&value).ok()),
        })
    }

    fn source_health_rows(
        &self,
        profile_id: Uuid,
    ) -> Result<Vec<LibrarySourceStatus>, DatabaseError> {
        let mut statement = self.conn.prepare(
            "SELECT s.state_path, s.kind, d.prefix_path, d.location_id,
                    COALESCE(d.detection, 'manual source'),
                    COALESCE(d.health, CASE WHEN f.source_path IS NULL THEN 'waiting'
                         WHEN f.last_error IS NULL THEN 'healthy' ELSE 'parse_error' END),
                    d.last_seen_at, CASE WHEN d.health = 'waiting' THEN NULL
                         ELSE COALESCE(d.last_error, f.last_error) END
               FROM achievement_sources s
               LEFT JOIN discovery_source_state d
                 ON d.profile_id = s.profile_id AND d.source_path = s.state_path
                AND d.location_id = (
                    SELECT latest.location_id FROM discovery_source_state latest
                     WHERE latest.profile_id = s.profile_id
                       AND latest.source_path = s.state_path
                     ORDER BY latest.last_seen_at DESC, latest.location_id ASC
                     LIMIT 1
                )
               LEFT JOIN source_fingerprints f
                 ON f.profile_id = s.profile_id AND f.source_path = s.state_path
              WHERE s.profile_id = ?1 ORDER BY s.id, d.location_id",
        )?;
        let rows = statement
            .query_map([profile_id.to_string()], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, Option<String>>(7)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|row| {
                Ok(LibrarySourceStatus {
                    state_path: PathBuf::from(row.0),
                    kind: row.1.parse().map_err(DatabaseError::Profile)?,
                    prefix_path: row.2.map(PathBuf::from),
                    location_id: row.3.map(|value| parse_uuid(&value)).transpose()?,
                    detection: row.4,
                    health: row.5.parse().map_err(DatabaseError::Profile)?,
                    last_seen_at: row.6.map(|value| parse_timestamp(&value)).transpose()?,
                    last_error: row.7,
                })
            })
            .collect()
    }

    fn library_achievements(
        &self,
        app_id: &str,
        profile_id: Uuid,
    ) -> Result<Vec<LibraryAchievement>, DatabaseError> {
        let mut statement = self.conn.prepare(
            "WITH achievement_keys AS (
                 SELECT achievement_key FROM achievement_definitions WHERE app_id = ?1
                 UNION
                 SELECT achievement_key FROM achievement_observations WHERE profile_id = ?2
             )
             SELECT k.achievement_key,
                    COALESCE(NULLIF(d.display_name, ''), k.achievement_key),
                    COALESCE(d.description, ''),
                    d.rarity_percent,
                    COALESCE(o.unlocked, 0),
                    o.unlocked_at,
                    CASE WHEN COALESCE(o.unlocked, 0) = 1
                         THEN COALESCE(unlocked_asset.local_path, locked_asset.local_path)
                         ELSE COALESCE(locked_asset.local_path, unlocked_asset.local_path)
                    END
               FROM achievement_keys k
               LEFT JOIN achievement_definitions d
                 ON d.app_id = ?1 AND d.achievement_key = k.achievement_key
                AND d.language = (
                    SELECT candidate.language
                      FROM achievement_definitions candidate
                     WHERE candidate.app_id = ?1
                       AND candidate.achievement_key = k.achievement_key
                     ORDER BY CASE WHEN lower(candidate.language) = 'english' THEN 0 ELSE 1 END,
                              candidate.language COLLATE BINARY
                     LIMIT 1
                )
               LEFT JOIN achievement_observations o
                 ON o.profile_id = ?2 AND o.achievement_key = k.achievement_key
               LEFT JOIN achievement_assets unlocked_asset
                 ON unlocked_asset.sha256 = d.unlocked_asset_sha256
               LEFT JOIN achievement_assets locked_asset
                 ON locked_asset.sha256 = d.locked_asset_sha256",
        )?;
        let rows = statement
            .query_map(params![app_id, profile_id.to_string()], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<f64>>(3)?,
                    row.get::<_, i64>(4)? != 0,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut achievements = rows
            .into_iter()
            .map(
                |(
                    achievement_key,
                    display_name,
                    description,
                    rarity_percent,
                    unlocked,
                    unlocked_at,
                    icon_path,
                )| {
                    Ok(LibraryAchievement {
                        achievement_key,
                        display_name,
                        description,
                        rarity_percent,
                        unlocked,
                        unlocked_at: unlocked_at
                            .map(|value| parse_timestamp(&value))
                            .transpose()?,
                        icon_path: icon_path.map(PathBuf::from),
                    })
                },
            )
            .collect::<Result<Vec<_>, DatabaseError>>()?;
        achievements.sort_by(|left, right| {
            let title_and_key = || {
                left.display_name
                    .cmp(&right.display_name)
                    .then_with(|| left.achievement_key.cmp(&right.achievement_key))
            };
            match (left.unlocked, right.unlocked) {
                (true, false) => std::cmp::Ordering::Less,
                (false, true) => std::cmp::Ordering::Greater,
                (true, true) => match (&left.unlocked_at, &right.unlocked_at) {
                    (Some(left_at), Some(right_at)) => {
                        right_at.cmp(left_at).then_with(title_and_key)
                    }
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => title_and_key(),
                },
                (false, false) => title_and_key(),
            }
        });
        Ok(achievements)
    }

    fn last_played_at(&self, profile_id: Uuid) -> Result<Option<Timestamp>, DatabaseError> {
        let mut statement = self.conn.prepare(
            "SELECT ended_at FROM completed_sessions WHERE profile_id = ?1
             UNION ALL
             SELECT last_checkpoint_at FROM active_sessions WHERE profile_id = ?1",
        )?;
        let timestamps = statement
            .query_map([profile_id.to_string()], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        timestamps
            .into_iter()
            .map(|value| parse_timestamp(&value))
            .collect::<Result<Vec<_>, _>>()
            .map(|timestamps| timestamps.into_iter().max())
    }

    pub fn library_detail(
        &self,
        profile_id: Uuid,
    ) -> Result<Option<LibraryGameDetail>, DatabaseError> {
        let Some(stored) = self.profile(profile_id)? else {
            return Ok(None);
        };
        let summary = self.library_summary(&stored)?;
        let sources = self.source_health_rows(profile_id)?;
        let achievements = self.library_achievements(&stored.profile.app_id, profile_id)?;
        let last_played_at = summary.last_played_at;
        let mut statement = self.conn.prepare(
            "SELECT achievement_key FROM achievement_definitions WHERE app_id = ?1
             UNION SELECT achievement_key FROM achievement_observations WHERE profile_id = ?2
             ORDER BY achievement_key",
        )?;
        let achievement_keys = statement
            .query_map(
                params![stored.profile.app_id, profile_id.to_string()],
                |row| row.get(0),
            )?
            .collect::<Result<Vec<_>, _>>()?;
        let metadata_error = self
            .conn
            .query_row(
                "SELECT last_error FROM game_metadata WHERE app_id = ?1",
                [&stored.profile.app_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        let session_count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM completed_sessions WHERE profile_id = ?1",
            [profile_id.to_string()],
            |row| row.get(0),
        )?;
        let mut sessions_statement = self.conn.prepare(
            "SELECT session_id, duration_seconds, ended_at, synced
               FROM completed_sessions WHERE profile_id = ?1
              ORDER BY ended_at DESC LIMIT 10",
        )?;
        let session_rows = sessions_statement
            .query_map([profile_id.to_string()], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, bool>(3)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let recent_sessions = session_rows
            .into_iter()
            .map(|(id, duration, ended_at, synced)| {
                Ok(CompletedSession {
                    session_id: parse_uuid(&id)?,
                    profile_id,
                    app_id: stored.profile.app_id.clone(),
                    duration_seconds: u64::try_from(duration)
                        .map_err(|_| DatabaseError::IntegerRange)?,
                    ended_at: parse_timestamp(&ended_at)?,
                    synced,
                })
            })
            .collect::<Result<Vec<_>, DatabaseError>>()?;
        let pending_sessions: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM completed_sessions WHERE profile_id = ?1 AND synced = 0",
            [profile_id.to_string()],
            |row| row.get(0),
        )?;
        let pending_achievements: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM achievement_observations
              WHERE profile_id = ?1 AND unlocked = 1 AND synced = 0",
            [profile_id.to_string()],
            |row| row.get(0),
        )?;
        let sync_row: Option<(String, Option<String>, Option<String>)> = self
            .conn
            .query_row(
                "SELECT state, next_attempt_at, last_error FROM sync_state
                  WHERE source_game_id = ?1",
                [&stored.profile.app_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let (sync_state, sync_next_attempt_at, sync_error) = match sync_row {
            Some((state, next, error)) => (
                match state.as_str() {
                    "idle" => SyncState::Idle,
                    "retrying" => SyncState::Retrying,
                    "blocked" => SyncState::Blocked,
                    _ => {
                        return Err(DatabaseError::Profile(format!(
                            "invalid sync state {state}"
                        )));
                    }
                },
                next.map(|value| parse_timestamp(&value)).transpose()?,
                error,
            ),
            None => (SyncState::Idle, None, None),
        };
        let binding_method = self
            .conn
            .query_row(
                "SELECT binding_method FROM profiles WHERE id = ?1",
                [profile_id.to_string()],
                |row| row.get::<_, Option<String>>(0),
            )?
            .map(|value| value.parse().map_err(DatabaseError::Profile))
            .transpose()?;
        // Achievements without a source of their own can only be imported.
        let imported_only: bool = self.conn.query_row(
            "SELECT NOT EXISTS (SELECT 1 FROM completed_sessions
                                 WHERE profile_id = ?1 AND origin_instance_id IS NULL)
                AND NOT EXISTS (SELECT 1 FROM active_sessions WHERE profile_id = ?1)
                AND (EXISTS (SELECT 1 FROM completed_sessions
                              WHERE profile_id = ?1 AND origin_instance_id IS NOT NULL)
                     OR EXISTS (SELECT 1 FROM achievement_observations WHERE profile_id = ?1))",
            [profile_id.to_string()],
            |row| row.get(0),
        )?;
        Ok(Some(LibraryGameDetail {
            summary,
            profile: stored.profile,
            binding_method,
            sources,
            achievement_keys,
            achievements,
            last_played_at,
            metadata_error,
            session_count: u64::try_from(session_count).map_err(|_| DatabaseError::IntegerRange)?,
            recent_sessions,
            pending_sessions: u64::try_from(pending_sessions)
                .map_err(|_| DatabaseError::IntegerRange)?,
            pending_achievements: u64::try_from(pending_achievements)
                .map_err(|_| DatabaseError::IntegerRange)?,
            sync_state,
            sync_next_attempt_at,
            sync_error,
            imported_only,
        }))
    }

    pub fn set_source_health(
        &mut self,
        profile_id: Uuid,
        source_path: &Path,
        health: SourceHealth,
        error: Option<&str>,
    ) -> Result<(), DatabaseError> {
        self.conn.execute(
            "UPDATE discovery_source_state SET health = ?3, last_error = ?4,
                    runtime_exists = CASE WHEN ?3 = 'healthy' THEN 1 ELSE runtime_exists END
              WHERE profile_id = ?1 AND source_path = ?2",
            params![
                profile_id.to_string(),
                path_string(source_path),
                health.as_str(),
                error
            ],
        )?;
        Ok(())
    }

    /// Permanently remove all local rows for one game and enqueue only
    /// Krotrek-owned filesystem paths for deletion by the daemon.
    pub fn remove_game(
        &mut self,
        profile_id: Uuid,
        game_data_dir: &Path,
    ) -> Result<bool, DatabaseError> {
        let tx = self.conn.transaction()?;
        let app_id: Option<String> = tx
            .query_row(
                "SELECT app_id FROM profiles WHERE id = ?1",
                [profile_id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        let Some(app_id) = app_id else {
            return Ok(false);
        };
        let mut hashes_statement = tx.prepare(
            "SELECT DISTINCT hash FROM (
               SELECT unlocked_asset_sha256 AS hash FROM achievement_definitions WHERE app_id = ?1
               UNION SELECT locked_asset_sha256 AS hash FROM achievement_definitions WHERE app_id = ?1
             ) WHERE hash IS NOT NULL",
        )?;
        let candidate_hashes = hashes_statement
            .query_map([&app_id], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(hashes_statement);
        tx.execute(
            "DELETE FROM profiles WHERE id = ?1",
            [profile_id.to_string()],
        )?;
        tx.execute(
            "DELETE FROM achievement_catalogs WHERE app_id = ?1",
            [&app_id],
        )?;
        tx.execute("DELETE FROM game_metadata WHERE app_id = ?1", [&app_id])?;
        tx.execute(
            "DELETE FROM sync_state WHERE source_game_id = ?1",
            [&app_id],
        )?;
        enqueue_cleanup(&tx, game_data_dir, "game_data")?;
        for hash in candidate_hashes {
            let referenced: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM achievement_definitions
                  WHERE unlocked_asset_sha256 = ?1 OR locked_asset_sha256 = ?1)",
                [&hash],
                |row| row.get(0),
            )?;
            if referenced {
                continue;
            }
            let path: Option<String> = tx
                .query_row(
                    "SELECT local_path FROM achievement_assets WHERE sha256 = ?1",
                    [&hash],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(path) = path {
                enqueue_cleanup(&tx, Path::new(&path), "shared_asset")?;
            }
            tx.execute("DELETE FROM achievement_assets WHERE sha256 = ?1", [&hash])?;
        }
        tx.commit()?;
        Ok(true)
    }

    pub fn pending_cleanup_paths(&self) -> Result<Vec<(Uuid, PathBuf)>, DatabaseError> {
        let mut statement = self
            .conn
            .prepare("SELECT id, path FROM cleanup_queue ORDER BY created_at, id")?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|(id, path)| Ok((parse_uuid(&id)?, PathBuf::from(path))))
            .collect()
    }

    pub fn cleanup_status(&self) -> Result<Vec<CleanupStatusEntry>, DatabaseError> {
        let mut statement = self.conn.prepare(
            "SELECT id, path, kind, last_error FROM cleanup_queue ORDER BY created_at, id",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|(id, path, kind, error)| Ok((parse_uuid(&id)?, PathBuf::from(path), kind, error)))
            .collect()
    }

    pub fn complete_cleanup(&mut self, id: Uuid) -> Result<(), DatabaseError> {
        self.conn
            .execute("DELETE FROM cleanup_queue WHERE id = ?1", [id.to_string()])?;
        Ok(())
    }

    pub fn fail_cleanup(&mut self, id: Uuid, error: &str) -> Result<(), DatabaseError> {
        self.conn.execute(
            "UPDATE cleanup_queue SET last_error = ?2 WHERE id = ?1",
            params![id.to_string(), error],
        )?;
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
            params![profile_id.to_string(), Timestamp::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn begin_session(
        &mut self,
        profile_id: Uuid,
        app_id: &str,
        started_at: Timestamp,
    ) -> Result<ActiveSession, DatabaseError> {
        self.begin_session_with_id(Uuid::new_v4(), profile_id, app_id, started_at)
    }

    pub fn begin_session_with_id(
        &mut self,
        session_id: Uuid,
        profile_id: Uuid,
        app_id: &str,
        started_at: Timestamp,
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
        checkpoint_at: Timestamp,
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

    /// End an active session.  It is recorded only when it lasted at least
    /// `min_seconds` (and at least one second); a shorter one is discarded,
    /// and `None` is returned.
    pub fn close_session(
        &mut self,
        session_id: Uuid,
        duration_seconds: u64,
        ended_at: Timestamp,
        min_seconds: u64,
    ) -> Result<Option<CompletedSession>, DatabaseError> {
        let duration_seconds = sqlite_i64(duration_seconds)?;
        let min_seconds = sqlite_i64(min_seconds.max(1))?;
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
        if total < min_seconds {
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
        _ended_at: Timestamp,
        min_seconds: u64,
    ) -> Result<Vec<CompletedSession>, DatabaseError> {
        let active = self.active_sessions()?;
        let mut recovered = Vec::new();
        for session in active {
            if let Some(done) = self.close_session(
                session.session_id,
                session.duration_seconds,
                session.last_checkpoint_at,
                min_seconds,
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

        let now = Timestamp::now();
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
                Timestamp::now().to_rfc3339(),
                last_error,
            ],
        )?;
        Ok(())
    }

    pub fn pending_game_ids(&self, now: Timestamp) -> Result<Vec<SteamAppId>, DatabaseError> {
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

    /// Mark an uploaded batch as synced.  `achievements` are the unlocks as
    /// they were sent: one whose time changed while the upload was in flight,
    /// for example to an earlier time from an import, stays pending so the
    /// new value is sent next.
    pub fn mark_sync_succeeded(
        &mut self,
        app_id: &str,
        session_ids: &[Uuid],
        achievements: &[SyncAchievement],
    ) -> Result<(), DatabaseError> {
        let tx = self.conn.transaction()?;
        for session_id in session_ids {
            tx.execute(
                "UPDATE completed_sessions SET synced = 1
                  WHERE app_id = ?1 AND session_id = ?2",
                params![app_id, session_id.to_string()],
            )?;
        }
        for achievement in achievements {
            let stored: Option<Option<String>> = tx
                .query_row(
                    "SELECT unlocked_at FROM achievement_observations
                      WHERE app_id = ?1 AND achievement_key = ?2",
                    params![app_id, achievement.achievement_key],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(stored) = stored else { continue };
            let stored = stored.map(|value| parse_timestamp(&value)).transpose()?;
            if stored != achievement.unlocked_at {
                continue;
            }
            tx.execute(
                "UPDATE achievement_observations SET synced = 1
                  WHERE app_id = ?1 AND achievement_key = ?2",
                params![app_id, achievement.achievement_key],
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
        next_attempt_at: Timestamp,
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
            }
        }
        Ok(())
    }

    /// Forget what was uploaded, because it went to a server that is no longer
    /// the configured one.  Uploads can be repeated safely, so reconnecting to
    /// the same server only sends known data again.
    pub fn forget_uploads(&mut self) -> Result<(), DatabaseError> {
        let tx = self.conn.transaction()?;
        tx.execute_batch(
            "UPDATE completed_sessions SET synced = 0 WHERE synced = 1;
             UPDATE achievement_observations SET synced = 0 WHERE synced = 1;
             UPDATE krollect_catalog_sync SET state = 'pending', attempts = 0,
                    next_attempt_at = NULL, last_error = NULL;
             DELETE FROM sync_state;
             DELETE FROM krollect_contact;",
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn sync_status(&self, now: Timestamp) -> Result<SyncStatus, DatabaseError> {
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
        let pending_catalogs = self.kronoir_pending_catalog_count()?;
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
        let next_attempt_at = match (next_attempt_at, self.kronoir_next_attempt_at(now)?) {
            (Some(progress), Some(kronoir)) => Some(progress.min(kronoir)),
            (Some(progress), None) => Some(progress),
            (None, Some(kronoir)) => Some(kronoir),
            (None, None) => None,
        };
        let state = if blocked {
            SyncState::Blocked
        } else if (retrying && next_attempt_at.is_some_and(|value| value > now))
            || pending_sessions > 0
            || pending_achievements > 0
            || pending_catalogs > 0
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
            next_attempt_at,
            last_error,
        })
    }

    /// This installation's stable identity, used as the origin of sessions
    /// recorded here when they are exported.
    pub fn local_instance_id(&self) -> Result<Uuid, DatabaseError> {
        let id: String =
            self.conn
                .query_row("SELECT id FROM local_instance LIMIT 1", [], |row| {
                    row.get(0)
                })?;
        parse_uuid(&id)
    }

    /// Every completed session, newest first, for the Transfer page.
    pub fn transfer_sessions(&self) -> Result<Vec<TransferSession>, DatabaseError> {
        let mut statement = self.conn.prepare(
            "SELECT c.session_id, c.profile_id, c.app_id,
                    COALESCE(m.title, p.display_name), c.duration_seconds, c.ended_at,
                    c.origin_instance_id, c.origin_label, c.imported_at, c.exported_at
               FROM completed_sessions c
               JOIN profiles p ON p.id = c.profile_id
               LEFT JOIN game_metadata m ON m.app_id = c.app_id
              ORDER BY c.ended_at DESC, c.session_id",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, Option<String>>(7)?,
                    row.get::<_, Option<String>>(8)?,
                    row.get::<_, Option<String>>(9)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(
                |(
                    session_id,
                    profile_id,
                    app_id,
                    title,
                    duration,
                    ended_at,
                    origin_id,
                    origin_label,
                    imported_at,
                    exported_at,
                )| {
                    Ok(TransferSession {
                        session_id: parse_uuid(&session_id)?,
                        profile_id: parse_uuid(&profile_id)?,
                        app_id,
                        title,
                        duration_seconds: u64::try_from(duration)
                            .map_err(|_| DatabaseError::IntegerRange)?,
                        ended_at: parse_timestamp(&ended_at)?,
                        origin_label: origin_id.map(|_| origin_label.unwrap_or_default()),
                        imported_at: imported_at
                            .map(|value| parse_timestamp(&value))
                            .transpose()?,
                        exported_at: exported_at
                            .map(|value| parse_timestamp(&value))
                            .transpose()?,
                    })
                },
            )
            .collect()
    }

    /// Build an export document.  Nothing is marked as exported here: the UI
    /// does that with [`Self::mark_sessions_exported`] once the file is
    /// safely written.
    pub fn build_session_export(
        &self,
        request: &ExportRequest,
        exporter_label: &str,
    ) -> Result<SessionExport, DatabaseError> {
        let local = ExportOrigin {
            instance_id: self.local_instance_id()?,
            label: exporter_label.to_owned(),
        };
        let mut export = SessionExport::new(local.clone());
        let mut games = BTreeMap::<String, ExportGame>::new();
        let mut seen = HashSet::new();
        for session_id in &request.session_ids {
            if !seen.insert(*session_id) {
                continue;
            }
            let row: Option<ExportSessionRow> = self
                .conn
                .query_row(
                    "SELECT c.app_id, COALESCE(m.title, p.display_name), c.duration_seconds,
                            c.ended_at, c.origin_instance_id, c.origin_label
                       FROM completed_sessions c
                       JOIN profiles p ON p.id = c.profile_id
                       LEFT JOIN game_metadata m ON m.app_id = c.app_id
                      WHERE c.session_id = ?1",
                    [session_id.to_string()],
                    |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                            row.get(5)?,
                        ))
                    },
                )
                .optional()?;
            let Some((app_id, title, duration, ended_at, origin_id, origin_label)) = row else {
                return Err(DatabaseError::Profile(format!(
                    "session {session_id} no longer exists"
                )));
            };
            let origin = match origin_id {
                Some(id) => ExportOrigin {
                    instance_id: parse_uuid(&id)?,
                    label: origin_label.unwrap_or_default(),
                },
                None => local.clone(),
            };
            games
                .entry(app_id.clone())
                .or_insert_with(|| ExportGame {
                    app_id,
                    title,
                    sessions: Vec::new(),
                    achievements: Vec::new(),
                })
                .sessions
                .push(ExportSession {
                    session_id: *session_id,
                    duration_seconds: u64::try_from(duration)
                        .map_err(|_| DatabaseError::IntegerRange)?,
                    ended_at: parse_timestamp(&ended_at)?,
                    origin,
                });
        }
        for app_id in &request.achievement_app_ids {
            let profile: Option<(String, String)> = self
                .conn
                .query_row(
                    "SELECT p.id, COALESCE(m.title, p.display_name)
                       FROM profiles p LEFT JOIN game_metadata m ON m.app_id = p.app_id
                      WHERE p.app_id = ?1",
                    [app_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((profile_id, title)) = profile else {
                continue;
            };
            let mut statement = self.conn.prepare(
                "SELECT achievement_key, unlocked_at FROM achievement_observations
                  WHERE profile_id = ?1 AND unlocked = 1 ORDER BY achievement_key",
            )?;
            let achievements = statement
                .query_map([&profile_id], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .map(|(achievement_key, unlocked_at)| {
                    Ok(ExportAchievement {
                        achievement_key,
                        unlocked_at: unlocked_at
                            .map(|value| parse_timestamp(&value))
                            .transpose()?,
                    })
                })
                .collect::<Result<Vec<_>, DatabaseError>>()?;
            if achievements.is_empty() {
                continue;
            }
            games
                .entry(app_id.clone())
                .or_insert_with(|| ExportGame {
                    app_id: app_id.clone(),
                    title,
                    sessions: Vec::new(),
                    achievements: Vec::new(),
                })
                .achievements = achievements;
        }
        for mut game in games.into_values() {
            game.sessions
                .sort_by_key(|session| (session.ended_at, session.session_id));
            export.games.push(game);
        }
        Ok(export)
    }

    pub fn mark_sessions_exported(
        &mut self,
        session_ids: &[Uuid],
        exported_at: Timestamp,
    ) -> Result<(), DatabaseError> {
        let tx = self.conn.transaction()?;
        for session_id in session_ids {
            tx.execute(
                "UPDATE completed_sessions SET exported_at = ?2 WHERE session_id = ?1",
                params![session_id.to_string(), exported_at.to_rfc3339()],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Delete completed sessions by id and return how many were removed.
    /// Unknown ids are ignored.  Kronoir has no way to delete an uploaded
    /// session, so a synced one is removed here only.
    pub fn delete_sessions(&mut self, session_ids: &[Uuid]) -> Result<usize, DatabaseError> {
        let tx = self.conn.transaction()?;
        let mut deleted = 0;
        for session_id in session_ids {
            deleted += tx.execute(
                "DELETE FROM completed_sessions WHERE session_id = ?1",
                [session_id.to_string()],
            )?;
        }
        tx.commit()?;
        Ok(deleted)
    }

    /// Merge an export into this database.  With `dry_run` the same work is
    /// done inside a transaction that is rolled back, so a preview always
    /// matches the real import.  Sessions are keyed by UUID: identical ones
    /// are duplicates, and any difference is a conflict that is skipped,
    /// never overwritten, because Kronoir rejects a changed session.
    /// Imported unlocks never notify and never relock.
    pub fn import_sessions(
        &mut self,
        export: &SessionExport,
        dry_run: bool,
    ) -> Result<ImportReport, DatabaseError> {
        let local_id = self.local_instance_id()?;
        let now = Timestamp::now().to_rfc3339();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut report = ImportReport {
            exporter_label: export.exporter.label.clone(),
            exported_at: Some(export.exported_at),
            ..ImportReport::default()
        };
        for game in &export.games {
            if game.sessions.is_empty() && game.achievements.is_empty() {
                continue;
            }
            let existing: Option<(String, String)> = tx
                .query_row(
                    "SELECT p.id, COALESCE(m.title, p.display_name)
                       FROM profiles p LEFT JOIN game_metadata m ON m.app_id = p.app_id
                      WHERE p.app_id = ?1",
                    [&game.app_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let mut summary = ImportGameReport {
                app_id: game.app_id.clone(),
                title: game.title.clone(),
                ..ImportGameReport::default()
            };
            let profile_id = match existing {
                Some((id, title)) => {
                    summary.title = title;
                    id
                }
                None => {
                    // A game that is not installed here: no sources or
                    // matchers.  Discovery attaches to it by app id later.
                    let id = Uuid::new_v4().to_string();
                    tx.execute(
                        "INSERT INTO profiles
                           (id, app_id, display_name, enabled, notifications_enabled, parser,
                            definition_path, runtime_state_path, initial_scan_done,
                            created_at, updated_at)
                         VALUES (?1, ?2, ?3, 1, 1, ?4, NULL, '', 0, ?5, ?5)",
                        params![
                            id,
                            game.app_id,
                            game.title,
                            AchievementParserKind::GoldbergJson.as_str(),
                            now,
                        ],
                    )?;
                    tx.execute(
                        "INSERT INTO game_metadata (app_id, state, attempts)
                         VALUES (?1, 'pending', 0) ON CONFLICT(app_id) DO NOTHING",
                        [&game.app_id],
                    )?;
                    summary.creates_game = true;
                    id
                }
            };
            for session in &game.sessions {
                let session_id = session.session_id.to_string();
                let stored: Option<(String, i64, String)> = tx
                    .query_row(
                        "SELECT app_id, duration_seconds, ended_at
                           FROM completed_sessions WHERE session_id = ?1",
                        [&session_id],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .optional()?;
                let duration = sqlite_i64(session.duration_seconds)?;
                match stored {
                    Some((app_id, stored_duration, ended_at))
                        if app_id == game.app_id
                            && stored_duration == duration
                            && parse_timestamp(&ended_at)? == session.ended_at =>
                    {
                        summary.sessions_duplicate += 1;
                    }
                    Some(_) => summary.sessions_conflict += 1,
                    None => {
                        let active: bool = tx.query_row(
                            "SELECT EXISTS(SELECT 1 FROM active_sessions WHERE session_id = ?1)",
                            [&session_id],
                            |row| row.get(0),
                        )?;
                        if active {
                            summary.sessions_conflict += 1;
                            continue;
                        }
                        let (origin_id, origin_label) = if session.origin.instance_id == local_id {
                            (None, None)
                        } else {
                            (
                                Some(session.origin.instance_id.to_string()),
                                Some(session.origin.label.clone()),
                            )
                        };
                        tx.execute(
                            "INSERT INTO completed_sessions
                               (session_id, profile_id, app_id, duration_seconds, ended_at,
                                synced, created_at, origin_instance_id, origin_label, imported_at)
                             VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7, ?8, ?6)",
                            params![
                                session_id,
                                profile_id,
                                game.app_id,
                                duration,
                                session.ended_at.to_rfc3339(),
                                now,
                                origin_id,
                                origin_label,
                            ],
                        )?;
                        summary.sessions_new += 1;
                    }
                }
            }
            for achievement in &game.achievements {
                let stored: Option<(bool, Option<String>)> = tx
                    .query_row(
                        "SELECT unlocked, unlocked_at FROM achievement_observations
                          WHERE profile_id = ?1 AND achievement_key = ?2",
                        params![profile_id, achievement.achievement_key],
                        |row| Ok((row.get::<_, i64>(0)? != 0, row.get(1)?)),
                    )
                    .optional()?;
                match stored {
                    None => {
                        tx.execute(
                            "INSERT INTO achievement_observations
                               (profile_id, app_id, achievement_key, unlocked, unlocked_at,
                                first_seen_at, notified, synced)
                             VALUES (?1, ?2, ?3, 1, ?4, ?5, 1, 0)",
                            params![
                                profile_id,
                                game.app_id,
                                achievement.achievement_key,
                                achievement.unlocked_at.map(|value| value.to_rfc3339()),
                                now,
                            ],
                        )?;
                        summary.unlocks_new += 1;
                    }
                    Some((unlocked, old_time)) => {
                        let old_time = old_time.map(|value| parse_timestamp(&value)).transpose()?;
                        let merged = earliest_time(old_time, achievement.unlocked_at);
                        if unlocked && merged == old_time {
                            summary.unlocks_unchanged += 1;
                            continue;
                        }
                        tx.execute(
                            "UPDATE achievement_observations
                                SET unlocked = 1, unlocked_at = ?3, notified = 1, synced = 0
                              WHERE profile_id = ?1 AND achievement_key = ?2",
                            params![
                                profile_id,
                                achievement.achievement_key,
                                merged.map(|value| value.to_rfc3339()),
                            ],
                        )?;
                        if unlocked {
                            summary.unlocks_updated += 1;
                        } else {
                            summary.unlocks_new += 1;
                        }
                    }
                }
            }
            report.push(summary);
        }
        if dry_run {
            tx.rollback()?;
        } else {
            tx.commit()?;
        }
        Ok(report)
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
    game_install_path: Option<String>,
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

fn parse_timestamp(value: &str) -> Result<Timestamp, DatabaseError> {
    Timestamp::parse_rfc3339(value).map_err(|error| DatabaseError::Timestamp(error.to_string()))
}

fn earliest_time(first: Option<Timestamp>, second: Option<Timestamp>) -> Option<Timestamp> {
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

/// Delete a game's source, and the `prefixes` it was found in from the game's
/// roots once no other source of the game was found there.
fn delete_source(
    tx: &Transaction<'_>,
    profile_id: &str,
    source_path: &str,
    prefixes: &[String],
) -> Result<bool, DatabaseError> {
    let removed = tx.execute(
        "DELETE FROM achievement_sources WHERE profile_id = ?1 AND state_path = ?2",
        params![profile_id, source_path],
    )? > 0;
    tx.execute(
        "DELETE FROM source_fingerprints WHERE profile_id = ?1 AND source_path = ?2",
        params![profile_id, source_path],
    )?;
    // The profile's own path stands in for its sources when it has none.
    tx.execute(
        "UPDATE profiles SET runtime_state_path = '' WHERE id = ?1 AND runtime_state_path = ?2",
        params![profile_id, source_path],
    )?;
    for prefix in prefixes {
        tx.execute(
            "DELETE FROM discovery_roots WHERE profile_id = ?1 AND path = ?2
                AND NOT EXISTS(SELECT 1 FROM discovery_source_state
                                WHERE profile_id = ?1 AND prefix_path = ?2)",
            params![profile_id, prefix],
        )?;
    }
    Ok(removed)
}

fn enqueue_cleanup(tx: &Transaction<'_>, path: &Path, kind: &str) -> Result<(), DatabaseError> {
    tx.execute(
        "INSERT INTO cleanup_queue (id, path, kind, created_at, last_error)
         VALUES (?1, ?2, ?3, ?4, NULL)
         ON CONFLICT(path) DO NOTHING",
        params![
            Uuid::new_v4().to_string(),
            path_string(path),
            kind,
            Timestamp::now().to_rfc3339(),
        ],
    )?;
    Ok(())
}

fn truncate_error(value: &str) -> String {
    value.chars().take(512).collect()
}

/// Identifies what Kronoir learns from a catalog, so that only a change to
/// that queues another upload.  Downloading an icon changes local paths and
/// perhaps the Steam mirror in its URL, but not the image's file name, from
/// which Kronoir builds the URLs itself.
fn kronoir_digest(catalog: &AchievementCatalog) -> Result<String, DatabaseError> {
    let achievements = catalog
        .achievements
        .iter()
        .map(|entry| {
            let icon = entry
                .unlocked_asset
                .as_ref()
                .and_then(|asset| asset.source_url.as_ref())
                .and_then(|url| url.path_segments()?.next_back());
            (
                &entry.api_name,
                &entry.display_name,
                &entry.description,
                entry.hidden,
                entry.rarity_percent,
                icon,
            )
        })
        .collect::<Vec<_>>();
    let json = serde_json::to_vec(&(
        catalog.source.as_str(),
        catalog.fetched_at,
        catalog_completeness_name(catalog.completeness),
        achievements,
    ))
    .map_err(|error| DatabaseError::Profile(error.to_string()))?;
    Ok(digest_bytes(&json))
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
    use crate::catalog::{AchievementAssetRef, AchievementMetadata, CatalogSource};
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

    fn catalog(key: &str, fetched_at: Timestamp) -> AchievementCatalog {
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

    fn catalog_with_asset(app_id: &str, key: &str, path: &Path, hash: &str) -> AchievementCatalog {
        let mut value = catalog(key, Timestamp::now());
        value.app_id = app_id.to_owned();
        value.achievements[0].unlocked_asset = Some(AchievementAssetRef {
            sha256: Some(hash.to_owned()),
            mime_type: Some("image/png".to_owned()),
            source_url: None,
            local_path: Some(path.to_path_buf()),
        });
        value
    }

    fn library_metadata(key: &str, display_name: &str, description: &str) -> AchievementMetadata {
        AchievementMetadata {
            api_name: key.to_owned(),
            display_name: Some(display_name.to_owned()),
            description: Some(description.to_owned()),
            hidden: false,
            rarity_percent: None,
            unlocked_asset: None,
            locked_asset: None,
        }
    }

    fn local_asset(path: &Path, hash_character: char) -> AchievementAssetRef {
        fs::write(path, b"test achievement image").unwrap();
        AchievementAssetRef {
            sha256: Some(hash_character.to_string().repeat(64)),
            mime_type: Some("image/png".to_owned()),
            source_url: None,
            local_path: Some(path.to_path_buf()),
        }
    }

    fn timestamp(value: &str) -> Timestamp {
        Timestamp::parse_rfc3339(value).unwrap()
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
    fn version_one_database_is_rejected_by_clean_start_build() {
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

        let error = Database::open(&path).unwrap_err();
        assert!(error.to_string().contains("clean-start build"));
    }

    #[test]
    fn version_three_database_is_rejected_instead_of_migrated() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("state.sqlite3");
        let conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "user_version", 3).unwrap();
        drop(conn);
        let error = Database::open(&path).unwrap_err();
        assert!(error.to_string().contains("clean-start build"));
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
        let now = Timestamp::now();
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
                        now + time::Duration::seconds(index as i64 + 1),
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
    fn library_detail_uses_profile_observations_catalog_fallbacks_and_play_history() {
        let mut db = Database::open_in_memory().unwrap();
        let profile = profile();
        db.upsert_profile(&profile).unwrap();
        let other_profile = GameProfile::new(
            "570",
            "Other game",
            AchievementParserKind::GoldbergJson,
            "/games/other/achievements.json",
        )
        .unwrap();
        db.upsert_profile(&other_profile).unwrap();

        let root = tempfile::tempdir().unwrap();
        let mut english = catalog("SHARED", timestamp("2026-09-01T00:00:00Z"));
        let mut shared = library_metadata("SHARED", "Shared English", "English description");
        shared.rarity_percent = Some(12.5);
        shared.unlocked_asset = Some(local_asset(&root.path().join("shared-unlocked.png"), 'a'));
        shared.locked_asset = Some(local_asset(&root.path().join("shared-locked.png"), 'b'));
        let mut locked_both = library_metadata("LOCKED_BOTH", "Alpha locked", "Locked description");
        locked_both.unlocked_asset = Some(local_asset(&root.path().join("both-unlocked.png"), 'c'));
        locked_both.locked_asset = Some(local_asset(&root.path().join("both-locked.png"), 'd'));
        let mut unlocked_fallback = library_metadata(
            "UNLOCKED_FALLBACK",
            "Fallback unlocked",
            "Unlocked fallback",
        );
        unlocked_fallback.locked_asset =
            Some(local_asset(&root.path().join("fallback-locked.png"), 'e'));
        let mut locked_fallback =
            library_metadata("LOCKED_FALLBACK", "Zulu locked", "Locked fallback");
        locked_fallback.unlocked_asset =
            Some(local_asset(&root.path().join("fallback-unlocked.png"), 'f'));
        english.achievements = vec![
            shared,
            library_metadata("RECENT", "Newest", "Recent unlock"),
            library_metadata("OLDER", "Older", "Older unlock"),
            library_metadata("UNDATED", "No date", "Undated unlock"),
            locked_both,
            unlocked_fallback,
            locked_fallback,
        ];
        db.upsert_achievement_catalog(&english).unwrap();

        let mut french = catalog("SHARED", timestamp("2026-09-02T00:00:00Z"));
        french.language = "french".to_owned();
        french.achievements = vec![
            library_metadata("SHARED", "Partage français", "French description"),
            library_metadata("FRENCH_ONLY", "French only", "French-only description"),
        ];
        db.upsert_achievement_catalog(&french).unwrap();
        let mut german = catalog("FRENCH_ONLY", timestamp("2026-09-03T00:00:00Z"));
        german.language = "german".to_owned();
        german.achievements = vec![library_metadata(
            "FRENCH_ONLY",
            "German only",
            "German description",
        )];
        db.upsert_achievement_catalog(&german).unwrap();

        db.record_achievement_snapshot(
            profile.id,
            &[
                AchievementObservation::unlocked("RECENT", Some(timestamp("2026-09-06T00:00:00Z"))),
                AchievementObservation::unlocked("SHARED", Some(timestamp("2026-09-05T00:00:00Z"))),
                AchievementObservation::unlocked("OLDER", Some(timestamp("2026-09-04T00:00:00Z"))),
                AchievementObservation::unlocked(
                    "UNLOCKED_FALLBACK",
                    Some(timestamp("2026-09-03T00:00:00Z")),
                ),
                AchievementObservation {
                    achievement_key: "UNDATED".to_owned(),
                    unlocked: true,
                    unlocked_at: None,
                },
                AchievementObservation {
                    achievement_key: "UNKNOWN".to_owned(),
                    unlocked: true,
                    unlocked_at: None,
                },
            ],
        )
        .unwrap();
        db.raw_connection()
            .execute(
                "INSERT INTO achievement_observations
                   (profile_id, app_id, achievement_key, unlocked, unlocked_at, first_seen_at)
                 VALUES (?1, '480', 'CROSS_GAME', 1, ?2, ?2)",
                params![
                    other_profile.id.to_string(),
                    timestamp("2026-09-07T00:00:00Z").to_rfc3339()
                ],
            )
            .unwrap();

        let completed = db
            .begin_session(profile.id, "480", timestamp("2026-09-01T00:00:00Z"))
            .unwrap();
        db.close_session(
            completed.session_id,
            60,
            timestamp("2026-09-08T00:00:00Z"),
            0,
        )
        .unwrap();
        let active = db
            .begin_session(profile.id, "480", timestamp("2026-09-02T00:00:00Z"))
            .unwrap();
        db.checkpoint_session(active.session_id, 60, timestamp("2026-09-07T00:00:00Z"))
            .unwrap();
        let other_active = db
            .begin_session(other_profile.id, "480", timestamp("2026-09-10T00:00:00Z"))
            .unwrap();
        db.checkpoint_session(
            other_active.session_id,
            60,
            timestamp("2026-09-11T00:00:00Z"),
        )
        .unwrap();

        let detail = db.library_detail(profile.id).unwrap().unwrap();
        assert_eq!(
            detail.last_played_at,
            Some(timestamp("2026-09-08T00:00:00Z"))
        );
        let ordered_keys = detail
            .achievements
            .iter()
            .map(|achievement| achievement.achievement_key.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            ordered_keys,
            [
                "RECENT",
                "SHARED",
                "OLDER",
                "UNLOCKED_FALLBACK",
                "UNDATED",
                "UNKNOWN",
                "LOCKED_BOTH",
                "FRENCH_ONLY",
                "LOCKED_FALLBACK",
            ]
        );
        assert!(
            !detail
                .achievement_keys
                .iter()
                .any(|key| key == "CROSS_GAME")
        );
        let achievement = |key: &str| {
            detail
                .achievements
                .iter()
                .find(|achievement| achievement.achievement_key == key)
                .unwrap()
        };
        assert_eq!(achievement("SHARED").display_name, "Shared English");
        assert_eq!(achievement("SHARED").description, "English description");
        assert_eq!(achievement("SHARED").rarity_percent, Some(12.5));
        assert_eq!(achievement("FRENCH_ONLY").display_name, "French only");
        assert_eq!(
            achievement("FRENCH_ONLY").description,
            "French-only description"
        );
        assert_eq!(
            achievement("SHARED").icon_path,
            Some(root.path().join("shared-unlocked.png"))
        );
        assert_eq!(
            achievement("LOCKED_BOTH").icon_path,
            Some(root.path().join("both-locked.png"))
        );
        assert_eq!(
            achievement("UNLOCKED_FALLBACK").icon_path,
            Some(root.path().join("fallback-locked.png"))
        );
        assert_eq!(
            achievement("LOCKED_FALLBACK").icon_path,
            Some(root.path().join("fallback-unlocked.png"))
        );
        assert_eq!(achievement("UNKNOWN").display_name, "UNKNOWN");
        assert_eq!(achievement("UNKNOWN").description, "");
        assert!(achievement("UNKNOWN").unlocked);
        assert_eq!(achievement("UNKNOWN").unlocked_at, None);
        assert_eq!(achievement("UNKNOWN").icon_path, None);
        assert_eq!(achievement("UNKNOWN").rarity_percent, None);

        db.checkpoint_session(active.session_id, 120, timestamp("2026-09-12T00:00:00Z"))
            .unwrap();
        assert_eq!(
            db.library_detail(profile.id)
                .unwrap()
                .unwrap()
                .last_played_at,
            Some(timestamp("2026-09-12T00:00:00Z"))
        );

        let mut legacy_achievement_json = serde_json::to_value(achievement("SHARED")).unwrap();
        legacy_achievement_json
            .as_object_mut()
            .unwrap()
            .remove("rarity_percent");
        let legacy_achievement: LibraryAchievement =
            serde_json::from_value(legacy_achievement_json).unwrap();
        assert_eq!(legacy_achievement.rarity_percent, None);

        let mut legacy_json = serde_json::to_value(&detail).unwrap();
        legacy_json.as_object_mut().unwrap().remove("achievements");
        legacy_json
            .as_object_mut()
            .unwrap()
            .remove("last_played_at");
        let legacy_detail: LibraryGameDetail = serde_json::from_value(legacy_json).unwrap();
        assert!(legacy_detail.achievements.is_empty());
        assert_eq!(legacy_detail.last_played_at, None);
    }

    #[test]
    fn available_games_are_recorded_per_location_and_forgotten_with_it() {
        let mut db = Database::open_in_memory().unwrap();
        let (kept, dropped) = (Uuid::new_v4(), Uuid::new_v4());
        let mut game = AvailableGame {
            location_id: kept,
            app_id: "480".to_owned(),
            title: Some("Spacewar".to_owned()),
            stats_path: PathBuf::from("/stats/UserGameStats_7_480.bin"),
            fingerprint: "1:2:3".to_owned(),
            unlocked_keys: ["ACH_A".to_owned()].into(),
            total_achievements: 2,
            last_played: Timestamp::from_unix(1_700_000_000),
        };
        db.record_available_game(&game).unwrap();
        // A later reading without a title keeps the known one.
        game.title = None;
        game.unlocked_keys.insert("ACH_B".to_owned());
        db.record_available_game(&game).unwrap();
        db.record_available_game(&AvailableGame {
            location_id: dropped,
            ..game.clone()
        })
        .unwrap();
        let stored = db.available_games(kept).unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].title.as_deref(), Some("Spacewar"));
        assert_eq!(stored[0].unlocked_keys, game.unlocked_keys);
        assert_eq!(stored[0].last_played, game.last_played);
        assert!(
            db.record_available_game(&AvailableGame {
                app_id: "0480".to_owned(),
                ..game
            })
            .is_err()
        );

        db.retain_discovery_locations(&[kept]).unwrap();
        assert!(db.available_games(dropped).unwrap().is_empty());
        assert_eq!(db.available_games(kept).unwrap().len(), 1);
    }

    #[test]
    fn launched_games_join_the_library_once_without_sources() {
        let mut db = Database::open_in_memory().unwrap();
        assert!(db.add_launched_game("570", None).unwrap());
        assert!(!db.add_launched_game("570", Some("Dota 2")).unwrap());
        assert!(db.add_launched_game("0570", None).is_err());
        assert!(db.add_launched_game("480", Some(" Spacewar ")).unwrap());
        let profiles = db.list_profiles().unwrap();
        assert_eq!(profiles.len(), 2);
        let names = profiles
            .iter()
            .map(|stored| {
                (
                    stored.profile.app_id.as_str(),
                    stored.profile.display_name.as_str(),
                )
            })
            .collect::<BTreeMap<_, _>>();
        assert_eq!(
            names,
            BTreeMap::from([("480", "Spacewar"), ("570", "Steam 570")])
        );
        let profiles = profiles
            .into_iter()
            .filter(|stored| stored.profile.app_id == "570")
            .collect::<Vec<_>>();
        assert_eq!(profiles[0].profile.app_id, "570");
        assert!(profiles[0].profile.effective_sources().is_empty());
        assert!(profiles[0].profile.matchers.is_empty());
        assert_eq!(
            db.metadata_due_app_ids(Timestamp::now(), 16).unwrap(),
            ["480", "570"]
        );
    }

    #[test]
    fn a_catalog_refresh_replaces_rarity_and_its_refresh_time() {
        let mut db = Database::open_in_memory().unwrap();
        db.upsert_profile(&profile()).unwrap();
        assert_eq!(db.catalog_refreshed_at("480", "english").unwrap(), None);
        assert_eq!(
            db.library_summaries().unwrap()[0].catalog_refreshed_at,
            None
        );

        let first = timestamp("2026-12-01T00:00:00Z");
        let mut stale = catalog("ACH", first);
        stale.achievements[0].rarity_percent = Some(24.8);
        db.upsert_achievement_catalog(&stale).unwrap();
        assert_eq!(
            db.catalog_refreshed_at("480", "english").unwrap(),
            Some(first)
        );
        assert_eq!(db.catalog_refreshed_at("480", "french").unwrap(), None);

        let second = timestamp("2026-12-14T01:00:00Z");
        let mut refreshed = catalog("ACH", second);
        refreshed.achievements[0].rarity_percent = Some(19.3);
        let stored = db.upsert_achievement_catalog(&refreshed).unwrap();
        assert_eq!(stored.achievements[0].rarity_percent, Some(19.3));
        assert_eq!(
            db.catalog_refreshed_at("480", "english").unwrap(),
            Some(second)
        );
        // The window reloads an open game when its summary changes.
        assert_eq!(
            db.library_summaries().unwrap()[0].catalog_refreshed_at,
            Some(second)
        );
    }

    #[test]
    fn sessions_checkpoint_and_recover_at_last_durable_duration() {
        let mut db = Database::open_in_memory().unwrap();
        let profile = profile();
        db.upsert_profile(&profile).unwrap();
        let start = Timestamp::parse_rfc3339("2026-09-09T00:00:00Z").unwrap();
        let active = db.begin_session(profile.id, "480", start).unwrap();
        let checkpoint = start + time::Duration::seconds(20);
        db.checkpoint_session(active.session_id, 20, checkpoint)
            .unwrap();
        let recovered = db
            .recover_active_sessions(start + time::Duration::hours(2), 0)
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
        let now = Timestamp::now();
        assert!(
            db.record_achievement_snapshot(
                profile.id,
                &[AchievementObservation {
                    achievement_key: "LATER".into(),
                    unlocked: false,
                    unlocked_at: None,
                }],
            )
            .unwrap()
            .is_empty()
        );
        let unlocks = db
            .record_achievement_snapshot(
                profile.id,
                &[AchievementObservation::unlocked("LATER", Some(now))],
            )
            .unwrap();
        assert_eq!(unlocks.len(), 1);

        let active = db.begin_session(profile.id, "480", now).unwrap();
        assert!(
            db.close_session(active.session_id, 0, now, 0)
                .unwrap()
                .is_none()
        );
        assert!(db.active_sessions().unwrap().is_empty());
    }

    #[test]
    fn deleted_sessions_leave_totals_and_the_sync_queue() {
        let mut db = Database::open_in_memory().unwrap();
        let profile = profile();
        db.upsert_profile(&profile).unwrap();
        let now = Timestamp::now();
        let kept = db.begin_session(profile.id, "480", now).unwrap();
        db.close_session(kept.session_id, 60, now, 0).unwrap();
        let deleted = db.begin_session(profile.id, "480", now).unwrap();
        db.close_session(deleted.session_id, 30, now, 0).unwrap();

        assert_eq!(
            db.delete_sessions(&[deleted.session_id, Uuid::new_v4()])
                .unwrap(),
            1
        );
        let sessions = db.transfer_sessions().unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].session_id, kept.session_id);
        let batch = db.pending_batch("480", 100, 100).unwrap().unwrap();
        assert_eq!(batch.session_ids, vec![kept.session_id]);
    }

    #[test]
    fn sessions_shorter_than_the_minimum_are_discarded() {
        let mut db = Database::open_in_memory().unwrap();
        let profile = profile();
        db.upsert_profile(&profile).unwrap();
        let now = Timestamp::now();

        let short = db.begin_session(profile.id, "480", now).unwrap();
        assert!(
            db.close_session(short.session_id, 29, now, 30)
                .unwrap()
                .is_none()
        );
        let kept = db.begin_session(profile.id, "480", now).unwrap();
        assert_eq!(
            db.close_session(kept.session_id, 30, now, 30)
                .unwrap()
                .unwrap()
                .duration_seconds,
            30
        );

        // A session left open by a crash obeys the minimum on recovery too.
        let crashed = db.begin_session(profile.id, "480", now).unwrap();
        db.checkpoint_session(crashed.session_id, 15, now).unwrap();
        assert!(db.recover_active_sessions(now, 30).unwrap().is_empty());
        assert!(db.active_sessions().unwrap().is_empty());
        assert_eq!(db.transfer_sessions().unwrap().len(), 1);
    }

    #[test]
    fn achievement_snapshots_are_additive_and_first_scan_is_silent() {
        let mut db = Database::open_in_memory().unwrap();
        let profile = profile();
        db.upsert_profile(&profile).unwrap();
        let unlock_time = Timestamp::parse_rfc3339("2026-09-09T00:00:00Z").unwrap();
        assert!(
            db.record_achievement_snapshot(
                profile.id,
                &[AchievementObservation::unlocked("FIRST", Some(unlock_time))],
            )
            .unwrap()
            .is_empty()
        );
        let later = unlock_time + time::Duration::hours(1);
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
        assert!(
            db.record_achievement_snapshot(
                profile.id,
                &[
                    AchievementObservation {
                        achievement_key: "FIRST".into(),
                        unlocked: false,
                        unlocked_at: None,
                    },
                    AchievementObservation::unlocked(
                        "FIRST",
                        Some(unlock_time - time::Duration::days(1))
                    ),
                ],
            )
            .unwrap()
            .is_empty()
        );
        let batch = db.pending_batch("480", 100, 100).unwrap().unwrap();
        assert_eq!(batch.payload.achievements.len(), 2);
        assert_eq!(batch.payload.achievements[0].achievement_key, "FIRST");
        assert_eq!(
            batch.payload.achievements[0].unlocked_at,
            Some(unlock_time - time::Duration::days(1))
        );
    }

    #[test]
    fn sync_success_is_idempotent_and_retry_state_is_visible() {
        let mut db = Database::open_in_memory().unwrap();
        let profile = profile();
        db.upsert_profile(&profile).unwrap();
        let now = Timestamp::now();
        let active = db.begin_session(profile.id, "480", now).unwrap();
        db.close_session(active.session_id, 1, now, 0).unwrap();
        let batch = db.pending_batch("480", 100, 100).unwrap().unwrap();
        db.mark_sync_retry("480", now + time::Duration::seconds(30), "offline")
            .unwrap();
        assert_eq!(db.pending_game_ids(now).unwrap(), Vec::<String>::new());
        assert_eq!(db.sync_status(now).unwrap().state, SyncState::Retrying);
        db.mark_sync_succeeded("480", &batch.session_ids, &batch.payload.achievements)
            .unwrap();
        assert!(db.pending_batch("480", 100, 100).unwrap().is_none());
        assert_eq!(db.sync_status(now).unwrap().state, SyncState::Idle);
    }

    #[test]
    fn kronoir_catalog_queue_is_independent_and_idempotent() {
        let mut db = Database::open_in_memory().unwrap();
        let now = Timestamp::now();
        db.upsert_achievement_catalog(&catalog("KRONOIR", now))
            .unwrap();
        let pending = db.pending_kronoir_catalogs(now).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(db.kronoir_pending_catalog_count().unwrap(), 1);
        db.mark_kronoir_catalog_succeeded(
            &pending[0].app_id,
            &pending[0].language,
            &pending[0].digest,
        )
        .unwrap();
        assert!(db.pending_kronoir_catalogs(now).unwrap().is_empty());
        assert_eq!(db.kronoir_pending_catalog_count().unwrap(), 0);
    }

    #[test]
    fn downloading_icons_queues_nothing_for_kronoir() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("icon.jpg");
        fs::write(&file, b"icon").unwrap();
        let mut db = Database::open_in_memory().unwrap();
        let now = Timestamp::now();
        let icon = |host: &str, name: &str, local_path: Option<&Path>| {
            Some(crate::catalog::AchievementAssetRef {
                sha256: local_path.map(|_| "a".repeat(64)),
                mime_type: local_path.map(|_| "image/jpeg".to_owned()),
                source_url: Some(format!("https://{host}/apps/480/{name}").parse().unwrap()),
                local_path: local_path.map(Path::to_path_buf),
            })
        };
        let mut catalog = catalog("WIN", now);
        catalog.achievements[0].unlocked_asset = icon("one.example", "win.jpg", None);
        db.upsert_achievement_catalog(&catalog).unwrap();
        let pending = db.pending_kronoir_catalogs(now).unwrap().remove(0);
        db.mark_kronoir_catalog_succeeded(&pending.app_id, &pending.language, &pending.digest)
            .unwrap();

        catalog.achievements[0].unlocked_asset = icon("two.example", "win.jpg", Some(&file));
        catalog.achievements[0].locked_asset = icon("two.example", "gray.jpg", Some(&file));
        db.upsert_achievement_catalog(&catalog).unwrap();
        assert_eq!(db.known_asset_paths().unwrap().len(), 1);
        assert_eq!(db.sync_status(now).unwrap().state, SyncState::Idle);

        catalog.achievements[0].unlocked_asset = icon("two.example", "new.jpg", Some(&file));
        db.upsert_achievement_catalog(&catalog).unwrap();
        assert_eq!(db.sync_status(now).unwrap().pending_catalogs, 1);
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
    fn discovered_sources_merge_without_overwriting_user_profile_fields() {
        let mut db = Database::open_in_memory().unwrap();
        let mut profile = profile();
        profile.display_name = "My Spacewar".to_owned();
        profile.enabled = false;
        db.upsert_profile(&profile).unwrap();
        db.mark_initial_scan_done(profile.id).unwrap();
        let location = Uuid::new_v4();
        let (id, created) = db
            .merge_discovered_source(
                "480",
                AchievementParserKind::GbeForkJson,
                Path::new("/prefix/GSE Saves/480/achievements.json"),
                None,
                location,
                Some(Path::new("/prefix")),
                "GSE Saves",
                true,
            )
            .unwrap();
        assert_eq!(id, profile.id);
        assert!(!created);
        let stored = db.profile(profile.id).unwrap().unwrap();
        assert_eq!(stored.profile.display_name, "My Spacewar");
        assert!(!stored.profile.enabled);
        assert_eq!(stored.profile.effective_sources().len(), 2);
        assert!(!stored.initial_scan_done);
        db.mark_location_sources_unreadable(location, "permission denied")
            .unwrap();
        let detail = db.library_detail(profile.id).unwrap().unwrap();
        let discovered = detail
            .sources
            .iter()
            .find(|source| source.location_id == Some(location))
            .unwrap();
        assert_eq!(discovered.health, SourceHealth::Unreadable);
        assert_eq!(discovered.last_error.as_deref(), Some("permission denied"));
        db.mark_location_sources_missing(location).unwrap();
        let detail = db.library_detail(profile.id).unwrap().unwrap();
        let discovered = detail
            .sources
            .iter()
            .find(|source| source.location_id == Some(location))
            .unwrap();
        assert_eq!(discovered.health, SourceHealth::Missing);
    }

    #[test]
    fn overlapping_discovery_locations_choose_latest_source_metadata_deterministically() {
        let mut db = Database::open_in_memory().unwrap();
        let low_location = Uuid::parse_str("00000000-0000-4000-8000-000000000001").unwrap();
        let high_location = Uuid::parse_str("00000000-0000-4000-8000-000000000002").unwrap();
        let state_path = Path::new("/shared/480/achievements.json");
        let (profile_id, created) = db
            .merge_discovered_source(
                "480",
                AchievementParserKind::GoldbergJson,
                state_path,
                None,
                low_location,
                Some(Path::new("/location-low")),
                "lowest-id record",
                true,
            )
            .unwrap();
        assert!(created);
        db.merge_discovered_source(
            "480",
            AchievementParserKind::GoldbergJson,
            state_path,
            None,
            high_location,
            Some(Path::new("/location-high")),
            "highest-id record",
            false,
        )
        .unwrap();

        let tied_seen = "2026-09-01T00:00:00Z";
        for location_id in [low_location, high_location] {
            db.raw_connection()
                .execute(
                    "UPDATE discovery_source_state SET last_seen_at = ?3
                      WHERE profile_id = ?1 AND location_id = ?2",
                    params![profile_id.to_string(), location_id.to_string(), tied_seen],
                )
                .unwrap();
        }

        let tied_detail = db.library_detail(profile_id).unwrap().unwrap();
        assert_eq!(tied_detail.profile.effective_sources().len(), 1);
        assert_eq!(tied_detail.sources.len(), 1);
        assert_eq!(tied_detail.sources[0].location_id, Some(low_location));
        assert_eq!(
            tied_detail.sources[0].prefix_path,
            Some(PathBuf::from("/location-low"))
        );
        assert_eq!(tied_detail.sources[0].detection, "lowest-id record");
        assert_eq!(tied_detail.sources[0].health, SourceHealth::Healthy);
        assert_eq!(
            tied_detail.sources[0].last_seen_at,
            Some(parse_timestamp(tied_seen).unwrap())
        );
        let mut expected_locations = vec![low_location, high_location];
        expected_locations.sort();
        assert_eq!(
            db.profile_discovery_locations(profile_id).unwrap(),
            expected_locations
        );

        let latest_seen = "2026-09-02T00:00:00Z";
        db.raw_connection()
            .execute(
                "UPDATE discovery_source_state SET last_seen_at = ?3
                  WHERE profile_id = ?1 AND location_id = ?2",
                params![
                    profile_id.to_string(),
                    high_location.to_string(),
                    latest_seen
                ],
            )
            .unwrap();
        let latest_detail = db.library_detail(profile_id).unwrap().unwrap();
        assert_eq!(latest_detail.sources.len(), 1);
        assert_eq!(latest_detail.sources[0].location_id, Some(high_location));
        assert_eq!(
            latest_detail.sources[0].prefix_path,
            Some(PathBuf::from("/location-high"))
        );
        assert_eq!(latest_detail.sources[0].detection, "highest-id record");
        assert_eq!(latest_detail.sources[0].health, SourceHealth::Waiting);
        assert_eq!(
            latest_detail.sources[0].last_seen_at,
            Some(parse_timestamp(latest_seen).unwrap())
        );
    }

    #[test]
    fn distinct_discovered_runtime_paths_remain_separate_library_sources() {
        let mut db = Database::open_in_memory().unwrap();
        let location = Uuid::new_v4();
        let (profile_id, _) = db
            .merge_discovered_source(
                "480",
                AchievementParserKind::GoldbergJson,
                Path::new("/prefix/480/achievements.json"),
                None,
                location,
                Some(Path::new("/prefix")),
                "goldberg",
                true,
            )
            .unwrap();
        db.merge_discovered_source(
            "480",
            AchievementParserKind::GbeForkJson,
            Path::new("/prefix/480/achievements.ini"),
            None,
            location,
            Some(Path::new("/prefix")),
            "fork",
            true,
        )
        .unwrap();

        let detail = db.library_detail(profile_id).unwrap().unwrap();
        assert_eq!(detail.profile.effective_sources().len(), 2);
        assert_eq!(detail.sources.len(), 2);
        let paths = detail
            .sources
            .iter()
            .map(|source| source.state_path.clone())
            .collect::<HashSet<_>>();
        assert_eq!(
            paths,
            HashSet::from([
                PathBuf::from("/prefix/480/achievements.json"),
                PathBuf::from("/prefix/480/achievements.ini"),
            ])
        );
    }

    #[test]
    fn removing_a_source_keeps_the_game_its_history_and_its_other_sources() {
        let mut db = Database::open_in_memory().unwrap();
        let paths = ["/old/480/achievements.json", "/new/480/achievements.json"];
        let mut profile_id = Uuid::nil();
        for (path, prefix) in paths.iter().zip(["/old", "/new"]) {
            (profile_id, _) = db
                .merge_discovered_source(
                    "480",
                    AchievementParserKind::GbeForkJson,
                    Path::new(path),
                    None,
                    Uuid::new_v4(),
                    Some(Path::new(prefix)),
                    "GSE Saves",
                    true,
                )
                .unwrap();
        }
        db.record_achievement_snapshot(profile_id, &[unlocked("WIN", "2026-09-01T00:00:00Z")])
            .unwrap();
        // A source of a removed location has no discovery state left.
        db.retain_discovery_locations(&[]).unwrap();

        assert!(
            db.remove_achievement_source(profile_id, Path::new(paths[0]))
                .unwrap()
        );
        assert!(
            !db.remove_achievement_source(profile_id, Path::new(paths[0]))
                .unwrap()
        );
        let detail = db.library_detail(profile_id).unwrap().unwrap();
        assert_eq!(detail.sources.len(), 1);
        assert_eq!(detail.sources[0].state_path, Path::new(paths[1]));

        // Without any source the first path must not come back as a fallback.
        db.remove_achievement_source(profile_id, Path::new(paths[1]))
            .unwrap();
        let stored = db.profile(profile_id).unwrap().unwrap();
        assert!(stored.profile.effective_sources().is_empty());
        assert_eq!(db.unlocked_achievement_keys("480").unwrap().len(), 1);
    }

    #[test]
    fn removing_and_readding_a_game_clears_its_discovery_provenance() {
        let mut db = Database::open_in_memory().unwrap();
        let location = Uuid::new_v4();
        let state_path = Path::new("/prefix/480/achievements.json");
        let (profile_id, _) = db
            .merge_discovered_source(
                "480",
                AchievementParserKind::GoldbergJson,
                state_path,
                None,
                location,
                Some(Path::new("/prefix")),
                "discovered",
                true,
            )
            .unwrap();
        assert_eq!(
            db.profile_discovery_locations(profile_id).unwrap(),
            vec![location]
        );
        assert!(
            db.remove_game(profile_id, Path::new("/tmp/removed-game-480"))
                .unwrap()
        );

        let mut readded = GameProfile::new(
            "480",
            "Re-added Spacewar",
            AchievementParserKind::GoldbergJson,
            state_path,
        )
        .unwrap();
        readded.id = profile_id;
        db.upsert_profile(&readded).unwrap();

        assert!(
            db.profile_discovery_locations(profile_id)
                .unwrap()
                .is_empty()
        );
        let detail = db.library_detail(profile_id).unwrap().unwrap();
        assert_eq!(detail.profile.effective_sources().len(), 1);
        assert_eq!(detail.sources.len(), 1);
        assert_eq!(detail.sources[0].state_path, state_path);
        assert_eq!(detail.sources[0].location_id, None);
        assert_eq!(detail.sources[0].health, SourceHealth::Waiting);
    }

    #[test]
    fn discovery_retention_prunes_stale_locations_and_supports_empty_active_set() {
        let mut db = Database::open_in_memory().unwrap();
        let active_location = Uuid::new_v4();
        let stale_location = Uuid::new_v4();
        let state_path = Path::new("/prefix/480/achievements.json");
        let (profile_id, _) = db
            .merge_discovered_source(
                "480",
                AchievementParserKind::GoldbergJson,
                state_path,
                None,
                active_location,
                Some(Path::new("/prefix")),
                "active location",
                true,
            )
            .unwrap();
        db.merge_discovered_source(
            "480",
            AchievementParserKind::GoldbergJson,
            state_path,
            None,
            stale_location,
            Some(Path::new("/old-prefix")),
            "stale location",
            false,
        )
        .unwrap();
        for location_id in [active_location, stale_location] {
            db.record_discovery_scan(&DiscoveryScanStatus {
                location_id,
                state: "complete".to_owned(),
                started_at: None,
                completed_at: None,
                duration_ms: Some(1),
                directories_examined: 1,
                results_found: 1,
                truncated: false,
                error: None,
            })
            .unwrap();
        }

        db.retain_discovery_locations(&[active_location]).unwrap();
        assert_eq!(
            db.profile_discovery_locations(profile_id).unwrap(),
            vec![active_location]
        );
        assert_eq!(
            db.discovery_scan_statuses()
                .unwrap()
                .iter()
                .map(|status| status.location_id)
                .collect::<Vec<_>>(),
            vec![active_location]
        );
        let retained = db.profile(profile_id).unwrap().unwrap();
        assert_eq!(retained.profile.effective_sources().len(), 1);
        assert_eq!(
            db.library_detail(profile_id).unwrap().unwrap().sources[0].location_id,
            Some(active_location)
        );

        db.retain_discovery_locations(&[]).unwrap();
        assert!(
            db.profile_discovery_locations(profile_id)
                .unwrap()
                .is_empty()
        );
        assert!(db.discovery_scan_statuses().unwrap().is_empty());
        let retained = db.profile(profile_id).unwrap().unwrap();
        assert_eq!(retained.profile.effective_sources().len(), 1);
        let detail = db.library_detail(profile_id).unwrap().unwrap();
        assert_eq!(detail.sources.len(), 1);
        assert_eq!(detail.sources[0].location_id, None);
        assert_eq!(
            db.known_game_ids().unwrap(),
            HashSet::from(["480".to_owned()])
        );
    }

    #[test]
    fn remove_game_deletes_local_rows_and_queues_only_owned_data() {
        let root = tempfile::tempdir().unwrap();
        let game_dir = root.path().join("games/480");
        fs::create_dir_all(&game_dir).unwrap();
        fs::write(game_dir.join("catalog.json"), b"{}").unwrap();
        let external = root.path().join("prefix/achievements.json");
        fs::create_dir_all(external.parent().unwrap()).unwrap();
        fs::write(&external, b"{}").unwrap();

        let mut db = Database::open_in_memory().unwrap();
        let mut profile = profile();
        profile.runtime_state_path = external.clone();
        profile.sources.clear();
        db.upsert_profile(&profile).unwrap();
        db.request_metadata_refresh("480").unwrap();
        db.upsert_achievement_catalog(&catalog("ACH_ONE", Timestamp::now()))
            .unwrap();

        assert!(db.remove_game(profile.id, &game_dir).unwrap());
        assert!(db.list_profiles().unwrap().is_empty());
        assert!(db.achievement_catalog("480", "english").unwrap().is_none());
        assert!(db.request_metadata_refresh("480").is_err());
        assert_eq!(db.pending_cleanup_paths().unwrap()[0].1, game_dir);
        assert!(
            external.exists(),
            "database removal must not touch prefix files"
        );
    }

    #[test]
    fn shared_assets_are_queued_only_after_the_final_game_reference_is_removed() {
        let root = tempfile::tempdir().unwrap();
        let asset_path = root.path().join("achievement-assets/shared.png");
        fs::create_dir_all(asset_path.parent().unwrap()).unwrap();
        fs::write(&asset_path, b"shared icon").unwrap();
        let hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let mut db = Database::open_in_memory().unwrap();

        let first = profile();
        let second = GameProfile::new(
            "481",
            "Second",
            AchievementParserKind::GbeForkJson,
            "/prefix/481/achievements.json",
        )
        .unwrap();
        db.upsert_profile(&first).unwrap();
        db.upsert_profile(&second).unwrap();
        db.upsert_achievement_catalog(&catalog_with_asset("480", "ONE", &asset_path, hash))
            .unwrap();
        db.upsert_achievement_catalog(&catalog_with_asset("481", "TWO", &asset_path, hash))
            .unwrap();

        db.remove_game(first.id, &root.path().join("games/480"))
            .unwrap();
        assert!(
            db.pending_cleanup_paths()
                .unwrap()
                .iter()
                .all(|(_, path)| path != &asset_path)
        );
        assert!(db.known_asset_paths().unwrap().contains(&asset_path));

        db.remove_game(second.id, &root.path().join("games/481"))
            .unwrap();
        assert!(
            db.pending_cleanup_paths()
                .unwrap()
                .iter()
                .any(|(_, path)| path == &asset_path)
        );
        assert!(!db.known_asset_paths().unwrap().contains(&asset_path));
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
                [Timestamp::now().to_rfc3339()],
            )
            .unwrap_err();
        assert!(error.to_string().to_lowercase().contains("foreign key"));
    }

    #[test]
    fn discovery_watch_and_folder_attempt_survive_restart() {
        let root = tempfile::tempdir().unwrap();
        let db_path = root.path().join("library.db");
        let prefix = root.path().join("prefix");
        let folder = root.path().join("game");
        let location = Uuid::new_v4();
        let id = {
            let mut db = Database::open(&db_path).unwrap();
            let (id, created) = db
                .merge_discovered_source(
                    "480",
                    AchievementParserKind::GoldbergJson,
                    &prefix.join("state.json"),
                    None,
                    location,
                    Some(&prefix),
                    "test",
                    false,
                )
                .unwrap();
            assert!(created);
            let deadline = db.binding_watches().unwrap()[0].1;
            assert!(deadline > Timestamp::now());
            let (_, created_again) = db
                .merge_discovered_source(
                    "480",
                    AchievementParserKind::GoldbergJson,
                    &prefix.join("state.json"),
                    None,
                    location,
                    Some(&prefix),
                    "test",
                    false,
                )
                .unwrap();
            assert!(!created_again);
            assert_eq!(db.binding_watches().unwrap().len(), 1);
            db.record_folder_binding_attempt(id, &folder).unwrap();
            id
        };
        let mut db = Database::open(&db_path).unwrap();
        assert_eq!(db.binding_watches().unwrap()[0].0, id);
        assert!(db.folder_binding_attempted(id, &folder).unwrap());
        let manual = ProcessMatcher::new("manual.exe");
        db.replace_profile_matcher(id, &manual, BindingMethod::ChosenProcess)
            .unwrap();
        assert_eq!(
            db.library_detail(id).unwrap().unwrap().binding_method,
            Some(BindingMethod::ChosenProcess)
        );
        assert!(
            !db.bind_profile_if_unbound(
                id,
                &ProcessMatcher::new("auto.exe"),
                BindingMethod::RunningProcess
            )
            .unwrap()
        );
        assert_eq!(
            db.profile(id).unwrap().unwrap().profile.matchers,
            vec![manual]
        );
        db.complete_binding_watch(id).unwrap();
        assert!(db.binding_watches().unwrap()[0].2);
    }

    #[test]
    fn binding_method_is_atomic_and_survives_restart_and_profile_edit() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("library.db");
        let mut game = profile();
        game.matchers.clear();
        {
            let mut db = Database::open(&path).unwrap();
            db.upsert_profile(&game).unwrap();
            assert!(
                db.bind_profile_if_unbound(
                    game.id,
                    &ProcessMatcher::new("game.exe"),
                    BindingMethod::FaugusLauncher
                )
                .unwrap()
            );
            assert!(
                !db.bind_profile_if_unbound(
                    game.id,
                    &ProcessMatcher::new("other.exe"),
                    BindingMethod::RunningProcess
                )
                .unwrap()
            );
            assert_eq!(
                db.library_detail(game.id).unwrap().unwrap().binding_method,
                Some(BindingMethod::FaugusLauncher)
            );
        }
        let mut db = Database::open(&path).unwrap();
        let mut updated = db.profile(game.id).unwrap().unwrap().profile;
        updated.enabled = false;
        db.upsert_profile(&updated).unwrap();
        assert_eq!(
            db.library_detail(game.id).unwrap().unwrap().binding_method,
            Some(BindingMethod::FaugusLauncher)
        );
        updated.matchers = vec![ProcessMatcher::new("chosen.exe")];
        db.upsert_profile(&updated).unwrap();
        assert_eq!(
            db.library_detail(game.id).unwrap().unwrap().binding_method,
            Some(BindingMethod::ProfileEditor)
        );
    }

    #[test]
    fn version_eight_migration_preserves_profiles_and_contact_survives_reopen() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("library.db");
        let game = profile();
        {
            let mut db = Database::open(&path).unwrap();
            db.upsert_profile(&game).unwrap();
            db.raw_connection()
                .execute_batch("DROP TABLE krollect_contact; PRAGMA user_version = 8;")
                .unwrap();
        }
        let endpoint = "https://kronoir.example/";
        let now = Timestamp::now();
        {
            let mut db = Database::open(&path).unwrap();
            assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
            assert_eq!(
                db.profile(game.id).unwrap().unwrap().profile.matchers,
                game.matchers
            );
            assert_eq!(db.last_kronoir_contact(endpoint).unwrap(), None);
            db.record_kronoir_contact(endpoint, now - time::Duration::hours(1))
                .unwrap();
            db.record_kronoir_contact(endpoint, now).unwrap();
        }
        let db = Database::open(&path).unwrap();
        assert_eq!(db.last_kronoir_contact(endpoint).unwrap(), Some(now));
        assert_eq!(
            db.last_kronoir_contact("https://other.example/").unwrap(),
            None
        );
    }

    #[test]
    fn version_seven_database_migrates_without_losing_profiles() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("library.db");
        let game = profile();
        {
            let mut db = Database::open(&path).unwrap();
            db.upsert_profile(&game).unwrap();
            db.raw_connection()
                .execute_batch(
                    "ALTER TABLE profiles DROP COLUMN binding_method; PRAGMA user_version = 7;",
                )
                .unwrap();
        }
        let db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        assert_eq!(
            db.profile(game.id).unwrap().unwrap().profile.matchers,
            game.matchers
        );
        assert_eq!(
            db.library_detail(game.id).unwrap().unwrap().binding_method,
            None
        );
    }

    #[test]
    fn version_six_database_migrates_without_losing_profiles() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("library.db");
        let existing = profile();
        {
            let mut db = Database::open(&path).unwrap();
            db.upsert_profile(&existing).unwrap();
            db.raw_connection()
                .execute_batch(
                    "DROP TABLE binding_folder_attempts;
                 DROP TABLE binding_watches;
                 PRAGMA user_version = 6;",
                )
                .unwrap();
        }
        let db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        assert_eq!(
            db.profile(existing.id).unwrap().unwrap().profile.matchers,
            existing.matchers
        );
        assert!(db.binding_watches().unwrap().is_empty());
    }

    fn play(db: &mut Database, profile: &GameProfile, ended: &str, seconds: u64) -> Uuid {
        let ended_at = timestamp(ended);
        let active = db
            .begin_session(profile.id, &profile.app_id, ended_at)
            .unwrap();
        db.close_session(active.session_id, seconds, ended_at, 0)
            .unwrap()
            .unwrap()
            .session_id
    }

    fn unlocked(key: &str, at: &str) -> AchievementObservation {
        AchievementObservation::unlocked(key, Some(timestamp(at)))
    }

    /// A source database with two sessions and two unlocks for game 480.
    fn exporting_database() -> (Database, GameProfile, Vec<Uuid>) {
        let mut db = Database::open_in_memory().unwrap();
        let game = profile();
        db.upsert_profile(&game).unwrap();
        let first = play(&mut db, &game, "2026-12-01T20:00:00Z", 600);
        let second = play(&mut db, &game, "2026-12-02T20:00:00Z", 1200);
        db.record_achievement_snapshot(
            game.id,
            &[
                unlocked("WIN", "2026-12-01T19:00:00Z"),
                AchievementObservation {
                    achievement_key: "LOSE".into(),
                    unlocked: false,
                    unlocked_at: None,
                },
                unlocked("FIRST", "2026-12-02T19:00:00Z"),
            ],
        )
        .unwrap();
        (db, game, vec![first, second])
    }

    fn export_all(db: &Database, sessions: &[Uuid]) -> SessionExport {
        let request = ExportRequest {
            session_ids: sessions.to_vec(),
            achievement_app_ids: vec!["480".into()],
        };
        let export = db.build_session_export(&request, "laptop").unwrap();
        // Every export must survive the file round trip and validation.
        SessionExport::from_json(&serde_json::to_string(&export).unwrap()).unwrap()
    }

    #[test]
    fn exported_history_imports_into_an_instance_without_the_game() {
        let (source, _, sessions) = exporting_database();
        let export = export_all(&source, &sessions);
        assert_eq!(export.games.len(), 1);
        assert_eq!(export.games[0].sessions.len(), 2);
        assert_eq!(export.games[0].achievements.len(), 2);
        assert_eq!(
            export.games[0].sessions[0].origin.instance_id,
            source.local_instance_id().unwrap()
        );

        let mut target = Database::open_in_memory().unwrap();
        assert_ne!(
            target.local_instance_id().unwrap(),
            source.local_instance_id().unwrap()
        );
        let report = target.import_sessions(&export, false).unwrap();
        assert_eq!(report.games_created, 1);
        assert_eq!(report.sessions_new, 2);
        assert_eq!(report.unlocks_new, 2);

        let profiles = target.list_profiles().unwrap();
        assert_eq!(profiles.len(), 1);
        let imported = &profiles[0].profile;
        assert_eq!(imported.app_id, "480");
        assert_eq!(imported.display_name, "Spacewar");
        assert!(imported.effective_sources().is_empty());
        assert!(imported.matchers.is_empty());
        let summary = &target.library_summaries().unwrap()[0];
        assert_eq!(summary.total_playtime_seconds, 1800);
        assert_eq!(summary.unlocked_achievements, 2);
        assert_eq!(
            target.metadata_due_app_ids(Timestamp::now(), 10).unwrap(),
            ["480"]
        );

        let listed = target.transfer_sessions().unwrap();
        assert_eq!(listed.len(), 2);
        assert!(
            listed
                .iter()
                .all(|row| row.origin_label.as_deref() == Some("laptop"))
        );
        assert!(listed.iter().all(|row| row.imported_at.is_some()));
        // Imported history is queued for Kronoir like local history.
        let batch = target.pending_batch("480", 100, 100).unwrap().unwrap();
        assert_eq!(batch.payload.sessions.len(), 2);
        assert_eq!(batch.payload.achievements.len(), 2);

        // A sourceless game can still be edited from the profile form.
        let mut edited = imported.clone();
        edited.notifications_enabled = false;
        target.upsert_profile(&edited).unwrap();
        assert!(
            target
                .profile(edited.id)
                .unwrap()
                .unwrap()
                .profile
                .effective_sources()
                .is_empty()
        );
    }

    #[test]
    fn only_games_with_nothing_but_imported_history_are_marked_imported() {
        let (source, _, sessions) = exporting_database();
        let source_id = source.list_profiles().unwrap()[0].profile.id;
        // Local history, though there is no achievement source.
        assert!(
            !source
                .library_detail(source_id)
                .unwrap()
                .unwrap()
                .imported_only
        );

        let mut target = Database::open_in_memory().unwrap();
        target
            .import_sessions(&export_all(&source, &sessions), false)
            .unwrap();
        let id = target.list_profiles().unwrap()[0].profile.id;
        assert!(target.library_detail(id).unwrap().unwrap().imported_only);

        // Played here: running, then finished.
        let active = target.begin_session(id, "480", Timestamp::now()).unwrap();
        assert!(!target.library_detail(id).unwrap().unwrap().imported_only);
        target
            .close_session(active.session_id, 60, Timestamp::now(), 0)
            .unwrap();
        assert!(!target.library_detail(id).unwrap().unwrap().imported_only);

        // A Steam-launched game with nothing recorded yet.
        target.add_launched_game("570", None).unwrap();
        let launched = target
            .list_profiles()
            .unwrap()
            .into_iter()
            .find(|stored| stored.profile.app_id == "570")
            .unwrap();
        assert!(
            !target
                .library_detail(launched.profile.id)
                .unwrap()
                .unwrap()
                .imported_only
        );
    }

    #[test]
    fn importing_twice_or_back_into_the_source_changes_nothing() {
        let (mut source, _, sessions) = exporting_database();
        let export = export_all(&source, &sessions);
        let mut target = Database::open_in_memory().unwrap();
        target.import_sessions(&export, false).unwrap();
        let again = target.import_sessions(&export, false).unwrap();
        assert_eq!(again.games_created, 0);
        assert_eq!(again.sessions_new, 0);
        assert_eq!(again.sessions_duplicate, 2);
        assert_eq!(again.unlocks_new + again.unlocks_updated, 0);
        assert_eq!(target.transfer_sessions().unwrap().len(), 2);

        // Exporting from the target keeps the original origin, and the
        // source recognizes both its own sessions and its own identity.
        let target_ids = target
            .transfer_sessions()
            .unwrap()
            .into_iter()
            .map(|row| row.session_id)
            .collect::<Vec<_>>();
        let echoed = export_all(&target, &target_ids);
        assert!(
            echoed.games[0]
                .sessions
                .iter()
                .all(|session| session.origin.instance_id == source.local_instance_id().unwrap())
        );
        let back = source.import_sessions(&echoed, false).unwrap();
        assert_eq!(back.sessions_duplicate, 2);
        assert_eq!(back.sessions_new, 0);
    }

    #[test]
    fn changed_or_moved_sessions_are_conflicts_and_never_overwrite() {
        let (source, _, sessions) = exporting_database();
        let mut export = export_all(&source, &sessions);
        let mut target = Database::open_in_memory().unwrap();
        target.import_sessions(&export, false).unwrap();

        export.games[0].sessions[0].duration_seconds += 1;
        let moved = export.games[0].sessions[1].clone();
        export.games[0].sessions.truncate(1);
        export.games.push(ExportGame {
            app_id: "620".into(),
            title: "Portal 2".into(),
            sessions: vec![moved],
            achievements: Vec::new(),
        });
        let report = target.import_sessions(&export, false).unwrap();
        assert_eq!(report.sessions_conflict, 2);
        assert_eq!(report.sessions_new, 0);
        let rows = target.transfer_sessions().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row.app_id == "480"));
        assert_eq!(
            rows.iter().map(|row| row.duration_seconds).sum::<u64>(),
            1800
        );
    }

    #[test]
    fn import_preview_matches_the_import_and_changes_nothing() {
        let (source, _, sessions) = exporting_database();
        let export = export_all(&source, &sessions);
        let mut target = Database::open_in_memory().unwrap();
        let preview = target.import_sessions(&export, true).unwrap();
        assert!(target.list_profiles().unwrap().is_empty());
        assert!(target.transfer_sessions().unwrap().is_empty());
        assert!(
            target
                .metadata_due_app_ids(Timestamp::now(), 10)
                .unwrap()
                .is_empty()
        );
        let applied = target.import_sessions(&export, false).unwrap();
        assert_eq!(preview, applied);
    }

    #[test]
    fn imported_unlocks_merge_earliest_never_relock_and_never_notify() {
        let mut target = Database::open_in_memory().unwrap();
        let game = profile();
        target.upsert_profile(&game).unwrap();
        // Baseline: LOSE is locked, LATE is unlocked later than the import.
        target
            .record_achievement_snapshot(
                game.id,
                &[
                    AchievementObservation {
                        achievement_key: "LOSE".into(),
                        unlocked: false,
                        unlocked_at: None,
                    },
                    unlocked("LATE", "2026-12-05T00:00:00Z"),
                ],
            )
            .unwrap();
        let sent = target.pending_batch("480", 100, 100).unwrap().unwrap();
        target
            .mark_sync_succeeded("480", &[], &sent.payload.achievements)
            .unwrap();

        let mut export = SessionExport::new(ExportOrigin {
            instance_id: Uuid::new_v4(),
            label: "desk".into(),
        });
        export.games.push(ExportGame {
            app_id: "480".into(),
            title: "Spacewar".into(),
            sessions: Vec::new(),
            achievements: vec![
                ExportAchievement {
                    achievement_key: "LOSE".into(),
                    unlocked_at: Some(timestamp("2026-12-03T00:00:00Z")),
                },
                ExportAchievement {
                    achievement_key: "LATE".into(),
                    unlocked_at: Some(timestamp("2026-12-01T00:00:00Z")),
                },
            ],
        });
        let report = target.import_sessions(&export, false).unwrap();
        assert_eq!(report.unlocks_new, 1);
        assert_eq!(report.unlocks_updated, 1);
        let pending = target.pending_batch("480", 100, 100).unwrap().unwrap();
        assert_eq!(pending.payload.achievements.len(), 2);
        let late = pending
            .payload
            .achievements
            .iter()
            .find(|achievement| achievement.achievement_key == "LATE")
            .unwrap();
        assert_eq!(late.unlocked_at, Some(timestamp("2026-12-01T00:00:00Z")));

        // The local file still says LOSE is locked: no relock, no notification.
        let unlocks = target
            .record_achievement_snapshot(
                game.id,
                &[AchievementObservation {
                    achievement_key: "LOSE".into(),
                    unlocked: false,
                    unlocked_at: None,
                }],
            )
            .unwrap();
        assert!(unlocks.is_empty());
        assert_eq!(
            target.library_summaries().unwrap()[0].unlocked_achievements,
            2
        );
    }

    #[test]
    fn an_unlock_lowered_during_an_upload_stays_pending_with_the_earlier_time() {
        let mut db = Database::open_in_memory().unwrap();
        let game = profile();
        db.upsert_profile(&game).unwrap();
        db.record_achievement_snapshot(game.id, &[unlocked("WIN", "2026-12-02T19:00:00Z")])
            .unwrap();
        // The upload is built with the later time...
        let in_flight = db.pending_batch("480", 100, 100).unwrap().unwrap();
        // ...an import lowers it before the upload finishes...
        let mut export = SessionExport::new(ExportOrigin {
            instance_id: Uuid::new_v4(),
            label: "desk".into(),
        });
        export.games.push(ExportGame {
            app_id: "480".into(),
            title: "Spacewar".into(),
            sessions: Vec::new(),
            achievements: vec![ExportAchievement {
                achievement_key: "WIN".into(),
                unlocked_at: Some(timestamp("2026-12-01T19:00:00Z")),
            }],
        });
        db.import_sessions(&export, false).unwrap();
        db.mark_sync_succeeded("480", &[], &in_flight.payload.achievements)
            .unwrap();
        // ...so the earlier time is still waiting to be sent.
        let next = db.pending_batch("480", 100, 100).unwrap().unwrap();
        assert_eq!(
            next.payload.achievements[0].unlocked_at,
            Some(timestamp("2026-12-01T19:00:00Z"))
        );
        db.mark_sync_succeeded("480", &[], &next.payload.achievements)
            .unwrap();
        assert!(db.pending_batch("480", 100, 100).unwrap().is_none());
    }

    #[test]
    fn discovery_attaches_to_an_imported_game_without_notifying() {
        let (source, _, sessions) = exporting_database();
        let export = export_all(&source, &sessions);
        let mut target = Database::open_in_memory().unwrap();
        target.import_sessions(&export, false).unwrap();
        let imported_id = target.list_profiles().unwrap()[0].profile.id;

        let (profile_id, created) = target
            .merge_discovered_source(
                "480",
                AchievementParserKind::GoldbergJson,
                Path::new("/prefix/achievements.json"),
                None,
                Uuid::new_v4(),
                Some(Path::new("/prefix")),
                "goldberg",
                true,
            )
            .unwrap();
        assert_eq!(profile_id, imported_id);
        assert!(!created);
        let stored = target.profile(profile_id).unwrap().unwrap();
        assert_eq!(stored.profile.effective_sources().len(), 1);
        assert!(!stored.initial_scan_done);
        // The first scan of the new source is a silent baseline.
        let unlocks = target
            .record_achievement_snapshot(
                profile_id,
                &[
                    unlocked("WIN", "2026-12-01T19:00:00Z"),
                    unlocked("NEW", "2026-12-04T19:00:00Z"),
                ],
            )
            .unwrap();
        assert!(unlocks.is_empty());
        assert_eq!(target.transfer_sessions().unwrap().len(), 2);
        assert_eq!(target.list_profiles().unwrap().len(), 1);
    }

    #[test]
    fn export_marks_and_selection_are_explicit() {
        let (mut source, _, sessions) = exporting_database();
        assert!(
            source
                .transfer_sessions()
                .unwrap()
                .iter()
                .all(|row| row.exported_at.is_none() && row.origin_label.is_none())
        );
        let only_first = source
            .build_session_export(
                &ExportRequest {
                    session_ids: vec![sessions[0], sessions[0]],
                    achievement_app_ids: Vec::new(),
                },
                "laptop",
            )
            .unwrap();
        assert_eq!(only_first.games[0].sessions.len(), 1);
        assert!(only_first.games[0].achievements.is_empty());

        let at = timestamp("2026-12-05T12:00:00Z");
        source.mark_sessions_exported(&sessions[..1], at).unwrap();
        let rows = source.transfer_sessions().unwrap();
        let first = rows
            .iter()
            .find(|row| row.session_id == sessions[0])
            .unwrap();
        let second = rows
            .iter()
            .find(|row| row.session_id == sessions[1])
            .unwrap();
        assert_eq!(first.exported_at, Some(at));
        assert_eq!(second.exported_at, None);

        let missing = source.build_session_export(
            &ExportRequest {
                session_ids: vec![Uuid::new_v4()],
                achievement_app_ids: Vec::new(),
            },
            "laptop",
        );
        assert!(missing.is_err());
    }

    #[test]
    fn version_nine_database_gains_transfer_columns_without_losing_sessions() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("library.db");
        let game = profile();
        let session_id;
        {
            let mut db = Database::open(&path).unwrap();
            db.upsert_profile(&game).unwrap();
            session_id = play(&mut db, &game, "2026-12-01T20:00:00Z", 60);
            db.raw_connection()
                .execute_batch(
                    "ALTER TABLE completed_sessions DROP COLUMN origin_instance_id;
                     ALTER TABLE completed_sessions DROP COLUMN origin_label;
                     ALTER TABLE completed_sessions DROP COLUMN imported_at;
                     ALTER TABLE completed_sessions DROP COLUMN exported_at;
                     DROP TABLE local_instance;
                     PRAGMA user_version = 9;",
                )
                .unwrap();
        }
        let db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        let rows = db.transfer_sessions().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].session_id, session_id);
        let instance = db.local_instance_id().unwrap();
        drop(db);
        assert_eq!(
            Database::open(&path).unwrap().local_instance_id().unwrap(),
            instance
        );
    }
}
