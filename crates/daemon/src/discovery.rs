//! Persistent prefix discovery, automatic metadata acquisition, and cleanup.

use crate::DaemonState;
use anyhow::{Result, anyhow};
use krotrek_core::catalog::{
    CatalogError, FetchedAchievementAsset, SteamGridDbArtwork, persist_asset, save_catalog,
    steam_schema_catalog,
};
use krotrek_core::tracking::discover_selected_roots;
use krotrek_core::{
    AvailableGame, DiscoveryLocation, DiscoveryMode, DiscoveryScanStatus, LibraryGameDetail,
    LibraryGameSummary, Timestamp,
};
use serde::Serialize;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use tokio::task::JoinSet;
use tracing::{debug, info, warn};
use uuid::Uuid;

#[derive(Serialize)]
struct AvailableGameView {
    location_id: Uuid,
    app_id: String,
    title: Option<String>,
    unlocked_achievements: usize,
    total_achievements: u64,
    last_played: Option<Timestamp>,
}

/// Language of the achievement catalogs Krotrek keeps.
pub(crate) const CATALOG_LANGUAGE: &str = "english";
/// How old a game's global achievement rates may get before they are fetched
/// again; Steam recomputes them about daily.
const RARITY_REFRESH_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Serialize)]
struct DiscoverySettingsView {
    locations: Vec<DiscoveryLocation>,
    auto_scan_interval_seconds: u64,
    process_scan_enabled: bool,
    steam_launch_detection: bool,
    process_scan_interval_seconds: u64,
    min_session_seconds: u64,
    ignored_launched_games: BTreeMap<String, String>,
    /// Steam games found by locations that add them on activity, not in the
    /// Library and not ignored; most recently played first.
    available_games: Vec<AvailableGameView>,
    scans: Vec<DiscoveryScanStatus>,
    cleanup: Vec<serde_json::Value>,
    /// Steam clients installed at standard places that no location covers,
    /// offered as one-click locations.
    steam_installs: Vec<krotrek_core::tracking::SteamInstall>,
}

