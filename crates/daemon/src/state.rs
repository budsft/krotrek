use crate::notifications::Notifier;
use anyhow::{Result, anyhow};
use krotrek_core::Timestamp;
use krotrek_core::catalog::{CatalogFetcher, is_valid_persisted_asset, persist_asset};
use krotrek_core::credentials;
use krotrek_core::tracking::AchievementDefinition;
use krotrek_core::transfer::{
    ExportGame, ExportOrigin, ExportRequest, ExportSession, STEAM_ORIGIN_ID, STEAM_ORIGIN_LABEL,
    SessionExport,
};
use krotrek_core::{
    AchievementObservation, AchievementUnlock, AppConfig, AppPaths, BindingMethod, ConfigStore,
    Database, GameProfile, ProcessMatcher, SyncClient, SyncError, SyncState, SyncStatus,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::{
    Arc, Mutex, RwLock,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::{Mutex as AsyncMutex, Notify};
use tracing::{debug, info, warn};
use uuid::Uuid;
use zbus::proxy::MethodFlags;
use zbus::{Connection, OwnedObjectPath, Proxy};

/// Notification choices the window saves; absent ones are left as they are.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct NotificationOptions {
    notify_game_stopped: Option<bool>,
    sound_game_started: Option<String>,
    sound_game_stopped: Option<String>,
    sound_achievement: Option<String>,
}

/// One game on the Transfer page's Steam import list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SteamPlaytimeView {
    pub app_id: String,
    pub title: String,
    pub in_library: bool,
    pub steam_seconds: u64,
    pub last_played_at: Option<Timestamp>,
    /// Playtime Krotrek already has for the game, from any source.
    pub tracked_seconds: u64,
    /// What importing adds: Steam's figure less what Krotrek has, or 0 when
    /// that is under a minute.
    pub import_seconds: u64,
}

/// Steam playtime beside the Library's, most played first.  `library` maps
/// an AppID to its title and recorded playtime; `title` reads a game's name
/// from the Steam client for games outside the Library.
fn steam_playtime_views(
    steam: Vec<krotrek_core::tracking::SteamPlaytime>,
    library: &HashMap<String, (String, u64)>,
    title: impl Fn(&Path, &str) -> Option<String>,
) -> Vec<SteamPlaytimeView> {
    let mut views: Vec<_> = steam
        .into_iter()
        .map(|game| {
            let known = library.get(&game.app_id);
            let steam_seconds = game.minutes.saturating_mul(60);
            let tracked_seconds = known.map_or(0, |(_, seconds)| *seconds);
            let missing = steam_seconds.saturating_sub(tracked_seconds);
            SteamPlaytimeView {
                title: known
                    .map(|(title, _)| title.clone())
                    .or_else(|| title(&game.steam_root, &game.app_id))
                    .unwrap_or_else(|| format!("Steam {}", game.app_id)),
                in_library: known.is_some(),
                steam_seconds,
                last_played_at: game.last_played.and_then(Timestamp::from_unix),
                tracked_seconds,
                import_seconds: if missing >= 60 { missing } else { 0 },
                app_id: game.app_id,
            }
        })
        .collect();
    views.sort_by(|left, right| {
        right
            .steam_seconds
            .cmp(&left.steam_seconds)
            .then_with(|| left.title.cmp(&right.title))
    });
    views
}

const NO_PROGRESS_RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(30);
const TOKEN_RETRY_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub paused: bool,
    #[serde(default = "enabled_by_default")]
    pub auto_sync: bool,
    #[serde(default = "enabled_by_default")]
    pub process_scanning: bool,
    pub configured: bool,
    pub sync: SyncStatus,
    pub active_sessions: usize,
    pub last_error: Option<String>,
    #[serde(default)]
    pub last_kronoir_contact: Option<Timestamp>,
}

impl Default for DaemonStatus {
    fn default() -> Self {
        Self {
            paused: false,
            auto_sync: true,
            process_scanning: true,
            configured: false,
            sync: SyncStatus {
                state: SyncState::Idle,
                pending_sessions: 0,
                pending_achievements: 0,
                pending_catalogs: 0,
                next_attempt_at: None,
                last_error: None,
            },
            active_sessions: 0,
            last_error: None,
            last_kronoir_contact: None,
        }
    }
}

fn enabled_by_default() -> bool {
    true
}

pub struct DaemonState {
    pub(crate) db: Arc<Mutex<Database>>,
    pub(crate) paths: AppPaths,
    pub(crate) config_store: ConfigStore,
    pub(crate) config: RwLock<AppConfig>,
    notifier: Notifier,
    pub(crate) catalog_fetcher: CatalogFetcher,
    sync_client: RwLock<Option<SyncClient>>,
    paused: AtomicBool,
    last_error: RwLock<Option<String>>,
    pending_rescans: Mutex<HashSet<String>>,
    sync_gate: AsyncMutex<()>,
    sync_wakeup: Notify,
    /// Stops a running sync when its server is no longer the configured one.
    sync_cancel: Notify,
    pub(crate) pending_discovery_scans: Mutex<HashSet<Uuid>>,
    pub(crate) discovery_wakeup: Notify,
    pub(crate) binding_wakeup: Notify,
    pub(crate) folder_binding_wakeup: Notify,
    pub(crate) discovery_gate: AsyncMutex<()>,
    metadata_gates: Mutex<HashMap<String, Arc<AsyncMutex<()>>>>,
    pub(crate) metadata_fetch_gate: AsyncMutex<()>,
    /// When each game's global rates were last requested, so reopening its
    /// page, or a failing request, does not ask again within a day.
    pub(crate) rarity_refresh_attempts: Mutex<HashMap<String, std::time::Instant>>,
    pub(crate) icon_wakeup: Notify,
    pub(crate) icon_priority: Mutex<Option<String>>,
}

impl DaemonState {
    pub fn new(
        paths: AppPaths,
        config: AppConfig,
        mut database: Database,
        session_connection: Connection,
    ) -> Result<Arc<Self>> {
        config.validate_discovery()?;
        database.retain_discovery_locations(
            &config
                .discovery_locations
                .iter()
                .map(|location| location.id)
                .collect::<Vec<_>>(),
        )?;
        let config_store = ConfigStore::new(paths.clone());
        if let Ok(url) = config.validate_api_url() {
            let origin = credentials::token_origin(&url);
            if let Err(error) = credentials::migrate_legacy_token(&config_store, &origin) {
                warn!(error = %error, "could not bind the saved API token to the configured server");
            }
        }
        let sync_client = make_sync_client(&config_store, &config);
        let catalog_fetcher = CatalogFetcher::new()?;
        Ok(Arc::new(Self {
            db: Arc::new(Mutex::new(database)),
            paths,
            config_store,
            paused: AtomicBool::new(config.paused),
            config: RwLock::new(config),
            notifier: Notifier::new(session_connection),
            catalog_fetcher,
            sync_client: RwLock::new(sync_client),
            last_error: RwLock::new(None),
            pending_rescans: Mutex::new(HashSet::new()),
            sync_gate: AsyncMutex::new(()),
            sync_wakeup: Notify::new(),
            sync_cancel: Notify::new(),
            discovery_gate: AsyncMutex::new(()),
            pending_discovery_scans: Mutex::new(HashSet::new()),
            discovery_wakeup: Notify::new(),
            binding_wakeup: Notify::new(),
            folder_binding_wakeup: Notify::new(),
            metadata_gates: Mutex::new(HashMap::new()),
            metadata_fetch_gate: AsyncMutex::new(()),
            rarity_refresh_attempts: Mutex::new(HashMap::new()),
            icon_wakeup: Notify::new(),
            icon_priority: Mutex::new(None),
        }))
    }

