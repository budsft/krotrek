//! Guided discovery of known offline-emulator save layouts.
//!
//! Discovery is deliberately explicit: callers pass roots selected by the
//! user, and this module only searches those roots.  It never inspects `$HOME`
//! or launcher directories on its own.  The daemon can present the returned
//! candidates for confirmation before turning one into a tracked profile.

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use super::achievements::{AchievementParser, read_bounded_regular_bytes};
use super::process::ProcessCandidate;
use super::steam;

/// Alias used by discovery/profile code when it only needs the parser kind.
pub type ParserKind = AchievementParser;

/// A runtime source attached to a confirmed game profile.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AchievementSource {
    pub parser: AchievementParser,
    pub runtime_path: PathBuf,
    /// Definition files are always supplied by the user; discovery never
    /// guesses or generates one.
    pub definition_path: Option<PathBuf>,
}

/// One source found below a user-selected root.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DiscoveredSource {
    /// Canonical decimal Steam app id (for example, `480`, never `000480`).
    pub app_id: String,
    pub source: AchievementSource,
    /// Human-readable reason for the candidate picker.
    pub detection: String,
    /// False when a known emulator app directory exists but its runtime state
    /// file has not been created yet. The observer can still watch the parent.
    #[serde(default = "default_true")]
    pub runtime_exists: bool,
    /// The Wine/Proton prefix that produced this runtime source when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix_path: Option<PathBuf>,
}

fn default_true() -> bool {
    true
}

/// A root that could not be scanned.  Other selected roots remain useful.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DiscoveryIssue {
    pub root: PathBuf,
    pub error: String,
}

/// Result of scanning all user-selected roots.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct DiscoveryReport {
    pub sources: Vec<DiscoveredSource>,
    pub issues: Vec<DiscoveryIssue>,
    /// Canonical roots inspected after resolving a selected game folder to
    /// related Wine/Proton prefixes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub searched_roots: Vec<PathBuf>,
    #[serde(default)]
    pub directories_examined: usize,
    #[serde(default)]
    pub truncated: bool,
}

const MAX_DISCOVERY_DEPTH: usize = 16;
const MAX_DISCOVERY_ENTRIES: usize = 20_000;

#[derive(Default)]
struct WalkBudget {
    entries: usize,
    directories: usize,
    truncated: bool,
}

impl WalkBudget {
    fn visit_entry(&mut self) -> bool {
        if self.entries >= MAX_DISCOVERY_ENTRIES {
            self.truncated = true;
            return false;
        }
        self.entries += 1;
        true
    }
}

/// Scan one selected root.
pub fn discover_selected_root(root: &Path) -> io::Result<Vec<DiscoveredSource>> {
    let root = fs::canonicalize(root)?;
    if !root.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "selected discovery root is not a directory",
        ));
    }

    let (mut found, _) = discover_canonical_root(&root);
    found.sort_by(|left, right| {
        left.app_id
            .cmp(&right.app_id)
            .then_with(|| left.source.runtime_path.cmp(&right.source.runtime_path))
    });
    found.dedup_by(|left, right| {
        left.app_id == right.app_id && left.source.runtime_path == right.source.runtime_path
    });
    Ok(found)
}

fn discover_canonical_root(root: &Path) -> (Vec<DiscoveredSource>, WalkBudget) {
    let mut found = Vec::new();
    let mut budget = WalkBudget::default();
    walk_selected_root(root, 0, &mut found, &mut budget);
    (found, budget)
}