impl DaemonState {
    pub fn discovery_settings_json(&self) -> Result<String> {
        let config = self
            .config
            .read()
            .map_err(|_| anyhow!("configuration lock is poisoned"))?;
        let scans = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .discovery_scan_statuses()?;
        let cleanup = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .cleanup_status()?
            .into_iter()
            .map(|(id, path, kind, last_error)| {
                json!({"id": id, "path": path, "kind": kind, "last_error": last_error})
            })
            .collect();
        let available_games = self.available_games_view(&config.discovery_locations)?;
        let steam_installs = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|home| home.is_absolute())
            .map(|home| {
                let data_home = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
                uncovered_steam_installs(
                    krotrek_core::tracking::installed_steam_clients(&home, data_home.as_deref()),
                    &config.discovery_locations,
                )
            })
            .unwrap_or_default();
        Ok(serde_json::to_string(&DiscoverySettingsView {
            locations: config.discovery_locations.clone(),
            auto_scan_interval_seconds: config.auto_scan_interval_seconds,
            process_scan_enabled: config.process_scan_enabled,
            steam_launch_detection: config.steam_launch_detection,
            process_scan_interval_seconds: config.process_scan_interval_seconds,
            min_session_seconds: config.min_session_seconds,
            ignored_launched_games: config.ignored_launched_games.clone(),
            available_games,
            scans,
            cleanup,
            steam_installs,
        })?)
    }

    fn available_games_view(
        &self,
        locations: &[DiscoveryLocation],
    ) -> Result<Vec<AvailableGameView>> {
        let known = self
            .profiles()?
            .into_iter()
            .map(|stored| stored.profile.app_id)
            .collect::<HashSet<_>>();
        let database = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?;
        let mut games = Vec::new();
        let mut listed = HashSet::new();
        for location in locations
            .iter()
            .filter(|location| location.steam_games_on_activity)
        {
            for game in database.available_games(location.id)? {
                if known.contains(&game.app_id)
                    || location.ignored_app_ids.contains(&game.app_id)
                    || !listed.insert(game.app_id.clone())
                {
                    continue;
                }
                games.push(AvailableGameView {
                    location_id: location.id,
                    unlocked_achievements: game.unlocked_keys.len(),
                    total_achievements: game.total_achievements,
                    last_played: game.last_played,
                    title: game.title,
                    app_id: game.app_id,
                });
            }
        }
        games.sort_by_key(|game| std::cmp::Reverse(game.last_played));
        Ok(games)
    }

    /// Import Steam games a location lists as available, by AppID.
    /// Returns how many joined the Library.
    pub fn add_available_games(&self, location_id: &str, app_ids: &[String]) -> Result<usize> {
        let location_id = Uuid::parse_str(location_id)?;
        let ignored = self
            .config
            .read()
            .map_err(|_| anyhow!("configuration lock is poisoned"))?
            .discovery_locations
            .iter()
            .find(|location| location.id == location_id)
            .ok_or_else(|| anyhow!("discovery location does not exist"))?
            .ignored_app_ids
            .clone();
        let mut added = Vec::new();
        {
            let mut database = self
                .db
                .lock()
                .map_err(|_| anyhow!("database lock is poisoned"))?;
            let games = database
                .available_games(location_id)?
                .into_iter()
                .map(|game| (game.app_id.clone(), game))
                .collect::<HashMap<_, _>>();
            for app_id in app_ids {
                let Some(game) = games.get(app_id).filter(|_| !ignored.contains(app_id)) else {
                    continue;
                };
                let (_, created) = database.merge_discovered_source(
                    app_id,
                    krotrek_core::AchievementParserKind::SteamStats,
                    &game.stats_path,
                    None,
                    location_id,
                    None,
                    STEAM_STATS_DETECTION,
                    true,
                )?;
                if created {
                    added.push(app_id.clone());
                }
            }
        }
        if !added.is_empty() {
            info!(
                games = added.len(),
                "added available Steam games to the Library"
            );
            self.binding_wakeup.notify_one();
            // Fetch the new games' titles, artwork, and achievement lists.
            self.discovery_wakeup.notify_one();
        }
        for app_id in &added {
            let _ = self.request_rescan(app_id);
        }
        Ok(added.len())
    }

    /// For a location that adds Steam games on activity: record every Steam
    /// game it found and return the AppIDs to import.  Those are the games
    /// already in the Library and the games with an achievement unlocked
    /// since the location's first scan, which only records what each game
    /// has.  Files that did not change since the last scan are not read.
    async fn steam_activity_imports(
        &self,
        location: &DiscoveryLocation,
        sources: &[krotrek_core::tracking::DiscoveredSource],
    ) -> Result<HashSet<String>> {
        let found = sources
            .iter()
            .filter(|source| {
                source.source.parser == krotrek_core::tracking::AchievementParser::SteamStats
                    && !location.ignored_app_ids.contains(&source.app_id)
            })
            .map(|source| (source.app_id.clone(), source.source.runtime_path.clone()))
            .collect::<Vec<_>>();
        if found.is_empty() {
            return Ok(HashSet::new());
        }
        let known = self
            .profiles()?
            .into_iter()
            .map(|stored| stored.profile.app_id)
            .collect::<HashSet<_>>();
        let mut recorded = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .available_games(location.id)?
            .into_iter()
            .map(|game| (game.app_id.clone(), game))
            .collect::<HashMap<_, _>>();
        let first_scan = recorded.is_empty();
        let location_id = location.id;
        let reads = tokio::task::spawn_blocking(move || {
            found
                .into_iter()
                .map(|(app_id, stats_path)| {
                    let previous = recorded.remove(&app_id);
                    let current =
                        read_available_game(location_id, &app_id, &stats_path, previous.as_ref());
                    (app_id, current, previous)
                })
                .collect::<Vec<_>>()
        })
        .await?;
        let mut imports = HashSet::new();
        let mut database = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?;
        for (app_id, current, previous) in reads {
            // An unreadable file keeps its last reading and is read again
            // at the next scan; it is never a reason to import.
            let Some(current) = current else {
                if known.contains(&app_id) {
                    imports.insert(app_id);
                }
                continue;
            };
            let new_unlock = match &previous {
                Some(previous) => !current.unlocked_keys.is_subset(&previous.unlocked_keys),
                None => !current.unlocked_keys.is_empty(),
            };
            if known.contains(&app_id) {
                imports.insert(app_id.clone());
            } else if !first_scan && new_unlock {
                info!(
                    app_id,
                    "Steam game unlocked an achievement; adding it to the Library"
                );
                imports.insert(app_id.clone());
            }
            database.record_available_game(&current)?;
        }
        Ok(imports)
    }

    pub fn upsert_discovery_location_json(&self, json: &str) -> Result<String> {
        let mut location: DiscoveryLocation = serde_json::from_str(json)?;
        if location.id.is_nil() {
            location.id = Uuid::new_v4();
        }
        if !location.path.is_absolute() || location.path.as_os_str().is_empty() {
            return Err(anyhow!("discovery location must be an absolute path"));
        }
        if location
            .label
            .as_ref()
            .is_some_and(|label| label.len() > 128)
        {
            return Err(anyhow!("discovery location label is too long"));
        }
        let should_scan = {
            let mut config = self
                .config
                .write()
                .map_err(|_| anyhow!("configuration lock is poisoned"))?;
            let mut next = config.clone();
            let existing = next
                .discovery_locations
                .iter()
                .position(|entry| entry.id == location.id);
            // A new path is scanned even for a manual location: the scan
            // replaces what the old path found.
            let auto = location.mode == DiscoveryMode::Auto;
            let should_scan = existing.map_or(auto, |index| {
                let old = &next.discovery_locations[index];
                old.path != location.path || (auto && old.mode != location.mode)
            });
            // Not editable: new locations add Steam games on activity,
            // existing ones keep what they had.
            location.steam_games_on_activity = existing
                .map(|index| next.discovery_locations[index].steam_games_on_activity)
                .unwrap_or(true);
            if let Some(index) = existing {
                location.ignored_app_ids.extend(
                    next.discovery_locations[index]
                        .ignored_app_ids
                        .iter()
                        .cloned(),
                );
                location.ignored_game_titles.extend(
                    next.discovery_locations[index]
                        .ignored_game_titles
                        .iter()
                        .map(|(app_id, title)| (app_id.clone(), title.clone())),
                );
                next.discovery_locations[index] = location.clone();
            } else {
                next.discovery_locations.push(location.clone());
            }
            next.validate_discovery()?;
            self.config_store.save(&next)?;
            *config = next;
            should_scan
        };
        if should_scan {
            self.queue_discovery_scan(location.id)?;
        }
        Ok(serde_json::to_string(&location)?)
    }

    pub fn remove_discovery_location(&self, location_id: &str) -> Result<bool> {
        let location_id = Uuid::parse_str(location_id)?;
        let removed = {
            let mut config = self
                .config
                .write()
                .map_err(|_| anyhow!("configuration lock is poisoned"))?;
            let mut next = config.clone();
            let before = next.discovery_locations.len();
            next.discovery_locations
                .retain(|entry| entry.id != location_id);
            let removed = before != next.discovery_locations.len();
            if removed {
                self.config_store.save(&next)?;
                *config = next;
                self.db
                    .lock()
                    .map_err(|_| anyhow!("database lock is poisoned"))?
                    .retain_discovery_locations(
                        &config
                            .discovery_locations
                            .iter()
                            .map(|location| location.id)
                            .collect::<Vec<_>>(),
                    )?;
            }
            removed
        };
        self.discovery_wakeup.notify_one();
        Ok(removed)
    }

    pub fn set_auto_scan_interval(&self, seconds: u64) -> Result<()> {
        let mut config = self
            .config
            .write()
            .map_err(|_| anyhow!("configuration lock is poisoned"))?;
        let mut next = config.clone();
        next.auto_scan_interval_seconds = seconds;
        next.validate_discovery()?;
        self.config_store.save(&next)?;
        *config = next;
        drop(config);
        // Wake only to reschedule; no location is queued by an interval edit.
        self.discovery_wakeup.notify_one();
        Ok(())
    }

    /// Save the process scan switches and interval together.  The observer
    /// reads them on its next pass.
    pub fn set_process_scanning(
        &self,
        enabled: bool,
        steam_launch_detection: bool,
        interval_seconds: u64,
    ) -> Result<()> {
        let mut config = self
            .config
            .write()
            .map_err(|_| anyhow!("configuration lock is poisoned"))?;
        let mut next = config.clone();
        next.process_scan_enabled = enabled;
        next.steam_launch_detection = steam_launch_detection;
        next.process_scan_interval_seconds = interval_seconds;
        next.validate_discovery()?;
        self.config_store.save(&next)?;
        *config = next;
        Ok(())
    }

    /// Save the shortest play session that is recorded.  Sessions that end
    /// from now on, or are recovered after a restart, use it.
    pub fn set_min_session_seconds(&self, seconds: u64) -> Result<()> {
        let mut config = self
            .config
            .write()
            .map_err(|_| anyhow!("configuration lock is poisoned"))?;
        let mut next = config.clone();
        next.min_session_seconds = seconds;
        next.validate_discovery()?;
        self.config_store.save(&next)?;
        *config = next;
        Ok(())
    }

    /// Let Steam launch detection add a removed game again.
    pub fn restore_ignored_launched_game(&self, app_id: &str) -> Result<bool> {
        krotrek_core::canonical_steam_app_id(app_id)?;
        let mut config = self
            .config
            .write()
            .map_err(|_| anyhow!("configuration lock is poisoned"))?;
        let mut next = config.clone();
        let restored = next.ignored_launched_games.remove(app_id).is_some();
        if restored {
            self.config_store.save(&next)?;
            *config = next;
        }
        Ok(restored)
    }

    pub fn queue_discovery_scan(&self, location_id: Uuid) -> Result<()> {
        let exists = self
            .config
            .read()
            .map_err(|_| anyhow!("configuration lock is poisoned"))?
            .discovery_locations
            .iter()
            .any(|entry| entry.id == location_id);
        if !exists {
            return Err(anyhow!("unknown discovery location {location_id}"));
        }
        self.pending_discovery_scans
            .lock()
            .map_err(|_| anyhow!("discovery queue lock is poisoned"))?
            .insert(location_id);
        self.discovery_wakeup.notify_one();
        Ok(())
    }

    pub fn queue_all_discovery_scans(&self) -> Result<usize> {
        let location_ids = self
            .config
            .read()
            .map_err(|_| anyhow!("configuration lock is poisoned"))?
            .discovery_locations
            .iter()
            .map(|location| location.id)
            .collect::<Vec<_>>();
        if !location_ids.is_empty() {
            self.pending_discovery_scans
                .lock()
                .map_err(|_| anyhow!("discovery queue lock is poisoned"))?
                .extend(location_ids.iter().copied());
            self.discovery_wakeup.notify_one();
        }
        Ok(location_ids.len())
    }

    pub fn restore_ignored_app(&self, location_id: &str, app_id: &str) -> Result<bool> {
        krotrek_core::canonical_steam_app_id(app_id)?;
        let location_id = Uuid::parse_str(location_id)?;
        let restored = {
            let mut config = self
                .config
                .write()
                .map_err(|_| anyhow!("configuration lock is poisoned"))?;
            let mut next = config.clone();
            let location = next
                .discovery_locations
                .iter_mut()
                .find(|entry| entry.id == location_id)
                .ok_or_else(|| anyhow!("unknown discovery location {location_id}"))?;
            let restored = location.ignored_app_ids.remove(app_id);
            if restored {
                location.ignored_game_titles.remove(app_id);
                // Restoring a game brings it back however it was found.
                next.ignored_launched_games.remove(app_id);
                self.config_store.save(&next)?;
                *config = next;
            }
            restored
        };
        if restored {
            self.queue_discovery_scan(location_id)?;
        }
        Ok(restored)
    }

    pub fn library_json(&self) -> Result<String> {
        let mut library = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .library_summaries()?;
        for summary in &mut library {
            self.add_artwork(summary);
        }
        Ok(serde_json::to_string(&library)?)
    }

    pub fn library_game_json(self: &Arc<Self>, profile_id: &str) -> Result<String> {
        let profile_id = Uuid::parse_str(profile_id)?;
        let mut detail = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .library_detail(profile_id)?
            .ok_or_else(|| anyhow!("library game does not exist"))?;
        self.add_artwork(&mut detail.summary);
        // The game open in the window gets its icons first.
        self.prioritize_icons(&detail.summary.app_id);
        self.refresh_rarity_if_due(&detail.summary.app_id);
        Ok(serde_json::to_string(&detail)?)
    }

    /// Steam's global achievement rates change daily, but a game's catalog is
    /// otherwise fetched only when it is added or refreshed by hand.  When an
    /// opened game's catalog is older than [`RARITY_REFRESH_INTERVAL`], fetch
    /// the official one again in the background; the merge keeps the newest
    /// rates, and the changed summary reloads the open page.
    fn refresh_rarity_if_due(self: &Arc<Self>, app_id: &str) {
        if self.is_paused() || !self.claim_rarity_refresh(app_id, Timestamp::now(), Instant::now())
        {
            return;
        }
        let state = Arc::clone(self);
        let app_id = app_id.to_owned();
        let _worker = tokio::spawn(async move {
            let Ok(gate) = state.metadata_gate(&app_id) else {
                return;
            };
            let _metadata_guard = gate.lock().await;
            match state
                .catalog_fetcher
                .fetch_official(&app_id, CATALOG_LANGUAGE)
                .await
            {
                Ok(official) => match state.store_catalog(&official) {
                    // A refresh can bring achievements added since the last one.
                    Ok(()) => state.icon_wakeup.notify_one(),
                    Err(error) => warn!(%error, app_id, "could not store refreshed catalog"),
                },
                Err(error) => debug!(%error, app_id, "global achievement rates not refreshed"),
            }
        });
    }

    /// Whether `app_id` has a catalog older than [`RARITY_REFRESH_INTERVAL`]
    /// whose rates were not already requested within that interval.  A
    /// `true` answer records the request, so reopening the page, or a
    /// request that fails, does not repeat it until the interval passes.
    fn claim_rarity_refresh(&self, app_id: &str, now: Timestamp, now_instant: Instant) -> bool {
        let refreshed_at = self
            .db
            .lock()
            .ok()
            .and_then(|database| database.catalog_refreshed_at(app_id, CATALOG_LANGUAGE).ok())
            .flatten();
        let interval = time::Duration::seconds(RARITY_REFRESH_INTERVAL.as_secs() as i64);
        // A game without a catalog yet gets one from the metadata fetch.
        if refreshed_at.is_none_or(|refreshed_at| now < refreshed_at + interval) {
            return false;
        }
        let Ok(mut attempts) = self.rarity_refresh_attempts.lock() else {
            return false;
        };
        if attempts.get(app_id).is_some_and(|tried| {
            now_instant.saturating_duration_since(*tried) < RARITY_REFRESH_INTERVAL
        }) {
            return false;
        }
        attempts.insert(app_id.to_owned(), now_instant);
        true
    }

    fn add_artwork(&self, summary: &mut LibraryGameSummary) {
        summary.poster_path =
            self.library_artwork_path(&summary.app_id, &["sgdb_600x900", "library_600x900"]);
        summary.icon_path = self.game_icon_path(&summary.app_id);
        summary.hero_path =
            self.library_artwork_path(&summary.app_id, &[SteamGridDbArtwork::Hero.file_stem()]);
        let artwork = [&summary.poster_path, &summary.icon_path, &summary.hero_path];
        summary.artwork_version = artwork
            .into_iter()
            .flatten()
            .filter_map(|path| fs::metadata(path).ok()?.modified().ok())
            .filter_map(|modified| modified.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map(|age| age.as_millis() as u64)
            .max()
            .unwrap_or(0);
    }

    /// A game's square icon: SteamGridDB's when configured, else the one
    /// copied from the local Steam client.
    pub(crate) fn game_icon_path(&self, app_id: &str) -> Option<PathBuf> {
        self.library_artwork_path(app_id, &["sgdb_icon", "steam_icon"])
    }

    /// Keep the local Steam client's icon for a game.
    pub(crate) fn save_steam_icon(
        &self,
        app_id: &str,
        icon: &krotrek_core::tracking::SteamIcon,
    ) -> Result<()> {
        krotrek_core::canonical_steam_app_id(app_id)?;
        let artwork_dir = self.paths.game_data_dir(app_id).join("artwork");
        atomic_write(
            &artwork_dir.join(format!("steam_icon.{}", icon.extension)),
            &icon.bytes,
        )?;
        for extension in ["jpg", "png", "webp", "gif"] {
            if extension != icon.extension {
                let _ = fs::remove_file(artwork_dir.join(format!("steam_icon.{extension}")));
            }
        }
        Ok(())
    }

    fn library_artwork_path(&self, app_id: &str, names: &[&str]) -> Option<PathBuf> {
        let artwork_dir = self.paths.game_data_dir(app_id).join("artwork");
        for name in names {
            for extension in ["jpg", "png", "webp", "gif"] {
                let path = artwork_dir.join(format!("{name}.{extension}"));
                if let Ok(metadata) = fs::symlink_metadata(&path)
                    && metadata.file_type().is_file()
                {
                    return Some(path);
                }
            }
        }
        None
    }

    fn artwork_choices_path(&self, app_id: &str) -> PathBuf {
        self.paths
            .game_data_dir(app_id)
            .join("artwork/choices.json")
    }

    /// SteamGridDB images the player picked for a game, by artwork kind.
    fn artwork_choices(&self, app_id: &str) -> BTreeMap<String, url::Url> {
        let choices: BTreeMap<String, String> = fs::read(self.artwork_choices_path(app_id))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        choices
            .into_iter()
            .filter_map(|(kind, url)| Some((kind, url::Url::parse(&url).ok()?)))
            .collect()
    }

    fn save_artwork_choice(
        &self,
        app_id: &str,
        kind: SteamGridDbArtwork,
        url: Option<url::Url>,
    ) -> Result<()> {
        let mut choices = self.artwork_choices(app_id);
        match url {
            Some(url) => choices.insert(kind.name().to_owned(), url),
            None => choices.remove(kind.name()),
        };
        let choices: BTreeMap<_, _> = choices
            .iter()
            .map(|(kind, url)| (kind, url.as_str()))
            .collect();
        atomic_write(
            &self.artwork_choices_path(app_id),
            &serde_json::to_vec_pretty(&choices)?,
        )
    }

    fn save_steamgriddb_artwork(
        &self,
        app_id: &str,
        kind: SteamGridDbArtwork,
        asset: &FetchedAchievementAsset,
    ) -> Result<()> {
        let extension = match asset.mime_type.as_str() {
            "image/png" => "png",
            "image/webp" => "webp",
            "image/gif" => "gif",
            _ => "jpg",
        };
        let artwork_dir = self.paths.game_data_dir(app_id).join("artwork");
        let name = kind.file_stem();
        atomic_write(
            &artwork_dir.join(format!("{name}.{extension}")),
            &asset.bytes,
        )?;
        for old_extension in ["jpg", "png", "webp", "gif"] {
            if old_extension != extension {
                let _ = fs::remove_file(artwork_dir.join(format!("{name}.{old_extension}")));
            }
        }
        Ok(())
    }

    fn steamgriddb_key(&self) -> Result<String> {
        self.config_store
            .load_steamgriddb_key()?
            .ok_or_else(|| anyhow!("Save a SteamGridDB API key in Settings first."))
    }

    fn require_library_game(&self, app_id: &str) -> Result<()> {
        let known = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .known_game_ids()?
            .contains(app_id);
        if known {
            Ok(())
        } else {
            Err(anyhow!("library game does not exist"))
        }
    }

    /// The SteamGridDB images a player can pick from, and their current pick.
    pub async fn artwork_options_json(&self, app_id: &str, kind: &str) -> Result<String> {
        let kind = artwork_kind(kind)?;
        self.require_library_game(app_id)?;
        let images = self
            .catalog_fetcher
            .list_steamgriddb_artwork(app_id, &self.steamgriddb_key()?, kind)
            .await
            .map_err(steamgriddb_error)?;
        let images: Vec<_> = images
            .iter()
            .map(|image| {
                json!({
                    "url": image.url.as_str(),
                    "thumb": image.thumb.as_str(),
                    "width": image.width,
                    "height": image.height,
                })
            })
            .collect();
        let selected = self.artwork_choices(app_id).remove(kind.name());
        Ok(json!({
            "images": images,
            "selected": selected.as_ref().map_or("", url::Url::as_str),
        })
        .to_string())
    }

    /// Use one SteamGridDB image for a game and keep it across metadata
    /// refreshes.  An empty `url` returns to the automatic choice.
    pub async fn choose_artwork(&self, app_id: &str, kind: &str, url: &str) -> Result<()> {
        let kind = artwork_kind(kind)?;
        let choice = match url {
            "" => None,
            url => Some(url::Url::parse(url)?),
        };
        let gate = self.metadata_gate(app_id)?;
        let _metadata_guard = gate.lock().await;
        self.require_library_game(app_id)?;
        let asset = match &choice {
            Some(url) => Some(
                self.catalog_fetcher
                    .fetch_steamgriddb_image(url.clone(), kind)
                    .await?,
            ),
            None => self
                .catalog_fetcher
                .fetch_steamgriddb_artwork(app_id, &self.steamgriddb_key()?, kind)
                .await
                .map_err(steamgriddb_error)?,
        };
        if let Some(asset) = asset {
            self.save_steamgriddb_artwork(app_id, kind, &asset)?;
        }
        self.save_artwork_choice(app_id, kind, choice)
    }

    pub fn refresh_game_metadata(&self, app_id: &str) -> Result<()> {
        krotrek_core::canonical_steam_app_id(app_id)?;
        self.db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .request_metadata_refresh(app_id)?;
        self.discovery_wakeup.notify_one();
        Ok(())
    }

    pub fn cleanup_status_json(&self) -> Result<String> {
        let pending = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .cleanup_status()?;
        Ok(serde_json::to_string(
            &pending
                .into_iter()
                .map(|(id, path, kind, last_error)| {
                    json!({
                        "id": id,
                        "path": path,
                        "kind": kind,
                        "last_error": last_error,
                    })
                })
                .collect::<Vec<_>>(),
        )?)
    }

    pub async fn remove_and_ignore(&self, profile_id: &str) -> Result<bool> {
        let profile_id = Uuid::parse_str(profile_id)?;
        let _scan_guard = self.discovery_gate.lock().await;
        let (detail, location_ids): (LibraryGameDetail, BTreeSet<Uuid>) = {
            let database = self
                .db
                .lock()
                .map_err(|_| anyhow!("database lock is poisoned"))?;
            let detail = database
                .library_detail(profile_id)?
                .ok_or_else(|| anyhow!("library game does not exist"))?;
            let location_ids = database
                .profile_discovery_locations(profile_id)?
                .into_iter()
                .collect();
            (detail, location_ids)
        };
        let gate = self.metadata_gate(&detail.summary.app_id)?;
        let _metadata_guard = gate.lock().await;

        {
            let mut config = self
                .config
                .write()
                .map_err(|_| anyhow!("configuration lock is poisoned"))?;
            let mut next = config.clone();
            // Keep Steam launch detection from adding the game back.
            next.ignored_launched_games
                .insert(detail.summary.app_id.clone(), detail.summary.title.clone());
            for location in &mut next.discovery_locations {
                if location_ids.contains(&location.id) {
                    location
                        .ignored_app_ids
                        .insert(detail.summary.app_id.clone());
                    location
                        .ignored_game_titles
                        .insert(detail.summary.app_id.clone(), detail.summary.title.clone());
                }
            }
            self.config_store.save(&next)?;
            *config = next;
        }
        let removed = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .remove_game(
                profile_id,
                &self.paths.game_data_dir(&detail.summary.app_id),
            )?;
        self.process_cleanup_queue()?;
        Ok(removed)
    }

    pub async fn run_discovery_scheduler(self: Arc<Self>) -> Result<()> {
        self.process_cleanup_queue()?;
        self.sweep_orphans()?;
        if !self.is_paused() {
            self.scan_locations(None).await;
            self.queue_metadata_fetch();
        }
        let mut last_auto_scan = tokio::time::Instant::now();
        loop {
            // While paused only explicitly requested scans run; resuming
            // wakes this loop and an overdue automatic scan runs at once.
            let paused = self.is_paused();
            let interval = self
                .config
                .read()
                .map_err(|_| anyhow!("configuration lock is poisoned"))?
                .auto_scan_interval_seconds;
            // The deadline is anchored to the previous automatic scan, so other
            // wakeups do not postpone it and an interval edit applies at once.
            let next_auto_scan = last_auto_scan + Duration::from_secs(interval);
            tokio::select! {
                _ = tokio::time::sleep_until(next_auto_scan), if !paused => {
                    self.scan_locations(None).await;
                    last_auto_scan = tokio::time::Instant::now();
                }
                _ = self.discovery_wakeup.notified() => {
                    let queued = self.take_discovery_scans()?;
                    if !queued.is_empty() {
                        self.scan_locations(Some(queued)).await;
                    }
                }
            }
            if !self.is_paused() {
                self.queue_metadata_fetch();
            }
            self.process_cleanup_queue()?;
        }
    }

    fn take_discovery_scans(&self) -> Result<HashSet<Uuid>> {
        let mut scans = self
            .pending_discovery_scans
            .lock()
            .map_err(|_| anyhow!("discovery queue lock is poisoned"))?;
        Ok(std::mem::take(&mut *scans))
    }

    async fn scan_locations(&self, selected: Option<HashSet<Uuid>>) {
        let _scan_guard = self.discovery_gate.lock().await;
        let locations = match self.config.read() {
            Ok(config) => config
                .discovery_locations
                .iter()
                .filter(|location| {
                    selected
                        .as_ref()
                        .map(|ids| ids.contains(&location.id))
                        .unwrap_or(location.mode == DiscoveryMode::Auto)
                })
                .cloned()
                .collect::<Vec<_>>(),
            Err(_) => return,
        };
        for location in locations {
            let started_at = Timestamp::now();
            let started = Instant::now();
            // Unavailable folders, such as an unmounted drive, forget nothing.
            let root = fs::canonicalize(&location.path).ok();
            let mut forgotten = Vec::new();
            {
                let Ok(config) = self.config.read() else {
                    continue;
                };
                if !config
                    .discovery_locations
                    .iter()
                    .any(|current| current.id == location.id && current.path == location.path)
                {
                    continue;
                }
                if let Ok(mut database) = self.db.lock() {
                    let _ = database.record_discovery_scan(&DiscoveryScanStatus {
                        location_id: location.id,
                        state: "scanning".to_owned(),
                        started_at: Some(started_at),
                        completed_at: None,
                        duration_ms: None,
                        directories_examined: 0,
                        results_found: 0,
                        truncated: false,
                        error: None,
                    });
                    if let Some(root) = &root {
                        match database.forget_location_sources_outside(location.id, root) {
                            Ok(sources) => forgotten = sources,
                            Err(error) => {
                                warn!(%error, location = %location.path.display(), "could not forget sources outside the location")
                            }
                        }
                    }
                }
            }
            let mut roots = self
                .db
                .lock()
                .ok()
                .and_then(|database| database.known_prefix_roots(location.id).ok())
                .unwrap_or_default();
            roots.retain(|root| root != &location.path);
            roots.push(location.path.clone());
            let report = tokio::task::spawn_blocking(move || discover_selected_roots(&roots)).await;
            let report = match report {
                Ok(report) => report,
                Err(error) => {
                    self.record_scan_failure(location.id, started_at, started, error.to_string());
                    continue;
                }
            };
            let steam_imports = if location.steam_games_on_activity {
                match self
                    .steam_activity_imports(&location, &report.sources)
                    .await
                {
                    Ok(imports) => Some(imports),
                    Err(error) => {
                        warn!(%error, location = %location.path.display(), "could not check Steam games for new activity");
                        Some(HashSet::new())
                    }
                }
            } else {
                None
            };
            let mut imported = 0u64;
            let mut new_app_ids = Vec::new();
            let mut seen_profile_ids = HashSet::new();
            let error = report
                .issues
                .iter()
                .map(|issue| format!("{}: {}", issue.root.display(), issue.error))
                .collect::<Vec<_>>()
                .join("; ");
            {
                let Ok(config) = self.config.read() else {
                    continue;
                };
                let Some(current) = config
                    .discovery_locations
                    .iter()
                    .find(|current| current.id == location.id && current.path == location.path)
                else {
                    continue;
                };
                if let Ok(mut database) = self.db.lock() {
                    let location_missing = fs::symlink_metadata(&location.path)
                        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound);
                    if (report.issues.is_empty() && !report.truncated) || location_missing {
                        let _ = database.mark_location_sources_missing(location.id);
                    } else {
                        let reason = if error.is_empty() {
                            "discovery scan was truncated"
                        } else {
                            &error
                        };
                        let _ = database.mark_location_sources_unreadable(location.id, reason);
                    }
                    for source in &report.sources {
                        if current.ignored_app_ids.contains(&source.app_id) {
                            continue;
                        }
                        if source.source.parser
                            == krotrek_core::tracking::AchievementParser::SteamStats
                            && steam_imports
                                .as_ref()
                                .is_some_and(|imports| !imports.contains(&source.app_id))
                        {
                            continue;
                        }
                        if let Ok((profile_id, created)) = database.merge_discovered_source(
                            &source.app_id,
                            parser_kind(source.source.parser),
                            &source.source.runtime_path,
                            source.source.definition_path.as_deref(),
                            location.id,
                            source.prefix_path.as_deref(),
                            &source.detection,
                            source.runtime_exists,
                        ) {
                            imported += 1;
                            seen_profile_ids.insert(profile_id);
                            if created {
                                new_app_ids.push(source.app_id.clone());
                            }
                        }
                    }
                    let status = DiscoveryScanStatus {
                        location_id: location.id,
                        state: if error.is_empty() && !report.truncated {
                            "complete"
                        } else {
                            "partial"
                        }
                        .to_owned(),
                        started_at: Some(started_at),
                        completed_at: Some(Timestamp::now()),
                        duration_ms: Some(
                            started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64
                        ),
                        directories_examined: report.directories_examined as u64,
                        results_found: imported,
                        truncated: report.truncated,
                        error: (!error.is_empty()).then_some(error),
                    };
                    let _ = database.record_discovery_scan(&status);
                }
            }
            for (profile_id, old_prefix) in forgotten {
                if let Err(error) = self
                    .settle_forgotten_source(profile_id, old_prefix.as_deref())
                    .await
                {
                    warn!(%error, %profile_id, "could not update a game after its location changed");
                }
            }
            if let Err(error) = self.bind_from_launcher_metadata(&seen_profile_ids).await {
                warn!(error = %error, "could not check launcher executable mappings");
            }
            if !new_app_ids.is_empty() {
                self.binding_wakeup.notify_one();
            }
            for app_id in new_app_ids {
                let _ = self.request_rescan(&app_id);
            }
            info!(location = %location.path.display(), imported, "discovery scan completed");
        }
    }

    /// After a scan replaced a source outside the location's folder: follow
    /// the game to its new prefix, or drop a game that is no longer found and
    /// has nothing recorded.
    async fn settle_forgotten_source(
        &self,
        profile_id: Uuid,
        old_prefix: Option<&Path>,
    ) -> Result<()> {
        let lock = || {
            self.db
                .lock()
                .map_err(|_| anyhow!("database lock is poisoned"))
        };
        let Some(stored) = lock()?.profile(profile_id)? else {
            return Ok(());
        };
        let app_id = stored.profile.app_id;
        if let (Some(old), [new]) = (old_prefix, stored.profile.discovery_roots.as_slice())
            && old != new
        {
            lock()?.move_profile_prefix(profile_id, old, new)?;
        }
        if !self.artwork_choices(&app_id).is_empty() || !lock()?.is_empty_game(profile_id)? {
            return self.request_rescan(&app_id);
        }
        let gate = self.metadata_gate(&app_id)?;
        let _metadata_guard = gate.lock().await;
        // The game may have been started while a download held the gate.
        let mut database = lock()?;
        if database.is_empty_game(profile_id)? {
            database.remove_game(profile_id, &self.paths.game_data_dir(&app_id))?;
            info!(app_id, "removed a game its location no longer contains");
        }
        Ok(())
    }

    /// Detach a source the user no longer wants read.
    pub fn remove_achievement_source(&self, profile_id: &str, state_path: &str) -> Result<bool> {
        let profile_id = Uuid::parse_str(profile_id)?;
        let (removed, stored) = {
            let mut database = self
                .db
                .lock()
                .map_err(|_| anyhow!("database lock is poisoned"))?;
            let removed = database.remove_achievement_source(profile_id, Path::new(state_path))?;
            (removed, database.profile(profile_id)?)
        };
        if let Some(stored) = stored.filter(|_| removed) {
            self.request_rescan(&stored.profile.app_id)?;
        }
        Ok(removed)
    }

    fn record_scan_failure(
        &self,
        location_id: Uuid,
        started_at: Timestamp,
        started: Instant,
        error: String,
    ) {
        let Ok(config) = self.config.read() else {
            return;
        };
        if !config
            .discovery_locations
            .iter()
            .any(|location| location.id == location_id)
        {
            return;
        }
        if let Ok(mut database) = self.db.lock() {
            let _ = database.record_discovery_scan(&DiscoveryScanStatus {
                location_id,
                state: "error".to_owned(),
                started_at: Some(started_at),
                completed_at: Some(Timestamp::now()),
                duration_ms: Some(started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64),
                directories_examined: 0,
                results_found: 0,
                truncated: false,
                error: Some(error),
            });
        }
    }

    fn queue_metadata_fetch(self: &Arc<Self>) {
        let state = Arc::clone(self);
        let _worker = tokio::spawn(async move {
            state.fetch_due_metadata().await;
        });
    }

    async fn fetch_due_metadata(self: &Arc<Self>) {
        let _fetch_guard = self.metadata_fetch_gate.lock().await;
        let due = match self.db.lock() {
            Ok(database) => database
                .metadata_due_app_ids(Timestamp::now(), 100_000)
                .unwrap_or_default(),
            Err(_) => return,
        };
        let mut app_ids = self.most_recent_first(due);
        app_ids.truncate(16);
        let mut jobs = JoinSet::new();
        for app_id in app_ids {
            while jobs.len() >= 2 {
                let _ = jobs.join_next().await;
            }
            let state = self.clone();
            jobs.spawn(async move {
                if let Err(error) = state.fetch_metadata_for_game(&app_id).await {
                    state.defer_metadata(&app_id, &error.to_string());
                }
            });
        }
        while jobs.join_next().await.is_some() {}
    }

    async fn fetch_metadata_for_game(&self, app_id: &str) -> Result<()> {
        let gate = self.metadata_gate(app_id)?;
        let _metadata_guard = gate.lock().await;
        if !self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .known_game_ids()?
            .contains(app_id)
        {
            return Ok(());
        }
        let metadata_result = self
            .catalog_fetcher
            .fetch_game_metadata(app_id, "english")
            .await;
        let game_dir = self.paths.game_data_dir(app_id);
        if let Ok(metadata) = &metadata_result {
            let cover_path = metadata.cover.as_ref().and_then(|cover| {
                persist_asset(game_dir.join("artwork"), cover)
                    .map(|asset| asset.local_path)
                    .map_err(|error| warn!(%error, app_id, "could not persist game artwork"))
                    .ok()
            });
            if let Some(poster) = &metadata.poster {
                let extension = match poster.mime_type.as_str() {
                    "image/png" => "png",
                    "image/webp" => "webp",
                    "image/gif" => "gif",
                    _ => "jpg",
                };
                let poster_path = game_dir
                    .join("artwork")
                    .join(format!("library_600x900.{extension}"));
                if let Err(error) = atomic_write(&poster_path, &poster.bytes) {
                    warn!(%error, app_id, "could not persist game poster artwork");
                }
            }
            self.db
                .lock()
                .map_err(|_| anyhow!("database lock is poisoned"))?
                .record_game_metadata_success(
                    app_id,
                    Some(&metadata.title),
                    metadata.cover_url.as_ref().map(url::Url::as_str),
                    cover_path.as_deref(),
                )?;
        }
        if let Ok(Some(key)) = self.config_store.load_steamgriddb_key() {
            let choices = self.artwork_choices(app_id);
            for kind in SteamGridDbArtwork::ALL {
                let fetched = match choices.get(kind.name()) {
                    // The player's choice stays until they change it.
                    Some(_)
                        if self
                            .library_artwork_path(app_id, &[kind.file_stem()])
                            .is_some() =>
                    {
                        continue;
                    }
                    Some(url) => self
                        .catalog_fetcher
                        .fetch_steamgriddb_image(url.clone(), kind)
                        .await
                        .map(Some),
                    None => {
                        self.catalog_fetcher
                            .fetch_steamgriddb_artwork(app_id, &key, kind)
                            .await
                    }
                };
                match fetched {
                    Ok(Some(asset)) => {
                        if let Err(error) = self.save_steamgriddb_artwork(app_id, kind, &asset) {
                            warn!(%error, app_id, "could not persist SteamGridDB artwork");
                        }
                    }
                    Ok(None) => {}
                    Err(error) => warn!(%error, app_id, "SteamGridDB artwork unavailable"),
                }
            }
        }
        // Achievement lists are saved before any icon is downloaded; the icon
        // queue fetches those slowly afterwards.
        let mut catalog_error = None;
        let local_catalog = self.steam_schema_path(app_id).and_then(|schema| {
            steam_schema_catalog(&schema, app_id, CATALOG_LANGUAGE)
                .map_err(|error| debug!(%error, app_id, "Steam schema unusable as a catalog"))
                .ok()
        });
        if let Some(local) = local_catalog {
            self.store_catalog(&local)?;
            // Steam's current list adds achievements newer than the local
            // schema and rarity; the local list stands if this fails.
            match self
                .catalog_fetcher
                .fetch_official(app_id, CATALOG_LANGUAGE)
                .await
            {
                Ok(official) => self.store_catalog(&official)?,
                Err(error) => {
                    debug!(%error, app_id, "official catalog did not complete the Steam schema")
                }
            }
        } else {
            match self.catalog_fetcher.fetch(app_id, CATALOG_LANGUAGE).await {
                Ok(catalog) => self.store_catalog(&catalog)?,
                Err(CatalogError::NoAchievements | CatalogError::NoApiNames) => {}
                Err(error) => catalog_error = Some(error.to_string()),
            }
        }
        self.icon_wakeup.notify_one();
        if let Err(error) = metadata_result {
            return Err(error.into());
        }
        if let Some(error) = catalog_error {
            return Err(anyhow!(error));
        }
        Ok(())
    }

    /// Merge a catalog into the database and rewrite the game's catalog and
    /// Goldberg-format definition files from the merged result.
    pub(crate) fn store_catalog(
        &self,
        catalog: &krotrek_core::catalog::AchievementCatalog,
    ) -> Result<()> {
        let stored = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .upsert_achievement_catalog(catalog)?;
        let language_dir = self
            .paths
            .game_data_dir(&stored.app_id)
            .join(&stored.language);
        fs::create_dir_all(&language_dir)?;
        save_catalog(language_dir.join("catalog.json"), &stored)?;
        let definition_path = language_dir.join("achievements.json");
        atomic_write(&definition_path, &stored.to_goldberg_json_bytes()?)?;
        self.db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .attach_definition_to_app(&stored.app_id, &definition_path)?;
        Ok(())
    }

    /// The Steam schema beside a game's official Steam stats source.
    fn steam_schema_path(&self, app_id: &str) -> Option<PathBuf> {
        let profiles = self.profiles().ok()?;
        profiles
            .iter()
            .filter(|stored| stored.profile.app_id == app_id)
            .flat_map(|stored| stored.profile.effective_sources())
            .filter(|source| source.kind == krotrek_core::AchievementParserKind::SteamStats)
            .find_map(|source| {
                let name = source.state_path.file_name()?.to_str()?;
                let app = name.strip_suffix(".bin")?.rsplit_once('_')?.1;
                let schema = source
                    .state_path
                    .with_file_name(format!("UserGameStatsSchema_{app}.bin"));
                schema.is_file().then_some(schema)
            })
    }

    /// Order games by their newest achievement source file, the best local
    /// sign of when each was last played.
    pub(crate) fn most_recent_first(&self, app_ids: Vec<String>) -> Vec<String> {
        let mut newest = HashMap::<String, SystemTime>::new();
        for stored in self.profiles().unwrap_or_default() {
            for source in stored.profile.effective_sources() {
                if let Ok(modified) =
                    fs::metadata(&source.state_path).and_then(|meta| meta.modified())
                {
                    let entry = newest
                        .entry(stored.profile.app_id.clone())
                        .or_insert(SystemTime::UNIX_EPOCH);
                    *entry = (*entry).max(modified);
                }
            }
        }
        let mut ordered = app_ids;
        ordered.sort_by_key(|app_id| {
            std::cmp::Reverse(
                newest
                    .get(app_id)
                    .copied()
                    .unwrap_or(SystemTime::UNIX_EPOCH),
            )
        });
        ordered
    }

    fn defer_metadata(&self, app_id: &str, error: &str) {
        if let Ok(mut database) = self.db.lock() {
            let attempts = database.metadata_attempts(app_id).unwrap_or(0);
            let exponent = attempts.min(7);
            let seconds = (60u64.saturating_mul(1u64 << exponent)).min(86_400);
            let _ = database.record_game_metadata_retry(
                app_id,
                error,
                Timestamp::now() + time::Duration::seconds(seconds as i64),
            );
        }
        warn!(app_id, error, "automatic game metadata fetch deferred");
    }

    pub(crate) fn process_cleanup_queue(&self) -> Result<()> {
        let pending = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .pending_cleanup_paths()?;
        for (id, path) in pending {
            match remove_owned_path(&self.paths.data_dir, &path) {
                Ok(()) => self
                    .db
                    .lock()
                    .map_err(|_| anyhow!("database lock is poisoned"))?
                    .complete_cleanup(id)?,
                Err(error) => self
                    .db
                    .lock()
                    .map_err(|_| anyhow!("database lock is poisoned"))?
                    .fail_cleanup(id, &error.to_string())?,
            }
        }
        Ok(())
    }

    fn sweep_orphans(&self) -> Result<()> {
        let (game_ids, asset_paths) = {
            let database = self
                .db
                .lock()
                .map_err(|_| anyhow!("database lock is poisoned"))?;
            (database.known_game_ids()?, database.known_asset_paths()?)
        };
        sweep_child_directories(
            &self.paths.data_dir,
            &self.paths.achievement_catalogs_dir(),
            &game_ids,
        )?;
        sweep_unreferenced_files(
            &self.paths.data_dir,
            &self.paths.achievement_assets_dir(),
            &asset_paths,
        )?;
        Ok(())
    }
}