    pub fn database(&self) -> &Arc<Mutex<Database>> {
        &self.db
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    pub fn profiles(&self) -> Result<Vec<krotrek_core::StoredProfile>> {
        Ok(self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .list_profiles()?)
    }

    pub fn paths(&self) -> &AppPaths {
        &self.paths
    }

    pub fn status(&self) -> Result<DaemonStatus> {
        let sync = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .sync_status(Timestamp::now())?;
        let active_sessions = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .active_sessions()?
            .len();
        let configured = self
            .config
            .read()
            .map_err(|_| anyhow!("configuration lock is poisoned"))?
            .validate_api_url()
            .is_ok()
            && self
                .sync_client
                .read()
                .map_err(|_| anyhow!("sync lock is poisoned"))?
                .is_some();
        let (endpoint, auto_sync, process_scanning) = {
            let config = self
                .config
                .read()
                .map_err(|_| anyhow!("configuration lock is poisoned"))?;
            (
                config.validate_api_url().ok(),
                config.auto_sync_enabled,
                config.process_scan_enabled,
            )
        };
        let last_kronoir_contact = match endpoint {
            Some(endpoint) => self
                .db
                .lock()
                .map_err(|_| anyhow!("database lock is poisoned"))?
                .last_kronoir_contact(endpoint.as_str())?,
            None => None,
        };
        Ok(DaemonStatus {
            paused: self.paused.load(Ordering::Relaxed),
            auto_sync,
            process_scanning,
            configured,
            sync,
            active_sessions,
            last_kronoir_contact,
            last_error: self
                .last_error
                .read()
                .map_err(|_| anyhow!("error lock is poisoned"))?
                .clone(),
        })
    }

    pub fn status_json(&self) -> Result<String> {
        Ok(serde_json::to_string(&self.status()?)?)
    }

    pub fn list_profiles_json(&self) -> Result<String> {
        let profiles = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .list_profiles()?;
        Ok(serde_json::to_string(
            &profiles
                .into_iter()
                .map(|stored| stored.profile)
                .collect::<Vec<_>>(),
        )?)
    }

    pub fn upsert_profile_json(&self, json: &str) -> Result<()> {
        let mut profile: GameProfile = serde_json::from_str(json)?;
        if profile.id.is_nil() {
            profile.id = Uuid::new_v4();
        }
        self.db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .upsert_profile(&profile)?;
        Ok(())
    }

    pub fn set_game_install_path(&self, profile_id: &str, path: &str) -> Result<()> {
        let profile_id = Uuid::parse_str(profile_id)?;
        let path = (!path.trim().is_empty()).then(|| Path::new(path));
        self.db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .set_game_install_path(profile_id, path)?;
        self.folder_binding_wakeup.notify_one();
        Ok(())
    }

    pub fn transfer_sessions_json(&self) -> Result<String> {
        let sessions = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .transfer_sessions()?;
        Ok(serde_json::to_string(&sessions)?)
    }

    pub fn build_session_export_json(&self, request_json: &str) -> Result<String> {
        let request: ExportRequest = serde_json::from_str(request_json)?;
        let export = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .build_session_export(&request, &host_label())?;
        Ok(serde_json::to_string_pretty(&export)?)
    }

    pub fn mark_sessions_exported_json(&self, session_ids_json: &str) -> Result<()> {
        let session_ids: Vec<Uuid> = serde_json::from_str(session_ids_json)?;
        self.db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .mark_sessions_exported(&session_ids, Timestamp::now())?;
        Ok(())
    }

    /// Delete completed sessions, given as a JSON array of ids, and return
    /// how many were removed.  Synced ones stay on Kronoir.
    pub fn delete_sessions_json(&self, session_ids_json: &str) -> Result<usize> {
        let session_ids: Vec<Uuid> = serde_json::from_str(session_ids_json)?;
        let deleted = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .delete_sessions(&session_ids)?;
        info!(deleted, "deleted play sessions");
        Ok(deleted)
    }

    /// Validate an export file's content and report what importing it would
    /// do, without changing anything.
    pub fn preview_session_import_json(&self, document_json: &str) -> Result<String> {
        let export = SessionExport::from_json(document_json)?;
        let report = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .import_sessions(&export, true)?;
        Ok(serde_json::to_string(&report)?)
    }

    pub fn import_sessions_json(&self, document_json: &str) -> Result<String> {
        let export = SessionExport::from_json(document_json)?;
        let report = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .import_sessions(&export, false)?;
        info!(
            games_created = report.games_created,
            sessions = report.sessions_new,
            unlocks = report.unlocks_new + report.unlocks_updated,
            "imported play history"
        );
        // New history is queued for Kronoir, and newly added games need
        // their title, artwork, and achievement catalog.
        self.sync_wakeup.notify_one();
        self.discovery_wakeup.notify_one();
        Ok(serde_json::to_string(&report)?)
    }

    /// The playtime the local Steam client records for each game, beside
    /// what Krotrek already has, for the Transfer page to choose from.
    /// Reading it stores nothing.
    pub fn steam_playtime_json(&self) -> Result<String> {
        Ok(serde_json::to_string(&self.steam_playtime()?)?)
    }

    fn steam_playtime(&self) -> Result<Vec<SteamPlaytimeView>> {
        let Some(home) = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .filter(|home| home.is_absolute())
        else {
            return Ok(Vec::new());
        };
        let data_home = std::env::var_os("XDG_DATA_HOME").map(std::path::PathBuf::from);
        let steam = krotrek_core::tracking::local_steam_playtime(&home, data_home.as_deref());
        let library = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .library_summaries()?
            .into_iter()
            .map(|game| (game.app_id, (game.title, game.total_playtime_seconds)))
            .collect::<HashMap<_, _>>();
        Ok(steam_playtime_views(steam, &library, |root, app_id| {
            krotrek_core::tracking::local_steam_title(root, app_id)
        }))
    }

    /// Add the Steam playtime Krotrek has not counted yet for the chosen
    /// games, one session each, ending when Steam last launched the game.
    /// Games that are not chosen are not read into the database at all.
    pub fn import_steam_playtime_json(&self, app_ids_json: &str) -> Result<String> {
        let chosen: HashSet<String> = serde_json::from_str::<Vec<String>>(app_ids_json)?
            .into_iter()
            .collect();
        let report = self.import_steam_playtime(self.steam_playtime()?, &chosen)?;
        Ok(serde_json::to_string(&report)?)
    }

    fn import_steam_playtime(
        &self,
        games: Vec<SteamPlaytimeView>,
        chosen: &HashSet<String>,
    ) -> Result<krotrek_core::transfer::ImportReport> {
        let origin = ExportOrigin {
            instance_id: STEAM_ORIGIN_ID,
            label: STEAM_ORIGIN_LABEL.to_owned(),
        };
        let now = Timestamp::now();
        let mut export = SessionExport::new(origin.clone());
        for game in games {
            if !chosen.contains(&game.app_id) || game.import_seconds == 0 {
                continue;
            }
            export.games.push(ExportGame {
                app_id: game.app_id,
                title: game.title,
                sessions: vec![ExportSession {
                    session_id: Uuid::new_v4(),
                    duration_seconds: game.import_seconds,
                    ended_at: game
                        .last_played_at
                        .filter(|ended| *ended <= now)
                        .unwrap_or(now),
                    origin: origin.clone(),
                }],
                achievements: Vec::new(),
            });
        }
        let report = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .import_sessions(&export, false)?;
        info!(
            games = report.games.len(),
            games_created = report.games_created,
            "imported Steam playtime"
        );
        if report.sessions_new > 0 {
            self.sync_wakeup.notify_one();
            self.discovery_wakeup.notify_one();
        }
        Ok(report)
    }

    pub async fn bind_profile_process_json(
        &self,
        profile_id: &str,
        matcher_json: &str,
    ) -> Result<()> {
        let profile_id = Uuid::parse_str(profile_id)?;
        let matcher: krotrek_core::ProcessMatcher = serde_json::from_str(matcher_json)?;
        let profile = {
            let mut db = self
                .db
                .lock()
                .map_err(|_| anyhow!("database lock is poisoned"))?;
            let profile = db
                .profile(profile_id)?
                .ok_or_else(|| anyhow!("library game does not exist"))?
                .profile;
            db.replace_profile_matcher(profile_id, &matcher, BindingMethod::ChosenProcess)?;
            profile
        };
        self.notify_binding_complete(&profile, &matcher, BindingMethod::ChosenProcess)
            .await;
        Ok(())
    }

    pub(crate) async fn notify_binding_complete(
        &self,
        profile: &GameProfile,
        matcher: &ProcessMatcher,
        method: BindingMethod,
    ) {
        let enabled = self
            .config
            .read()
            .ok()
            .is_some_and(|config| config.notifications_enabled);
        if !enabled || !profile.notifications_enabled {
            return;
        }
        let method_text = match method {
            BindingMethod::RunningProcess => "Found by process scan during the discovery watch",
            BindingMethod::InstallFolder => "Found in the saved game install folder",
            BindingMethod::FaugusLauncher => "Found using Faugus games.json",
            BindingMethod::ChosenExecutable => "Chosen from the saved game install folder",
            BindingMethod::ChosenProcess => "Chosen from the running process list",
            BindingMethod::ProfileEditor => "Set in the profile editor",
        };
        match self
            .notifier
            .binding_completed(&profile.display_name, &matcher.executable, method_text)
            .await
        {
            Ok(notification_id) => info!(
                profile_id = %profile.id, notification_id,
                "executable-binding notification delivered"
            ),
            Err(error) => warn!(profile_id = %profile.id, %error,
                "executable-binding notification failed"),
        }
    }

    pub async fn remove_profile(&self, profile_id: &str) -> Result<bool> {
        self.remove_and_ignore(profile_id).await
    }

    pub(crate) fn metadata_gate(&self, app_id: &str) -> Result<Arc<AsyncMutex<()>>> {
        let mut gates = self
            .metadata_gates
            .lock()
            .map_err(|_| anyhow!("metadata gate lock is poisoned"))?;
        Ok(gates
            .entry(app_id.to_owned())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone())
    }

    /// Pausing holds all automatic work; explicit requests (sync now, scan
    /// now, rescan) still run.  Resuming wakes every scheduler so overdue
    /// scans and queued sync run at once.
    pub fn set_paused(&self, paused: bool) -> Result<()> {
        self.update_config(|config| config.paused = paused)?;
        self.paused.store(paused, Ordering::Relaxed);
        if !paused {
            self.sync_wakeup.notify_one();
            self.discovery_wakeup.notify_one();
            self.binding_wakeup.notify_one();
            self.icon_wakeup.notify_one();
        }
        Ok(())
    }

    pub fn set_auto_sync(&self, enabled: bool) -> Result<()> {
        self.update_config(|config| config.auto_sync_enabled = enabled)?;
        if enabled {
            self.sync_wakeup.notify_one();
        }
        Ok(())
    }

    /// Whether sync may start without an explicit request.
    fn auto_sync_allowed(&self) -> bool {
        !self.is_paused()
            && self
                .config
                .read()
                .is_ok_and(|config| config.auto_sync_enabled)
    }

    /// Opportunistic upload after new local activity.
    async fn sync_automatically(&self) -> Result<()> {
        if self.auto_sync_allowed() {
            self.sync_now().await?;
        }
        Ok(())
    }

    pub fn request_rescan(&self, app_id: &str) -> Result<()> {
        if !app_id.is_empty()
            && !self
                .profiles()?
                .iter()
                .any(|stored| stored.profile.app_id == app_id)
        {
            return Err(anyhow!("no profile exists for Steam app id {app_id}"));
        }
        self.pending_rescans
            .lock()
            .map_err(|_| anyhow!("rescan lock is poisoned"))?
            .insert(app_id.to_owned());
        Ok(())
    }

    pub fn take_rescan_requests(&self) -> HashSet<String> {
        let Ok(mut requests) = self.pending_rescans.lock() else {
            return HashSet::new();
        };
        std::mem::take(&mut *requests)
    }

    pub fn resume_sync(&self, app_id: Option<&str>) -> Result<()> {
        self.db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .resume_sync(app_id)?;
        if let Ok(mut error) = self.last_error.write() {
            *error = None;
        }
        self.sync_wakeup.notify_one();
        Ok(())
    }

    /// Change the Kronoir server; an empty endpoint disconnects.  Another
    /// server starts with nothing uploaded, so it receives the full history.
    pub fn set_endpoint(&self, endpoint: &str, allow_insecure_http: bool) -> Result<()> {
        let mut config = self
            .config
            .write()
            .map_err(|_| anyhow!("configuration lock is poisoned"))?;
        // Validate and persist a copy so a rejected endpoint never reaches the
        // in-memory configuration that later saves would write to disk.
        let mut next = config.clone();
        next.server_url = endpoint.to_owned();
        next.allow_insecure_http = allow_insecure_http;
        if !endpoint.is_empty() {
            next.validate_api_url()
                .map_err(|error| anyhow!(error.to_string()))?;
        }
        self.config_store.save(&next)?;
        let client = make_sync_client(&self.config_store, &next);
        let server_changed = config.validate_api_url().ok() != next.validate_api_url().ok();
        *config = next;
        *self
            .sync_client
            .write()
            .map_err(|_| anyhow!("sync lock is poisoned"))? = client;
        if server_changed {
            self.sync_cancel.notify_waiters();
            self.db
                .lock()
                .map_err(|_| anyhow!("database lock is poisoned"))?
                .forget_uploads()?;
        }
        self.resume_sync(None)?;
        Ok(())
    }

    pub fn set_notifications_enabled(&self, enabled: bool) -> Result<()> {
        self.update_config(|config| config.notifications_enabled = enabled)
    }

    /// The notification choices beyond the main switch, as JSON.  Only the
    /// options present change.
    pub fn set_notification_options_json(&self, options_json: &str) -> Result<()> {
        let options: NotificationOptions = serde_json::from_str(options_json)?;
        for sound in [
            &options.sound_game_started,
            &options.sound_game_stopped,
            &options.sound_achievement,
        ]
        .into_iter()
        .flatten()
        {
            if !crate::sounds::is_valid_choice(sound) {
                return Err(anyhow!("unknown sound {sound:?}"));
            }
        }
        self.update_config(|config| {
            if let Some(enabled) = options.notify_game_stopped {
                config.notify_game_stopped = enabled;
            }
            if let Some(sound) = options.sound_game_started {
                config.sound_game_started = sound;
            }
            if let Some(sound) = options.sound_game_stopped {
                config.sound_game_stopped = sound;
            }
            if let Some(sound) = options.sound_achievement {
                config.sound_achievement = sound;
            }
        })
    }

    /// Play a built-in sound now, for choosing one in Settings.
    pub fn preview_sound(&self, key: &str) -> Result<()> {
        crate::sounds::play(&self.paths.cache_dir, key)
    }

    /// Play the sound chosen for a notification; failures are only logged.
    fn play_notification_sound(&self, choose: impl FnOnce(&AppConfig) -> String) {
        let Ok(key) = self.config.read().map(|config| choose(&config)) else {
            return;
        };
        if let Err(error) = crate::sounds::play(&self.paths.cache_dir, &key) {
            warn!(error = %error, sound = %key, "could not play notification sound");
        }
    }

    pub fn mark_onboarding_complete(&self) -> Result<()> {
        self.update_config(|config| config.onboarding_complete = true)
    }

    /// Saves an edited copy of the configuration and publishes it only after
    /// the save succeeds, so a failed save changes nothing.
    fn update_config(&self, edit: impl FnOnce(&mut AppConfig)) -> Result<()> {
        let mut config = self
            .config
            .write()
            .map_err(|_| anyhow!("configuration lock is poisoned"))?;
        let mut next = config.clone();
        edit(&mut next);
        self.config_store.save(&next)?;
        *config = next;
        Ok(())
    }

    /// Event boundary for the process observer.  The observer owns process
    /// identity/union accounting; this method only persists its durable
    /// session start.
    pub fn session_started(
        &self,
        profile_id: Uuid,
        app_id: &str,
        started_at: Timestamp,
    ) -> Result<Uuid> {
        Ok(self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .begin_session(profile_id, app_id, started_at)?
            .session_id)
    }

    pub async fn session_started_with_id(
        self: &Arc<Self>,
        session_id: Uuid,
        profile_id: Uuid,
        app_id: &str,
        game_name: &str,
        profile_notifications_enabled: bool,
        started_at: Timestamp,
    ) -> Result<Uuid> {
        let session_id = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .begin_session_with_id(session_id, profile_id, app_id, started_at)?
            .session_id;
        let global_notifications_enabled = self
            .config
            .read()
            .map_err(|_| anyhow!("configuration lock is poisoned"))?
            .notifications_enabled;
        if global_notifications_enabled && profile_notifications_enabled {
            self.play_notification_sound(|config| config.sound_game_started.clone());
            let icon = self.game_icon_path(app_id);
            match self.notifier.game_started(game_name, icon.as_deref()).await {
                Ok(notification_id) => {
                    info!(app_id, notification_id, "game-start notification delivered")
                }
                Err(error) => {
                    warn!(error = %error, app_id, "game-start notification failed");
                }
            }
        }
        Ok(session_id)
    }

    pub fn session_checkpoint(
        &self,
        session_id: Uuid,
        duration_seconds: u64,
        at: Timestamp,
    ) -> Result<()> {
        self.db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .checkpoint_session(session_id, duration_seconds, at)?;
        Ok(())
    }

    /// Close the local session and opportunistically upload.  The caller may
    /// invoke this from a current-thread Tokio task; no network request is
    /// made until after the SQLite transaction has committed.  Returns
    /// whether the session was recorded: one shorter than the configured
    /// minimum is discarded.
    pub async fn session_finished(
        self: &Arc<Self>,
        session_id: Uuid,
        duration_seconds: u64,
        ended_at: Timestamp,
    ) -> Result<bool> {
        let min_seconds = self.min_session_seconds()?;
        let completed = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .close_session(session_id, duration_seconds, ended_at, min_seconds)?;
        if completed.is_none() {
            if (1..min_seconds).contains(&duration_seconds) {
                info!(
                    %session_id,
                    duration_seconds, min_seconds, "discarded session shorter than the minimum"
                );
            }
            return Ok(false);
        }
        self.sync_wakeup.notify_one();
        self.sync_automatically().await?;
        Ok(true)
    }

    fn min_session_seconds(&self) -> Result<u64> {
        Ok(self
            .config
            .read()
            .map_err(|_| anyhow!("configuration lock is poisoned"))?
            .min_session_seconds)
    }

    /// Notify that a tracked game stopped, when notifications are on for it
    /// and for stopped games.  Called once its completed session is stored.
    pub async fn game_stopped(
        &self,
        app_id: &str,
        game_name: &str,
        profile_notifications_enabled: bool,
        duration_seconds: u64,
    ) -> Result<()> {
        let enabled = {
            let config = self
                .config
                .read()
                .map_err(|_| anyhow!("configuration lock is poisoned"))?;
            config.notifications_enabled && config.notify_game_stopped
        };
        if !enabled || !profile_notifications_enabled || duration_seconds == 0 {
            return Ok(());
        }
        self.play_notification_sound(|config| config.sound_game_stopped.clone());
        let icon = self.game_icon_path(app_id);
        match self
            .notifier
            .game_stopped(game_name, icon.as_deref(), duration_seconds)
            .await
        {
            Ok(notification_id) => {
                info!(app_id, notification_id, "game-stop notification delivered")
            }
            Err(error) => warn!(error = %error, app_id, "game-stop notification failed"),
        }
        Ok(())
    }

    /// Merge a parser snapshot, notify only transitions after the initial
    /// scan, then opportunistically sync the additive queue.
    pub async fn achievement_snapshot(
        self: &Arc<Self>,
        profile_id: Uuid,
        profile_notifications_enabled: bool,
        observations: &[AchievementObservation],
        definitions: &BTreeMap<String, AchievementDefinition>,
    ) -> Result<Vec<AchievementUnlock>> {
        let unlocks = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .record_achievement_snapshot(profile_id, observations)?;
        if observations.iter().any(|observation| observation.unlocked) {
            self.sync_wakeup.notify_one();
        }
        let global_notifications_enabled = self
            .config
            .read()
            .map_err(|_| anyhow!("configuration lock is poisoned"))?
            .notifications_enabled;
        // One sound for a snapshot, however many unlocks it brings.
        if global_notifications_enabled && profile_notifications_enabled && !unlocks.is_empty() {
            self.play_notification_sound(|config| config.sound_achievement.clone());
        }
        for unlock in unlocks
            .iter()
            .filter(|_| global_notifications_enabled && profile_notifications_enabled)
        {
            let definition = definitions.get(&unlock.achievement_key);
            let notification_icon = self
                .notification_icon(
                    &unlock.app_id.to_string(),
                    &unlock.achievement_key,
                    definition.and_then(|value| value.icon.as_deref()),
                )
                .await;
            match self
                .notifier
                .achievement_unlocked(
                    &unlock.achievement_key,
                    definition.and_then(|value| value.display_name.as_deref()),
                    definition.and_then(|value| value.description.as_deref()),
                    notification_icon.as_deref(),
                )
                .await
            {
                Ok(notification_id) => info!(
                    app_id = %unlock.app_id,
                    key = %unlock.achievement_key,
                    notification_id,
                    "achievement notification delivered"
                ),
                Err(error) => {
                    warn!(error = %error, key = %unlock.achievement_key, "Plasma notification failed");
                }
            }
        }
        if !unlocks.is_empty() || observations.iter().any(|observation| observation.unlocked) {
            self.sync_automatically().await?;
        }
        Ok(unlocks)
    }

    async fn notification_icon(
        &self,
        app_id: &str,
        achievement_key: &str,
        icon: Option<&str>,
    ) -> Option<String> {
        let icon = icon.map(str::trim).filter(|value| !value.is_empty());
        let stored = self
            .db
            .lock()
            .ok()
            .and_then(|database| {
                database
                    .achievement_notification_asset(app_id, achievement_key)
                    .ok()
            })
            .flatten();
        if let Some(icon) = icon {
            let path = Path::new(icon);
            let valid = stored
                .as_ref()
                .is_some_and(|(sha256, _, _)| is_valid_persisted_asset(path, sha256));
            if path.is_absolute() && (valid || (stored.is_none() && path.is_file())) {
                return Some(icon.to_owned());
            }
        }
        if let Some((sha256, path, _)) = &stored
            && is_valid_persisted_asset(path, sha256)
        {
            return Some(path.to_string_lossy().into_owned());
        }
        let source_url = icon
            .filter(|value| url::Url::parse(value).is_ok())
            .map(ToOwned::to_owned)
            .or_else(|| stored.and_then(|(_, _, source_url)| source_url))?;

        // Catalog definitions can retain a public source URL even if the
        // local content-addressed file has been removed. Fetch through the
        // bounded, signature-validating Steam metadata client and
        // put the recovered bytes back in Krotrek's durable cache.
        let identifier = url::Url::parse(&source_url)
            .ok()?
            .path_segments()?
            .next_back()?
            .to_owned();
        match self.catalog_fetcher.fetch_asset(app_id, identifier).await {
            Ok(asset) => match persist_asset(self.paths.achievement_assets_dir(), &asset) {
                Ok(stored) => Some(stored.local_path.to_string_lossy().into_owned()),
                Err(error) => {
                    warn!(%error, "could not cache recovered achievement notification image");
                    None
                }
            },
            Err(error) => {
                warn!(%error, "could not recover achievement notification image");
                None
            }
        }
    }

    /// Upload now.  Automatic callers go through `sync_automatically`; an
    /// explicit request runs even while paused or with automatic sync off.
    /// A queue with no eligible rows returns without opening a network
    /// connection.
    pub async fn sync_now(&self) -> Result<()> {
        let _sync_guard = self.sync_gate.lock().await;
        let client = self
            .sync_client
            .read()
            .map_err(|_| anyhow!("sync lock is poisoned"))?
            .clone();
        let Some(client) = client else { return Ok(()) };
        let result = tokio::select! {
            // First, so that a response arriving together with the change
            // cannot mark rows as uploaded to the new server.
            biased;
            _ = self.sync_cancel.notified() => {
                debug!("Kronoir sync stopped because the server changed");
                return Ok(());
            }
            result = client.sync_pending(&self.db) => result,
        };
        match result {
            Ok(outcome) => {
                debug!(
                    batches = outcome.batches,
                    sessions = outcome.sessions,
                    achievements = outcome.achievements,
                    "Kronoir sync completed"
                );
                if outcome.warnings.is_empty() {
                    if let Ok(mut error) = self.last_error.write() {
                        *error = None;
                    }
                } else {
                    for warning in &outcome.warnings {
                        warn!(warning = %warning, "Kronoir catalog sync deferred");
                    }
                    self.set_last_error(outcome.warnings.join("; "));
                }
                Ok(())
            }
            Err(error @ SyncError::Blocked { .. }) => {
                self.set_last_error(error.to_string());
                Err(error.into())
            }
            Err(error @ SyncError::Retryable { .. }) => {
                self.set_last_error(error.to_string());
                Err(error.into())
            }
            Err(error) => {
                self.set_last_error(error.to_string());
                Err(error.into())
            }
        }
    }

    /// Sleep until a durable retry is due or new local work/configuration
    /// wakes the scheduler. An empty or blocked queue performs no polling and
    /// opens no network connection.
    pub async fn run_sync_scheduler(self: Arc<Self>) -> Result<()> {
        loop {
            let notified = self.sync_wakeup.notified();
            let status = self.status()?.sync;
            let has_client = self
                .sync_client
                .read()
                .map_err(|_| anyhow!("sync lock is poisoned"))?
                .is_some();
            let has_work = status.pending_sessions > 0
                || status.pending_achievements > 0
                || status.pending_catalogs > 0;
            if !self.auto_sync_allowed()
                || !has_client
                || !has_work
                || matches!(status.state, SyncState::Blocked)
            {
                notified.await;
                continue;
            }
            if let Some(next_attempt) = status
                .next_attempt_at
                .filter(|value| *value > Timestamp::now())
            {
                let delay = std::time::Duration::try_from(next_attempt - Timestamp::now())
                    .unwrap_or_else(|_| std::time::Duration::from_secs(1));
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    _ = notified => {}
                }
                continue;
            }
            if let Err(error) = self.sync_now().await {
                debug!(error = %error, "scheduled Kronoir sync did not complete");
            }
            let after = self.status()?.sync;
            if should_back_off_after_sync(&status, &after) {
                // A successful HTTP cycle that cannot durably reduce the
                // queue must not become a tight network/CPU loop. A wakeup
                // still interrupts this guard immediately for new activity.
                tokio::select! {
                    _ = tokio::time::sleep(NO_PROGRESS_RETRY_DELAY) => {}
                    _ = notified => {}
                }
            }
        }
    }