/// Scan multiple selected roots.  A failed root is reported rather than
/// aborting discovery for all other roots.
pub fn discover_selected_roots(roots: &[PathBuf]) -> DiscoveryReport {
    let mut report = DiscoveryReport::default();
    let mut seen_paths = BTreeSet::new();
    for root in roots {
        match fs::canonicalize(root) {
            Ok(canonical) if canonical.is_dir() => {
                if let Err(error) = fs::read_dir(&canonical) {
                    report.issues.push(DiscoveryIssue {
                        root: root.clone(),
                        error: error.to_string(),
                    });
                    continue;
                }
                let (sources, budget) = discover_canonical_root(&canonical);
                report.searched_roots.push(canonical);
                report.directories_examined += budget.directories;
                report.truncated |= budget.truncated;
                for source in sources {
                    let key = source.source.runtime_path.to_string_lossy().into_owned();
                    if seen_paths.insert(key) {
                        report.sources.push(source);
                    }
                }
            }
            Ok(_) => report.issues.push(DiscoveryIssue {
                root: root.clone(),
                error: "selected discovery root is not a directory".to_owned(),
            }),
            Err(error) => report.issues.push(DiscoveryIssue {
                root: root.clone(),
                error: error.to_string(),
            }),
        }
    }
    report.sources.sort_by(|left, right| {
        left.app_id
            .cmp(&right.app_id)
            .then_with(|| left.source.runtime_path.cmp(&right.source.runtime_path))
    });
    report
}

/// Resolve a user-selected game or prefix folder and scan its related runtime
/// state locations. Running Wine processes provide a launcher-independent
/// prefix signal. When the game is stopped, small launcher adapters may map a
/// game installation back to its prefix; Faugus is currently supported.
pub fn discover_selected_context(
    selected: &Path,
    candidates: &[ProcessCandidate],
) -> DiscoveryReport {
    let home = env::var_os("HOME").map(PathBuf::from);
    discover_selected_context_with_home(selected, candidates, home.as_deref())
}

fn discover_selected_context_with_home(
    selected: &Path,
    candidates: &[ProcessCandidate],
    home: Option<&Path>,
) -> DiscoveryReport {
    let selected = match fs::canonicalize(selected) {
        Ok(path) if path.is_dir() => path,
        Ok(_) => {
            return DiscoveryReport {
                issues: vec![DiscoveryIssue {
                    root: selected.to_path_buf(),
                    error: "selected discovery root is not a directory".to_owned(),
                }],
                ..DiscoveryReport::default()
            };
        }
        Err(error) => {
            return DiscoveryReport {
                issues: vec![DiscoveryIssue {
                    root: selected.to_path_buf(),
                    error: error.to_string(),
                }],
                ..DiscoveryReport::default()
            };
        }
    };

    let mut roots = vec![selected.clone()];
    if let Some(prefix) = wine_prefix_ancestor(&selected) {
        push_unique_path(&mut roots, prefix);
    }
    for candidate in candidates {
        let Some(prefix) = candidate.wine_prefix.as_deref() else {
            continue;
        };
        if path_is_within(&candidate.executable_path, &selected)
            && let Some(prefix) = canonical_wine_prefix(prefix)
        {
            push_unique_path(&mut roots, prefix);
        }
    }
    if let Some(home) = home {
        for prefix in faugus_prefixes_for_selection(home, &selected) {
            push_unique_path(&mut roots, prefix);
        }
    }

    let mut report = DiscoveryReport::default();
    for root in roots {
        report.searched_roots.push(root.clone());
        if looks_like_wine_prefix(&root) {
            let mut budget = WalkBudget::default();
            let sources = discover_wine_prefix_bounded(&root, &mut budget);
            report.directories_examined += budget.directories;
            report.truncated |= budget.truncated;
            report.sources.extend(sources);
        } else {
            let (sources, budget) = discover_canonical_root(&root);
            report.directories_examined += budget.directories;
            report.truncated |= budget.truncated;
            report.sources.extend(sources);
        }
    }
    report.sources.sort_by(|left, right| {
        left.app_id
            .cmp(&right.app_id)
            .then_with(|| left.source.runtime_path.cmp(&right.source.runtime_path))
    });
    report.sources.dedup_by(|left, right| {
        left.app_id == right.app_id && left.source.runtime_path == right.source.runtime_path
    });
    report
}

