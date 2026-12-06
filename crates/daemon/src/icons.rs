//! Background download of achievement icons.
//!
//! Catalogs are saved with icon URLs only.  This single queue downloads the
//! images afterwards at one polite pace shared by every game: the game open in
//! the window first, then by most recent play, and within a game the icons on
//! screen first.  Progress is kept in the stored catalogs, so the queue resumes
//! where it stopped after a restart, and it waits while the daemon is paused.

use crate::DaemonState;
use crate::discovery::CATALOG_LANGUAGE;
use anyhow::{Result, anyhow};
use krotrek_core::catalog::{
    AchievementAssetRef, AchievementCatalog, AchievementMetadata, CatalogError, persist_asset,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;
use tracing::{debug, info};
use url::Url;

/// Time between two icon downloads, across all games.
const ICON_PACE: Duration = Duration::from_millis(500);
/// Downloaded icons are saved to the catalog this often within one game
/// (about 25 s); unsaved ones are cleaned up and fetched again after a
/// restart.
const SAVE_EVERY: usize = 50;
/// An icon that failed is not tried again for this long.
const FAILED_ICON_RETRY: Duration = Duration::from_secs(3600);
/// After this many failures in a row (usually no network) the queue rests.
const FAILURES_BEFORE_REST: usize = 5;
const FAILURE_REST: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IconSlot {
    Unlocked,
    Locked,
}

impl IconSlot {
    fn of(self, entry: &AchievementMetadata) -> Option<&AchievementAssetRef> {
        match self {
            Self::Unlocked => entry.unlocked_asset.as_ref(),
            Self::Locked => entry.locked_asset.as_ref(),
        }
    }

    fn of_mut(self, entry: &mut AchievementMetadata) -> &mut Option<AchievementAssetRef> {
        match self {
            Self::Unlocked => &mut entry.unlocked_asset,
            Self::Locked => &mut entry.locked_asset,
        }
    }
}

/// Icons still to download, those shown first leading: the color icon of
/// each earned achievement, then the gray icon of each locked one, then the
/// rest.
fn missing_icons(
    catalog: &AchievementCatalog,
    unlocked: &HashSet<String>,
) -> Vec<(usize, IconSlot)> {
    let mut missing = Vec::new();
    for (index, entry) in catalog.achievements.iter().enumerate() {
        let earned = unlocked.contains(&entry.api_name);
        for slot in [IconSlot::Unlocked, IconSlot::Locked] {
            let Some(asset) = slot.of(entry) else {
                continue;
            };
            let downloaded = asset.local_path.as_ref().is_some_and(|path| path.is_file());
            if downloaded || asset.source_url.is_none() {
                continue;
            }
            let rank = match (earned, slot) {
                (true, IconSlot::Unlocked) => 0,
                (false, IconSlot::Locked) => 1,
                _ => 2,
            };
            missing.push((rank, index, slot));
        }
    }
    missing.sort_by_key(|(rank, index, _)| (*rank, *index));
    missing
        .into_iter()
        .map(|(_, index, slot)| (index, slot))
        .collect()
}

impl DaemonState {
    /// Download this game's icons before any other's.
    pub fn prioritize_icons(&self, app_id: &str) {
        if let Ok(mut priority) = self.icon_priority.lock()
            && priority.as_deref() != Some(app_id)
        {
            *priority = Some(app_id.to_owned());
            self.icon_wakeup.notify_one();
        }
    }

    fn priority_moved_from(&self, app_id: &str) -> bool {
        self.icon_priority
            .lock()
            .ok()
            .and_then(|priority| priority.clone())
            .is_some_and(|priority| priority != app_id)
    }

    pub async fn run_icon_scheduler(self: Arc<Self>) -> Result<()> {
        // Games with nothing left to fetch, until the next wakeup.
        let mut settled = HashSet::new();
        let mut failed = HashMap::<Url, Instant>::new();
        let mut failures_in_a_row = 0;
        loop {
            let notified = self.icon_wakeup.notified();
            let next = if self.is_paused() {
                None
            } else {
                self.next_icon_game(&settled)?
            };
            let Some(mut catalog) = next else {
                notified.await;
                settled.clear();
                continue;
            };
            let app_id = catalog.app_id.clone();
            failed.retain(|_, at| at.elapsed() < FAILED_ICON_RETRY);
            let unlocked = self
                .db
                .lock()
                .map_err(|_| anyhow!("database lock is poisoned"))?
                .unlocked_achievement_keys(&app_id)?;
            let pending = missing_icons(&catalog, &unlocked)
                .into_iter()
                .filter(|(index, slot)| {
                    slot.of(&catalog.achievements[*index])
                        .and_then(|asset| asset.source_url.as_ref())
                        .is_some_and(|url| !failed.contains_key(url))
                })
                .collect::<Vec<_>>();
            if pending.is_empty() {
                settled.insert(app_id);
                continue;
            }
            debug!(
                app_id,
                icons = pending.len(),
                "downloading achievement icons"
            );
            let mut unsaved = 0;
            let mut rest = None;
            for (index, slot) in pending {
                if self.is_paused() || self.priority_moved_from(&app_id) {
                    break;
                }
                let Some(url) = slot
                    .of(&catalog.achievements[index])
                    .and_then(|asset| asset.source_url.clone())
                else {
                    continue;
                };
                let Some(identifier) = url.path_segments().and_then(|mut path| path.next_back())
                else {
                    continue;
                };
                let result = self
                    .catalog_fetcher
                    .fetch_asset(&app_id, identifier)
                    .await
                    .and_then(|fetched| {
                        persist_asset(self.paths.achievement_assets_dir(), &fetched)
                    });
                match result {
                    Ok(stored) => {
                        *slot.of_mut(&mut catalog.achievements[index]) = Some(stored.as_ref());
                        unsaved += 1;
                        failures_in_a_row = 0;
                    }
                    Err(CatalogError::RateLimited { host, retry_after }) => {
                        info!(
                            host,
                            seconds = retry_after.as_secs(),
                            "icon downloads paused by the server"
                        );
                        rest = Some(retry_after);
                        break;
                    }
                    Err(error) => {
                        debug!(%error, app_id, "achievement icon unavailable");
                        failed.insert(url, Instant::now());
                        failures_in_a_row += 1;
                        if failures_in_a_row >= FAILURES_BEFORE_REST {
                            failures_in_a_row = 0;
                            rest = Some(FAILURE_REST);
                            break;
                        }
                    }
                }
                if unsaved >= SAVE_EVERY {
                    self.store_catalog(&catalog)?;
                    unsaved = 0;
                }
                tokio::time::sleep(ICON_PACE).await;
            }
            if unsaved > 0 {
                self.store_catalog(&catalog)?;
            }
            if let Some(rest) = rest {
                // A wakeup (a game opened, resume) does not cut the rest
                // short: the server or network asked for the pause.
                tokio::time::sleep(rest).await;
            }
        }
    }

    /// The prioritized game if it has icons to fetch, else the most recently
    /// played such game.
    fn next_icon_game(&self, settled: &HashSet<String>) -> Result<Option<AchievementCatalog>> {
        let candidates = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .apps_with_missing_icons(CATALOG_LANGUAGE)?
            .into_iter()
            .filter(|app_id| !settled.contains(app_id))
            .collect::<Vec<_>>();
        let mut ordered = self.most_recent_first(candidates);
        if let Ok(mut priority) = self.icon_priority.lock()
            && let Some(app_id) = priority.as_deref()
        {
            if let Some(position) = ordered.iter().position(|candidate| candidate == app_id) {
                let app_id = ordered.remove(position);
                ordered.insert(0, app_id);
            } else {
                // A game with nothing to fetch must not stay the priority:
                // `priority_moved_from` would stop every other game's
                // downloads before their first await, and the scheduler
                // would spin without yielding.
                *priority = None;
            }
        }
        let Some(app_id) = ordered.into_iter().next() else {
            return Ok(None);
        };
        Ok(self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .achievement_catalog(&app_id, CATALOG_LANGUAGE)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use krotrek_core::Timestamp;
    use krotrek_core::catalog::{CatalogCompleteness, CatalogSource};

    fn icon(url: &str, local: Option<&std::path::Path>) -> Option<AchievementAssetRef> {
        Some(AchievementAssetRef {
            source_url: Some(Url::parse(url).unwrap()),
            local_path: local.map(ToOwned::to_owned),
            ..AchievementAssetRef::default()
        })
    }

    fn entry(name: &str, local: Option<&std::path::Path>) -> AchievementMetadata {
        AchievementMetadata {
            api_name: name.to_owned(),
            display_name: None,
            description: None,
            hidden: false,
            rarity_percent: None,
            unlocked_asset: icon(&format!("https://cdn.example/{name}.jpg"), local),
            locked_asset: icon(&format!("https://cdn.example/{name}_gray.jpg"), None),
        }
    }

    #[test]
    fn icons_on_screen_download_first_and_finished_ones_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let done = dir.path().join("done.jpg");
        std::fs::write(&done, b"x").unwrap();
        let catalog = AchievementCatalog {
            app_id: "480".to_owned(),
            language: "english".to_owned(),
            source: CatalogSource::Local,
            fetched_at: Timestamp::now(),
            completeness: CatalogCompleteness::Complete,
            achievements: vec![
                entry("LOCKED", None),
                entry("EARNED", None),
                entry("EARNED_DONE", Some(&done)),
                AchievementMetadata {
                    unlocked_asset: None,
                    locked_asset: None,
                    ..entry("NO_ICONS", None)
                },
            ],
        };
        let unlocked = HashSet::from(["EARNED".to_owned(), "EARNED_DONE".to_owned()]);
        assert_eq!(
            missing_icons(&catalog, &unlocked),
            [
                (1, IconSlot::Unlocked),
                (0, IconSlot::Locked),
                (0, IconSlot::Unlocked),
                (1, IconSlot::Locked),
                (2, IconSlot::Locked),
            ]
        );
    }

    #[tokio::test]
    async fn opening_a_game_with_nothing_to_fetch_does_not_stop_other_downloads() {
        let fixture = crate::test_support::Fixture::new().await;
        let state = &fixture.state;
        state
            .store_catalog(&AchievementCatalog {
                app_id: "480".to_owned(),
                language: CATALOG_LANGUAGE.to_owned(),
                source: CatalogSource::Local,
                fetched_at: Timestamp::now(),
                completeness: CatalogCompleteness::Complete,
                achievements: vec![entry("PENDING", None)],
            })
            .unwrap();
        // The window shows a game without icons left to download.
        state.prioritize_icons("570");

        let next = state.next_icon_game(&HashSet::new()).unwrap().unwrap();
        assert_eq!(next.app_id, "480");
        // Otherwise the scheduler breaks out of 480's downloads before any
        // await and picks 480 again, forever.
        assert!(!state.priority_moved_from("480"));
    }
}
