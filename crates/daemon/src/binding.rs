//! Short-lived process binding and one-time installation-folder fallback.

use crate::DaemonState;
use anyhow::{Result, anyhow};
use krotrek_core::Timestamp;
use krotrek_core::tracking::{
    ProcScanner, ProcessCandidate, faugus_executable_for_prefix, resolve_wine_drive_path,
};
use krotrek_core::{BindingMethod, GameProfile, ProcessMatcher};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tracing::{info, warn};
use uuid::Uuid;

const PROCESS_POLL: Duration = Duration::from_secs(10);
const MAX_FOLDER_DEPTH: usize = 8;
const MAX_FOLDER_ENTRIES: usize = 4096;

impl DaemonState {
    /// Discovery calls this for profiles it actually saw. An exact launcher
    /// mapping may appear minutes after the prefix, once the game launches.
    pub(crate) async fn bind_from_launcher_metadata(
        &self,
        ids: &std::collections::HashSet<Uuid>,
    ) -> Result<()> {
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
            return Ok(());
        };
        if ids.is_empty() {
            return Ok(());
        }
        let active_watches = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .binding_watches()?
            .into_iter()
            .filter(|(_, deadline, completed)| !completed && Timestamp::now() < *deadline)
            .map(|(id, _, _)| id)
            .collect::<std::collections::HashSet<_>>();
        let profiles = self.profiles()?;
        for stored in &profiles {
            let profile = &stored.profile;
            if !ids.contains(&profile.id)
                || active_watches.contains(&profile.id)
                || !profile.matchers.is_empty()
            {
                continue;
            }
            let Some((prefix, executable)) = choose_launcher_executable(&home, profile, &profiles)
            else {
                continue;
            };
            let mut matcher = matcher_from_file(&executable, profile);
            matcher.wine_prefix = Some(prefix);
            if self
                .db
                .lock()
                .map_err(|_| anyhow!("database lock is poisoned"))?
                .bind_profile_if_unbound(profile.id, &matcher, BindingMethod::FaugusLauncher)?
            {
                info!(profile_id = %profile.id, executable = %matcher.executable,
                    "bound game to exact launcher executable");
                self.notify_binding_complete(profile, &matcher, BindingMethod::FaugusLauncher)
                    .await;
            }
        }
        Ok(())
    }

    pub async fn run_binding_scheduler(self: Arc<Self>) -> Result<()> {
        let mut interval = tokio::time::interval(PROCESS_POLL);
        loop {
            let deadline_delay = self
                .db
                .lock()
                .ok()
                .and_then(|db| db.binding_watches().ok())
                .and_then(|watches| {
                    watches
                        .into_iter()
                        .filter(|(_, _, completed)| !completed)
                        .map(|(_, deadline, _)| deadline)
                        .min()
                })
                .map(|deadline| {
                    Duration::try_from(deadline - Timestamp::now())
                        .unwrap_or_default()
                        .max(Duration::from_millis(1))
                })
                .unwrap_or(PROCESS_POLL);
            let (scan_processes, reset_interval) = tokio::select! {
                _ = interval.tick() => (true, false),
                _ = self.binding_wakeup.notified() => (true, true),
                _ = self.folder_binding_wakeup.notified() => (false, false),
                _ = tokio::time::sleep(deadline_delay) => (true, true),
            };
            if reset_interval {
                interval.reset();
            }
            if let Err(error) = self.binding_tick(scan_processes).await {
                warn!(error = %error, "automatic executable binding pass failed");
            }
        }
    }

    async fn binding_tick(&self, scan_processes: bool) -> Result<()> {
        let watches = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .binding_watches()?;
        let profiles = self.profiles()?;
        let by_id = profiles
            .iter()
            .map(|stored| (stored.profile.id, &stored.profile))
            .collect::<HashMap<_, _>>();
        let now = Timestamp::now();
        let process_scan_enabled = self
            .config
            .read()
            .map_err(|_| anyhow!("configuration lock is poisoned"))?
            .process_scan_enabled;
        let needs_scan = scan_processes
            && process_scan_enabled
            && !self.is_paused()
            && watches.iter().any(|(id, deadline, completed)| {
                !completed
                    && now <= *deadline
                    && by_id
                        .get(id)
                        .is_some_and(|profile| profile.matchers.is_empty())
            });
        let candidates = if needs_scan {
            match ProcScanner::new().and_then(|scanner| scanner.scan_all()) {
                Ok(candidates) => candidates,
                Err(error) => {
                    warn!(error = %error, "could not scan processes for automatic binding");
                    Vec::new()
                }
            }
        } else {
            Vec::new()
        };

        let mut expired_ids = std::collections::HashSet::new();
        for (id, deadline, completed) in &watches {
            if *completed {
                continue;
            }
            let Some(profile) = by_id.get(id) else {
                continue;
            };
            if profile.matchers.is_empty() && now <= *deadline {
                let matcher = choose_process(profile, &profiles, &candidates)
                    .map(matcher_from_process)
                    .or_else(|| choose_prefixless_process(profile, &profiles, &candidates));
                if let Some(matcher) = matcher
                    && self
                        .db
                        .lock()
                        .map_err(|_| anyhow!("database lock is poisoned"))?
                        .bind_profile_if_unbound(*id, &matcher, BindingMethod::RunningProcess)?
                {
                    info!(profile_id = %id, executable = %matcher.executable,
                            "bound newly discovered game to running executable");
                    self.notify_binding_complete(profile, &matcher, BindingMethod::RunningProcess)
                        .await;
                }
            }
            if now >= *deadline
                || !self
                    .db
                    .lock()
                    .map_err(|_| anyhow!("database lock is poisoned"))?
                    .profile(*id)?
                    .is_some_and(|stored| stored.profile.matchers.is_empty())
            {
                self.db
                    .lock()
                    .map_err(|_| anyhow!("database lock is poisoned"))?
                    .complete_binding_watch(*id)?;
                if now >= *deadline {
                    expired_ids.insert(*id);
                }
            }
        }
        // Give the running-process watch its full chance before consulting
        // launcher-specific metadata, including for manual Discovery locations.
        self.bind_from_launcher_metadata(&expired_ids).await?;

        let watches = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .binding_watches()?;
        let active = watches
            .iter()
            .filter(|(_, deadline, done)| !done && now < *deadline)
            .map(|(id, _, _)| *id)
            .collect::<std::collections::HashSet<_>>();
        for stored in self.profiles()? {
            let profile = stored.profile;
            let Some(folder) = profile.game_install_path.clone() else {
                continue;
            };
            if !profile.matchers.is_empty()
                || profile.discovery_roots.is_empty()
                || active.contains(&profile.id)
            {
                continue;
            }
            let key = folder.canonicalize().unwrap_or_else(|_| folder.clone());
            if self
                .db
                .lock()
                .map_err(|_| anyhow!("database lock is poisoned"))?
                .folder_binding_attempted(profile.id, &key)?
            {
                continue;
            }
            let title = profile.display_name.clone();
            let scan_folder = folder.clone();
            let selected =
                tokio::task::spawn_blocking(move || choose_folder_executable(&scan_folder, &title))
                    .await?;
            let bound = {
                let mut db = self
                    .db
                    .lock()
                    .map_err(|_| anyhow!("database lock is poisoned"))?;
                // A path change or manual binding while the filesystem was scanned wins.
                let current = db.profile(profile.id)?;
                if current.as_ref().is_some_and(|stored| {
                    stored.profile.game_install_path.as_deref() == Some(folder.as_path())
                }) {
                    db.record_folder_binding_attempt(profile.id, &key)?;
                    if current.is_some_and(|stored| stored.profile.matchers.is_empty()) {
                        if let Some(path) = selected {
                            let matcher = matcher_from_file(&path, &profile);
                            db.bind_profile_if_unbound(
                                profile.id,
                                &matcher,
                                BindingMethod::InstallFolder,
                            )?
                            .then_some(matcher)
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            if let Some(matcher) = bound {
                info!(profile_id = %profile.id, executable = %matcher.executable,
                    "bound game to executable in install folder");
                self.notify_binding_complete(&profile, &matcher, BindingMethod::InstallFolder)
                    .await;
            }
        }
        Ok(())
    }

    pub async fn bind_profile_executable(&self, profile_id: &str, executable: &str) -> Result<()> {
        let id = Uuid::parse_str(profile_id)?;
        let stored = self
            .db
            .lock()
            .map_err(|_| anyhow!("database lock is poisoned"))?
            .profile(id)?
            .ok_or_else(|| anyhow!("library game does not exist"))?;
        let folder = stored
            .profile
            .game_install_path
            .as_deref()
            .ok_or_else(|| anyhow!("save a game install folder first"))?;
        let selected = validate_selected_executable(folder, Path::new(executable))?;
        let matcher = matcher_from_file(&selected, &stored.profile);
        {
            let mut db = self
                .db
                .lock()
                .map_err(|_| anyhow!("database lock is poisoned"))?;
            let current = db
                .profile(id)?
                .ok_or_else(|| anyhow!("library game does not exist"))?;
            if current.profile.game_install_path != stored.profile.game_install_path {
                return Err(anyhow!(
                    "game install folder changed; choose the executable again"
                ));
            }
            db.replace_profile_matcher(id, &matcher, BindingMethod::ChosenExecutable)?;
        }
        self.notify_binding_complete(&stored.profile, &matcher, BindingMethod::ChosenExecutable)
            .await;
        Ok(())
    }
}

fn validate_selected_executable(folder: &Path, executable: &Path) -> Result<PathBuf> {
    let root = folder.canonicalize()?;
    if !root.is_dir() {
        return Err(anyhow!("game install folder is not a directory"));
    }
    let selected = executable.canonicalize()?;
    if !selected.starts_with(&root)
        || !selected.is_file()
        || !selected
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return Err(anyhow!(
            "choose an .exe inside the saved game install folder"
        ));
    }
    Ok(selected)
}

fn choose_process<'a>(
    profile: &GameProfile,
    all_profiles: &[krotrek_core::StoredProfile],
    candidates: &'a [ProcessCandidate],
) -> Option<&'a ProcessCandidate> {
    let matching = candidates
        .iter()
        .filter(|candidate| {
            candidate
                .executable_name
                .to_ascii_lowercase()
                .ends_with(".exe")
                && !is_helper(&candidate.executable_name)
                && candidate.wine_prefix.as_ref().is_some_and(|prefix| {
                    profile
                        .discovery_roots
                        .iter()
                        .any(|root| path_equal(prefix, root))
                })
        })
        .collect::<Vec<_>>();
    // Wine may expose multiple PIDs for the same executable. Treat these as
    // one candidate when deciding whether the choice is ambiguous.
    let mut distinct = Vec::new();
    for candidate in matching {
        if !distinct.iter().any(|other: &&ProcessCandidate| {
            path_equal(&other.executable_path, &candidate.executable_path)
        }) {
            distinct.push(candidate);
        }
    }
    let title = profile.display_name.trim();
    let placeholder = title
        .strip_prefix("Steam ")
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()));
    let names = (!placeholder)
        .then_some(title)
        .into_iter()
        .chain(
            profile
                .discovery_roots
                .iter()
                .filter(|root| prefix_is_exclusive(root, all_profiles))
                .filter_map(|root| root.file_name().and_then(|name| name.to_str())),
        )
        .map(name_key)
        .filter(|key| !key.is_empty())
        .collect::<Vec<_>>();
    let named = distinct
        .iter()
        .copied()
        .filter(|candidate| names.contains(&name_key(&candidate.executable_name)))
        .collect::<Vec<_>>();
    if named.len() == 1 {
        return Some(named[0]);
    }
    if named.len() > 1 || distinct.len() != 1 {
        return None;
    }
    let exclusive = distinct[0].wine_prefix.as_ref().is_some_and(|prefix| {
        profile
            .discovery_roots
            .iter()
            .any(|root| path_equal(prefix, root) && prefix_is_exclusive(root, all_profiles))
    });
    exclusive.then_some(distinct[0])
}