fn wine_prefix_ancestor(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .find(|ancestor| looks_like_wine_prefix(ancestor))
        .map(Path::to_path_buf)
}

fn canonical_wine_prefix(path: &Path) -> Option<PathBuf> {
    let path = fs::canonicalize(path).ok()?;
    looks_like_wine_prefix(&path).then_some(path)
}

fn looks_like_wine_prefix(path: &Path) -> bool {
    path.join("drive_c").is_dir()
        && (path.join("system.reg").is_file()
            || path.join("user.reg").is_file()
            || path.join("dosdevices").is_dir())
}

fn path_is_within(path: &Path, root: &Path) -> bool {
    fs::canonicalize(path)
        .map(|path| path.starts_with(root))
        .unwrap_or_else(|_| path.starts_with(root))
}

fn push_unique_path(paths: &mut Vec<PathBuf>, path: PathBuf) {
    if !paths.iter().any(|existing| existing == &path) {
        paths.push(path);
    }
}

#[derive(Deserialize)]
struct FaugusGame {
    path: PathBuf,
    prefix: PathBuf,
}

const FAUGUS_GAME_FILES: &[&str] = &[
    ".local/share/faugus-launcher/games.json",
    ".config/faugus-launcher/games.json",
    ".var/app/io.github.Faugus.faugus-launcher/data/faugus-launcher/games.json",
    ".var/app/io.github.Faugus.faugus-launcher/config/faugus-launcher/games.json",
];

/// Return the one launcher-configured executable for an exact Wine prefix.
/// Conflicting launcher records are ambiguous and cannot be auto-bound.
pub fn faugus_executable_for_prefix(home: &Path, prefix: &Path) -> Option<PathBuf> {
    let prefix = fs::canonicalize(prefix).ok()?;
    let mut selected = None;
    for relative in FAUGUS_GAME_FILES {
        let Ok(bytes) = fs::read(home.join(relative)) else {
            continue;
        };
        let Ok(games) = serde_json::from_slice::<Vec<FaugusGame>>(&bytes) else {
            continue;
        };
        for game in games {
            if fs::canonicalize(&game.prefix).ok().as_deref() != Some(prefix.as_path()) {
                continue;
            }
            let Ok(path) = fs::canonicalize(&game.path) else {
                continue;
            };
            if !path.is_file()
                || !path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
            {
                continue;
            }
            if selected.as_ref().is_some_and(|existing| existing != &path) {
                return None;
            }
            selected = Some(path);
        }
    }
    selected
}

fn faugus_prefixes_for_selection(home: &Path, selected: &Path) -> Vec<PathBuf> {
    let mut prefixes = Vec::new();
    for relative in FAUGUS_GAME_FILES {
        let Ok(bytes) = fs::read(home.join(relative)) else {
            continue;
        };
        let Ok(games) = serde_json::from_slice::<Vec<FaugusGame>>(&bytes) else {
            continue;
        };
        for game in games {
            if path_is_within(&game.path, selected)
                && let Some(prefix) = canonical_wine_prefix(&game.prefix)
            {
                push_unique_path(&mut prefixes, prefix);
            }
        }
    }
    prefixes
}

fn safe_prefix_dir(prefix: &Path, path: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(prefix) else {
        return false;
    };
    let mut current = prefix.to_path_buf();
    for component in relative.components() {
        current.push(component);
        let Ok(metadata) = fs::symlink_metadata(&current) else {
            return false;
        };
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return false;
        }
    }
    true
}

#[cfg(test)]
fn discover_wine_prefix(prefix: &Path) -> Vec<DiscoveredSource> {
    let mut budget = WalkBudget::default();
    discover_wine_prefix_bounded(prefix, &mut budget)
}

