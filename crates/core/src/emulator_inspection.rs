//! Bounded, read-only inspection of game directories for emulator evidence.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, VecDeque};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Bound traversal when a game directory contains a large compatibility prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanLimits {
    pub max_depth: usize,
    pub max_entries: usize,
}

impl Default for ScanLimits {
    fn default() -> Self {
        Self {
            max_depth: 8,
            max_entries: 4096,
        }
    }
}

/// Emulator families recognized by read-only inspection.
#[derive(Debug, Clone, Copy, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EmulatorFamily {
    Goldberg,
    GbeFork,
    Codex,
    Rune,
    SmartSteamEmu,
    Ali213,
    Cpy,
    Tenoke,
    Empress,
    OnlineFix,
}

impl EmulatorFamily {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Goldberg => "goldberg",
            Self::GbeFork => "gbe_fork",
            Self::Codex => "codex",
            Self::Rune => "rune",
            Self::SmartSteamEmu => "smart_steam_emu",
            Self::Ali213 => "ali213",
            Self::Cpy => "cpy",
            Self::Tenoke => "tenoke",
            Self::Empress => "empress",
            Self::OnlineFix => "online_fix",
        }
    }
}

impl fmt::Display for EmulatorFamily {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A file found while inspecting a selected game root.
#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct DetectionEvidence {
    pub path: PathBuf,
    pub reason: String,
}

/// A concrete emulator candidate found below the selected game directory.
#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct DetectedTarget {
    pub family: EmulatorFamily,
    /// Canonical selected-root path.
    pub root: PathBuf,
    /// Directory containing the family-specific metadata file.
    pub config_dir: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dll_path: Option<PathBuf>,
    #[serde(default)]
    pub evidence: Vec<DetectionEvidence>,
}

/// Result of a bounded inspection; multiple candidates are reported together.
#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct TargetInspection {
    pub selected_root: PathBuf,
    pub candidates: Vec<DetectedTarget>,
    pub ambiguous: bool,
    pub truncated: bool,
    #[serde(default)]
    pub skipped_symlinks: Vec<PathBuf>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Error)]
pub enum InspectionError {
    #[error("could not inspect selected root {root}: {message}")]
    InvalidRoot { root: PathBuf, message: String },
    #[error("symlink is not accepted for `{0}`")]
    Symlink(PathBuf),
    #[error("I/O failed for `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

impl InspectionError {
    fn io(path: impl Into<PathBuf>, source: io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}

/// Inspect only `selected_root`, without following symlinks or walking beyond
/// the supplied limits.
pub fn inspect_target(
    selected_root: impl AsRef<Path>,
) -> Result<TargetInspection, InspectionError> {
    inspect_target_with_limits(selected_root, ScanLimits::default())
}

pub fn inspect_target_with_limits(
    selected_root: impl AsRef<Path>,
    limits: ScanLimits,
) -> Result<TargetInspection, InspectionError> {
    let selected_root = selected_root.as_ref();
    let metadata = fs::symlink_metadata(selected_root)
        .map_err(|error| InspectionError::io(selected_root, error))?;
    if metadata.file_type().is_symlink() {
        return Err(InspectionError::Symlink(selected_root.to_path_buf()));
    }
    if !metadata.is_dir() {
        return Err(InspectionError::InvalidRoot {
            root: selected_root.to_path_buf(),
            message: "selected root is not a directory".to_owned(),
        });
    }
    let root = selected_root
        .canonicalize()
        .map_err(|error| InspectionError::io(selected_root, error))?;
    let mut state = ScanState {
        root: root.clone(),
        entries_seen: 0,
        truncated: false,
        skipped_symlinks: Vec::new(),
        directories: Vec::new(),
        files: Vec::new(),
        warnings: Vec::new(),
    };
    let mut queue = VecDeque::from([(root.clone(), 0usize)]);
    while let Some((dir, depth)) = queue.pop_front() {
        state.directories.push(dir.clone());
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) => {
                state
                    .warnings_mut()
                    .push(format!("could not read {}: {error}", dir.display()));
                continue;
            }
        };
        for entry in entries {
            if state.entries_seen >= limits.max_entries {
                state.truncated = true;
                break;
            }
            state.entries_seen += 1;
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    state.warnings_mut().push(format!(
                        "could not inspect directory entry in {}: {error}",
                        dir.display()
                    ));
                    continue;
                }
            };
            let path = entry.path();
            let file_type = match entry.file_type() {
                Ok(file_type) => file_type,
                Err(error) => {
                    state
                        .warnings_mut()
                        .push(format!("could not inspect {}: {error}", path.display()));
                    continue;
                }
            };
            if file_type.is_symlink() {
                state.skipped_symlinks.push(path);
                continue;
            }
            if file_type.is_dir() {
                if depth < limits.max_depth {
                    queue.push_back((path, depth + 1));
                } else {
                    state.truncated = true;
                }
                continue;
            }
            if file_type.is_file() {
                state.files.push(path);
            }
        }
    }

    let mut candidates = detect_candidates(&state);
    candidates.sort_by(|left, right| {
        left.family
            .cmp(&right.family)
            .then_with(|| left.config_dir.cmp(&right.config_dir))
            .then_with(|| left.config_path.cmp(&right.config_path))
    });
    candidates.dedup_by(|left, right| {
        left.family == right.family
            && left.config_dir == right.config_dir
            && left.config_path == right.config_path
    });
    let mut warnings = state.warnings;
    if state.truncated {
        warnings.push(format!(
            "target scan bounded at depth {} and {} entries",
            limits.max_depth, limits.max_entries
        ));
    }
    Ok(TargetInspection {
        selected_root: root,
        ambiguous: candidates.len() > 1,
        candidates,
        truncated: state.truncated,
        skipped_symlinks: state.skipped_symlinks,
        warnings,
    })
}

