//! Resident process and achievement observers.
//!
//! Process polling is intentionally small and pull-based: `/proc` has no
//! portable event stream, and one scan every few seconds (ten by default,
//! configurable) is cheap for a single-user daemon.  Achievement state is
//! event-driven through inotify (via `notify`) with a 500ms stability
//! debounce and a 60s reconciliation pass for missed or overflowed events.
//! Pausing the daemon stops both; resuming reconciles every game.

use anyhow::Result;
use krotrek_core::Timestamp;
use krotrek_core::tracking::{
    AchievementObservation as ParsedAchievementObservation, AchievementParser, ParseError,
    ProcScanner, ProcessCandidate, SessionEvent, SessionTracker, local_steam_game,
    parse_achievement_file, parse_definition_file, steam_root_from_command_line,
};
use krotrek_core::{AchievementObservation, AchievementParserKind, SourceHealth, StoredProfile};
use notify::{Config, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};
use tracing::{debug, info, warn};
use uuid::Uuid;

const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(15);
const FILE_POLL_INTERVAL: Duration = Duration::from_millis(250);
const FILE_DEBOUNCE: Duration = Duration::from_millis(500);
const RECONCILE_INTERVAL: Duration = Duration::from_secs(60);

pub struct Observer {
    state: Arc<crate::DaemonState>,
    scanner: Option<ProcScanner>,
    trackers: BTreeMap<Uuid, SessionTracker>,
    files: AchievementWatcher,
    last_checkpoint: Instant,
    /// Steam-launched games already looked up in the local Steam client.
    steam_lookups: HashSet<String>,
}

impl Observer {
    pub fn new(state: Arc<crate::DaemonState>) -> Self {
        let scanner = match ProcScanner::new() {
            Ok(scanner) => Some(scanner),
            Err(error) => {
                warn!(error = %error, "process tracking is unavailable until /proc can be read");
                None
            }
        };
        Self {
            state,
            scanner,
            trackers: BTreeMap::new(),
            files: AchievementWatcher::new(),
            last_checkpoint: Instant::now(),
            steam_lookups: HashSet::new(),
        }
    }

    pub async fn run(mut self) -> Result<()> {
        // A first scan establishes initial achievement baselines and catches
        // games that were configured before the daemon started.  While the
        // daemon is paused it waits for resume, which catches up the same way.
        let mut was_paused = self.state.is_paused();
        if !was_paused {
            self.reconcile_all().await;
        }
        let mut last_process_tick: Option<tokio::time::Instant> = None;
        let mut file_tick = tokio::time::interval(FILE_POLL_INTERVAL);
        let mut reconcile_tick = tokio::time::interval(RECONCILE_INTERVAL);
        loop {
            // Anchored to the previous pass and recomputed on every wakeup,
            // so an interval edit applies within one file poll.
            let next_process_tick = last_process_tick
                .map(|last| last + self.process_scan_settings().interval)
                .unwrap_or_else(tokio::time::Instant::now);
            tokio::select! {
                _ = tokio::time::sleep_until(next_process_tick) => {
                    self.process_tick().await;
                    last_process_tick = Some(tokio::time::Instant::now());
                }
                _ = file_tick.tick() => {
                    let paused = self.state.is_paused();
                    if was_paused && !paused {
                        // Pick up unlocks written while paused.
                        self.reconcile_all().await;
                    }
                    was_paused = paused;
                    self.file_tick(paused).await;
                }
                _ = reconcile_tick.tick() => {
                    if !self.state.is_paused() {
                        self.reconcile_all().await;
                    }
                }
            }
        }
    }

    fn process_scan_settings(&self) -> ProcessScanSettings {
        match self.state.config.read() {
            Ok(config) => ProcessScanSettings {
                enabled: config.process_scan_enabled,
                steam_launch_detection: config.process_scan_enabled
                    && config.steam_launch_detection,
                interval: Duration::from_secs(config.process_scan_interval_seconds),
                ignored_launched_games: config.ignored_launched_games.keys().cloned().collect(),
            },
            Err(_) => ProcessScanSettings {
                enabled: false,
                steam_launch_detection: false,
                interval: Duration::from_secs(10),
                ignored_launched_games: HashSet::new(),
            },
        }
    }