fn discover_wine_prefix_bounded(prefix: &Path, budget: &mut WalkBudget) -> Vec<DiscoveredSource> {
    let users = prefix.join("drive_c/users");
    if !safe_prefix_dir(prefix, &users) {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(users) else {
        return Vec::new();
    };
    budget.directories += 1;
    let mut found = Vec::new();
    for entry in entries.flatten() {
        if !budget.visit_entry() {
            break;
        }
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let user = entry.path();
        for base in [user.join("AppData/Roaming"), user.join("AppData/Local")] {
            if safe_prefix_dir(prefix, &base) {
                found.extend(scan_custom_json_layouts(&base, budget));
            }
        }
        for layout in [
            user.join("AppData/Roaming/Goldberg SteamEmu Saves"),
            user.join("AppData/Roaming/GSE Saves"),
            user.join("AppData/Local/Goldberg SteamEmu Saves"),
            user.join("AppData/Local/GSE Saves"),
            user.join("Documents/Steam/CODEX"),
            user.join("Documents/Steam/RUNE"),
        ] {
            if !safe_prefix_dir(prefix, &layout) {
                continue;
            }
            let Some((parser, runtime_name, detection)) = known_layout(&layout) else {
                continue;
            };
            found.extend(scan_known_layout(
                &layout,
                parser,
                runtime_name,
                detection,
                budget,
            ));
        }
    }
    for source in &mut found {
        source.prefix_path = Some(prefix.to_path_buf());
    }
    found
}

fn scan_custom_json_layouts(base: &Path, budget: &mut WalkBudget) -> Vec<DiscoveredSource> {
    let Ok(roots) = fs::read_dir(base) else {
        return Vec::new();
    };
    budget.directories += 1;
    let mut sources = Vec::new();
    for root in roots.flatten() {
        if !budget.visit_entry() {
            break;
        }
        if !root.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let root = root.path();
        if known_layout(&root).is_some() {
            continue;
        }
        let Ok(apps) = fs::read_dir(&root) else {
            continue;
        };
        budget.directories += 1;
        for app in apps.flatten() {
            if !budget.visit_entry() {
                break;
            }
            if !app.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let Some(app_id) = canonical_app_id(app.file_name().to_string_lossy().as_ref()) else {
                continue;
            };
            let runtime_path = app.path().join("achievements.json");
            if !is_regular_file(&runtime_path) {
                continue;
            }
            sources.push(DiscoveredSource {
                app_id,
                source: AchievementSource {
                    parser: AchievementParser::GbeForkJson,
                    runtime_path,
                    definition_path: None,
                },
                detection: "custom GBE-compatible save root".to_owned(),
                runtime_exists: true,
                prefix_path: None,
            });
        }
    }
    sources
}

fn walk_selected_root(
    dir: &Path,
    depth: usize,
    found: &mut Vec<DiscoveredSource>,
    budget: &mut WalkBudget,
) {
    if depth > MAX_DISCOVERY_DEPTH || budget.entries >= MAX_DISCOVERY_ENTRIES {
        budget.truncated = true;
        return;
    }
    budget.directories += 1;

    if looks_like_wine_prefix(dir) {
        found.extend(discover_wine_prefix_bounded(dir, budget));
        return;
    }

    if is_steam_stats_dir(dir) {
        found.extend(scan_steam_stats(dir, budget));
        return;
    }

    if let Some((parser, runtime_name, detection)) = known_layout(dir) {
        found.extend(scan_known_layout(
            dir,
            parser,
            runtime_name,
            detection,
            budget,
        ));
        // Do not recurse into a known layout's app folders: their contents can
        // be large and no nested layout is meaningful there.
        return;
    }

    // A selected root can itself be the app-id directory.  This is useful
    // when a user picks a single save folder in a file chooser.
    if depth == 0
        && let Some(candidate) = direct_app_directory(dir, budget)
    {
        found.extend(candidate);
    }

    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if !budget.visit_entry() {
            break;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        // Do not follow symlinked directories.  The selected-root boundary is
        // an important safety and predictability guarantee.
        if file_type.is_dir() {
            walk_selected_root(&entry.path(), depth + 1, found, budget);
        }
    }
}

fn known_layout(dir: &Path) -> Option<(AchievementParser, &'static str, &'static str)> {
    let name = dir.file_name()?.to_string_lossy();
    if name.eq_ignore_ascii_case("Goldberg SteamEmu Saves") {
        return Some((
            AchievementParser::GoldbergJson,
            "achievements.json",
            "Goldberg SteamEmu Saves",
        ));
    }
    if name.eq_ignore_ascii_case("GSE Saves") {
        return Some((
            AchievementParser::GbeForkJson,
            "achievements.json",
            "GSE Saves",
        ));
    }
    if name.eq_ignore_ascii_case("CODEX") && parent_named(dir, "Steam") {
        return Some((
            AchievementParser::CodexIni,
            "achievements.ini",
            "Steam/CODEX",
        ));
    }
    if name.eq_ignore_ascii_case("RUNE") && parent_named(dir, "Steam") {
        return Some((AchievementParser::RuneIni, "achievements.ini", "Steam/RUNE"));
    }
    None
}

/// The Steam client's `appcache/stats`, which holds the official per-account
/// achievement state of every game played through Steam.
fn is_steam_stats_dir(dir: &Path) -> bool {
    dir.file_name()
        .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("stats"))
        && parent_named(dir, "appcache")
}