struct ScanState {
    root: PathBuf,
    entries_seen: usize,
    truncated: bool,
    skipped_symlinks: Vec<PathBuf>,
    directories: Vec<PathBuf>,
    files: Vec<PathBuf>,
    // Kept as a side channel so scan warnings can be added while preserving a
    // compact public result shape.
    warnings: Vec<String>,
}

impl ScanState {
    fn warnings_mut(&mut self) -> &mut Vec<String> {
        &mut self.warnings
    }
}

fn detect_candidates(state: &ScanState) -> Vec<DetectedTarget> {
    let mut candidates = Vec::new();
    let file_set: BTreeSet<PathBuf> = state.files.iter().cloned().collect();

    for directory in &state.directories {
        let directory_name = directory
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let lower_name = directory_name.to_ascii_lowercase();
        for (family, label) in [
            (EmulatorFamily::SmartSteamEmu, "smartsteamemu"),
            (EmulatorFamily::Ali213, "ali213"),
            (EmulatorFamily::Cpy, "cpy"),
            (EmulatorFamily::Tenoke, "tenoke"),
            (EmulatorFamily::Empress, "empress"),
            (EmulatorFamily::OnlineFix, "onlinefix"),
        ] {
            if lower_name == label {
                candidates.push(DetectedTarget {
                    family,
                    root: state.root.clone(),
                    config_dir: directory.clone(),
                    config_path: first_file_with_family_marker(&file_set, directory, family),
                    dll_path: None,
                    evidence: vec![DetectionEvidence {
                        path: directory.clone(),
                        reason: format!("native {label} directory marker"),
                    }],
                });
            }
        }
    }

    for file in &state.files {
        let Some(name) = file.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        let parent = file.parent().unwrap_or(&state.root);

        if is_steam_api_name(&lower) {
            let settings = parent.join("steam_settings");
            if is_regular_dir(&settings) {
                let gbe = has_gbe_marker(&settings, &file_set);
                let family = if gbe {
                    EmulatorFamily::GbeFork
                } else {
                    EmulatorFamily::Goldberg
                };
                let mut evidence = vec![DetectionEvidence {
                    path: file.clone(),
                    reason: "Steam API DLL".to_owned(),
                }];
                evidence.push(DetectionEvidence {
                    path: settings.clone(),
                    reason: if gbe {
                        "GBE settings marker".to_owned()
                    } else {
                        "steam_settings beside Steam API DLL".to_owned()
                    },
                });
                candidates.push(DetectedTarget {
                    family,
                    root: state.root.clone(),
                    config_dir: settings.clone(),
                    config_path: regular_file_or_none(&settings.join("achievements.json")),
                    dll_path: Some(file.clone()),
                    evidence,
                });
            } else {
                // A replaced Steam API library can exist before any local
                // schema has been generated. Treat it as an unconfigured
                // Goldberg-compatible candidate; the dry-run still requires
                // explicit user selection before creating steam_settings.
                candidates.push(DetectedTarget {
                    family: EmulatorFamily::Goldberg,
                    root: state.root.clone(),
                    config_dir: settings,
                    config_path: None,
                    dll_path: Some(file.clone()),
                    evidence: vec![DetectionEvidence {
                        path: file.clone(),
                        reason: "Steam API DLL with no adjacent steam_settings (unconfigured Goldberg-compatible candidate)".to_owned(),
                    }],
                });
            }
        }

        if lower == "achievements.json"
            && parent.file_name().is_some_and(|value| {
                value
                    .to_string_lossy()
                    .eq_ignore_ascii_case("steam_settings")
            })
            && !candidates.iter().any(|candidate| {
                candidate.config_dir == parent
                    && matches!(
                        candidate.family,
                        EmulatorFamily::Goldberg | EmulatorFamily::GbeFork
                    )
            })
        {
            let family = if has_gbe_marker(parent, &file_set) {
                EmulatorFamily::GbeFork
            } else {
                EmulatorFamily::Goldberg
            };
            candidates.push(DetectedTarget {
                family,
                root: state.root.clone(),
                config_dir: parent.to_path_buf(),
                config_path: Some(file.clone()),
                dll_path: None,
                evidence: vec![DetectionEvidence {
                    path: file.clone(),
                    reason: "Goldberg-compatible achievements.json".to_owned(),
                }],
            });
        }

        let family_marker = family_from_marker_file(&lower);
        if let Some(family) = family_marker {
            candidates.push(DetectedTarget {
                family,
                root: state.root.clone(),
                config_dir: parent.to_path_buf(),
                config_path: Some(file.clone()),
                dll_path: if lower.ends_with(".dll") {
                    Some(file.clone())
                } else {
                    None
                },
                evidence: vec![DetectionEvidence {
                    path: file.clone(),
                    reason: "native emulator marker/configuration file".to_owned(),
                }],
            });
        }

        if lower == "steam_emu.ini" || lower == "steam_emu_config.ini" {
            let family = infer_codex_or_rune(file, parent);
            candidates.push(DetectedTarget {
                family,
                root: state.root.clone(),
                config_dir: parent.to_path_buf(),
                config_path: Some(file.clone()),
                dll_path: None,
                evidence: vec![DetectionEvidence {
                    path: file.clone(),
                    reason: format!("{} configuration", family),
                }],
            });
        }
    }
    candidates
}