    /// Add Steam-launched games that are not in the Library yet, named from
    /// the local Steam client, and give launched games without an icon
    /// Steam's.  Returns whether any game was added.
    fn add_launched_games(
        &mut self,
        processes: &[ProcessCandidate],
        profiles: &[StoredProfile],
        ignored: &HashSet<String>,
    ) -> bool {
        let known = profiles
            .iter()
            .map(|stored| stored.profile.app_id.as_str())
            .collect::<HashSet<_>>();
        let launched = processes
            .iter()
            .filter_map(|candidate| candidate.steam_app_id.as_deref())
            .filter(|app_id| !ignored.contains(*app_id))
            .collect::<BTreeSet<_>>();
        let mut added = false;
        for app_id in launched {
            let is_new = !known.contains(app_id);
            // Known games are looked up once per run, for their icon.
            if !self.steam_lookups.insert(app_id.to_owned()) && !is_new {
                continue;
            }
            let local = processes
                .iter()
                .filter(|candidate| candidate.steam_app_id.as_deref() == Some(app_id))
                .find_map(|candidate| steam_root_from_command_line(&candidate.command_line))
                .map(|root| local_steam_game(&root, app_id))
                .unwrap_or_default();
            if is_new {
                let result = match self.state.database().lock() {
                    Ok(mut database) => database.add_launched_game(app_id, local.title.as_deref()),
                    Err(_) => return added,
                };
                match result {
                    Ok(true) => {
                        info!(app_id, title = ?local.title, "added Steam-launched game to the Library");
                        added = true;
                    }
                    Ok(false) => {}
                    Err(error) => {
                        warn!(error = %error, app_id, "could not add Steam-launched game");
                    }
                }
            }
            if let Some(icon) = &local.icon
                && self.state.game_icon_path(app_id).is_none()
                && let Err(error) = self.state.save_steam_icon(app_id, icon)
            {
                warn!(%error, app_id, "could not keep the Steam icon");
            }
        }
        if added {
            // Fetch the new games' titles, artwork, and achievement catalogs.
            self.state.discovery_wakeup.notify_one();
        }
        added
    }