/// Choose one `UserGameStats_<account>_<appid>.bin` per AppID: the account
/// Steam marks as most recently signed in when it has a file for the game,
/// otherwise the most recently written file.
fn scan_steam_stats(dir: &Path, budget: &mut WalkBudget) -> Vec<DiscoveredSource> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    budget.directories += 1;
    let mut by_app: BTreeMap<u64, Vec<(u64, PathBuf, SystemTime)>> = BTreeMap::new();
    for entry in entries.flatten() {
        if !budget.visit_entry() {
            break;
        }
        // `DirEntry` metadata does not follow symlinks.
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let Some((account, app_id)) = entry
            .file_name()
            .to_str()
            .and_then(steam::parse_user_stats_file_name)
        else {
            continue;
        };
        let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        by_app
            .entry(app_id)
            .or_default()
            .push((account, entry.path(), modified));
    }
    if by_app.is_empty() {
        return Vec::new();
    }
    let preferred = dir
        .parent()
        .and_then(Path::parent)
        .and_then(|steam_root| {
            read_bounded_regular_bytes(&steam_root.join("config/loginusers.vdf")).ok()
        })
        .and_then(|bytes| steam::most_recent_account_id(&String::from_utf8_lossy(&bytes)));
    by_app
        .into_iter()
        .filter_map(|(app_id, files)| {
            let (_, runtime_path, _) = files
                .iter()
                .find(|(account, _, _)| Some(*account) == preferred)
                .or_else(|| {
                    files.iter().max_by(|left, right| {
                        left.2.cmp(&right.2).then_with(|| right.1.cmp(&left.1))
                    })
                })?;
            Some(DiscoveredSource {
                app_id: app_id.to_string(),
                source: AchievementSource {
                    parser: AchievementParser::SteamStats,
                    runtime_path: runtime_path.clone(),
                    definition_path: None,
                },
                detection: "Steam appcache/stats".to_owned(),
                runtime_exists: true,
                prefix_path: None,
            })
        })
        .collect()
}

fn parent_named(path: &Path, expected: &str) -> bool {
    path.parent()
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().eq_ignore_ascii_case(expected))
        .unwrap_or(false)
}

fn scan_known_layout(
    dir: &Path,
    parser: AchievementParser,
    runtime_name: &str,
    detection: &str,
    budget: &mut WalkBudget,
) -> Vec<DiscoveredSource> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    budget.directories += 1;
    let mut sources = Vec::new();
    for entry in entries.flatten() {
        if !budget.visit_entry() {
            break;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let app_dir = entry.path();
        let Some(app_id) = canonical_app_id(entry.file_name().to_string_lossy().as_ref()) else {
            continue;
        };
        let runtime_path = app_dir.join(runtime_name);
        sources.push(DiscoveredSource {
            app_id,
            source: AchievementSource {
                parser,
                runtime_path: runtime_path.clone(),
                definition_path: None,
            },
            detection: detection.to_string(),
            runtime_exists: is_regular_file(&runtime_path),
            prefix_path: None,
        });
    }
    sources
}