fn parser_kind(
    value: krotrek_core::tracking::AchievementParser,
) -> krotrek_core::AchievementParserKind {
    match value {
        krotrek_core::tracking::AchievementParser::GoldbergJson => {
            krotrek_core::AchievementParserKind::GoldbergJson
        }
        krotrek_core::tracking::AchievementParser::GbeForkJson => {
            krotrek_core::AchievementParserKind::GbeForkJson
        }
        krotrek_core::tracking::AchievementParser::CodexIni => {
            krotrek_core::AchievementParserKind::CodexIni
        }
        krotrek_core::tracking::AchievementParser::RuneIni => {
            krotrek_core::AchievementParserKind::RuneIni
        }
        krotrek_core::tracking::AchievementParser::SteamStats => {
            krotrek_core::AchievementParserKind::SteamStats
        }
    }
}

const STEAM_STATS_DETECTION: &str = "Steam appcache/stats";

/// Read a Steam game's unlocks, achievement count, and title, reusing the
/// previous reading when neither the stats file nor its schema changed.
/// `None` when the files cannot be read yet.
fn read_available_game(
    location_id: Uuid,
    app_id: &str,
    stats_path: &Path,
    previous: Option<&AvailableGame>,
) -> Option<AvailableGame> {
    let schema_path = stats_path.with_file_name(format!("UserGameStatsSchema_{app_id}.bin"));
    let modified = |path: &Path| fs::metadata(path).and_then(|meta| meta.modified()).ok();
    let stamp = |time: Option<SystemTime>| {
        time.and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_nanos())
    };
    let stats_modified = modified(stats_path);
    let fingerprint = format!(
        "{}:{}:{}",
        stamp(stats_modified),
        fs::metadata(stats_path).map_or(0, |meta| meta.len()),
        stamp(modified(&schema_path)),
    );
    if let Some(previous) = previous
        && previous.fingerprint == fingerprint
        && previous.stats_path == stats_path
    {
        return Some(previous.clone());
    }
    let snapshot = krotrek_core::tracking::parse_achievement_file(
        krotrek_core::tracking::AchievementParser::SteamStats,
        stats_path,
    )
    .ok()?;
    let title = krotrek_core::tracking::read_steam_schema(&schema_path, CATALOG_LANGUAGE)
        .ok()
        .and_then(|schema| schema.game_name);
    Some(AvailableGame {
        location_id,
        app_id: app_id.to_owned(),
        title,
        stats_path: stats_path.to_owned(),
        fingerprint,
        total_achievements: snapshot.achievements.len() as u64,
        unlocked_keys: snapshot
            .achievements
            .into_iter()
            .filter(|entry| entry.unlocked)
            .map(|entry| entry.achievement_key)
            .collect(),
        last_played: stats_modified
            .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
            .and_then(|since| Timestamp::from_unix(since.as_secs() as i64)),
    })
}