    async fn process_tick(&mut self) {
        let settings = self.process_scan_settings();
        let mut profiles = match self.state.profiles() {
            Ok(profiles) => profiles,
            Err(error) => {
                warn!(error = %error, "could not load tracking profiles");
                return;
            }
        };
        self.files.refresh(&profiles);
        let enabled = profiles
            .iter()
            .filter(|profile| profile.profile.enabled)
            .collect::<Vec<_>>();
        let enabled_ids = enabled
            .iter()
            .map(|profile| profile.profile.id)
            .collect::<HashSet<_>>();
        // Profiles can be removed or disabled from the settings UI while a
        // process is running.  Close any in-memory interval at the next tick
        // instead of leaving a durable active row behind forever.
        let removed = self
            .trackers
            .keys()
            .copied()
            .filter(|profile_id| !enabled_ids.contains(profile_id))
            .collect::<Vec<_>>();
        for profile_id in removed {
            if let Some(mut tracker) = self.trackers.remove(&profile_id) {
                let session_id = tracker.active_session_id();
                if let Some(completed) =
                    tracker.close(Instant::now(), Timestamp::now().unix_timestamp())
                {
                    if let Err(error) = self
                        .state
                        .session_finished(
                            completed.session_id,
                            completed.duration_seconds,
                            unix_to_utc(completed.ended_at_unix),
                        )
                        .await
                    {
                        warn!(error = %error, "could not persist session closed by profile change");
                    }
                } else if let Some(session_id) = session_id
                    && let Err(error) = self
                        .state
                        .session_finished(session_id, 0, Timestamp::now())
                        .await
                {
                    warn!(error = %error, "could not discard zero-second session closed by profile change");
                }
            }
        }

        // Read the process table once per tick and match it against every
        // enabled game, rather than once per game.  Without Steam launch
        // detection, only games bound to an executable can match.
        let needs_scan = settings.steam_launch_detection
            || enabled
                .iter()
                .any(|stored| !stored.profile.matchers.is_empty());
        let processes = match &self.scanner {
            Some(scanner) if settings.enabled && !self.state.is_paused() => {
                if !needs_scan {
                    // Nothing can match, so sessions still open (for example
                    // after Steam launch detection was switched off) end.
                    Some(Vec::new())
                } else {
                    match scanner.scan_processes() {
                        Ok(processes) => Some(processes),
                        Err(error) => {
                            warn!(error = %error, "process scan failed");
                            None
                        }
                    }
                }
            }
            _ => None,
        };
        let mut enabled = enabled;
        if settings.steam_launch_detection
            && let Some(processes) = &processes
            && self.add_launched_games(processes, &profiles, &settings.ignored_launched_games)
        {
            // Start tracking the new games in this same pass.
            match self.state.profiles() {
                Ok(reloaded) => {
                    profiles = reloaded;
                    enabled = profiles
                        .iter()
                        .filter(|profile| profile.profile.enabled)
                        .collect();
                }
                Err(error) => warn!(error = %error, "could not reload tracking profiles"),
            }
        }

        let now = Instant::now();
        let observed_at = Timestamp::now().unix_timestamp();
        for stored in enabled {
            let profile = &stored.profile;
            let tracker = self
                .trackers
                .entry(profile.id)
                .or_insert_with(|| SessionTracker::new(profile.app_id.clone()));

            // Editing a profile can change its app id.  Do not let the old
            // tracker continue writing sessions under the previous game.
            if tracker.game_id() != profile.app_id {
                let session_id = tracker.active_session_id();
                if let Some(completed) = tracker.close(now, observed_at) {
                    if let Err(error) = self
                        .state
                        .session_finished(
                            completed.session_id,
                            completed.duration_seconds,
                            unix_to_utc(completed.ended_at_unix),
                        )
                        .await
                    {
                        warn!(error = %error, "could not close session after app-id profile change");
                    }
                } else if let Some(session_id) = session_id
                    && let Err(error) = self
                        .state
                        .session_finished(session_id, 0, unix_to_utc(observed_at))
                        .await
                {
                    warn!(error = %error, "could not discard zero-second session after app-id profile change");
                }
                *tracker = SessionTracker::new(profile.app_id.clone());
            }

            // Turning process scanning off ends running sessions as a pause does.
            if self.state.is_paused() || !settings.enabled {
                if !tracker.is_paused() {
                    let session_id = tracker.active_session_id();
                    if let Some(completed) = tracker.pause(now, observed_at) {
                        if let Err(error) = self
                            .state
                            .session_finished(
                                completed.session_id,
                                completed.duration_seconds,
                                unix_to_utc(completed.ended_at_unix),
                            )
                            .await
                        {
                            warn!(error = %error, "could not persist paused session");
                        }
                    } else if let Some(session_id) = session_id
                        && let Err(error) = self
                            .state
                            .session_finished(session_id, 0, unix_to_utc(observed_at))
                            .await
                    {
                        warn!(error = %error, "could not discard zero-second paused session");
                    }
                }
                continue;
            }
            tracker.resume();
            let Some(processes) = &processes else {
                continue;
            };
            let matchers = profile
                .matchers
                .iter()
                .map(to_tracking_matcher)
                .collect::<Vec<_>>();
            let candidates = game_processes(
                &profile.app_id,
                settings.steam_launch_detection,
                &matchers,
                processes,
            );
            let matched_processes = candidates.len();
            let identities = candidates
                .into_iter()
                .map(|candidate| candidate.identity.clone());
            let session_before = tracker.active_session_id();
            let Some(event) = tracker.observe(now, observed_at, identities) else {
                if let Some(session_id) = session_before.filter(|_| !tracker.is_active())
                    && let Err(error) = self
                        .state
                        .session_finished(session_id, 0, unix_to_utc(observed_at))
                        .await
                {
                    warn!(error = %error, "could not discard zero-second completed session");
                }
                continue;
            };
            match event {
                SessionEvent::Started {
                    session_id,
                    game_id,
                } => {
                    info!(
                        app_id = %profile.app_id,
                        game = %profile.display_name,
                        processes = matched_processes,
                        "game process matched; starting tracked session"
                    );
                    if let Err(error) = self
                        .state
                        .session_started_with_id(
                            session_id,
                            profile.id,
                            &game_id,
                            &profile.display_name,
                            profile.notifications_enabled,
                            unix_to_utc(observed_at),
                        )
                        .await
                    {
                        warn!(error = %error, app_id = %profile.app_id, "could not persist session start");
                    }
                }
                SessionEvent::Completed(completed) => {
                    let recorded = self
                        .state
                        .session_finished(
                            completed.session_id,
                            completed.duration_seconds,
                            unix_to_utc(completed.ended_at_unix),
                        )
                        .await;
                    // A session too short to count is not announced either.
                    if let Err(error) = &recorded {
                        warn!(error = %error, app_id = %profile.app_id, "could not persist completed session");
                    } else if matches!(recorded, Ok(true))
                        && let Err(error) = self
                            .state
                            .game_stopped(
                                &profile.app_id,
                                &profile.display_name,
                                profile.notifications_enabled,
                                completed.duration_seconds,
                            )
                            .await
                    {
                        warn!(error = %error, app_id = %profile.app_id, "could not notify that the game stopped");
                    }
                }
            }
        }

        if now.duration_since(self.last_checkpoint) >= CHECKPOINT_INTERVAL {
            self.last_checkpoint = now;
            let checkpoint_at = Timestamp::now();
            for tracker in self.trackers.values_mut() {
                if let Some(checkpoint) = tracker.checkpoint(now, checkpoint_at.unix_timestamp())
                    && let Err(error) = self.state.session_checkpoint(
                        checkpoint.session_id,
                        checkpoint.duration_seconds(),
                        checkpoint_at,
                    )
                {
                    warn!(error = %error, "could not persist active session checkpoint");
                }
            }
        }
    }