/// Select one game executable from running-process evidence when /proc hides
/// WINEPREFIX. A direct Wine process resolves through the discovered prefix's
/// drive links. During prefix setup, a unique absolute .exe launch argument
/// can also identify the game before its Wine process appears.
fn choose_prefixless_process(
    profile: &GameProfile,
    all_profiles: &[krotrek_core::StoredProfile],
    candidates: &[ProcessCandidate],
) -> Option<ProcessMatcher> {
    let title = profile.display_name.trim();
    let placeholder = title
        .strip_prefix("Steam ")
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()));
    let title_key = (!placeholder).then(|| name_key(title));
    let mut found = Vec::<(PathBuf, PathBuf)>::new();
    for prefix in &profile.discovery_roots {
        if !prefix_is_exclusive(prefix, all_profiles) {
            continue;
        }
        let prefix_key = prefix
            .file_name()
            .map(|name| name_key(&name.to_string_lossy()));
        let unique_prefix_name = prefix_key.as_ref().is_some_and(|key| {
            all_profiles
                .iter()
                .filter(|stored| {
                    stored.profile.discovery_roots.iter().any(|root| {
                        root.file_name()
                            .is_some_and(|name| name_key(&name.to_string_lossy()) == *key)
                    })
                })
                .count()
                == 1
        });
        for candidate in candidates {
            let key = name_key(&candidate.executable_name);
            if key.is_empty()
                || !candidate.is_wine
                || candidate.wine_prefix.is_some()
                || is_helper(&candidate.executable_name)
                || !candidate
                    .executable_name
                    .to_ascii_lowercase()
                    .ends_with(".exe")
                || (prefix_key.as_ref() != Some(&key) && title_key.as_ref() != Some(&key))
            {
                continue;
            }
            let direct_game = candidate
                .command_line
                .first()
                .is_some_and(|first| path_equal(Path::new(first), &candidate.executable_path));
            let launch_argument = unique_prefix_name
                && prefix_key.as_ref() == Some(&key)
                && candidate.executable_path.is_absolute()
                && candidate
                    .command_line
                    .iter()
                    .any(|argument| path_equal(Path::new(argument), &candidate.executable_path));
            let resolved = direct_game
                .then(|| resolve_wine_drive_path(&candidate.executable_path, prefix))
                .flatten()
                .or_else(|| launch_argument.then(|| candidate.executable_path.clone()));
            let Some(path) = resolved.and_then(|path| fs::canonicalize(path).ok()) else {
                continue;
            };
            if !path.is_file()
                || !path.file_name().is_some_and(|name| {
                    name.to_string_lossy()
                        .eq_ignore_ascii_case(&candidate.executable_name)
                })
            {
                continue;
            }
            if !found.iter().any(|(earlier_prefix, earlier_path)| {
                path_equal(earlier_prefix, prefix) && earlier_path == &path
            }) {
                found.push((prefix.clone(), path));
            }
        }
    }
    let (prefix, path) = found.pop()?;
    if !found.is_empty() {
        return None;
    }
    Some(ProcessMatcher {
        executable: path.file_name()?.to_string_lossy().into_owned(),
        path_prefix: path.parent().map(Path::to_path_buf),
        wine_prefix: Some(prefix),
        command_line_suffix: None,
    })
}