    /// At boot krotrekd starts before the desktop session, when the wallet that
    /// holds the API token is missing or locked.  Load the token once the
    /// wallet is open; until then sync would stay off as if never set up.
    pub async fn run_token_scheduler(self: Arc<Self>, connection: Connection) -> Result<()> {
        loop {
            tokio::time::sleep(TOKEN_RETRY_INTERVAL).await;
            if let Some(origin) = self.origin_without_client()?
                && token_is_unlocked(&connection, &origin)
                    .await
                    .unwrap_or_default()
            {
                self.reload_token()?;
            }
        }
    }

    fn reload_token(&self) -> Result<()> {
        let config = self
            .config
            .read()
            .map_err(|_| anyhow!("configuration lock is poisoned"))?;
        if let Some(client) = make_sync_client(&self.config_store, &config) {
            *self
                .sync_client
                .write()
                .map_err(|_| anyhow!("sync lock is poisoned"))? = Some(client);
            info!("loaded the API token after the wallet was opened");
            self.sync_wakeup.notify_one();
        }
        Ok(())
    }

    /// The configured server's origin while there is no sync client for it.
    fn origin_without_client(&self) -> Result<Option<String>> {
        let config = self
            .config
            .read()
            .map_err(|_| anyhow!("configuration lock is poisoned"))?;
        let has_client = self
            .sync_client
            .read()
            .map_err(|_| anyhow!("sync lock is poisoned"))?
            .is_some();
        Ok(config
            .validate_api_url()
            .ok()
            .filter(|_| !has_client)
            .map(|url| credentials::token_origin(&url)))
    }