    /// While paused only explicit rescans run; file events are dropped
    /// because resuming reconciles every game.
    async fn file_tick(&mut self, paused: bool) {
        let requested = self.state.take_rescan_requests();
        let mut paths = self.files.due_paths(Instant::now());
        if paused {
            paths.clear();
        }
        if paths.is_empty() && requested.is_empty() {
            return;
        }
        let profiles = match self.state.profiles() {
            Ok(profiles) => profiles,
            Err(error) => {
                warn!(error = %error, "could not load profiles for achievement event");
                return;
            }
        };
        if !requested.is_empty() {
            for stored in &profiles {
                if requested.contains("") || requested.contains(&stored.profile.app_id) {
                    self.reconcile_profile(stored).await;
                }
            }
        }
        for path in paths {
            for stored in &profiles {
                if stored
                    .profile
                    .effective_sources()
                    .iter()
                    .any(|source| path_affects_source(&path, &source.state_path))
                {
                    self.reconcile_profile(stored).await;
                }
            }
        }
    }

    async fn reconcile_all(&mut self) {
        let profiles = match self.state.profiles() {
            Ok(profiles) => profiles,
            Err(error) => {
                warn!(error = %error, "could not load profiles for reconciliation");
                return;
            }
        };
        self.files.refresh(&profiles);
        for stored in profiles {
            if stored.profile.enabled {
                self.reconcile_profile(&stored).await;
            }
        }
    }