fn prefix_is_exclusive(prefix: &Path, all_profiles: &[krotrek_core::StoredProfile]) -> bool {
    all_profiles
        .iter()
        .filter(|stored| {
            stored
                .profile
                .discovery_roots
                .iter()
                .any(|root| path_equal(prefix, root))
        })
        .count()
        == 1
}

fn choose_launcher_executable(
    home: &Path,
    profile: &GameProfile,
    all_profiles: &[krotrek_core::StoredProfile],
) -> Option<(PathBuf, PathBuf)> {
    let mut selected: Option<(PathBuf, PathBuf)> = None;
    for prefix in &profile.discovery_roots {
        if !prefix_is_exclusive(prefix, all_profiles) {
            continue;
        }
        let Some(executable) = faugus_executable_for_prefix(home, prefix) else {
            continue;
        };
        if selected
            .as_ref()
            .is_some_and(|(_, earlier)| earlier != &executable)
        {
            return None;
        }
        selected = Some((prefix.clone(), executable));
    }
    selected
}

fn matcher_from_process(candidate: &ProcessCandidate) -> ProcessMatcher {
    ProcessMatcher {
        executable: candidate.executable_name.clone(),
        path_prefix: candidate
            .executable_path
            .is_absolute()
            .then(|| candidate.executable_path.parent().map(Path::to_path_buf))
            .flatten(),
        wine_prefix: candidate.wine_prefix.clone(),
        command_line_suffix: None,
    }
}