fn direct_app_directory(dir: &Path, budget: &mut WalkBudget) -> Option<Vec<DiscoveredSource>> {
    let app_id = canonical_app_id(dir.file_name()?.to_string_lossy().as_ref())?;
    let mut file_name = None;
    for entry in dir.read_dir().ok()?.flatten() {
        if !budget.visit_entry() {
            break;
        }
        let name = entry.file_name();
        if name
            .to_string_lossy()
            .eq_ignore_ascii_case("achievements.json")
            && is_regular_file(&entry.path())
        {
            file_name = Some((AchievementParser::GoldbergJson, entry.path()));
            break;
        }
        if name
            .to_string_lossy()
            .eq_ignore_ascii_case("achievements.ini")
            && is_regular_file(&entry.path())
        {
            file_name = Some((AchievementParser::CodexIni, entry.path()));
            break;
        }
    }
    let file_name = file_name?;
    Some(vec![DiscoveredSource {
        app_id,
        source: AchievementSource {
            parser: file_name.0,
            runtime_path: file_name.1,
            definition_path: None,
        },
        detection: "selected app directory".to_string(),
        runtime_exists: true,
        prefix_path: None,
    }])
}

fn is_regular_file(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|metadata| metadata.is_file())
        .unwrap_or(false)
}

fn canonical_app_id(value: &str) -> Option<String> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let id = value.parse::<u64>().ok()?;
    if id == 0 {
        return None;
    }
    Some(id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root() -> PathBuf {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("krotrek-discovery-{}-{suffix}", std::process::id()))
    }

    fn touch(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "{}\n").unwrap();
    }

    #[test]
    fn discovers_only_known_layouts_below_selected_root() {
        let root = temp_root();
        touch(&root.join("Goldberg SteamEmu Saves/000480/achievements.json"));
        touch(&root.join("GSE Saves/999/achievements.json"));
        touch(&root.join("Steam/CODEX/480/achievements.ini"));
        touch(&root.join("Steam/RUNE/481/achievements.ini"));
        touch(&root.join("random/482/achievements.json"));

        let found = discover_selected_root(&root).unwrap();
        assert_eq!(found.len(), 4);
        assert!(found.iter().any(|source| {
            source.app_id == "480"
                && source.source.parser == AchievementParser::GoldbergJson
                && source
                    .source
                    .runtime_path
                    .ends_with("Goldberg SteamEmu Saves/000480/achievements.json")
        }));
        assert!(found.iter().any(|source| {
            source.app_id == "480" && source.source.parser == AchievementParser::CodexIni
        }));
        assert!(found.iter().any(|source| {
            source.app_id == "999" && source.source.parser == AchievementParser::GbeForkJson
        }));
        assert!(!found.iter().any(|source| source.app_id == "482"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn supports_selecting_one_app_folder_and_reports_bad_roots() {
        let root = temp_root().join("GSE Saves/480");
        touch(&root.join("achievements.json"));
        let found = discover_selected_root(&root).unwrap();
        assert_eq!(found[0].app_id, "480");
        assert_eq!(found[0].detection, "selected app directory");

        let report = discover_selected_roots(&[root.clone(), root.join("missing")]);
        assert_eq!(report.sources.len(), 1);
        assert_eq!(report.issues.len(), 1);
        fs::remove_dir_all(root.ancestors().nth(2).unwrap()).unwrap();
    }

    #[test]
    fn discovers_runtime_state_inside_a_wine_prefix() {
        let prefix = temp_root();
        touch(&prefix.join("system.reg"));
        touch(
            &prefix
                .join("drive_c/users/steamuser/AppData/Roaming/GSE Saves/000480/achievements.json"),
        );

        let found = discover_wine_prefix(&prefix);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].app_id, "480");
        assert_eq!(found[0].source.parser, AchievementParser::GbeForkJson);
        fs::remove_dir_all(prefix).unwrap();
    }

    #[test]
    fn offers_known_prefix_source_before_runtime_file_exists() {
        let prefix = temp_root();
        touch(&prefix.join("system.reg"));
        fs::create_dir_all(prefix.join("drive_c/users/steamuser/AppData/Roaming/GSE Saves/588650"))
            .unwrap();

        let found = discover_wine_prefix(&prefix);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].app_id, "588650");
        assert!(!found[0].runtime_exists);
        assert!(
            found[0]
                .source
                .runtime_path
                .ends_with("GSE Saves/588650/achievements.json")
        );
        fs::remove_dir_all(prefix).unwrap();
    }

    #[test]
    fn discovers_risk_of_rain_returns_from_gse_runtime_without_game_schema() {
        let container = temp_root();
        let prefix = container.join("risk-of-rain-returns");
        touch(&prefix.join("system.reg"));
        touch(
            &prefix.join(
                "drive_c/users/steamuser/AppData/Roaming/GSE Saves/1337520/achievements.json",
            ),
        );

        let report = discover_selected_roots(std::slice::from_ref(&container));
        assert!(report.issues.is_empty());
        assert!(!report.truncated);
        let source = report
            .sources
            .iter()
            .find(|source| source.app_id == "1337520")
            .unwrap();
        assert_eq!(source.source.parser, AchievementParser::GbeForkJson);
        assert_eq!(source.prefix_path.as_deref(), Some(prefix.as_path()));
        assert!(source.runtime_exists);
        fs::remove_dir_all(container).unwrap();
    }

    #[test]
    fn prefix_scan_does_not_follow_a_symlinked_save_root() {
        let prefix = temp_root();
        let outside = temp_root();
        touch(&prefix.join("system.reg"));
        fs::create_dir_all(prefix.join("drive_c/users/steamuser/AppData")).unwrap();
        touch(&outside.join("GSE Saves/480/achievements.json"));
        std::os::unix::fs::symlink(
            &outside,
            prefix.join("drive_c/users/steamuser/AppData/Roaming"),
        )
        .unwrap();

        let report = discover_selected_roots(std::slice::from_ref(&prefix));
        assert!(report.sources.is_empty());
        fs::remove_dir_all(prefix).unwrap();
        fs::remove_dir_all(outside).unwrap();
    }

    #[test]
    fn prefix_appid_enumeration_respects_the_shared_entry_budget() {
        let prefix = temp_root();
        touch(&prefix.join("system.reg"));
        touch(
            &prefix.join("drive_c/users/steamuser/AppData/Roaming/GSE Saves/480/achievements.json"),
        );
        let mut budget = WalkBudget {
            entries: MAX_DISCOVERY_ENTRIES - 1,
            ..WalkBudget::default()
        };
        let found = discover_wine_prefix_bounded(&prefix, &mut budget);
        assert!(found.is_empty());
        assert!(budget.truncated);
        assert_eq!(budget.entries, MAX_DISCOVERY_ENTRIES);
        fs::remove_dir_all(prefix).unwrap();
    }

    #[test]
    fn resolves_faugus_game_folder_to_its_prefix() {
        let home = temp_root();
        let game_dir = home.join("Games/Example Game");
        let executable = game_dir.join("example.exe");
        let prefix = home.join("Faugus/example");
        touch(&executable);
        touch(&prefix.join("system.reg"));
        fs::create_dir_all(prefix.join("drive_c")).unwrap();
        let data_dir = home.join(".var/app/io.github.Faugus.faugus-launcher/data/faugus-launcher");
        fs::create_dir_all(&data_dir).unwrap();
        fs::write(
            data_dir.join("games.json"),
            serde_json::to_vec(&serde_json::json!([{
                "path": executable,
                "prefix": prefix,
            }]))
            .unwrap(),
        )
        .unwrap();

        let found = faugus_prefixes_for_selection(&home, &game_dir);
        assert_eq!(found, vec![fs::canonicalize(&prefix).unwrap()]);

        fs::create_dir_all(prefix.join("drive_c/users/steamuser/AppData/Roaming/GSE Saves/588650"))
            .unwrap();
        let report = discover_selected_context_with_home(&game_dir, &[], Some(&home));
        assert_eq!(report.sources.len(), 1);
        assert_eq!(report.sources[0].app_id, "588650");
        assert!(!report.sources[0].runtime_exists);
        assert!(
            report
                .searched_roots
                .contains(&fs::canonicalize(&prefix).unwrap())
        );
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn steam_stats_choose_the_most_recent_login_or_newest_file() {
        let root = temp_root();
        let stats = root.join("Steam/appcache/stats");
        let write_at = |name: &str, seconds: u64| {
            let path = stats.join(name);
            touch(&path);
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(seconds))
                .unwrap();
            path
        };
        let first_480 = write_at("UserGameStats_1_480.bin", 2_000);
        let second_480 = write_at("UserGameStats_2_480.bin", 1_000);
        let only_570 = write_at("UserGameStats_1_570.bin", 1_000);
        write_at("UserGameStatsSchema_480.bin", 1_000);
        write_at("UserGameStats_1_0.bin", 1_000);

        let paths = |found: &[DiscoveredSource]| {
            found
                .iter()
                .map(|source| {
                    assert_eq!(source.source.parser, AchievementParser::SteamStats);
                    (source.app_id.clone(), source.source.runtime_path.clone())
                })
                .collect::<Vec<_>>()
        };
        let canonical = |path: &Path| fs::canonicalize(path).unwrap();

        // Without loginusers.vdf, the newest file wins.
        let found = discover_selected_root(&root).unwrap();
        assert_eq!(
            paths(&found),
            [
                ("480".to_owned(), canonical(&first_480)),
                ("570".to_owned(), canonical(&only_570)),
            ]
        );

        // The most recent login wins where it has a file for the game.
        let login_users = root.join("Steam/config/loginusers.vdf");
        fs::create_dir_all(login_users.parent().unwrap()).unwrap();
        fs::write(
            &login_users,
            "\"users\" { \"76561197960265730\" { \"MostRecent\" \"1\" } }",
        )
        .unwrap();
        let found = discover_selected_root(&stats).unwrap();
        assert_eq!(
            paths(&found),
            [
                ("480".to_owned(), canonical(&second_480)),
                ("570".to_owned(), canonical(&only_570)),
            ]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn faugus_mapping_resolves_one_exact_executable_per_prefix() {
        let home = temp_root();
        let prefix = home.join("Faugus/deadcells");
        let game = home.join("Games/Dead Cells/deadcells.exe");
        touch(&prefix.join("system.reg"));
        touch(&game);
        let config = home.join(".config/faugus-launcher/games.json");
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        fs::write(
            &config,
            serde_json::json!([
                {"prefix": prefix, "path": game}
            ])
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            faugus_executable_for_prefix(&home, &prefix),
            Some(fs::canonicalize(&game).unwrap())
        );
        assert!(faugus_executable_for_prefix(&home, &home.join("other")).is_none());
        let other = home.join("Games/Dead Cells/other.exe");
        touch(&other);
        fs::write(
            &config,
            serde_json::json!([
                {"prefix": prefix, "path": game},
                {"prefix": prefix, "path": other}
            ])
            .to_string(),
        )
        .unwrap();
        assert!(faugus_executable_for_prefix(&home, &prefix).is_none());
        fs::remove_dir_all(home).unwrap();
    }
}