    async fn reconcile_profile(&self, stored: &StoredProfile) {
        let profile = &stored.profile;
        let sources = profile.effective_sources();
        if sources.is_empty() {
            // A game added by importing play history has nothing to read
            // until Discovery attaches a source.
            return;
        }
        let mut observations = Vec::new();
        let mut definitions = BTreeMap::new();
        let mut failures = 0usize;
        let mut missing_sources = 0usize;
        for source in &sources {
            let parser = to_tracking_parser(source.kind);
            let mut parsed = parse_achievement_file(parser, &source.state_path);
            for delay in [100u64, 250, 500, 1_000] {
                if !parsed.as_ref().is_err_and(retryable_snapshot_error) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(delay)).await;
                parsed = parse_achievement_file(parser, &source.state_path);
            }
            match parsed {
                Ok(snapshot) => {
                    observations.extend(snapshot.achievements.into_iter().map(to_core_observation));
                    if let Some(definition_path) = &source.definition_path {
                        match parse_definition_file(definition_path) {
                            Ok(entries) => {
                                let base =
                                    definition_path.parent().unwrap_or_else(|| Path::new("."));
                                for mut entry in entries {
                                    if let Some(icon) = entry.icon.as_mut() {
                                        if url::Url::parse(icon).is_ok_and(|url| {
                                            url.scheme() == "https"
                                                && url.username().is_empty()
                                                && url.password().is_none()
                                        }) {
                                            definitions
                                                .insert(entry.achievement_key.clone(), entry);
                                            continue;
                                        }
                                        let icon_path = Path::new(icon);
                                        if icon_path.is_relative() {
                                            *icon =
                                                base.join(icon_path).to_string_lossy().into_owned();
                                        }
                                    }
                                    definitions.insert(entry.achievement_key.clone(), entry);
                                }
                            }
                            Err(error) => {
                                debug!(error = %error, path = %definition_path.display(), "achievement definitions are unavailable; raw keys will be shown")
                            }
                        }
                    }
                    let fingerprint = file_fingerprint(&source.state_path);
                    if let Ok(mut database) = self.state.database().lock() {
                        let _ = database.record_source_fingerprint(
                            profile.id,
                            &source.state_path,
                            &fingerprint,
                            None,
                        );
                        let _ = database.set_source_health(
                            profile.id,
                            &source.state_path,
                            SourceHealth::Healthy,
                            None,
                        );
                    }
                }
                Err(error) => {
                    failures += 1;
                    if source_is_missing(&error) {
                        missing_sources += 1;
                    }
                    debug!(error = %error, path = %source.state_path.display(), "achievement source is not a complete snapshot yet");
                    if let Ok(mut database) = self.state.database().lock() {
                        let _ = database.record_source_fingerprint(
                            profile.id,
                            &source.state_path,
                            "",
                            Some(&error.to_string()),
                        );
                        let health = if source_is_missing(&error) {
                            if source.state_path.parent().is_some_and(Path::is_dir) {
                                SourceHealth::Waiting
                            } else {
                                SourceHealth::Missing
                            }
                        } else if matches!(&error, ParseError::Io(_)) {
                            SourceHealth::Unreadable
                        } else {
                            SourceHealth::ParseError
                        };
                        let _ = database.set_source_health(
                            profile.id,
                            &source.state_path,
                            health,
                            Some(&error.to_string()),
                        );
                    }
                }
            }
        }
        // If every configured source is absent, the known baseline is empty.
        // Mark it now so the first file created by an emulator can produce
        // user-facing unlock transitions. Malformed, unreadable, or partial
        // files remain unbaselined and will still be ingested silently after
        // they become a trustworthy complete snapshot.
        if !stored.initial_scan_done && !sources.is_empty() && missing_sources == sources.len() {
            if let Ok(mut database) = self.state.database().lock()
                && let Err(error) = database.mark_initial_scan_done(profile.id)
            {
                warn!(error = %error, app_id = %profile.app_id, "could not record empty achievement baseline");
            }
            return;
        }
        // During onboarding, do not mark an incomplete multi-source profile
        // as baselined.  A subsequent reconciliation can then remain silent
        // for all achievements found in the complete first snapshot.  An
        // absent source is complete as it is: waiting for a file that may
        // never come back would keep the other sources unread.
        if observations.is_empty() || (!stored.initial_scan_done && failures > missing_sources) {
            return;
        }
        if let Err(error) = self
            .state
            .achievement_snapshot(
                profile.id,
                &profile.display_name,
                profile.notifications_enabled,
                &observations,
                &definitions,
            )
            .await
        {
            warn!(error = %error, app_id = %profile.app_id, "could not persist achievement snapshot");
        }
    }
}

fn to_tracking_matcher(
    matcher: &krotrek_core::ProcessMatcher,
) -> krotrek_core::tracking::ProcessMatcher {
    krotrek_core::tracking::ProcessMatcher {
        executable_name: matcher.executable.clone(),
        executable_path: None,
        path_prefix: matcher.path_prefix.clone(),
        command_line_suffix: matcher.command_line_suffix.clone(),
        wine_prefix: matcher.wine_prefix.clone(),
    }
}

/// A game's processes: those its executable matchers select, plus any the
/// Steam client launched for its AppID.
fn game_processes<'a>(
    app_id: &str,
    steam_launch_detection: bool,
    matchers: &[krotrek_core::tracking::ProcessMatcher],
    processes: &'a [ProcessCandidate],
) -> Vec<&'a ProcessCandidate> {
    processes
        .iter()
        .filter(|candidate| {
            (steam_launch_detection && candidate.steam_app_id.as_deref() == Some(app_id))
                || matchers
                    .iter()
                    .any(|matcher| matcher.matches(candidate).is_some())
        })
        .collect()
}