fn matcher_from_file(path: &Path, profile: &GameProfile) -> ProcessMatcher {
    ProcessMatcher {
        executable: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        path_prefix: path.parent().map(Path::to_path_buf),
        wine_prefix: (profile.discovery_roots.len() == 1)
            .then(|| profile.discovery_roots[0].clone()),
        command_line_suffix: None,
    }
}

fn choose_folder_executable(folder: &Path, title: &str) -> Option<PathBuf> {
    if fs::symlink_metadata(folder).ok()?.file_type().is_symlink() {
        return None;
    }
    let root = folder.canonicalize().ok()?;
    if !root.is_dir() {
        return None;
    }
    let mut queue = VecDeque::from([(root.clone(), 0usize)]);
    let mut files = Vec::new();
    let mut entries = 0usize;
    while let Some((dir, depth)) = queue.pop_front() {
        let listing = fs::read_dir(&dir).ok()?;
        for entry in listing {
            let entry = entry.ok()?;
            entries += 1;
            if entries > MAX_FOLDER_ENTRIES {
                return None;
            }
            let kind = entry.file_type().ok()?;
            if kind.is_symlink() {
                continue;
            }
            let path = entry.path();
            if kind.is_dir() {
                if depth < MAX_FOLDER_DEPTH {
                    queue.push_back((path, depth + 1));
                } else {
                    return None;
                }
            } else if kind.is_file()
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                && !is_helper(&path.file_name()?.to_string_lossy())
            {
                files.push((path, depth));
            }
        }
    }
    let title_key = name_key(title);
    let folder_key = name_key(&root.file_name()?.to_string_lossy());
    let mut named = files
        .iter()
        .filter(|(path, _)| {
            path.file_name().is_some_and(|name| {
                let key = name_key(&name.to_string_lossy());
                (!title_key.is_empty() && key == title_key) || key == folder_key
            })
        })
        .collect::<Vec<_>>();
    named.sort_by_key(|(_, depth)| *depth);
    if let Some(first) = named.first() {
        if named.len() == 1 || named[1].1 > first.1 {
            return Some(first.0.clone());
        }
        return None;
    }
    (files.len() == 1).then(|| files[0].0.clone())
}