    fn set_last_error(&self, value: String) {
        if let Ok(mut error) = self.last_error.write() {
            *error = Some(value);
        }
    }

    pub fn recover_sessions(&self, ended_at: Timestamp) -> Result<usize> {
        let min_seconds = self.min_session_seconds()?;
        Ok(self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .recover_active_sessions(ended_at, min_seconds)?
            .len())
    }

    /// Scan the root explicitly selected by the user and narrowly related
    /// Wine prefixes. Launcher metadata is read only to resolve an exact game
    /// path match; discovery never walks the home directory implicitly.
    /// Blocking: walks the selected directory and scans `/proc`.  Run it with
    /// `spawn_blocking`, never directly on the daemon's single runtime thread.
    pub fn discover_json(root: &str) -> String {
        let candidates = krotrek_core::tracking::ProcScanner::new()
            .and_then(|scanner| scanner.scan_all())
            .unwrap_or_default();
        let report =
            krotrek_core::tracking::discover_selected_context(Path::new(root), &candidates);
        serde_json::to_string(&report)
            .unwrap_or_else(|_| "{\"sources\":[],\"issues\":[]}".to_owned())
    }

    /// Blocking: scans `/proc`.  Run it with `spawn_blocking`.
    pub fn candidates_json() -> String {
        match krotrek_core::tracking::ProcScanner::new().and_then(|scanner| scanner.scan_all()) {
            Ok(candidates) => {
                serde_json::to_string(&candidates).unwrap_or_else(|_| "[]".to_owned())
            }
            Err(_) => "[]".to_owned(),
        }
    }
}