/// The installs whose `appcache/stats` no location points at or contains.
fn uncovered_steam_installs(
    installs: Vec<krotrek_core::tracking::SteamInstall>,
    locations: &[DiscoveryLocation],
) -> Vec<krotrek_core::tracking::SteamInstall> {
    let covered = locations
        .iter()
        .map(|location| fs::canonicalize(&location.path).unwrap_or_else(|_| location.path.clone()))
        .collect::<Vec<_>>();
    installs
        .into_iter()
        .filter(|install| {
            !covered
                .iter()
                .any(|path| install.stats_path.starts_with(path))
        })
        .collect()
}

fn artwork_kind(name: &str) -> Result<SteamGridDbArtwork> {
    SteamGridDbArtwork::from_name(name).ok_or_else(|| anyhow!("unknown artwork kind {name}"))
}

fn steamgriddb_error(error: CatalogError) -> anyhow::Error {
    match error {
        CatalogError::HttpStatus {
            status: 401 | 403, ..
        } => anyhow!("SteamGridDB rejected the API key. Save a new one in Settings."),
        error => error.into(),
    }
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| anyhow!("output path has no parent"))?;
    fs::create_dir_all(parent)?;
    // A unique temporary name keeps concurrent writers (and sibling files that
    // differ only by extension) from sharing one temporary file.
    let file_name = path
        .file_name()
        .ok_or_else(|| anyhow!("output path has no file name"))?
        .to_string_lossy();
    let temp = parent.join(format!(".{file_name}.{}.tmp", Uuid::new_v4()));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temp)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = written.and_then(|()| fs::rename(&temp, path)) {
        let _ = fs::remove_file(&temp);
        return Err(error.into());
    }
    Ok(())
}