fn is_helper(name: &str) -> bool {
    let key = name_key(name);
    matches!(
        key.as_str(),
        "explorer"
            | "services"
            | "rpcss"
            | "plugplay"
            | "svchost"
            | "conhost"
            | "wineboot"
            | "winedevice"
            | "start"
            | "steam"
            | "launcher"
            | "setup"
            | "install"
            | "uninstall"
            | "dxsetup"
    ) || key.ends_with("launcher")
        || key.starts_with("unins")
        || key.starts_with("vcredist")
        || key.starts_with("unitycrashhandler")
        || key.starts_with("crashreporter")
}

fn name_key(value: &str) -> String {
    let value = if value.to_ascii_lowercase().ends_with(".exe") {
        &value[..value.len() - 4]
    } else {
        value
    };
    value
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn path_equal(left: &Path, right: &Path) -> bool {
    let left_text = left.to_string_lossy().replace('\\', "/");
    let right_text = right.to_string_lossy().replace('\\', "/");
    left_text
        .trim_end_matches('/')
        .eq_ignore_ascii_case(right_text.trim_end_matches('/'))
        || fs::canonicalize(left)
            .ok()
            .zip(fs::canonicalize(right).ok())
            .is_some_and(|(left, right)| left == right)
}

#[cfg(test)]
mod tests {
    use super::*;
    use krotrek_core::tracking::ProcessIdentity;
    use krotrek_core::{AchievementParserKind, StoredProfile};
    use std::os::unix::fs::symlink;
    use tempfile::tempdir;

    fn profile(name: &str, prefix: &Path) -> GameProfile {
        let mut profile = GameProfile::new(
            "480",
            name,
            AchievementParserKind::GoldbergJson,
            prefix.join("state.json"),
        )
        .unwrap();
        profile.discovery_roots.push(prefix.to_path_buf());
        profile
    }

    fn candidate(pid: u32, name: &str, prefix: &Path) -> ProcessCandidate {
        ProcessCandidate {
            identity: ProcessIdentity {
                boot_id: "boot".into(),
                pid,
                start_ticks: 1,
            },
            host_executable_path: PathBuf::from("/usr/bin/wine"),
            executable_path: PathBuf::from(format!("/games/{name}")),
            executable_name: name.into(),
            command_line: vec![name.into()],
            command_line_suffix: String::new(),
            wine_prefix: Some(prefix.to_path_buf()),
            is_wine: true,
            steam_app_id: None,
        }
    }

    #[test]
    fn process_selection_requires_clear_prefix_match() {
        let prefix = Path::new("/prefix/game");
        let game = profile("Example Game", prefix);
        let profiles = vec![StoredProfile {
            profile: game.clone(),
            initial_scan_done: false,
        }];
        let helper = candidate(1, "services.exe", prefix);
        let game_process = candidate(2, "ExampleGame.exe", prefix);
        let unrelated = candidate(3, "ExampleGame.exe", Path::new("/prefix/other"));
        assert_eq!(
            choose_process(
                &game,
                &profiles,
                &[helper.clone(), game_process.clone(), unrelated]
            )
            .map(|candidate| candidate.identity.pid),
            Some(2)
        );
        assert!(choose_process(&game, &profiles, &[helper]).is_none());
        assert!(
            choose_process(
                &game,
                &profiles,
                &[
                    candidate(2, "One.exe", prefix),
                    candidate(3, "Two.exe", prefix)
                ]
            )
            .is_none()
        );
        let second = StoredProfile {
            profile: profile("Another Game", prefix),
            initial_scan_done: false,
        };
        assert!(
            choose_process(
                &game,
                &[profiles[0].clone(), second],
                &[candidate(4, "Unrelated.exe", prefix)]
            )
            .is_none()
        );
        assert!(
            choose_process(
                &game,
                &[
                    profiles[0].clone(),
                    StoredProfile {
                        profile: profile("Another Game", prefix),
                        initial_scan_done: false,
                    },
                ],
                &[candidate(5, "game.exe", prefix)]
            )
            .is_none()
        );
    }

    #[test]
    fn first_watch_uses_unique_game_executable_without_launcher_metadata() {
        let root = tempdir().unwrap();
        let prefix = root.path().join("Faugus/deadcells");
        let folder = root.path().join("Games/Dead Cells");
        let executable = folder.join("deadcells.exe");
        fs::create_dir_all(prefix.join("dosdevices")).unwrap();
        fs::create_dir_all(&folder).unwrap();
        fs::write(&executable, "").unwrap();
        symlink(root.path(), prefix.join("dosdevices/s:")).unwrap();
        let game = profile("Steam 588650", &prefix);
        let profiles = vec![StoredProfile {
            profile: game.clone(),
            initial_scan_done: false,
        }];
        let mut wrapper = candidate(1, "deadcells.exe", &prefix);
        wrapper.host_executable_path = PathBuf::from("python3");
        wrapper.executable_path = executable.clone();
        wrapper.command_line = vec![
            "python3".into(),
            "umu-run".into(),
            executable.to_string_lossy().into_owned(),
        ];
        wrapper.wine_prefix = None;
        assert!(choose_process(&game, &profiles, &[wrapper.clone()]).is_none());
        let selected = choose_prefixless_process(&game, &profiles, &[wrapper.clone()]).unwrap();
        assert_eq!(selected.executable, "deadcells.exe");
        assert_eq!(selected.path_prefix, Some(folder.clone()));
        assert_eq!(selected.wine_prefix, Some(prefix.clone()));

        let mut actual = wrapper.clone();
        actual.identity.pid = 2;
        actual.host_executable_path = PathBuf::from("deadcells.exe");
        actual.executable_path = PathBuf::from("S:\\Games\\Dead Cells\\deadcells.exe");
        actual.command_line = vec![actual.executable_path.to_string_lossy().into_owned()];
        assert_eq!(
            choose_prefixless_process(&game, &profiles, &[wrapper.clone(), actual.clone()]),
            Some(selected.clone())
        );
        let tracking_matcher = krotrek_core::tracking::ProcessMatcher {
            executable_name: selected.executable.clone(),
            executable_path: None,
            path_prefix: selected.path_prefix.clone(),
            command_line_suffix: None,
            wine_prefix: selected.wine_prefix.clone(),
        };
        assert!(tracking_matcher.matches(&actual).is_some());
        assert!(tracking_matcher.matches(&wrapper).is_none());

        let other = root.path().join("Other/deadcells.exe");
        fs::create_dir_all(other.parent().unwrap()).unwrap();
        fs::write(&other, "").unwrap();
        let mut ambiguous = wrapper.clone();
        ambiguous.executable_path = other.clone();
        ambiguous.command_line = vec!["python3".into(), other.to_string_lossy().into_owned()];
        assert!(
            choose_prefixless_process(&game, &profiles, &[wrapper.clone(), ambiguous]).is_none()
        );
        let duplicate = StoredProfile {
            profile: profile("Steam 1", &root.path().join("Another/deadcells")),
            initial_scan_done: false,
        };
        assert!(
            choose_prefixless_process(&game, &[profiles[0].clone(), duplicate], &[wrapper])
                .is_none()
        );
    }

    #[test]
    fn folder_selection_is_bounded_and_conservative() {
        let root = tempdir().unwrap();
        let folder = root.path().join("Example Game");
        fs::create_dir_all(folder.join("bin")).unwrap();
        fs::write(folder.join("setup.exe"), "").unwrap();
        fs::write(folder.join("bin/ExampleGame.EXE"), "").unwrap();
        assert_eq!(
            choose_folder_executable(&folder, "Example Game"),
            Some(folder.join("bin/ExampleGame.EXE"))
        );
        fs::write(folder.join("bin/Other.exe"), "").unwrap();
        assert_eq!(
            choose_folder_executable(&folder, "Example Game"),
            Some(folder.join("bin/ExampleGame.EXE"))
        );
        fs::write(folder.join("bin/Example Game.exe"), "").unwrap();
        assert!(choose_folder_executable(&folder, "Example Game").is_none());
        symlink(root.path(), folder.join("outside")).unwrap();
        assert!(choose_folder_executable(&folder, "Example Game").is_none());
    }

    #[test]
    fn folder_search_skips_symlinks_and_rejects_truncated_tree() {
        let root = tempdir().unwrap();
        let folder = root.path().join("game");
        let outside = root.path().join("outside.exe");
        fs::create_dir_all(&folder).unwrap();
        fs::write(&outside, "").unwrap();
        symlink(&outside, folder.join("game.exe")).unwrap();
        assert!(choose_folder_executable(&folder, "game").is_none());
        let mut deep = folder.clone();
        for _ in 0..=MAX_FOLDER_DEPTH {
            deep = deep.join("nested");
            fs::create_dir(&deep).unwrap();
        }
        assert!(choose_folder_executable(&folder, "game").is_none());
    }

    #[test]
    fn manual_selection_must_remain_inside_saved_folder() {
        let root = tempdir().unwrap();
        let folder = root.path().join("game");
        let nested = folder.join("bin");
        fs::create_dir_all(&nested).unwrap();
        let selected = nested.join("play.exe");
        fs::write(&selected, "").unwrap();
        assert_eq!(
            validate_selected_executable(&folder, &selected).unwrap(),
            selected
        );
        let outside = root.path().join("outside.exe");
        fs::write(&outside, "").unwrap();
        assert!(validate_selected_executable(&folder, &outside).is_err());
        symlink(&outside, nested.join("escape.exe")).unwrap();
        assert!(validate_selected_executable(&folder, &nested.join("escape.exe")).is_err());
    }

    #[test]
    fn exact_launcher_mapping_does_not_require_running_process() {
        let home = tempdir().unwrap();
        let prefix = home.path().join("Faugus/deadcells");
        let executable = home.path().join("Games/Dead Cells/deadcells.exe");
        fs::create_dir_all(&prefix).unwrap();
        fs::create_dir_all(executable.parent().unwrap()).unwrap();
        fs::write(&executable, "").unwrap();
        let config = home.path().join(".config/faugus-launcher/games.json");
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        fs::write(
            &config,
            serde_json::json!([
                {"prefix": prefix, "path": executable}
            ])
            .to_string(),
        )
        .unwrap();
        let game = profile("Steam 588650", &prefix);
        let profiles = vec![StoredProfile {
            profile: game.clone(),
            initial_scan_done: false,
        }];
        assert_eq!(
            choose_launcher_executable(home.path(), &game, &profiles),
            Some((prefix.clone(), executable.clone()))
        );
        let shared = StoredProfile {
            profile: profile("Other Game", &prefix),
            initial_scan_done: false,
        };
        assert!(
            choose_launcher_executable(home.path(), &game, &[profiles[0].clone(), shared])
                .is_none()
        );
    }
}