/// The machine name written into export files so the receiving instance can
/// show where sessions came from.
fn host_label() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Krotrek".to_owned())
}

fn pending_work(status: &SyncStatus) -> [u64; 3] {
    [
        status.pending_sessions,
        status.pending_achievements,
        status.pending_catalogs,
    ]
}

fn should_back_off_after_sync(before: &SyncStatus, after: &SyncStatus) -> bool {
    pending_work(after).iter().any(|count| *count > 0)
        && pending_work(before) == pending_work(after)
        && after.next_attempt_at.is_none()
        && !matches!(after.state, SyncState::Blocked)
}

/// Whether the token for `origin` can be read without a password prompt.  This
/// does not start the Secret Service: before login it only fails or crashes.
async fn token_is_unlocked(connection: &Connection, origin: &str) -> zbus::Result<bool> {
    let found: Option<(Vec<OwnedObjectPath>, Vec<OwnedObjectPath>)> = Proxy::new(
        connection,
        "org.freedesktop.secrets",
        "/org/freedesktop/secrets",
        "org.freedesktop.Secret.Service",
    )
    .await?
    .call_with_flags(
        "SearchItems",
        MethodFlags::NO_AUTO_START,
        &(credentials::token_attributes(origin),),
    )
    .await?;
    Ok(found.is_some_and(|(unlocked, locked)| unlocked.len() == 1 && locked.is_empty()))
}