fn normalized_owned_path(root: &Path, path: &Path) -> Result<PathBuf> {
    if !path.is_absolute() || !root.is_absolute() {
        return Err(anyhow!("cleanup paths must be absolute"));
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(anyhow!("cleanup path contains a parent component"));
    }
    if path == root || !path.starts_with(root) {
        return Err(anyhow!("cleanup path is outside Krotrek's data directory"));
    }
    // A lexical prefix is insufficient when an intermediate directory has
    // been replaced by a symlink since the queue entry was committed.
    let mut parent = path.parent();
    while let Some(directory) = parent {
        if directory == root {
            break;
        }
        match fs::symlink_metadata(directory) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(anyhow!("cleanup path crosses a symlink"));
            }
            Ok(metadata) if !metadata.is_dir() => {
                return Err(anyhow!("cleanup parent is not a directory"));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        parent = directory.parent();
    }
    Ok(path.to_path_buf())
}

fn remove_owned_path(root: &Path, path: &Path) -> Result<()> {
    let path = normalized_owned_path(root, path)?;
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if metadata.file_type().is_symlink() || metadata.is_file() {
        fs::remove_file(path)?;
    } else if metadata.is_dir() {
        fs::remove_dir_all(path)?;
    } else {
        return Err(anyhow!("cleanup target is not a regular file or directory"));
    }
    Ok(())
}