fn is_steam_api_name(name: &str) -> bool {
    matches!(
        name,
        "steam_api.dll" | "steam_api64.dll" | "steam_api32.dll"
    )
}

fn is_regular_dir(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink())
        .unwrap_or(false)
}

fn regular_file_or_none(path: &Path) -> Option<PathBuf> {
    fs::symlink_metadata(path)
        .ok()
        .filter(|metadata| metadata.is_file() && !metadata.file_type().is_symlink())
        .map(|_| path.to_path_buf())
}

fn has_gbe_marker(settings: &Path, files: &BTreeSet<PathBuf>) -> bool {
    let settings_name = settings
        .file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if settings_name.contains("gbe") || settings_name.contains("gse") {
        return true;
    }
    files.iter().any(|path| {
        path.parent() == Some(settings)
            && path
                .file_name()
                .map(|name| {
                    matches!(
                        name.to_string_lossy().to_ascii_lowercase().as_str(),
                        "configs.app.ini"
                            | "configs.user.ini"
                            | "gbe.ini"
                            | "gbe_fork.ini"
                            | "gse.ini"
                    )
                })
                .unwrap_or(false)
    })
}

fn family_from_marker_file(name: &str) -> Option<EmulatorFamily> {
    if name == "smartsteamemu.ini"
        || name == "smartsteamemu.dll"
        || name == "smartsteamemu64.dll"
        || name == "smart_steam_emu.ini"
    {
        return Some(EmulatorFamily::SmartSteamEmu);
    }
    if name == "ali213.ini" || name == "ali213.dll" || name == "ali21364.dll" {
        return Some(EmulatorFamily::Ali213);
    }
    if name == "cpy.ini" || name == "cpy.dll" || name == "cpy64.dll" {
        return Some(EmulatorFamily::Cpy);
    }
    if name == "tenoke.ini"
        || name == "tenoke.dll"
        || name == "tenoke64.dll"
        || name == "steam_api_tenoke.dll"
        || name == "steam_api64_tenoke.dll"
    {
        return Some(EmulatorFamily::Tenoke);
    }
    if name == "empress.ini"
        || name == "empress.dll"
        || name == "empress64.dll"
        || name == "steam_api64_empress.dll"
    {
        return Some(EmulatorFamily::Empress);
    }
    if name == "onlinefix.ini"
        || name == "online-fix.ini"
        || name == "onlinefix.dll"
        || name == "onlinefix64.dll"
    {
        return Some(EmulatorFamily::OnlineFix);
    }
    None
}

fn first_file_with_family_marker(
    files: &BTreeSet<PathBuf>,
    directory: &Path,
    family: EmulatorFamily,
) -> Option<PathBuf> {
    files.iter().find_map(|path| {
        if path.parent() != Some(directory) {
            return None;
        }
        let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
        (family_from_marker_file(&name) == Some(family)).then_some(path.clone())
    })
}

fn infer_codex_or_rune(file: &Path, parent: &Path) -> EmulatorFamily {
    let path_text = file.to_string_lossy().to_ascii_lowercase();
    if path_text.contains("rune") || path_text.contains("/rune/") {
        return EmulatorFamily::Rune;
    }
    if path_text.contains("codex") || path_text.contains("/codex/") {
        return EmulatorFamily::Codex;
    }
    if let Ok(bytes) = fs::read(file) {
        let bounded = &bytes[..bytes.len().min(64 * 1024)];
        let text = String::from_utf8_lossy(bounded).to_ascii_lowercase();
        if text.contains("rune") {
            return EmulatorFamily::Rune;
        }
        if text.contains("codex") {
            return EmulatorFamily::Codex;
        }
    }
    if parent
        .file_name()
        .map(|name| name.to_string_lossy().eq_ignore_ascii_case("rune"))
        .unwrap_or(false)
    {
        EmulatorFamily::Rune
    } else {
        EmulatorFamily::Codex
    }
}