fn make_sync_client(config_store: &ConfigStore, config: &AppConfig) -> Option<SyncClient> {
    // Tokens are bound to the origin they were saved for, so pointing the
    // endpoint at another server leaves the client unconfigured.
    let url = config.validate_api_url().ok()?;
    let token = credentials::load_token(config_store, &credentials::token_origin(&url))?;
    match SyncClient::new(&config.server_url, token, config.allow_insecure_http) {
        Ok(client) => Some(client),
        Err(error) => {
            warn!(error = %error, "Kronoir sync client is not configured");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Fixture;
    use krotrek_core::AchievementParserKind;

    fn add_profile(fixture: &Fixture, app_id: &str) -> GameProfile {
        let profile = GameProfile::new(
            app_id,
            "Spacewar",
            AchievementParserKind::GoldbergJson,
            fixture.root.path().join("achievements.json"),
        )
        .unwrap();
        fixture
            .state
            .upsert_profile_json(&serde_json::to_string(&profile).unwrap())
            .unwrap();
        profile
    }

    fn at(value: &str) -> Timestamp {
        Timestamp::parse_rfc3339(value).unwrap()
    }

    #[tokio::test]
    async fn sessions_are_tracked_until_finished_and_queued_for_sync() {
        let fixture = Fixture::new().await;
        let profile = add_profile(&fixture, "480");
        let state = &fixture.state;

        let session_id = state
            .session_started(profile.id, "480", at("2026-09-09T00:00:00Z"))
            .unwrap();
        assert_eq!(state.status().unwrap().active_sessions, 1);
        state
            .session_checkpoint(session_id, 15, at("2026-09-09T00:00:15Z"))
            .unwrap();

        // No sync client is configured, so finishing makes no network request.
        state
            .session_finished(session_id, 30, at("2026-09-09T00:00:30Z"))
            .await
            .unwrap();
        let status = state.status().unwrap();
        assert_eq!(status.active_sessions, 0);
        assert_eq!(status.sync.pending_sessions, 1);
        assert!(!status.configured);
    }

    #[tokio::test]
    async fn sessions_shorter_than_the_configured_minimum_are_discarded() {
        let fixture = Fixture::new().await;
        let profile = add_profile(&fixture, "480");
        let state = &fixture.state;
        state.set_min_session_seconds(60).unwrap();
        assert!(state.set_min_session_seconds(3_601).is_err());

        let short = state
            .session_started(profile.id, "480", at("2026-09-09T00:00:00Z"))
            .unwrap();
        assert!(
            !state
                .session_finished(short, 59, at("2026-09-09T00:00:59Z"))
                .await
                .unwrap()
        );
        let long = state
            .session_started(profile.id, "480", at("2026-09-09T01:00:00Z"))
            .unwrap();
        assert!(
            state
                .session_finished(long, 60, at("2026-09-09T01:01:00Z"))
                .await
                .unwrap()
        );
        let status = state.status().unwrap();
        assert_eq!(status.active_sessions, 0);
        assert_eq!(status.sync.pending_sessions, 1);
    }

    #[tokio::test]
    async fn imported_history_is_queued_for_sync_and_wakes_workers() {
        let source = Fixture::new().await;
        let profile = add_profile(&source, "480");
        let session_id = source
            .state
            .session_started(profile.id, "480", at("2026-09-09T00:00:00Z"))
            .unwrap();
        source
            .state
            .session_finished(session_id, 30, at("2026-09-09T00:00:30Z"))
            .await
            .unwrap();
        let request = serde_json::json!({
            "session_ids": [session_id],
            "achievement_app_ids": ["480"]
        });
        let document = source
            .state
            .build_session_export_json(&request.to_string())
            .unwrap();
        source
            .state
            .mark_sessions_exported_json(&serde_json::json!([session_id]).to_string())
            .unwrap();
        let listed: serde_json::Value =
            serde_json::from_str(&source.state.transfer_sessions_json().unwrap()).unwrap();
        assert!(listed[0]["exported_at"].is_string());

        let target = Fixture::new().await;
        let preview: serde_json::Value =
            serde_json::from_str(&target.state.preview_session_import_json(&document).unwrap())
                .unwrap();
        assert_eq!(preview["games_created"], 1);
        assert_eq!(target.state.status().unwrap().sync.pending_sessions, 0);

        target.state.import_sessions_json(&document).unwrap();
        assert_eq!(target.state.status().unwrap().sync.pending_sessions, 1);
        assert_eq!(target.state.profiles().unwrap().len(), 1);
        let woken = std::time::Duration::from_secs(1);
        tokio::time::timeout(woken, target.state.sync_wakeup.notified())
            .await
            .expect("import wakes the sync scheduler");
        tokio::time::timeout(woken, target.state.discovery_wakeup.notified())
            .await
            .expect("import wakes metadata fetching");

        assert!(target.state.import_sessions_json("{}").is_err());
    }

    #[tokio::test]
    async fn sessions_left_open_by_a_restart_are_recovered() {
        let fixture = Fixture::new().await;
        let profile = add_profile(&fixture, "480");
        let state = &fixture.state;
        let session_id = state
            .session_started(profile.id, "480", at("2026-09-09T00:00:00Z"))
            .unwrap();
        state
            .session_checkpoint(session_id, 60, at("2026-09-09T00:01:00Z"))
            .unwrap();

        assert_eq!(
            state.recover_sessions(at("2026-09-09T05:00:00Z")).unwrap(),
            1
        );
        let status = state.status().unwrap();
        assert_eq!(status.active_sessions, 0);
        assert_eq!(status.sync.pending_sessions, 1);
        assert_eq!(
            state.recover_sessions(at("2026-09-09T06:00:00Z")).unwrap(),
            0
        );
    }

    #[tokio::test]
    async fn achievement_snapshots_report_only_new_unlocks_after_the_baseline() {
        let fixture = Fixture::new().await;
        let profile = add_profile(&fixture, "480");
        let state = &fixture.state;
        // The database reports unlocks only for profiles with notifications
        // on. Turn them off globally: nothing serves notification calls on the
        // fixture's D-Bus peer.
        state.set_notifications_enabled(false).unwrap();
        let snapshot = |unlocked: &[&str]| {
            ["ONE", "TWO"]
                .into_iter()
                .map(|key| AchievementObservation {
                    achievement_key: key.to_owned(),
                    unlocked: unlocked.contains(&key),
                    unlocked_at: None,
                })
                .collect::<Vec<_>>()
        };
        let record = |observations: Vec<AchievementObservation>| async move {
            state
                .achievement_snapshot(
                    profile.id,
                    profile.notifications_enabled,
                    &observations,
                    &BTreeMap::new(),
                )
                .await
                .unwrap()
                .into_iter()
                .map(|unlock| unlock.achievement_key)
                .collect::<Vec<_>>()
        };

        assert!(
            record(snapshot(&["ONE"])).await.is_empty(),
            "the first scan is a silent baseline"
        );
        assert_eq!(record(snapshot(&["ONE", "TWO"])).await, ["TWO"]);
        assert!(record(snapshot(&["ONE", "TWO"])).await.is_empty());
        // A locked observation never relocks an unlocked achievement.
        assert!(record(snapshot(&[])).await.is_empty());
        assert_eq!(state.status().unwrap().sync.pending_achievements, 2);
    }

    #[tokio::test]
    async fn config_setters_change_nothing_when_the_config_cannot_be_saved() {
        let fixture = Fixture::new().await;
        let state = &fixture.state;
        let saved = fixture.break_config_store();

        assert!(state.set_paused(true).is_err());
        assert!(!state.is_paused());
        assert!(state.set_notifications_enabled(false).is_err());
        assert!(state.set_auto_sync(false).is_err());
        assert!(state.mark_onboarding_complete().is_err());
        let memory = fixture.memory_config();
        assert!(!memory.paused);
        assert!(memory.notifications_enabled);
        assert!(memory.auto_sync_enabled);
        assert!(!memory.onboarding_complete);

        fixture.repair_config_store(&saved);
        state.set_paused(true).unwrap();
        state.set_notifications_enabled(false).unwrap();
        state.set_auto_sync(false).unwrap();
        state.mark_onboarding_complete().unwrap();
        assert!(state.is_paused() && state.status().unwrap().paused);
        assert!(!state.status().unwrap().auto_sync);
        for config in [fixture.memory_config(), fixture.saved_config()] {
            assert!(config.paused);
            assert!(!config.notifications_enabled);
            assert!(!config.auto_sync_enabled);
            assert!(config.onboarding_complete);
        }
        state.set_paused(false).unwrap();
        assert!(!state.is_paused() && !fixture.saved_config().paused);
    }

    #[tokio::test]
    async fn automatic_sync_waits_for_resume_and_the_setting() {
        let fixture = Fixture::new().await;
        let state = &fixture.state;
        assert!(state.auto_sync_allowed());
        let status = state.status().unwrap();
        assert!(status.auto_sync && status.process_scanning);

        state.set_paused(true).unwrap();
        assert!(!state.auto_sync_allowed());
        state.set_paused(false).unwrap();
        state.set_auto_sync(false).unwrap();
        assert!(!state.auto_sync_allowed());
        state.set_auto_sync(true).unwrap();
        assert!(state.auto_sync_allowed());
    }

    #[tokio::test]
    async fn rejected_endpoint_leaves_the_configuration_unchanged() {
        let fixture = Fixture::new().await;
        let state = &fixture.state;
        // Remote servers must use HTTPS unless loopback HTTP is allowed.
        assert!(state.set_endpoint("http://kronoir.example", false).is_err());
        assert!(state.set_endpoint("not a url", true).is_err());
        assert_eq!(fixture.memory_config().server_url, "");
        assert_eq!(fixture.saved_config().server_url, "");
        assert!(!state.status().unwrap().configured);
    }

    /// Save a token for a local server and make it the configured one.
    fn connect(fixture: &Fixture, address: std::net::SocketAddr) -> String {
        let endpoint = format!("http://{address}");
        fixture
            .state
            .config_store
            .save_fallback_token(&endpoint, &"t".repeat(32))
            .unwrap();
        fixture.state.set_endpoint(&endpoint, true).unwrap();
        assert!(fixture.state.status().unwrap().configured);
        endpoint
    }

    #[tokio::test]
    async fn token_that_was_unreadable_at_startup_is_loaded_later() {
        let fixture = Fixture::new().await;
        let state = &fixture.state;
        let endpoint = "http://127.0.0.1:1";
        assert_eq!(state.origin_without_client().unwrap(), None);
        // As after a boot: the server is configured, but there is no client.
        {
            let mut config = state.config.write().unwrap();
            config.server_url = endpoint.to_owned();
            config.allow_insecure_http = true;
        }
        assert!(!state.status().unwrap().configured);
        assert_eq!(
            state.origin_without_client().unwrap().as_deref(),
            Some(endpoint)
        );

        // The file stands in for the wallet, which tests must not touch.
        state
            .config_store
            .save_fallback_token(endpoint, &"t".repeat(32))
            .unwrap();
        state.reload_token().unwrap();
        assert!(state.status().unwrap().configured);
        assert_eq!(state.origin_without_client().unwrap(), None);
    }

    #[tokio::test]
    async fn another_server_receives_the_full_history_again() {
        let fixture = Fixture::new().await;
        let state = &fixture.state;
        let profile_id = add_profile(&fixture, "480").id;
        let endpoint = connect(&fixture, ([127, 0, 0, 1], 1).into());
        let pending = || state.status().unwrap().sync.pending_sessions;
        {
            let mut database = state.db.lock().unwrap();
            let now = Timestamp::now();
            let session = database.begin_session(profile_id, "480", now).unwrap();
            database
                .close_session(session.session_id, 60, now, 0)
                .unwrap();
            database
                .mark_sync_succeeded("480", &[session.session_id], &[])
                .unwrap();
            database.record_kronoir_contact(&endpoint, now).unwrap();
        }
        // Saving the same server, for example with a new token, keeps it.
        state.set_endpoint(&endpoint, true).unwrap();
        assert_eq!(pending(), 0);

        state.set_endpoint("", false).unwrap();
        assert_eq!(pending(), 1);
        assert!(!state.status().unwrap().configured);
        assert_eq!(fixture.saved_config().server_url, "");
        assert_eq!(state.profiles().unwrap().len(), 1);
        // Nothing is sent anywhere while disconnected.
        state.sync_now().await.unwrap();
        assert_eq!(pending(), 1);
    }

    #[tokio::test]
    async fn disconnecting_stops_a_running_sync() {
        let fixture = Fixture::new().await;
        let state = &fixture.state;
        let profile_id = add_profile(&fixture, "480").id;
        let now = Timestamp::now();
        {
            let mut database = state.db.lock().unwrap();
            let session = database.begin_session(profile_id, "480", now).unwrap();
            database
                .close_session(session.session_id, 60, now, 0)
                .unwrap();
        }
        // A server that accepts the upload and never answers.
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        connect(&fixture, server.local_addr().unwrap());
        let sync = tokio::spawn({
            let state = state.clone();
            async move { state.sync_now().await }
        });
        let _connection = server.accept().await.unwrap();
        state.set_endpoint("", false).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), sync)
            .await
            .expect("the sync must stop at once")
            .unwrap()
            .unwrap();
        let status = state.status().unwrap();
        assert_eq!(status.sync.pending_sessions, 1);
        assert_eq!(status.last_error, None);
    }

    #[tokio::test]
    async fn rescan_requests_need_a_known_profile_and_are_taken_once() {
        let fixture = Fixture::new().await;
        let state = &fixture.state;
        assert!(state.request_rescan("480").is_err());
        add_profile(&fixture, "480");
        state.request_rescan("480").unwrap();
        // An empty AppID requests a rescan of every profile.
        state.request_rescan("").unwrap();
        assert_eq!(
            state.take_rescan_requests(),
            HashSet::from(["480".to_owned(), String::new()])
        );
        assert!(state.take_rescan_requests().is_empty());
    }

    fn sync_status(pending_catalogs: u64) -> SyncStatus {
        SyncStatus {
            state: SyncState::Retrying,
            pending_sessions: 0,
            pending_achievements: 0,
            pending_catalogs,
            next_attempt_at: None,
            last_error: None,
        }
    }

    #[test]
    fn scheduler_backs_off_when_sync_makes_no_progress() {
        assert!(should_back_off_after_sync(&sync_status(2), &sync_status(2)));
        assert!(!should_back_off_after_sync(
            &sync_status(2),
            &sync_status(1)
        ));
        assert!(!should_back_off_after_sync(
            &sync_status(1),
            &sync_status(0)
        ));
    }

    #[test]
    fn steam_playtime_adds_only_what_krotrek_has_not_counted() {
        use krotrek_core::tracking::SteamPlaytime;
        let steam = |app_id: &str, minutes, last_played| SteamPlaytime {
            app_id: app_id.into(),
            minutes,
            last_played,
            steam_root: "/steam".into(),
        };
        let library = HashMap::from([
            ("480".to_owned(), ("Spacewar".to_owned(), 30 * 60)),
            ("620".to_owned(), ("Portal 2".to_owned(), 600 * 60 + 30)),
        ]);
        let views = steam_playtime_views(
            vec![
                steam("480", 90, Some(1_796_556_451)),
                steam("620", 600, None),
                steam("570", 5, None),
                steam("730", 1000, None),
            ],
            &library,
            |_, app_id| (app_id == "570").then(|| "Dota 2".to_owned()),
        );
        let summary: Vec<_> = views
            .iter()
            .map(|view| {
                (
                    view.app_id.as_str(),
                    view.title.as_str(),
                    view.in_library,
                    view.import_seconds,
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                ("730", "Steam 730", false, 1000 * 60),
                ("620", "Portal 2", true, 0),
                ("480", "Spacewar", true, 60 * 60),
                ("570", "Dota 2", false, 5 * 60),
            ]
        );
        assert_eq!(views[2].last_played_at, Timestamp::from_unix(1_796_556_451));
    }

    #[tokio::test]
    async fn steam_playtime_import_touches_only_the_chosen_games() {
        let fixture = Fixture::new().await;
        let profile = add_profile(&fixture, "480");
        let view = |app_id: &str, title: &str, import_seconds| SteamPlaytimeView {
            app_id: app_id.into(),
            title: title.into(),
            in_library: app_id == "480",
            steam_seconds: import_seconds,
            last_played_at: Timestamp::from_unix(1_796_556_451),
            tracked_seconds: 0,
            import_seconds,
        };
        let games = vec![
            view("480", "Spacewar", 3600),
            view("620", "Portal 2", 7200),
            view("570", "Dota 2", 600),
        ];
        let chosen = HashSet::from(["480".to_owned(), "570".to_owned()]);
        let report = fixture.state.import_steam_playtime(games, &chosen).unwrap();
        assert_eq!(report.sessions_new, 2);
        assert_eq!(report.games_created, 1);

        let sessions = fixture
            .state
            .db
            .lock()
            .unwrap()
            .transfer_sessions()
            .unwrap();
        let mut imported: Vec<_> = sessions
            .iter()
            .map(|session| {
                (
                    session.app_id.as_str(),
                    session.duration_seconds,
                    session.origin_label.as_deref(),
                )
            })
            .collect();
        imported.sort();
        assert_eq!(
            imported,
            vec![("480", 3600, Some("Steam")), ("570", 600, Some("Steam"))]
        );
        assert!(
            sessions
                .iter()
                .all(|session| Some(session.ended_at) == Timestamp::from_unix(1_796_556_451))
        );
        let library = fixture
            .state
            .db
            .lock()
            .unwrap()
            .library_summaries()
            .unwrap();
        let app_ids: HashSet<_> = library.iter().map(|game| game.app_id.as_str()).collect();
        assert_eq!(app_ids, HashSet::from(["480", "570"]));
        assert!(library.iter().any(|game| game.profile_id == profile.id));
    }

    #[tokio::test]
    async fn stopped_game_notification_follows_its_setting() {
        let fixture = Fixture::new().await;
        let state = &fixture.state;
        assert!(state.config.read().unwrap().notify_game_stopped);
        state
            .set_notification_options_json(r#"{"notify_game_stopped": false}"#)
            .unwrap();
        assert!(!state.config.read().unwrap().notify_game_stopped);
        assert!(
            !ConfigStore::new(fixture.state.paths.clone())
                .load()
                .unwrap()
                .notify_game_stopped
        );
        // Off, nothing is sent; the test peer would fail a real notification.
        state
            .game_stopped("480", "Spacewar", true, 600)
            .await
            .unwrap();
        assert!(
            state
                .set_notification_options_json(r#"{"volume": 3}"#)
                .is_err()
        );
    }

    #[tokio::test]
    async fn notification_sounds_are_saved_one_at_a_time() {
        let fixture = Fixture::new().await;
        let state = &fixture.state;
        state
            .set_notification_options_json(r#"{"sound_achievement": "bowl"}"#)
            .unwrap();
        state
            .set_notification_options_json(r#"{"sound_game_started": "neon"}"#)
            .unwrap();
        let config = state.config.read().unwrap().clone();
        assert_eq!(config.sound_achievement, "bowl");
        assert_eq!(config.sound_game_started, "neon");
        assert_eq!(config.sound_game_stopped, "");
        assert!(config.notify_game_stopped);
        assert!(
            state
                .set_notification_options_json(r#"{"sound_game_stopped": "../../x"}"#)
                .is_err()
        );
        state
            .set_notification_options_json(r#"{"sound_achievement": ""}"#)
            .unwrap();
        assert_eq!(state.config.read().unwrap().sound_achievement, "");
    }
}