fn to_tracking_parser(parser: AchievementParserKind) -> AchievementParser {
    match parser {
        AchievementParserKind::GoldbergJson => AchievementParser::GoldbergJson,
        AchievementParserKind::GbeForkJson => AchievementParser::GbeForkJson,
        AchievementParserKind::CodexIni => AchievementParser::CodexIni,
        AchievementParserKind::RuneIni => AchievementParser::RuneIni,
        AchievementParserKind::SteamStats => AchievementParser::SteamStats,
    }
}

fn to_core_observation(observation: ParsedAchievementObservation) -> AchievementObservation {
    AchievementObservation {
        achievement_key: observation.achievement_key,
        unlocked: observation.unlocked,
        unlocked_at: observation.unlocked_at.and_then(Timestamp::from_unix),
    }
}

fn unix_to_utc(seconds: i64) -> Timestamp {
    Timestamp::from_unix(seconds).unwrap_or_else(Timestamp::now)
}

fn file_fingerprint(path: &Path) -> String {
    match std::fs::metadata(path) {
        Ok(metadata) => {
            let modified = metadata
                .modified()
                .ok()
                .and_then(|value| value.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|value| value.as_nanos())
                .unwrap_or_default();
            format!("{}:{modified}", metadata.len())
        }
        Err(_) => "missing".to_owned(),
    }
}

fn retryable_snapshot_error(error: &ParseError) -> bool {
    matches!(
        error,
        ParseError::InvalidJson(_)
            | ParseError::InvalidShape(_)
            | ParseError::InvalidIni { .. }
            | ParseError::InvalidBinary(_)
    )
}

fn source_is_missing(error: &ParseError) -> bool {
    matches!(error, ParseError::Io(error) if error.kind() == std::io::ErrorKind::NotFound)
}

fn path_affects_source(event_path: &Path, source_path: &Path) -> bool {
    event_path == source_path
        || event_path.parent().is_some_and(|event_parent| {
            source_path
                .parent()
                .is_some_and(|source_parent| event_parent == source_parent)
        })
        || event_path == source_path.parent().unwrap_or(source_path)
}

struct ProcessScanSettings {
    enabled: bool,
    /// Already false when process scanning is off.
    steam_launch_detection: bool,
    interval: Duration,
    ignored_launched_games: HashSet<String>,
}

struct AchievementWatcher {
    watcher: Option<RecommendedWatcher>,
    receiver: Receiver<notify::Result<notify::Event>>,
    sender: Sender<notify::Result<notify::Event>>,
    watched: HashSet<PathBuf>,
    dirty: HashMap<PathBuf, Instant>,
}