fn sweep_child_directories(root: &Path, directory: &Path, keep: &HashSet<String>) -> Result<()> {
    let Ok(entries) = fs::read_dir(directory) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if krotrek_core::canonical_steam_app_id(&name).is_ok() && !keep.contains(&name) {
            remove_owned_path(root, &entry.path())?;
        }
    }
    Ok(())
}

fn sweep_unreferenced_files(root: &Path, directory: &Path, keep: &HashSet<PathBuf>) -> Result<()> {
    let Ok(entries) = fs::read_dir(directory) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_file()) && !keep.contains(&entry.path()) {
            remove_owned_path(root, &entry.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Fixture;
    use krotrek_core::DiscoveryLocation;
    use tempfile::tempdir;

    impl Fixture {
        /// A Wine prefix holding GSE save directories for `app_ids`.
        fn prefix(&self, app_ids: &[&str]) -> PathBuf {
            let prefix = self.root.path().join("prefix");
            fs::create_dir_all(&prefix).unwrap();
            fs::write(prefix.join("system.reg"), b"").unwrap();
            for app_id in app_ids {
                fs::create_dir_all(
                    prefix
                        .join("drive_c/users/steamuser/AppData/Roaming/GSE Saves")
                        .join(app_id),
                )
                .unwrap();
            }
            prefix
        }

        fn add_location(&self, path: PathBuf, mode: DiscoveryMode, ignored: &[&str]) -> Uuid {
            let mut location = DiscoveryLocation::new(path);
            location.mode = mode;
            location
                .ignored_app_ids
                .extend(ignored.iter().map(|app_id| (*app_id).to_owned()));
            let saved = self
                .state
                .upsert_discovery_location_json(&serde_json::to_string(&location).unwrap())
                .unwrap();
            serde_json::from_str::<DiscoveryLocation>(&saved)
                .unwrap()
                .id
        }

        fn library_app_ids(&self) -> Vec<String> {
            let mut app_ids = self
                .state
                .db
                .lock()
                .unwrap()
                .library_summaries()
                .unwrap()
                .into_iter()
                .map(|summary| summary.app_id)
                .collect::<Vec<_>>();
            app_ids.sort();
            app_ids
        }

        /// Ignored AppIDs in memory, and in the saved file when it is readable.
        fn ignored(&self, location_id: Uuid) -> (BTreeSet<String>, Option<BTreeSet<String>>) {
            let find = |config: &krotrek_core::AppConfig| {
                config
                    .discovery_locations
                    .iter()
                    .find(|location| location.id == location_id)
                    .unwrap()
                    .ignored_app_ids
                    .clone()
            };
            let memory = find(&self.state.config.read().unwrap());
            let disk = self
                .state
                .config_store
                .load()
                .ok()
                .map(|config| find(&config));
            (memory, disk)
        }

        fn last_scan_completed(&self, location_id: Uuid) -> Option<Timestamp> {
            self.state
                .db
                .lock()
                .unwrap()
                .discovery_scan_statuses()
                .unwrap()
                .into_iter()
                .find(|status| status.location_id == location_id && status.state == "complete")
                .and_then(|status| status.completed_at)
        }
    }

    #[tokio::test]
    async fn opening_a_game_refreshes_rarity_once_a_day_when_due() {
        let fixture = Fixture::new().await;
        let state = &fixture.state;
        let fetched = Timestamp::parse_rfc3339("2026-12-01T00:00:00Z").unwrap();
        let mut catalog = krotrek_core::catalog::parse_official_response(
            r#"{"response":{"achievements":[{"internal_name":"FRAct1Complete","player_percent_unlocked":"24.8"}]}}"#,
            "2694490",
            CATALOG_LANGUAGE,
        )
        .unwrap();
        catalog.fetched_at = fetched;
        state
            .db
            .lock()
            .unwrap()
            .upsert_achievement_catalog(&catalog)
            .unwrap();
        let opened = Instant::now();
        let day = time::Duration::days(1);

        // Not due within a day of the last fetch.
        assert!(!state.claim_rarity_refresh(
            "2694490",
            fetched + time::Duration::hours(23),
            opened
        ));
        // Due after it; reopening the page, or a failed request, does not
        // ask again until another day has passed.
        let later = fetched + day + time::Duration::hours(1);
        assert!(state.claim_rarity_refresh("2694490", later, opened));
        assert!(!state.claim_rarity_refresh("2694490", later, opened + Duration::from_secs(60)));
        assert!(state.claim_rarity_refresh(
            "2694490",
            later + day,
            opened + RARITY_REFRESH_INTERVAL + Duration::from_secs(60)
        ));
        // A game without a catalog gets one from the metadata fetch instead.
        assert!(!state.claim_rarity_refresh("480", later, opened));
    }

    /// A Valve binary KeyValues section.
    fn kv_section(key: &str, children: &[Vec<u8>]) -> Vec<u8> {
        let mut out = vec![0x00];
        out.extend_from_slice(key.as_bytes());
        out.push(0);
        for child in children {
            out.extend_from_slice(child);
        }
        out.push(0x08);
        out
    }

    fn kv_string(key: &str, value: &str) -> Vec<u8> {
        let mut out = vec![0x01];
        out.extend_from_slice(key.as_bytes());
        out.push(0);
        out.extend_from_slice(value.as_bytes());
        out.push(0);
        out
    }

    fn kv_int(key: &str, value: i32) -> Vec<u8> {
        let mut out = vec![0x02];
        out.extend_from_slice(key.as_bytes());
        out.push(0);
        out.extend_from_slice(&value.to_le_bytes());
        out
    }

    /// Write a Steam schema with two achievements and a stats file whose
    /// unlock bitfield is `unlocked`, dated `age` seconds in the future so
    /// every write reads as a change.
    fn write_steam_game(dir: &Path, app_id: &str, title: &str, unlocked: i32, age: u64) {
        let bit = |index: &str, name: &str| {
            kv_section(
                index,
                &[kv_string("name", name), kv_section("display", &[])],
            )
        };
        let schema = kv_section(
            app_id,
            &[
                kv_string("gamename", title),
                kv_section(
                    "stats",
                    &[kv_section(
                        "1",
                        &[kv_section("bits", &[bit("0", "ACH_A"), bit("1", "ACH_B")])],
                    )],
                ),
            ],
        );
        fs::write(
            dir.join(format!("UserGameStatsSchema_{app_id}.bin")),
            schema,
        )
        .unwrap();
        let stats_path = dir.join(format!("UserGameStats_7_{app_id}.bin"));
        let stats = kv_section("cache", &[kv_section("1", &[kv_int("data", unlocked)])]);
        fs::write(&stats_path, stats).unwrap();
        fs::File::options()
            .write(true)
            .open(&stats_path)
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(age))
            .unwrap();
    }

    #[tokio::test]
    async fn artwork_choices_are_kept_per_kind_and_only_from_steamgriddb() {
        let state = Fixture::new().await;
        let state = &state.state;
        let image = |name: &str| {
            url::Url::parse(&format!("https://cdn2.steamgriddb.com/{name}.png")).unwrap()
        };
        let (poster, hero) = (image("grid/a"), image("hero/b"));
        state
            .save_artwork_choice("480", SteamGridDbArtwork::Poster, Some(poster))
            .unwrap();
        state
            .save_artwork_choice("480", SteamGridDbArtwork::Hero, Some(hero.clone()))
            .unwrap();
        state
            .save_artwork_choice("480", SteamGridDbArtwork::Poster, None)
            .unwrap();
        assert_eq!(
            state.artwork_choices("480"),
            BTreeMap::from([("hero".to_owned(), hero)])
        );
        assert!(state.artwork_choices("570").is_empty());

        // Only Library games have artwork, and only SteamGridDB provides it.
        assert!(state.choose_artwork("480", "poster", "").await.is_err());
        assert!(state.choose_artwork("480", "banner", "").await.is_err());
        let elsewhere = url::Url::parse("https://example.com/grid/a.png").unwrap();
        assert!(
            state
                .catalog_fetcher
                .fetch_steamgriddb_image(elsewhere, SteamGridDbArtwork::Poster)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn steam_games_join_the_library_on_new_unlocks_or_when_added() {
        let fixture = Fixture::new().await;
        let stats = fixture.root.path().join("Steam/appcache/stats");
        fs::create_dir_all(&stats).unwrap();
        write_steam_game(&stats, "480", "Spacewar", 0b01, 1);
        write_steam_game(&stats, "570", "Dota 2", 0b00, 2);
        let location_id = fixture.add_location(stats.clone(), DiscoveryMode::Manual, &[]);
        let scan = || {
            fixture
                .state
                .scan_locations(Some(HashSet::from([location_id])))
        };
        let available = |fixture: &Fixture| {
            let settings: serde_json::Value =
                serde_json::from_str(&fixture.state.discovery_settings_json().unwrap()).unwrap();
            settings["available_games"]
                .as_array()
                .unwrap()
                .iter()
                .map(|game| {
                    format!(
                        "{} {} {}/{}",
                        game["app_id"].as_str().unwrap(),
                        game["title"].as_str().unwrap(),
                        game["unlocked_achievements"],
                        game["total_achievements"]
                    )
                })
                .collect::<Vec<_>>()
        };

        // The first scan only records what each game has.
        scan().await;
        assert!(fixture.library_app_ids().is_empty());
        assert_eq!(available(&fixture), ["570 Dota 2 0/2", "480 Spacewar 1/2"]);

        // A rewritten file without a new unlock is not activity.
        write_steam_game(&stats, "480", "Spacewar", 0b01, 3);
        scan().await;
        assert!(fixture.library_app_ids().is_empty());

        // A new unlock adds the game; a game first seen after the first
        // scan joins on its first unlock.
        write_steam_game(&stats, "480", "Spacewar", 0b11, 4);
        write_steam_game(&stats, "730", "Counter-Strike 2", 0b01, 5);
        scan().await;
        assert_eq!(fixture.library_app_ids(), ["480", "730"]);
        assert_eq!(available(&fixture), ["570 Dota 2 0/2"]);

        // Adding by hand imports a game with no activity.
        assert_eq!(
            fixture
                .state
                .add_available_games(
                    &location_id.to_string(),
                    &["570".to_owned(), "999".to_owned()]
                )
                .unwrap(),
            1
        );
        assert_eq!(fixture.library_app_ids(), ["480", "570", "730"]);

        // Removing ignores the game, so it is not listed; restoring it lists
        // it again without importing it.
        let profile_id = fixture
            .state
            .profiles()
            .unwrap()
            .into_iter()
            .find(|stored| stored.profile.app_id == "480")
            .unwrap()
            .profile
            .id
            .to_string();
        assert!(fixture.state.remove_profile(&profile_id).await.unwrap());
        scan().await;
        assert_eq!(fixture.library_app_ids(), ["570", "730"]);
        assert!(available(&fixture).is_empty());
        assert!(
            fixture
                .state
                .restore_ignored_app(&location_id.to_string(), "480")
                .unwrap()
        );
        scan().await;
        assert_eq!(fixture.library_app_ids(), ["570", "730"]);
        assert_eq!(available(&fixture), ["480 Spacewar 2/2"]);
    }

    #[tokio::test]
    async fn locations_added_before_activity_import_keep_importing_every_steam_game() {
        let fixture = Fixture::new().await;
        let stats = fixture.root.path().join("Steam/appcache/stats");
        fs::create_dir_all(&stats).unwrap();
        write_steam_game(&stats, "480", "Spacewar", 0, 1);
        let location_id = fixture.add_location(stats, DiscoveryMode::Manual, &[]);
        fixture.state.config.write().unwrap().discovery_locations[0].steam_games_on_activity =
            false;
        fixture
            .state
            .scan_locations(Some(HashSet::from([location_id])))
            .await;
        assert_eq!(fixture.library_app_ids(), ["480"]);
        // Editing such a location does not switch it over.
        let mut edited = fixture.state.config.read().unwrap().discovery_locations[0].clone();
        edited.label = Some("Steam".to_owned());
        edited.steam_games_on_activity = true;
        fixture
            .state
            .upsert_discovery_location_json(&serde_json::to_string(&edited).unwrap())
            .unwrap();
        assert!(
            !fixture.state.config.read().unwrap().discovery_locations[0].steam_games_on_activity
        );
    }

    fn set(app_ids: &[&str]) -> BTreeSet<String> {
        app_ids.iter().map(|app_id| (*app_id).to_owned()).collect()
    }

    #[tokio::test]
    async fn scan_imports_discovered_games_except_ignored_ones() {
        let fixture = Fixture::new().await;
        let prefix = fixture.prefix(&["480", "570"]);
        let location_id = fixture.add_location(prefix, DiscoveryMode::Manual, &["570"]);

        fixture
            .state
            .scan_locations(Some(HashSet::from([location_id])))
            .await;

        assert_eq!(fixture.library_app_ids(), ["480"]);
        let status = fixture
            .state
            .db
            .lock()
            .unwrap()
            .discovery_scan_statuses()
            .unwrap()
            .into_iter()
            .find(|status| status.location_id == location_id)
            .unwrap();
        assert_eq!(status.state, "complete");
        assert_eq!(status.results_found, 1);
    }

    /// A Wine prefix at `name` whose GSE saves have `key` unlocked for 480.
    fn prefix_with_unlock(fixture: &Fixture, name: &str, app_ids: &[&str], key: &str) -> PathBuf {
        let prefix = fixture.root.path().join(name);
        for app_id in app_ids {
            let saves = prefix
                .join("drive_c/users/steamuser/AppData/Roaming/GSE Saves")
                .join(app_id);
            fs::create_dir_all(&saves).unwrap();
            if *app_id == "480" {
                fs::write(
                    saves.join("achievements.json"),
                    format!(r#"{{"{key}": {{"earned": true, "earned_time": 1700000000}}}}"#),
                )
                .unwrap();
            }
        }
        fs::write(prefix.join("system.reg"), b"").unwrap();
        fs::canonicalize(prefix).unwrap()
    }

    fn change_path(fixture: &Fixture, location_id: Uuid, path: &Path) {
        let mut location = fixture
            .memory_config()
            .discovery_locations
            .into_iter()
            .find(|location| location.id == location_id)
            .unwrap();
        location.path = path.to_path_buf();
        fixture
            .state
            .upsert_discovery_location_json(&serde_json::to_string(&location).unwrap())
            .unwrap();
    }

    #[tokio::test]
    async fn changing_a_location_path_replaces_what_the_old_path_found() {
        let fixture = Fixture::new().await;
        let state = &fixture.state;
        // 480 is in both prefixes, 570 and 620 only in the old one; 620 has
        // a recorded session.
        let old = prefix_with_unlock(&fixture, "old", &["480", "570", "620"], "OLD");
        let new = prefix_with_unlock(&fixture, "new", &["480"], "NEW");
        let location_id = fixture.add_location(old.clone(), DiscoveryMode::Manual, &[]);
        state
            .scan_locations(Some(HashSet::from([location_id])))
            .await;
        assert_eq!(fixture.library_app_ids(), ["480", "570", "620"]);
        let profile = |app_id: &str| {
            state
                .profiles()
                .unwrap()
                .into_iter()
                .find(|stored| stored.profile.app_id == app_id)
                .unwrap()
                .profile
        };
        let moved = profile("480").id;
        {
            let mut database = state.db.lock().unwrap();
            let now = Timestamp::now();
            let played = database
                .list_profiles()
                .unwrap()
                .into_iter()
                .find(|stored| stored.profile.app_id == "620")
                .unwrap();
            let session = database
                .begin_session(played.profile.id, "620", now)
                .unwrap();
            database
                .close_session(session.session_id, 60, now, 0)
                .unwrap();
            let mut matcher = krotrek_core::ProcessMatcher::new("game.exe");
            matcher.wine_prefix = Some(old.clone());
            matcher.path_prefix = Some(old.join("drive_c/Game"));
            database
                .replace_profile_matcher(
                    moved,
                    &matcher,
                    krotrek_core::BindingMethod::ChosenProcess,
                )
                .unwrap();
        }

        // The old prefix still exists, and a manual location is scanned once
        // for its new path without another request.
        change_path(&fixture, location_id, &new);
        let queued = state.take_discovery_scans().unwrap();
        assert_eq!(queued, HashSet::from([location_id]));
        state.scan_locations(Some(queued)).await;

        // 570 had nothing recorded; 620 keeps its history without a source.
        assert_eq!(fixture.library_app_ids(), ["480", "620"]);
        assert!(profile("620").effective_sources().is_empty());
        let profile = profile("480");
        assert_eq!(profile.id, moved);
        assert_eq!(profile.discovery_roots, std::slice::from_ref(&new));
        let sources = profile.effective_sources();
        assert_eq!(sources.len(), 1);
        assert!(sources[0].state_path.starts_with(&new));
        assert_eq!(profile.matchers[0].wine_prefix, Some(new.clone()));
        assert_eq!(
            profile.matchers[0].path_prefix,
            Some(new.join("drive_c/Game"))
        );
        assert!(state.take_rescan_requests().contains("480"));

        // Scanning again keeps the result.
        state
            .scan_locations(Some(HashSet::from([location_id])))
            .await;
        assert_eq!(fixture.library_app_ids(), ["480", "620"]);
    }

    #[tokio::test]
    async fn a_source_another_location_still_finds_survives_a_path_change() {
        let fixture = Fixture::new().await;
        let old = prefix_with_unlock(&fixture, "old", &["480"], "OLD");
        let new = prefix_with_unlock(&fixture, "new", &["570"], "NEW");
        let changed = fixture.add_location(old.clone(), DiscoveryMode::Manual, &[]);
        let kept = fixture.add_location(old.join("drive_c"), DiscoveryMode::Manual, &[]);
        fixture
            .state
            .scan_locations(Some(HashSet::from([changed, kept])))
            .await;
        change_path(&fixture, changed, &new);
        fixture
            .state
            .scan_locations(Some(HashSet::from([changed])))
            .await;
        assert_eq!(fixture.library_app_ids(), ["480", "570"]);
        let profiles = fixture.state.profiles().unwrap();
        let shared = profiles
            .iter()
            .find(|stored| stored.profile.app_id == "480")
            .unwrap();
        assert_eq!(shared.profile.effective_sources().len(), 1);
    }

    #[tokio::test]
    async fn an_unavailable_location_forgets_nothing() {
        let fixture = Fixture::new().await;
        let old = prefix_with_unlock(&fixture, "old", &["480"], "OLD");
        let location_id = fixture.add_location(old, DiscoveryMode::Manual, &[]);
        let scan = || {
            fixture
                .state
                .scan_locations(Some(HashSet::from([location_id])))
        };
        scan().await;
        change_path(
            &fixture,
            location_id,
            &fixture.root.path().join("unmounted"),
        );
        scan().await;
        assert_eq!(fixture.library_app_ids(), ["480"]);
        let profiles = fixture.state.profiles().unwrap();
        assert_eq!(profiles[0].profile.effective_sources().len(), 1);
    }

    #[tokio::test]
    async fn restore_ignored_app_changes_nothing_when_the_config_cannot_be_saved() {
        let fixture = Fixture::new().await;
        let prefix = fixture.prefix(&["480"]);
        let location_id = fixture.add_location(prefix, DiscoveryMode::Manual, &["480"]);

        let saved = fixture.break_config_store();
        assert!(
            fixture
                .state
                .restore_ignored_app(&location_id.to_string(), "480")
                .is_err()
        );
        assert_eq!(
            fixture.ignored(location_id).0,
            set(&["480"]),
            "in-memory configuration must not run ahead of the saved file"
        );

        fixture.repair_config_store(&saved);
        assert!(
            fixture
                .state
                .restore_ignored_app(&location_id.to_string(), "480")
                .unwrap()
        );
        assert_eq!(fixture.ignored(location_id), (set(&[]), Some(set(&[]))));
    }

    #[tokio::test]
    async fn remove_and_ignore_keeps_the_game_when_the_config_cannot_be_saved() {
        let fixture = Fixture::new().await;
        let prefix = fixture.prefix(&["480"]);
        let location_id = fixture.add_location(prefix, DiscoveryMode::Manual, &[]);
        let scan = || {
            fixture
                .state
                .scan_locations(Some(HashSet::from([location_id])))
        };
        scan().await;
        let profile_id = fixture.state.profiles().unwrap()[0].profile.id.to_string();

        let saved = fixture.break_config_store();
        assert!(fixture.state.remove_and_ignore(&profile_id).await.is_err());
        assert_eq!(fixture.ignored(location_id).0, set(&[]));
        assert_eq!(fixture.library_app_ids(), ["480"]);

        fixture.repair_config_store(&saved);
        assert!(fixture.state.remove_and_ignore(&profile_id).await.unwrap());
        assert_eq!(
            fixture.ignored(location_id),
            (set(&["480"]), Some(set(&["480"])))
        );
        scan().await;
        assert!(fixture.library_app_ids().is_empty());
    }

    #[tokio::test]
    async fn removed_games_stay_ignored_by_steam_launch_detection_until_restored() {
        let fixture = Fixture::new().await;
        let prefix = fixture.prefix(&["480"]);
        let location_id = fixture.add_location(prefix, DiscoveryMode::Manual, &[]);
        fixture
            .state
            .scan_locations(Some(HashSet::from([location_id])))
            .await;
        let profile_id = fixture.state.profiles().unwrap()[0].profile.id.to_string();
        assert!(fixture.state.remove_and_ignore(&profile_id).await.unwrap());
        let ignored = |fixture: &Fixture| {
            fixture
                .saved_config()
                .ignored_launched_games
                .into_keys()
                .collect::<Vec<_>>()
        };
        assert_eq!(ignored(&fixture), ["480"]);

        // Restoring from a location clears the Steam launch ignore as well.
        assert!(
            fixture
                .state
                .restore_ignored_app(&location_id.to_string(), "480")
                .unwrap()
        );
        assert!(ignored(&fixture).is_empty());
        fixture
            .state
            .scan_locations(Some(HashSet::from([location_id])))
            .await;
        let profile_id = fixture.state.profiles().unwrap()[0].profile.id.to_string();

        // Restoring only the Steam launch ignore leaves the location's.
        assert!(fixture.state.remove_and_ignore(&profile_id).await.unwrap());
        assert!(fixture.state.restore_ignored_launched_game("480").unwrap());
        assert!(!fixture.state.restore_ignored_launched_game("480").unwrap());
        assert!(ignored(&fixture).is_empty());
        assert_eq!(fixture.ignored(location_id).0, set(&["480"]));
    }

    #[tokio::test]
    async fn process_scanning_settings_are_validated_and_saved() {
        let fixture = Fixture::new().await;
        assert!(fixture.state.set_process_scanning(true, false, 2).is_err());
        assert!(fixture.saved_config().steam_launch_detection);
        fixture
            .state
            .set_process_scanning(false, false, 30)
            .unwrap();
        let saved = fixture.saved_config();
        assert!(!saved.process_scan_enabled);
        assert!(!saved.steam_launch_detection);
        assert_eq!(saved.process_scan_interval_seconds, 30);
        assert_eq!(saved, fixture.memory_config());
    }

    #[tokio::test(start_paused = true)]
    async fn unrelated_wakeups_do_not_postpone_the_automatic_scan() {
        let fixture = Fixture::new().await;
        let empty = fixture.root.path().join("empty");
        fs::create_dir_all(&empty).unwrap();
        let location_id = fixture.add_location(empty, DiscoveryMode::Auto, &[]);
        let fixture = &fixture;
        let wait_for_scan_after = |previous: Option<Timestamp>, limit: Duration| async move {
            let deadline = tokio::time::Instant::now() + limit;
            loop {
                let completed = fixture.last_scan_completed(location_id);
                if completed.is_some() && completed != previous {
                    return completed;
                }
                if tokio::time::Instant::now() >= deadline {
                    return None;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };

        let scheduler = fixture.state.clone().run_discovery_scheduler();
        tokio::pin!(scheduler);
        let test = async {
            let first = wait_for_scan_after(None, Duration::from_secs(1))
                .await
                .expect("startup scan");
            tokio::time::sleep(Duration::from_secs(40)).await;
            // A wakeup that queues nothing, as sent by a metadata refresh.
            fixture.state.discovery_wakeup.notify_one();
            tokio::time::sleep(Duration::from_secs(25)).await;
            assert!(
                wait_for_scan_after(Some(first), Duration::from_secs(1))
                    .await
                    .is_some(),
                "the 60-second automatic scan was postponed by the wakeup"
            );
        };
        tokio::select! {
            result = &mut scheduler => panic!("scheduler stopped: {result:?}"),
            () = test => {}
        }
    }

    #[test]
    fn steam_installs_already_covered_by_a_location_are_not_offered() {
        use krotrek_core::tracking::SteamInstall;
        let home = tempdir().unwrap();
        let native = home.path().join("native/appcache/stats");
        let flatpak = home.path().join("flatpak/appcache/stats");
        let snap = home.path().join("snap/appcache/stats");
        for stats in [&native, &flatpak, &snap] {
            fs::create_dir_all(stats).unwrap();
        }
        let installs = [
            ("Steam", &native),
            ("Steam (Flatpak)", &flatpak),
            ("Steam (Snap)", &snap),
        ]
        .map(|(label, stats_path)| SteamInstall {
            label,
            stats_path: stats_path.clone(),
        })
        .to_vec();
        let locations = [
            // The stats folder itself, and a folder above another one.
            DiscoveryLocation::new(&native),
            DiscoveryLocation::new(home.path().join("flatpak")),
            // Unrelated, and one that does not exist.
            DiscoveryLocation::new(home.path().join("games")),
            DiscoveryLocation::new(home.path().join("missing")),
        ];
        let offered = uncovered_steam_installs(installs, &locations);
        assert_eq!(
            offered
                .iter()
                .map(|install| install.label)
                .collect::<Vec<_>>(),
            ["Steam (Snap)"]
        );
    }

    #[test]
    fn cleanup_is_confined_to_data_root_and_does_not_follow_symlinks() {
        let root = tempdir().unwrap();
        let outside = tempdir().unwrap();
        let owned = root.path().join("games/480");
        fs::create_dir_all(&owned).unwrap();
        fs::write(owned.join("catalog.json"), b"{}").unwrap();
        assert!(remove_owned_path(root.path(), root.path()).is_err());
        assert!(remove_owned_path(root.path(), outside.path()).is_err());
        remove_owned_path(root.path(), &owned).unwrap();
        assert!(!owned.exists());

        let outside_game = outside.path().join("480");
        fs::create_dir_all(&outside_game).unwrap();
        fs::write(outside_game.join("save.json"), b"keep").unwrap();
        fs::remove_dir(root.path().join("games")).unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("games")).unwrap();
        assert!(remove_owned_path(root.path(), &root.path().join("games/480")).is_err());
        assert!(outside_game.join("save.json").exists());
    }
}
