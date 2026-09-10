//! Guided discovery of known offline-emulator save layouts.
//!
//! Discovery is deliberately explicit: callers pass roots selected by the
//! user, and this module only searches those roots.  It never inspects `$HOME`
//! or launcher directories on its own.  The daemon can present the returned
//! candidates for confirmation before turning one into a tracked profile.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::achievements::AchievementParser;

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
}

const MAX_DISCOVERY_DEPTH: usize = 16;

/// Scan one selected root.
pub fn discover_selected_root(root: &Path) -> io::Result<Vec<DiscoveredSource>> {
    let root = fs::canonicalize(root)?;
    if !root.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "selected discovery root is not a directory",
        ));
    }

    let mut found = Vec::new();
    walk_selected_root(&root, 0, &mut found);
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

/// Scan multiple selected roots.  A failed root is reported rather than
/// aborting discovery for all other roots.
pub fn discover_selected_roots(roots: &[PathBuf]) -> DiscoveryReport {
    let mut report = DiscoveryReport::default();
    let mut seen_paths = BTreeSet::new();
    for root in roots {
        match discover_selected_root(root) {
            Ok(sources) => {
                for source in sources {
                    let key = source.source.runtime_path.to_string_lossy().into_owned();
                    if seen_paths.insert(key) {
                        report.sources.push(source);
                    }
                }
            }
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

fn walk_selected_root(dir: &Path, depth: usize, found: &mut Vec<DiscoveredSource>) {
    if depth > MAX_DISCOVERY_DEPTH {
        return;
    }

    if let Some((parser, runtime_name, detection)) = known_layout(dir) {
        found.extend(scan_known_layout(dir, parser, runtime_name, detection));
        // Do not recurse into a known layout's app folders: their contents can
        // be large and no nested layout is meaningful there.
        return;
    }

    // A selected root can itself be the app-id directory.  This is useful
    // when a user picks a single save folder in a file chooser.
    if depth == 0 {
        if let Some(candidate) = direct_app_directory(dir) {
            found.extend(candidate);
        }
    }

    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        // Do not follow symlinked directories.  The selected-root boundary is
        // an important safety and predictability guarantee.
        if file_type.is_dir() {
            walk_selected_root(&entry.path(), depth + 1, found);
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
) -> Vec<DiscoveredSource> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut sources = Vec::new();
    for entry in entries.flatten() {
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
        if !is_regular_file(&runtime_path) {
            continue;
        }
        sources.push(DiscoveredSource {
            app_id,
            source: AchievementSource {
                parser,
                runtime_path,
                definition_path: None,
            },
            detection: detection.to_string(),
        });
    }
    sources
}

fn direct_app_directory(dir: &Path) -> Option<Vec<DiscoveredSource>> {
    let app_id = canonical_app_id(dir.file_name()?.to_string_lossy().as_ref())?;
    let file_name = dir.read_dir().ok()?.flatten().find_map(|entry| {
        let name = entry.file_name();
        if name
            .to_string_lossy()
            .eq_ignore_ascii_case("achievements.json")
            && is_regular_file(&entry.path())
        {
            Some((AchievementParser::GoldbergJson, entry.path()))
        } else if name
            .to_string_lossy()
            .eq_ignore_ascii_case("achievements.ini")
            && is_regular_file(&entry.path())
        {
            Some((AchievementParser::CodexIni, entry.path()))
        } else {
            None
        }
    })?;
    Some(vec![DiscoveredSource {
        app_id,
        source: AchievementSource {
            parser: file_name.0,
            runtime_path: file_name.1,
            definition_path: None,
        },
        detection: "selected app directory".to_string(),
    }])
}

fn is_regular_file(path: &Path) -> bool {
    fs::metadata(path)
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
}