impl AchievementWatcher {
    fn new() -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            watcher: None,
            receiver,
            sender,
            watched: HashSet::new(),
            dirty: HashMap::new(),
        }
    }

    fn refresh(&mut self, profiles: &[StoredProfile]) {
        let mut desired = HashSet::new();
        for stored in profiles {
            if !stored.profile.enabled {
                continue;
            }
            for source in stored.profile.effective_sources() {
                if let Some(parent) = source.state_path.parent() {
                    desired.insert(parent.to_path_buf());
                }
            }
        }
        if desired == self.watched {
            return;
        }
        if self.watcher.is_none() {
            let sender = self.sender.clone();
            match RecommendedWatcher::new(
                move |result| {
                    let _ = sender.send(result);
                },
                Config::default(),
            ) {
                Ok(watcher) => self.watcher = Some(watcher),
                Err(error) => {
                    warn!(error = %error, "achievement filesystem watcher unavailable; reconciliation remains active");
                    self.watched = desired;
                    return;
                }
            }
        }
        let Some(watcher) = self.watcher.as_mut() else {
            self.watched = desired;
            return;
        };

        for path in self
            .watched
            .difference(&desired)
            .cloned()
            .collect::<Vec<_>>()
        {
            let _ = watcher.unwatch(&path);
        }
        for path in desired
            .difference(&self.watched)
            .cloned()
            .collect::<Vec<_>>()
        {
            if let Err(error) = watcher.watch(&path, RecursiveMode::NonRecursive) {
                debug!(error = %error, path = %path.display(), "could not watch achievement directory");
            }
        }
        self.watched = desired;
    }

    fn due_paths(&mut self, now: Instant) -> Vec<PathBuf> {
        while let Ok(result) = self.receiver.try_recv() {
            match result {
                Ok(event) => {
                    for path in event.paths {
                        self.dirty.entry(path).or_insert(now);
                    }
                }
                Err(error) => debug!(error = %error, "achievement watcher event was unavailable"),
            }
        }
        let due = self
            .dirty
            .iter()
            .filter(|(_, first_seen)| now.duration_since(**first_seen) >= FILE_DEBOUNCE)
            .map(|(path, _)| path.clone())
            .collect::<Vec<_>>();
        for path in &due {
            self.dirty.remove(path);
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn parser_and_epoch_conversion_are_explicit() {
        assert!(matches!(
            to_tracking_parser(AchievementParserKind::RuneIni),
            AchievementParser::RuneIni
        ));
        let parsed = to_core_observation(ParsedAchievementObservation {
            achievement_key: "A".into(),
            unlocked: true,
            unlocked_at: Some(1_700_000_000),
        });
        assert_eq!(parsed.achievement_key, "A");
        assert_eq!(parsed.unlocked_at.unwrap().unix_timestamp(), 1_700_000_000);
    }

    #[test]
    fn games_match_by_executable_or_steam_app_id() {
        let process = |pid: u32, name: &str, steam_app_id: Option<&str>| ProcessCandidate {
            identity: krotrek_core::tracking::ProcessIdentity {
                boot_id: "boot".into(),
                pid,
                start_ticks: 1,
            },
            host_executable_path: PathBuf::from(format!("/games/{name}")),
            executable_path: PathBuf::from(format!("/games/{name}")),
            executable_name: name.into(),
            command_line: vec![name.into()],
            command_line_suffix: String::new(),
            wine_prefix: None,
            is_wine: false,
            steam_app_id: steam_app_id.map(Into::into),
        };
        let processes = [
            process(1, "bound", None),
            process(2, "steam-game", Some("480")),
            process(3, "other-steam-game", Some("570")),
            process(4, "unrelated", None),
        ];
        let pids = |matchers: &[krotrek_core::tracking::ProcessMatcher]| {
            game_processes("480", true, matchers, &processes)
                .iter()
                .map(|candidate| candidate.identity.pid)
                .collect::<Vec<_>>()
        };
        assert_eq!(pids(&[]), [2]);
        assert_eq!(
            pids(&[krotrek_core::tracking::ProcessMatcher::new("bound")]),
            [1, 2]
        );
        assert!(game_processes("480", false, &[], &processes).is_empty());
    }

    #[tokio::test]
    async fn steam_launched_games_join_the_library_unless_ignored() {
        let fixture = crate::test_support::Fixture::new().await;
        let mut observer = Observer::new(fixture.state.clone());
        // The local Steam client: its reaper, a manifest naming 480, and
        // the icon it cached for 480.
        let steam = fixture.root.path().join("Steam");
        std::fs::create_dir_all(steam.join("steamrt64")).unwrap();
        std::fs::create_dir_all(steam.join("steamapps")).unwrap();
        std::fs::write(
            steam.join("steamapps/appmanifest_480.acf"),
            "\"AppState\" { \"appid\" \"480\" \"name\" \"Spacewar\" }",
        )
        .unwrap();
        let cache = steam.join("appcache/librarycache/480");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(
            cache.join("59b07284b33b50896e1f107501d56db5daa166dd.jpg"),
            b"\xff\xd8\xff\xe0icon",
        )
        .unwrap();
        let process = |pid: u32, command: &str, steam_app_id: Option<&str>| ProcessCandidate {
            identity: krotrek_core::tracking::ProcessIdentity {
                boot_id: "boot".into(),
                pid,
                start_ticks: 1,
            },
            host_executable_path: PathBuf::from(command),
            executable_path: PathBuf::from(command),
            executable_name: "game".into(),
            command_line: vec![command.into()],
            command_line_suffix: String::new(),
            wine_prefix: None,
            is_wine: false,
            steam_app_id: steam_app_id.map(Into::into),
        };
        let reaper = steam.join("steamrt64/reaper").display().to_string();
        let processes = [
            process(1, &reaper, Some("480")),
            process(2, "/games/game", Some("480")),
            process(3, &reaper, Some("570")),
            process(4, "/games/game", None),
        ];
        let ignored = HashSet::from(["570".to_owned()]);
        assert!(observer.add_launched_games(&processes, &[], &ignored));
        let profiles = fixture.state.profiles().unwrap();
        let games = profiles
            .iter()
            .map(|stored| {
                (
                    stored.profile.app_id.as_str(),
                    stored.profile.display_name.as_str(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(games, [("480", "Spacewar")]);
        let icon = fixture.state.game_icon_path("480").unwrap();
        assert!(icon.ends_with("480/artwork/steam_icon.jpg"));
        assert_eq!(std::fs::read(&icon).unwrap(), b"\xff\xd8\xff\xe0icon");
        assert!(!observer.add_launched_games(&processes, &profiles, &ignored));

        // Replacing the icon under the same path is visible to the window.
        let artwork = || {
            let library: serde_json::Value =
                serde_json::from_str(&fixture.state.library_json().unwrap()).unwrap();
            (
                library[0]["icon_path"].clone(),
                library[0]["artwork_version"].as_u64().unwrap(),
            )
        };
        let (path, version) = artwork();
        std::fs::File::options()
            .write(true)
            .open(&icon)
            .unwrap()
            .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5))
            .unwrap();
        let (new_path, new_version) = artwork();
        assert_eq!(path, new_path);
        assert!(new_version > version);

        // A game already in the Library gets Steam's icon when it has none.
        std::fs::remove_file(&icon).unwrap();
        let mut restarted = Observer::new(fixture.state.clone());
        assert!(!restarted.add_launched_games(&processes, &profiles, &ignored));
        assert_eq!(fixture.state.game_icon_path("480"), Some(icon));
        assert_eq!(fixture.state.profiles().unwrap().len(), 1);
    }

    #[test]
    fn debounce_waits_for_a_stable_event_window() {
        let mut watcher = AchievementWatcher::new();
        let start = Instant::now();
        watcher
            .dirty
            .insert(PathBuf::from("/tmp/achievements.json"), start);
        assert!(
            watcher
                .due_paths(start + Duration::from_millis(100))
                .is_empty()
        );
        assert_eq!(
            watcher.due_paths(start + Duration::from_millis(500)),
            vec![PathBuf::from("/tmp/achievements.json")]
        );
    }

    #[test]
    fn atomic_replacement_in_the_watched_directory_affects_source() {
        let source = Path::new("/games/480/achievements.json");
        assert!(path_affects_source(source, source));
        assert!(path_affects_source(
            Path::new("/games/480/.achievements.json.tmp"),
            source
        ));
        assert!(path_affects_source(Path::new("/games/480"), source));
        assert!(!path_affects_source(
            Path::new("/games/481/achievements.json"),
            source
        ));
    }

    #[tokio::test]
    async fn an_absent_source_does_not_hold_back_the_others() {
        let fixture = crate::test_support::Fixture::new().await;
        let observer = Observer::new(fixture.state.clone());
        let path = |name: &str| fixture.root.path().join(name);
        std::fs::write(
            path("present.json"),
            r#"{"WIN": {"earned": true, "earned_time": 1700000000}}"#,
        )
        .unwrap();
        std::fs::write(path("broken.json"), "{").unwrap();
        for (app_id, other, unlocked) in [("480", "gone/a.json", 1), ("570", "broken.json", 0)] {
            let kind = krotrek_core::AchievementParserKind::GbeForkJson;
            let mut profile =
                krotrek_core::GameProfile::new(app_id, app_id, kind, path("present.json")).unwrap();
            profile.sources = [path("present.json"), path(other)]
                .map(|state_path| krotrek_core::AchievementSource {
                    kind,
                    state_path,
                    definition_path: None,
                })
                .to_vec();
            fixture
                .state
                .database()
                .lock()
                .unwrap()
                .upsert_profile(&profile)
                .unwrap();
            let stored = fixture
                .state
                .profiles()
                .unwrap()
                .into_iter()
                .find(|stored| stored.profile.id == profile.id)
                .unwrap();
            observer.reconcile_profile(&stored).await;
            let keys = fixture
                .state
                .database()
                .lock()
                .unwrap()
                .unlocked_achievement_keys(app_id)
                .unwrap();
            assert_eq!(keys.len(), unlocked, "{app_id}");
        }
    }

    #[test]
    fn only_an_absent_source_establishes_an_empty_baseline() {
        assert!(source_is_missing(&ParseError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "missing",
        ))));
        assert!(!source_is_missing(&ParseError::Io(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "denied",
        ))));
        assert!(!source_is_missing(&ParseError::InvalidJson(
            "partial write".into()
        )));
    }
}
