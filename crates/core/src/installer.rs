//! Safe, dry-runnable achievement metadata installers.
//!
//! This module deliberately does not know how a catalog was fetched.  The
//! catalog crate can implement [`AchievementCatalogView`] (or convert to
//! [`InstallCatalog`]) and use the same writer for every front end.  Keeping
//! the installer input small also makes it possible to regenerate files from
//! a catalog while the network is unavailable.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

/// Directory traversal is intentionally conservative.  A user may point the
/// setup page at a game directory containing a large compatibility prefix;
/// installers must not turn that into an unbounded scan.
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

/// Emulator families known to the setup workflow.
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

    pub const fn has_verified_writer(self) -> bool {
        matches!(
            self,
            Self::Goldberg | Self::GbeFork | Self::Codex | Self::Rune
        )
    }
}

impl fmt::Display for EmulatorFamily {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A durable icon supplied by the catalog layer.
///
/// `sha256` is checked against `local_path` before it is copied.  An empty
/// hash is accepted for callers that have not persisted one yet; the actual
/// hash is then used for the generated filename and report.
#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct InstallAsset {
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub mime_type: String,
    #[serde(default)]
    pub size: u64,
    pub local_path: PathBuf,
}

/// The subset of catalog metadata required by an emulator writer.
#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct InstallAchievement {
    pub api_name: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub unlocked_icon: Option<InstallAsset>,
    #[serde(default)]
    pub locked_icon: Option<InstallAsset>,
}

/// A catalog adapter that can be used directly by the installer.
#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct InstallCatalog {
    pub app_id: String,
    pub achievements: Vec<InstallAchievement>,
}

/// Adapter implemented by the catalog module once its richer metadata types
/// are available.  Returning owned entries avoids coupling this module to
/// optional rarity/source fields and keeps adapter implementations simple.
pub trait AchievementCatalogView {
    fn app_id(&self) -> &str;
    fn install_achievements(&self) -> Vec<InstallAchievement>;
}

impl AchievementCatalogView for InstallCatalog {
    fn app_id(&self) -> &str {
        &self.app_id
    }

    fn install_achievements(&self) -> Vec<InstallAchievement> {
        self.achievements.clone()
    }
}

// The catalog module keeps asset fields optional until an image has been
// downloaded and persisted.  Only persisted assets can be installed, so the
// adapter drops an URL-only reference and preserves the durable path/hash
// fields for the writer.
impl AchievementCatalogView for crate::catalog::AchievementCatalog {
    fn app_id(&self) -> &str {
        &self.app_id
    }

    fn install_achievements(&self) -> Vec<InstallAchievement> {
        self.achievements
            .iter()
            .map(|entry| InstallAchievement {
                api_name: entry.api_name.clone(),
                display_name: entry
                    .display_name
                    .clone()
                    .unwrap_or_else(|| entry.api_name.clone()),
                description: entry.description.clone().unwrap_or_default(),
                hidden: entry.hidden,
                unlocked_icon: entry.unlocked_asset.as_ref().and_then(install_asset),
                locked_icon: entry.locked_asset.as_ref().and_then(install_asset),
            })
            .collect()
    }
}

fn install_asset(asset: &crate::catalog::AchievementAssetRef) -> Option<InstallAsset> {
    Some(InstallAsset {
        sha256: asset.sha256.clone().unwrap_or_default(),
        mime_type: asset.mime_type.clone().unwrap_or_default(),
        size: asset
            .local_path
            .as_ref()
            .and_then(|path| fs::metadata(path).ok())
            .map(|metadata| metadata.len())
            .unwrap_or_default(),
        local_path: asset.local_path.clone()?,
    })
}

/// A file found while inspecting a selected game root.
#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct DetectionEvidence {
    pub path: PathBuf,
    pub reason: String,
}

/// A concrete candidate.  The UI should pass an explicitly selected candidate
/// to [`plan_install`] when inspection reports more than one candidate.
#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct DetectedTarget {
    pub family: EmulatorFamily,
    /// Canonical selected-root path used as the write boundary.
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

impl DetectedTarget {
    pub fn new(
        family: EmulatorFamily,
        root: impl Into<PathBuf>,
        config_dir: impl Into<PathBuf>,
    ) -> Self {
        Self {
            family,
            root: root.into(),
            config_dir: config_dir.into(),
            config_path: None,
            dll_path: None,
            evidence: Vec::new(),
        }
    }

    pub fn supported_writer(&self) -> bool {
        self.family.has_verified_writer()
    }
}

/// Result of a bounded inspection.  `ambiguous` is explicit so a UI can show
/// the candidates and ask the user to choose without treating detection as a
/// failed operation.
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

impl TargetInspection {
    pub fn selected(&self) -> Result<&DetectedTarget, InstallerError> {
        if self.candidates.is_empty() {
            return Err(InstallerError::NoTarget {
                root: self.selected_root.clone(),
            });
        }
        if self.ambiguous {
            return Err(InstallerError::AmbiguousTarget {
                candidates: self.candidates.clone(),
            });
        }
        Ok(&self.candidates[0])
    }
}

/// A file that will be replaced or created by an install.
#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct PlannedWrite {
    pub path: PathBuf,
    pub purpose: String,
    pub byte_length: u64,
    pub sha256: String,
    pub existed: bool,
    /// Hash of the file observed while planning, or `None` when the path did
    /// not exist. Apply refuses to overwrite a different concurrent edit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_sha256: Option<String>,
    /// Contents are kept only for the apply step and omitted from JSON shown
    /// to the UI.  A plan is therefore safe to serialize for a preview, but a
    /// deserialized preview must be regenerated before applying.
    #[serde(skip)]
    pub(crate) contents: Vec<u8>,
}

/// A complete dry-run install plan.
#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct InstallPlan {
    pub app_id: String,
    pub family: EmulatorFamily,
    pub target_root: PathBuf,
    pub config_dir: PathBuf,
    pub writes: Vec<PlannedWrite>,
    pub degraded: bool,
    #[serde(default)]
    pub warnings: Vec<String>,
}

impl InstallPlan {
    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.writes.iter().map(|write| write.path.as_path())
    }
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct BackupEntry {
    pub original_path: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup_path: Option<PathBuf>,
    pub existed: bool,
    pub byte_length: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct BackupManifest {
    pub created_at: String,
    pub target_root: PathBuf,
    pub app_id: String,
    pub family: EmulatorFamily,
    pub entries: Vec<BackupEntry>,
}

#[derive(Debug, Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct InstallReport {
    pub app_id: String,
    pub family: EmulatorFamily,
    pub target_root: PathBuf,
    pub backup_path: PathBuf,
    pub written_files: Vec<PathBuf>,
    pub degraded: bool,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Error)]
pub enum InstallerError {
    #[error("could not inspect selected root {root}: {message}")]
    InvalidRoot { root: PathBuf, message: String },
    #[error("no supported emulator target was found below {root}")]
    NoTarget { root: PathBuf },
    #[error("multiple emulator targets were found: {candidates:?}")]
    AmbiguousTarget { candidates: Vec<DetectedTarget> },
    #[error("{family} has no verified native achievement writer")]
    UnsupportedFamily { family: EmulatorFamily },
    #[error("catalog app id `{catalog}` does not match target app id `{target}`")]
    AppIdMismatch { catalog: String, target: String },
    #[error("catalog is invalid: {0}")]
    InvalidCatalog(String),
    #[error("unsafe path `{path}`: {message}")]
    UnsafePath { path: PathBuf, message: String },
    #[error("symlink is not accepted for `{0}`")]
    Symlink(PathBuf),
    #[error("non-regular file is not accepted for `{0}`")]
    NonRegular(PathBuf),
    #[error("JSON metadata file `{path}` is invalid: {message}")]
    InvalidJson { path: PathBuf, message: String },
    #[error("INI metadata file `{path}` is invalid: {message}")]
    InvalidIni { path: PathBuf, message: String },
    #[error("I/O failed for `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("backup failed: {0}")]
    Backup(String),
    #[error("install failed: {operation}; rollback failed: {rollback}")]
    Rollback { operation: String, rollback: String },
    #[error("install failed: {0}")]
    Install(String),
}

impl InstallerError {
    fn io(path: impl Into<PathBuf>, source: io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}

/// Inspect only `selected_root`, without following symlinks or walking beyond
/// the supplied limits.
pub fn inspect_target(selected_root: impl AsRef<Path>) -> Result<TargetInspection, InstallerError> {
    inspect_target_with_limits(selected_root, ScanLimits::default())
}

pub fn inspect_target_with_limits(
    selected_root: impl AsRef<Path>,
    limits: ScanLimits,
) -> Result<TargetInspection, InstallerError> {
    let selected_root = selected_root.as_ref();
    let metadata = fs::symlink_metadata(selected_root)
        .map_err(|error| InstallerError::io(selected_root, error))?;
    if metadata.file_type().is_symlink() {
        return Err(InstallerError::Symlink(selected_root.to_path_buf()));
    }
    if !metadata.is_dir() {
        return Err(InstallerError::InvalidRoot {
            root: selected_root.to_path_buf(),
            message: "selected root is not a directory".to_owned(),
        });
    }
    let root = selected_root
        .canonicalize()
        .map_err(|error| InstallerError::io(selected_root, error))?;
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

/// Build a dry-run plan.  No target file or backup is changed by this call.
pub fn plan_install<C: AchievementCatalogView>(
    catalog: &C,
    target: &DetectedTarget,
) -> Result<InstallPlan, InstallerError> {
    let root = canonical_existing_directory(&target.root)?;
    if !target.family.has_verified_writer() {
        return Err(InstallerError::UnsupportedFamily {
            family: target.family,
        });
    }
    let config_dir = canonical_existing_or_new_directory(&root, &target.config_dir)?;
    let catalog_app_id = canonical_app_id(catalog.app_id())?;
    let mut entries = catalog.install_achievements();
    validate_catalog(&catalog_app_id, &mut entries)?;

    let normalized_target = DetectedTarget {
        root: root.clone(),
        config_dir: config_dir.clone(),
        config_path: target.config_path.clone(),
        dll_path: target.dll_path.clone(),
        family: target.family,
        evidence: target.evidence.clone(),
    };

    match target.family {
        EmulatorFamily::Goldberg | EmulatorFamily::GbeFork => {
            plan_goldberg(&catalog_app_id, &entries, &normalized_target)
        }
        EmulatorFamily::Codex | EmulatorFamily::Rune => {
            plan_codex(&catalog_app_id, &entries, &normalized_target)
        }
        _ => Err(InstallerError::UnsupportedFamily {
            family: target.family,
        }),
    }
}

/// Apply a previously generated plan.  The plan must not have been produced
/// from a deserialized preview because serialized plans intentionally omit
/// file contents; such a plan fails before touching the target.
pub fn apply_install(plan: &InstallPlan) -> Result<InstallReport, InstallerError> {
    if plan
        .writes
        .iter()
        .any(|write| write.contents.is_empty() && write.byte_length > 0)
    {
        return Err(InstallerError::Install(
            "install plan has no staged contents; regenerate the dry-run plan".to_owned(),
        ));
    }
    let root = canonical_existing_directory(&plan.target_root)?;
    let config_dir = canonical_existing_or_new_directory(&root, &plan.config_dir)?;
    for write in &plan.writes {
        validate_descendant_path(&root, &write.path, true)?;
        validate_destination_for_write(&write.path)?;
        validate_write_precondition(write)?;
    }
    let backup = create_backup(plan, &root, &config_dir)?;
    let mut written = Vec::new();
    let mut operation = String::new();
    let result = (|| {
        for write in &plan.writes {
            operation = format!("write {}", write.path.display());
            validate_write_precondition(write)?;
            atomic_write(&write.path, &write.contents)?;
            written.push(write.path.clone());
        }
        Ok::<(), InstallerError>(())
    })();
    if let Err(error) = result {
        match restore_backup(plan, &backup) {
            Ok(()) => {
                return Err(InstallerError::Install(format!(
                    "{operation}: {error}; original files restored from {}",
                    backup.path.display()
                )))
            }
            Err(rollback) => {
                return Err(InstallerError::Rollback {
                    operation: format!("{operation}: {error}"),
                    rollback: rollback.to_string(),
                })
            }
        }
    }
    Ok(InstallReport {
        app_id: plan.app_id.clone(),
        family: plan.family,
        target_root: root,
        backup_path: backup.path,
        written_files: written,
        degraded: plan.degraded,
        warnings: plan.warnings.clone(),
    })
}

struct CreatedBackup {
    path: PathBuf,
    manifest: BackupManifest,
}

fn validate_catalog(
    app_id: &str,
    entries: &mut [InstallAchievement],
) -> Result<(), InstallerError> {
    let mut names = BTreeSet::new();
    for entry in entries.iter_mut() {
        entry.api_name = entry.api_name.trim().to_owned();
        if entry.api_name.is_empty() {
            return Err(InstallerError::InvalidCatalog(
                "achievement API names must not be empty".to_owned(),
            ));
        }
        if entry.api_name.contains('/') || entry.api_name.contains('\\') {
            return Err(InstallerError::InvalidCatalog(format!(
                "achievement API name `{}` contains a path separator",
                entry.api_name
            )));
        }
        let key = entry.api_name.to_ascii_lowercase();
        if !names.insert(key) {
            return Err(InstallerError::InvalidCatalog(format!(
                "duplicate achievement API name `{}`",
                entry.api_name
            )));
        }
        // Keep catalog-provided size as a hint only.  The actual bytes are
        // checked while constructing the plan so stale metadata cannot cause
        // an incorrect copy or report.
        let _ = app_id;
    }
    Ok(())
}

fn canonical_app_id(value: &str) -> Result<String, InstallerError> {
    let value = value.trim();
    if value.is_empty()
        || value == "0"
        || !value.bytes().all(|byte| byte.is_ascii_digit())
        || (value.len() > 1 && value.starts_with('0'))
    {
        return Err(InstallerError::InvalidCatalog(format!(
            "invalid Steam app id `{value}`"
        )));
    }
    Ok(value.to_owned())
}

fn plan_goldberg(
    app_id: &str,
    entries: &[InstallAchievement],
    target: &DetectedTarget,
) -> Result<InstallPlan, InstallerError> {
    let metadata_path = target.config_dir.join("achievements.json");
    let existing = read_optional_regular(&metadata_path)?;
    let (json, mut icon_writes, degraded, mut warnings) = merge_goldberg(
        app_id,
        entries,
        existing.as_deref(),
        &target.root,
        &target.config_dir,
    )?;
    let appid_path = choose_appid_path(&target.root, &target.config_dir)?;
    let appid_existing = read_optional_regular(&appid_path)?;
    if let Some(bytes) = appid_existing.as_deref() {
        validate_existing_app_id(&appid_path, bytes, app_id)?;
    }
    let mut writes = Vec::new();
    writes.append(&mut icon_writes);
    writes.push(planned_write(
        metadata_path,
        "Goldberg/GBE achievement definitions",
        json,
    )?);
    if appid_existing.is_none() {
        writes.push(planned_write(
            appid_path,
            "Steam app id (created because it was missing)",
            format!("{app_id}\n").into_bytes(),
        )?);
    }
    if degraded {
        warnings.push(
            "one or more locked/unlocked icons were unavailable; existing icon paths were retained or a degraded fallback was used".to_owned(),
        );
    }
    Ok(InstallPlan {
        app_id: app_id.to_owned(),
        family: target.family,
        target_root: target.root.clone(),
        config_dir: target.config_dir.clone(),
        writes,
        degraded,
        warnings,
    })
}

fn plan_codex(
    app_id: &str,
    entries: &[InstallAchievement],
    target: &DetectedTarget,
) -> Result<InstallPlan, InstallerError> {
    let ini_path = target
        .config_path
        .clone()
        .unwrap_or_else(|| target.config_dir.join("steam_emu.ini"));
    let existing = read_required_regular(&ini_path)?;
    validate_existing_ini_app_id(&ini_path, &existing, app_id)?;
    let icon_dir = if target
        .config_dir
        .file_name()
        .map(|name| {
            name.to_string_lossy()
                .eq_ignore_ascii_case("steam_settings")
        })
        .unwrap_or(false)
    {
        target.config_dir.join("images")
    } else {
        target.root.join("steam_settings/images")
    };
    let (ini, icon_writes, degraded, warnings) =
        merge_codex(app_id, entries, &existing, &target.root, &icon_dir)?;
    let mut writes = icon_writes;
    writes.push(planned_write(
        ini_path,
        "CODEX/RUNE AchievementIcons entries",
        ini,
    )?);
    Ok(InstallPlan {
        app_id: app_id.to_owned(),
        family: target.family,
        target_root: target.root.clone(),
        config_dir: target.config_dir.clone(),
        writes,
        degraded,
        warnings,
    })
}

type MergeOutput = (Vec<u8>, Vec<PlannedWrite>, bool, Vec<String>);

fn merge_goldberg(
    app_id: &str,
    entries: &[InstallAchievement],
    existing: Option<&[u8]>,
    root: &Path,
    config_dir: &Path,
) -> Result<MergeOutput, InstallerError> {
    let mut root_value = if let Some(existing) = existing {
        serde_json::from_slice::<Value>(existing).map_err(|error| InstallerError::InvalidJson {
            path: config_dir.join("achievements.json"),
            message: error.to_string(),
        })?
    } else {
        Value::Array(Vec::new())
    };
    validate_json_app_id(&root_value, app_id, &config_dir.join("achievements.json"))?;
    let images_dir = config_dir.join("images");
    let mut writes = Vec::new();
    let mut degraded = false;
    let mut warnings = Vec::new();
    let mut prepared = Vec::with_capacity(entries.len());
    for entry in entries {
        prepared.push(prepare_icons(
            entry,
            root,
            &images_dir,
            &mut writes,
            &mut degraded,
            &mut warnings,
        )?);
    }
    merge_goldberg_value(&mut root_value, &prepared);
    let bytes =
        serde_json::to_vec_pretty(&root_value).map_err(|error| InstallerError::InvalidJson {
            path: config_dir.join("achievements.json"),
            message: error.to_string(),
        })?;
    Ok((append_newline(bytes), writes, degraded, warnings))
}

struct PreparedAchievement {
    entry: InstallAchievement,
    unlocked_path: Option<String>,
    locked_path: Option<String>,
}

fn prepare_icons(
    entry: &InstallAchievement,
    root: &Path,
    images_dir: &Path,
    writes: &mut Vec<PlannedWrite>,
    degraded: &mut bool,
    warnings: &mut Vec<String>,
) -> Result<PreparedAchievement, InstallerError> {
    let unlocked = prepare_icon(
        entry,
        entry.unlocked_icon.as_ref(),
        IconRole::Unlocked,
        root,
        images_dir,
        writes,
    )?;
    let locked = if let Some(asset) = entry.locked_icon.as_ref() {
        prepare_icon(
            entry,
            Some(asset),
            IconRole::Locked,
            root,
            images_dir,
            writes,
        )?
    } else {
        if unlocked.is_some() {
            *degraded = true;
            warnings.push(format!(
                "achievement `{}` has no separate locked icon; reusing the unlocked image path",
                entry.api_name
            ));
        }
        unlocked.clone()
    };
    Ok(PreparedAchievement {
        entry: entry.clone(),
        unlocked_path: unlocked,
        locked_path: locked,
    })
}

#[derive(Clone, Copy)]
enum IconRole {
    Unlocked,
    Locked,
}

impl IconRole {
    fn as_str(self) -> &'static str {
        match self {
            Self::Unlocked => "unlocked",
            Self::Locked => "locked",
        }
    }
}

fn prepare_icon(
    entry: &InstallAchievement,
    asset: Option<&InstallAsset>,
    role: IconRole,
    root: &Path,
    images_dir: &Path,
    writes: &mut Vec<PlannedWrite>,
) -> Result<Option<String>, InstallerError> {
    let Some(asset) = asset else {
        return Ok(None);
    };
    let (bytes, hash, ext) = load_asset(asset)?;
    let filename = format!("krotrek-{}-{}.{}", hash, role.as_str(), ext);
    let destination = images_dir.join(&filename);
    validate_descendant_path(root, &destination, true)?;
    if !writes.iter().any(|write| write.path == destination) {
        writes.push(planned_write(
            destination,
            format!("{} {} achievement icon", entry.api_name, role.as_str()),
            bytes,
        )?);
    }
    Ok(Some(format!("images/{filename}")))
}

fn merge_goldberg_value(root: &mut Value, prepared: &[PreparedAchievement]) {
    if let Value::Object(object) = root {
        if let Some(Value::Array(entries)) = object.get_mut("achievements") {
            merge_goldberg_array(entries, prepared);
            return;
        }
        if let Some(Value::Object(entries)) = object.get_mut("achievements") {
            merge_goldberg_map(entries, prepared);
            return;
        }
        // A direct object map is the runtime shape used by Goldberg.  Keep
        // all earned/progress fields while enriching each matching entry.
        if object.values().all(|value| value.is_object()) {
            merge_goldberg_map(object, prepared);
            return;
        }
    }
    if let Value::Array(entries) = root {
        merge_goldberg_array(entries, prepared);
    }
}

fn merge_goldberg_array(entries: &mut Vec<Value>, prepared: &[PreparedAchievement]) {
    for prepared in prepared {
        let found = entries.iter_mut().find_map(|value| {
            let object = value.as_object_mut()?;
            let key = object.get("name").and_then(Value::as_str)?;
            key.eq_ignore_ascii_case(&prepared.entry.api_name)
                .then_some(object)
        });
        if let Some(object) = found {
            enrich_definition(object, prepared);
        } else {
            let mut object = Map::new();
            object.insert(
                "name".to_owned(),
                Value::String(prepared.entry.api_name.clone()),
            );
            enrich_definition(&mut object, prepared);
            entries.push(Value::Object(object));
        }
    }
}

fn merge_goldberg_map(entries: &mut Map<String, Value>, prepared: &[PreparedAchievement]) {
    for prepared in prepared {
        let existing_key = entries
            .keys()
            .find(|key| key.eq_ignore_ascii_case(&prepared.entry.api_name))
            .cloned();
        if let Some(key) = existing_key {
            if let Some(Value::Object(object)) = entries.get_mut(&key) {
                enrich_definition(object, prepared);
            }
        } else {
            let mut object = Map::new();
            enrich_definition(&mut object, prepared);
            entries.insert(prepared.entry.api_name.clone(), Value::Object(object));
        }
    }
}

fn enrich_definition(object: &mut Map<String, Value>, prepared: &PreparedAchievement) {
    object.insert(
        "name".to_owned(),
        Value::String(prepared.entry.api_name.clone()),
    );
    object.insert(
        "displayName".to_owned(),
        Value::String(prepared.entry.display_name.clone()),
    );
    object.insert(
        "description".to_owned(),
        Value::String(prepared.entry.description.clone()),
    );
    object.insert(
        "hidden".to_owned(),
        Value::String(if prepared.entry.hidden { "1" } else { "0" }.to_owned()),
    );
    if let Some(path) = &prepared.unlocked_path {
        object.insert("icon".to_owned(), Value::String(path.clone()));
    }
    if let Some(path) = &prepared.locked_path {
        object.insert("icongray".to_owned(), Value::String(path.clone()));
    }
}

fn merge_codex(
    app_id: &str,
    entries: &[InstallAchievement],
    existing: &[u8],
    root: &Path,
    images_dir: &Path,
) -> Result<MergeOutput, InstallerError> {
    let text = std::str::from_utf8(existing).map_err(|error| InstallerError::InvalidIni {
        path: images_dir.parent().unwrap_or(root).join("steam_emu.ini"),
        message: format!("not valid UTF-8: {error}"),
    })?;
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut writes = Vec::new();
    let mut degraded = false;
    let mut warnings = Vec::new();
    let mut paths = BTreeMap::new();
    for entry in entries {
        let unlocked = prepare_icon(
            entry,
            entry.unlocked_icon.as_ref(),
            IconRole::Unlocked,
            root,
            images_dir,
            &mut writes,
        )?;
        let locked = if let Some(asset) = entry.locked_icon.as_ref() {
            prepare_icon(
                entry,
                Some(asset),
                IconRole::Locked,
                root,
                images_dir,
                &mut writes,
            )?
        } else {
            if unlocked.is_some() {
                degraded = true;
                warnings.push(format!(
                    "achievement `{}` has no separate locked icon; reusing the unlocked image path",
                    entry.api_name
                ));
            }
            unlocked.clone()
        };
        paths.insert(
            entry.api_name.to_ascii_lowercase(),
            (
                entry.api_name.clone(),
                unlocked
                    .as_deref()
                    .and_then(filename_from_relative)
                    .map(icon_ini_path),
                locked
                    .as_deref()
                    .and_then(filename_from_relative)
                    .map(icon_ini_path),
            ),
        );
    }
    let merged = merge_icons_ini(text, newline, &paths)?;
    // `app_id` is validated above from [SteamAchievements].  Keep the
    // parameter explicit to prevent callers accidentally using a different
    // target id in future extensions.
    let _ = app_id;
    Ok((merged.into_bytes(), writes, degraded, warnings))
}

fn merge_icons_ini(
    text: &str,
    newline: &str,
    paths: &BTreeMap<String, (String, Option<String>, Option<String>)>,
) -> Result<String, InstallerError> {
    let mut lines: Vec<String> = text.split_inclusive('\n').map(ToOwned::to_owned).collect();
    if lines.is_empty() {
        lines.push(String::new());
    }
    let mut section_ranges = Vec::new();
    let mut current: Option<usize> = None;
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim_matches(['\r', '\n']).trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if let Some(start) = current.take() {
                section_ranges.push((start, index));
            }
            if trimmed[1..trimmed.len() - 1]
                .trim()
                .eq_ignore_ascii_case("AchievementIcons")
            {
                current = Some(index);
            }
        }
    }
    if let Some(start) = current.take() {
        section_ranges.push((start, lines.len()));
    }

    if section_ranges.is_empty() {
        ensure_line_ending(&mut lines, newline);
        if !lines.last().is_some_and(|line| line.trim().is_empty()) {
            lines.push(newline.to_owned());
        }
        lines.push(format!("[AchievementIcons]{newline}"));
        for (name, unlocked, locked) in paths.values() {
            append_ini_icon_lines(
                &mut lines,
                newline,
                name,
                unlocked.as_deref(),
                locked.as_deref(),
            );
        }
        return Ok(lines.concat());
    }

    // Edit only the first AchievementIcons section.  Duplicate sections are
    // retained byte-for-byte so a user's unrelated emulator data survives.
    let (start, end) = section_ranges[0];
    let mut seen = BTreeSet::new();
    for line in lines.iter_mut().take(end).skip(start + 1) {
        let without_eol = line.trim_matches(['\r', '\n']);
        let Some((key, _)) = without_eol.split_once('=') else {
            continue;
        };
        let normalized = key.trim().to_ascii_lowercase();
        let (achievement_key, role) = normalize_ini_icon_key(&normalized);
        if let Some((_name, unlocked, locked)) = paths.get(achievement_key) {
            let value = match role {
                Some(IniIconRole::Unlocked) => unlocked.as_deref(),
                Some(IniIconRole::Locked) => locked.as_deref(),
                None => unlocked.as_deref().or(locked.as_deref()),
            };
            if let Some(value) = value {
                *line = format!("{}={value}{newline}", key.trim());
                seen.insert((achievement_key.to_owned(), role));
            }
        }
    }
    let mut additions = Vec::new();
    for (key, (name, unlocked, locked)) in paths {
        if unlocked.is_some() && !seen.contains(&(key.clone(), Some(IniIconRole::Unlocked))) {
            additions.push(format!(
                "{name} Achieved={}{}",
                unlocked.as_deref().unwrap_or_default(),
                newline
            ));
        }
        if locked.is_some() && !seen.contains(&(key.clone(), Some(IniIconRole::Locked))) {
            additions.push(format!(
                "{name} Unachieved={}{}",
                locked.as_deref().unwrap_or_default(),
                newline
            ));
        }
    }
    if !additions.is_empty() {
        let insertion = section_ranges[0].1;
        let mut additions = additions;
        if insertion > 0 && !lines[insertion - 1].ends_with('\n') {
            additions.insert(0, newline.to_owned());
        }
        lines.splice(insertion..insertion, additions);
    }
    Ok(lines.concat())
}

fn append_ini_icon_lines(
    lines: &mut Vec<String>,
    newline: &str,
    name: &str,
    unlocked: Option<&str>,
    locked: Option<&str>,
) {
    if let Some(unlocked) = unlocked {
        lines.push(format!("{name} Achieved={unlocked}{newline}"));
    }
    if let Some(locked) = locked {
        lines.push(format!("{name} Unachieved={locked}{newline}"));
    }
}

fn ensure_line_ending(lines: &mut [String], newline: &str) {
    if let Some(last) = lines.last_mut() {
        if !last.ends_with('\n') {
            last.push_str(newline);
        }
    }
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum IniIconRole {
    Unlocked,
    Locked,
}

fn normalize_ini_icon_key(key: &str) -> (&str, Option<IniIconRole>) {
    for (suffix, role) in [
        (" achieved", Some(IniIconRole::Unlocked)),
        (" unachieved", Some(IniIconRole::Locked)),
        (" unlocked", Some(IniIconRole::Unlocked)),
        (" locked", Some(IniIconRole::Locked)),
    ] {
        if let Some(base) = key.strip_suffix(suffix) {
            return (base.trim_end(), role);
        }
    }
    (key.trim(), None)
}

fn filename_from_relative(path: &str) -> Option<&str> {
    path.strip_prefix("images/")
}

fn icon_ini_path(filename: &str) -> String {
    format!("steam_settings\\images\\{filename}")
}

fn load_asset(asset: &InstallAsset) -> Result<(Vec<u8>, String, String), InstallerError> {
    let metadata = fs::symlink_metadata(&asset.local_path)
        .map_err(|error| InstallerError::io(&asset.local_path, error))?;
    if metadata.file_type().is_symlink() {
        return Err(InstallerError::Symlink(asset.local_path.clone()));
    }
    if !metadata.is_file() {
        return Err(InstallerError::NonRegular(asset.local_path.clone()));
    }
    const MAX_ICON_BYTES: u64 = 16 * 1024 * 1024;
    if metadata.len() > MAX_ICON_BYTES {
        return Err(InstallerError::InvalidCatalog(format!(
            "icon `{}` exceeds {} bytes",
            asset.local_path.display(),
            MAX_ICON_BYTES
        )));
    }
    let mut file = File::open(&asset.local_path)
        .map_err(|error| InstallerError::io(&asset.local_path, error))?;
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.read_to_end(&mut bytes)
        .map_err(|error| InstallerError::io(&asset.local_path, error))?;
    if bytes.is_empty() {
        return Err(InstallerError::InvalidCatalog(format!(
            "icon `{}` is empty",
            asset.local_path.display()
        )));
    }
    let hash = sha256_hex(&bytes);
    if !asset.sha256.trim().is_empty() && !asset.sha256.eq_ignore_ascii_case(&hash) {
        return Err(InstallerError::InvalidCatalog(format!(
            "icon `{}` hash mismatch: catalog {}, actual {}",
            asset.local_path.display(),
            asset.sha256,
            hash
        )));
    }
    let mime = asset.mime_type.trim().to_ascii_lowercase();
    if !mime.is_empty() && !mime.starts_with("image/") {
        return Err(InstallerError::InvalidCatalog(format!(
            "icon `{}` has non-image MIME type `{}`",
            asset.local_path.display(),
            asset.mime_type
        )));
    }
    let extension = extension_for_asset(&mime, &asset.local_path);
    Ok((bytes, hash, extension))
}

fn extension_for_asset(mime: &str, path: &Path) -> String {
    match mime {
        "image/jpeg" | "image/jpg" => "jpg".to_owned(),
        "image/png" => "png".to_owned(),
        "image/webp" => "webp".to_owned(),
        "image/gif" => "gif".to_owned(),
        _ => path
            .extension()
            .and_then(|extension| extension.to_str())
            .filter(|extension| {
                extension.len() <= 5 && extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
            })
            .map(|extension| extension.to_ascii_lowercase())
            .unwrap_or_else(|| "bin".to_owned()),
    }
}

fn planned_write(
    path: PathBuf,
    purpose: impl Into<String>,
    contents: Vec<u8>,
) -> Result<PlannedWrite, InstallerError> {
    let byte_length = contents.len() as u64;
    let previous = read_optional_regular(&path)?;
    let existed = previous.is_some();
    Ok(PlannedWrite {
        path,
        purpose: purpose.into(),
        byte_length,
        sha256: sha256_hex(&contents),
        existed,
        previous_sha256: previous.as_deref().map(sha256_hex),
        contents,
    })
}

fn validate_write_precondition(write: &PlannedWrite) -> Result<(), InstallerError> {
    let current = read_optional_regular(&write.path)?;
    let current_hash = current.as_deref().map(sha256_hex);
    if current_hash != write.previous_sha256 {
        return Err(InstallerError::Install(format!(
            "{} changed after the install preview; refresh the plan before writing",
            write.path.display()
        )));
    }
    Ok(())
}

fn regular_file_or_none_from_metadata(path: &Path) -> Result<bool, InstallerError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err(InstallerError::Symlink(path.to_path_buf()))
        }
        Ok(metadata) if metadata.is_file() => Ok(true),
        Ok(_) => Err(InstallerError::NonRegular(path.to_path_buf())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(InstallerError::io(path, error)),
    }
}

fn read_optional_regular(path: &Path) -> Result<Option<Vec<u8>>, InstallerError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err(InstallerError::Symlink(path.to_path_buf()))
        }
        Ok(metadata) if metadata.is_file() => {
            const MAX_MANAGED_FILE_BYTES: u64 = 16 * 1024 * 1024;
            if metadata.len() > MAX_MANAGED_FILE_BYTES {
                return Err(InstallerError::Install(format!(
                    "managed file {} exceeds {} bytes",
                    path.display(),
                    MAX_MANAGED_FILE_BYTES
                )));
            }
            fs::read(path)
                .map(Some)
                .map_err(|error| InstallerError::io(path, error))
        }
        Ok(_) => Err(InstallerError::NonRegular(path.to_path_buf())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(InstallerError::io(path, error)),
    }
}

fn read_required_regular(path: &Path) -> Result<Vec<u8>, InstallerError> {
    read_optional_regular(path)?.ok_or_else(|| InstallerError::InvalidIni {
        path: path.to_path_buf(),
        message: "verified CODEX/RUNE target has no steam_emu.ini".to_owned(),
    })
}

fn choose_appid_path(root: &Path, config_dir: &Path) -> Result<PathBuf, InstallerError> {
    let root_path = root.join("steam_appid.txt");
    let settings_path = config_dir.join("steam_appid.txt");
    let root_exists = fs::symlink_metadata(&root_path).is_ok();
    let settings_exists = fs::symlink_metadata(&settings_path).is_ok();
    if root_exists {
        Ok(root_path)
    } else if settings_exists {
        Ok(settings_path)
    } else {
        Ok(root_path)
    }
}

fn validate_existing_app_id(
    path: &Path,
    bytes: &[u8],
    expected: &str,
) -> Result<(), InstallerError> {
    let actual = std::str::from_utf8(bytes)
        .map_err(|error| InstallerError::InvalidIni {
            path: path.to_path_buf(),
            message: format!("app id file is not UTF-8: {error}"),
        })?
        .trim();
    let actual = canonical_app_id(actual).map_err(|_| InstallerError::AppIdMismatch {
        catalog: expected.to_owned(),
        target: actual.to_owned(),
    })?;
    if actual != expected {
        return Err(InstallerError::AppIdMismatch {
            catalog: expected.to_owned(),
            target: actual,
        });
    }
    Ok(())
}

fn validate_existing_ini_app_id(
    path: &Path,
    bytes: &[u8],
    expected: &str,
) -> Result<(), InstallerError> {
    let text = std::str::from_utf8(bytes).map_err(|error| InstallerError::InvalidIni {
        path: path.to_path_buf(),
        message: format!("not valid UTF-8: {error}"),
    })?;
    let mut section = String::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_ascii_lowercase();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if section == "steamachievements" && key.trim().eq_ignore_ascii_case("appid") {
            let actual =
                canonical_app_id(value.trim()).map_err(|_| InstallerError::AppIdMismatch {
                    catalog: expected.to_owned(),
                    target: value.trim().to_owned(),
                })?;
            if actual != expected {
                return Err(InstallerError::AppIdMismatch {
                    catalog: expected.to_owned(),
                    target: actual,
                });
            }
        }
    }
    Ok(())
}

fn validate_json_app_id(root: &Value, expected: &str, path: &Path) -> Result<(), InstallerError> {
    let Some(object) = root.as_object() else {
        return Ok(());
    };
    let Some(value) = object.get("appid").or_else(|| object.get("app_id")) else {
        return Ok(());
    };
    let actual = match value {
        Value::String(value) => value.trim().to_owned(),
        Value::Number(value) => value.to_string(),
        _ => {
            return Err(InstallerError::InvalidJson {
                path: path.to_path_buf(),
                message: "appid must be a decimal string or number".to_owned(),
            })
        }
    };
    let actual = canonical_app_id(&actual).map_err(|_| InstallerError::AppIdMismatch {
        catalog: expected.to_owned(),
        target: actual.clone(),
    })?;
    if actual != expected {
        return Err(InstallerError::AppIdMismatch {
            catalog: expected.to_owned(),
            target: actual,
        });
    }
    Ok(())
}

fn canonical_existing_directory(path: &Path) -> Result<PathBuf, InstallerError> {
    let metadata = fs::symlink_metadata(path).map_err(|error| InstallerError::io(path, error))?;
    if metadata.file_type().is_symlink() {
        return Err(InstallerError::Symlink(path.to_path_buf()));
    }
    if !metadata.is_dir() {
        return Err(InstallerError::NonRegular(path.to_path_buf()));
    }
    path.canonicalize()
        .map_err(|error| InstallerError::io(path, error))
}

fn canonical_existing_or_new_directory(
    root: &Path,
    path: &Path,
) -> Result<PathBuf, InstallerError> {
    validate_descendant_path(root, path, true)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err(InstallerError::Symlink(path.to_path_buf()))
        }
        Ok(metadata) if metadata.is_dir() => path
            .canonicalize()
            .map_err(|error| InstallerError::io(path, error)),
        Ok(_) => Err(InstallerError::NonRegular(path.to_path_buf())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(path.to_path_buf()),
        Err(error) => Err(InstallerError::io(path, error)),
    }
}

fn validate_descendant_path(
    root: &Path,
    path: &Path,
    allow_missing: bool,
) -> Result<(), InstallerError> {
    let root = root
        .canonicalize()
        .map_err(|error| InstallerError::io(root, error))?;
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    };
    let lexical = normalize_lexical(&candidate)?;
    if !lexical.starts_with(&root) {
        return Err(InstallerError::UnsafePath {
            path: candidate,
            message: "path escapes selected target root".to_owned(),
        });
    }
    let mut current = root.clone();
    let relative = lexical.strip_prefix(&root).unwrap_or(Path::new(""));
    let components: Vec<_> = relative.components().collect();
    for (index, component) in components.iter().enumerate() {
        let Component::Normal(component) = component else {
            continue;
        };
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(InstallerError::Symlink(current));
            }
            Ok(metadata) if index + 1 == components.len() && metadata.is_file() => {}
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => return Err(InstallerError::NonRegular(current)),
            Err(error) if error.kind() == io::ErrorKind::NotFound && allow_missing => break,
            Err(error) => return Err(InstallerError::io(current, error)),
        }
    }
    Ok(())
}

fn normalize_lexical(path: &Path) -> Result<PathBuf, InstallerError> {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) => {
                return Err(InstallerError::UnsafePath {
                    path: path.to_path_buf(),
                    message: "path prefixes are not supported".to_owned(),
                })
            }
            Component::RootDir => normalized.push(Path::new("/")),
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    return Err(InstallerError::UnsafePath {
                        path: path.to_path_buf(),
                        message: "path contains too many parent components".to_owned(),
                    });
                }
            }
            Component::Normal(part) => normalized.push(part),
        }
    }
    Ok(normalized)
}

fn validate_destination_for_write(path: &Path) -> Result<(), InstallerError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err(InstallerError::Symlink(path.to_path_buf()))
        }
        Ok(metadata) if metadata.is_file() => Ok(()),
        Ok(_) => Err(InstallerError::NonRegular(path.to_path_buf())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(InstallerError::io(path, error)),
    }
}

fn create_backup(
    plan: &InstallPlan,
    root: &Path,
    _config_dir: &Path,
) -> Result<CreatedBackup, InstallerError> {
    let backup_root = root.join(".krotrek-backups");
    validate_descendant_path(root, &backup_root, true)?;
    ensure_directory_tree(root, &backup_root)?;
    let timestamp = unique_backup_name(&backup_root)?;
    let path = backup_root.join(timestamp);
    fs::create_dir(&path).map_err(|error| InstallerError::io(&path, error))?;
    let files_dir = path.join("files");
    fs::create_dir(&files_dir).map_err(|error| InstallerError::io(&files_dir, error))?;
    let mut entries = Vec::new();
    for write in &plan.writes {
        validate_write_precondition(write)?;
        let existed = regular_file_or_none_from_metadata(&write.path)?;
        if existed {
            let relative =
                write
                    .path
                    .strip_prefix(root)
                    .map_err(|_| InstallerError::UnsafePath {
                        path: write.path.clone(),
                        message: "backup source is outside selected root".to_owned(),
                    })?;
            let backup_path = files_dir.join(relative);
            let parent = backup_path.parent().unwrap_or(&files_dir);
            ensure_directory_tree(&files_dir, parent)?;
            fs::copy(&write.path, &backup_path)
                .map_err(|error| InstallerError::io(&write.path, error))?;
            let bytes =
                fs::read(&write.path).map_err(|error| InstallerError::io(&write.path, error))?;
            entries.push(BackupEntry {
                original_path: write.path.clone(),
                backup_path: Some(backup_path),
                existed: true,
                byte_length: bytes.len() as u64,
                sha256: sha256_hex(&bytes),
            });
        } else {
            entries.push(BackupEntry {
                original_path: write.path.clone(),
                backup_path: None,
                existed: false,
                byte_length: 0,
                sha256: sha256_hex(&[]),
            });
        }
    }
    let manifest = BackupManifest {
        created_at: timestamp_to_string(),
        target_root: root.to_path_buf(),
        app_id: plan.app_id.clone(),
        family: plan.family,
        entries,
    };
    let manifest_path = path.join("manifest.json");
    let bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|error| InstallerError::Backup(error.to_string()))?;
    atomic_write_unchecked(&manifest_path, &append_newline(bytes))
        .map_err(|error| InstallerError::Backup(error.to_string()))?;
    Ok(CreatedBackup { path, manifest })
}

fn restore_backup(plan: &InstallPlan, backup: &CreatedBackup) -> Result<(), InstallerError> {
    for entry in backup.manifest.entries.iter().rev() {
        if entry.existed {
            let backup_path = entry.backup_path.as_ref().ok_or_else(|| {
                InstallerError::Backup(format!(
                    "missing backup path for {}",
                    entry.original_path.display()
                ))
            })?;
            let bytes =
                fs::read(backup_path).map_err(|error| InstallerError::io(backup_path, error))?;
            if sha256_hex(&bytes) != entry.sha256 {
                return Err(InstallerError::Backup(format!(
                    "backup hash mismatch for {}",
                    entry.original_path.display()
                )));
            }
            validate_destination_for_write(&entry.original_path)?;
            atomic_write(&entry.original_path, &bytes)?;
        } else if fs::symlink_metadata(&entry.original_path).is_ok() {
            let metadata = fs::symlink_metadata(&entry.original_path)
                .map_err(|error| InstallerError::io(&entry.original_path, error))?;
            if metadata.file_type().is_symlink() {
                return Err(InstallerError::Symlink(entry.original_path.clone()));
            }
            if !metadata.is_file() {
                return Err(InstallerError::NonRegular(entry.original_path.clone()));
            }
            fs::remove_file(&entry.original_path)
                .map_err(|error| InstallerError::io(&entry.original_path, error))?;
        }
    }
    let _ = plan;
    Ok(())
}

fn ensure_directory_tree(root: &Path, directory: &Path) -> Result<(), InstallerError> {
    validate_descendant_path(root, directory, true)?;
    let relative = directory
        .strip_prefix(root)
        .map_err(|_| InstallerError::UnsafePath {
            path: directory.to_path_buf(),
            message: "directory is outside selected root".to_owned(),
        })?;
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            continue;
        };
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(InstallerError::Symlink(current));
            }
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => return Err(InstallerError::NonRegular(current)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&current).map_err(|error| InstallerError::io(&current, error))?;
            }
            Err(error) => return Err(InstallerError::io(&current, error)),
        }
    }
    Ok(())
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), InstallerError> {
    let parent = path.parent().ok_or_else(|| InstallerError::UnsafePath {
        path: path.to_path_buf(),
        message: "destination has no parent directory".to_owned(),
    })?;
    ensure_parent_directory(parent)?;
    validate_destination_for_write(path)?;
    atomic_write_unchecked(path, bytes)
}

fn ensure_parent_directory(parent: &Path) -> Result<(), InstallerError> {
    let metadata = fs::symlink_metadata(parent);
    match metadata {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err(InstallerError::Symlink(parent.to_path_buf()))
        }
        Ok(metadata) if metadata.is_dir() => Ok(()),
        Ok(_) => Err(InstallerError::NonRegular(parent.to_path_buf())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(parent).map_err(|error| InstallerError::io(parent, error))?;
            // Recheck every component after create_dir_all; it must not have
            // crossed a symlink planted by another process.
            let mut current = PathBuf::new();
            for component in parent.components() {
                current.push(component.as_os_str());
                if let Ok(metadata) = fs::symlink_metadata(&current) {
                    if metadata.file_type().is_symlink() || !metadata.is_dir() {
                        return Err(InstallerError::UnsafePath {
                            path: current,
                            message: "created parent path is not a real directory".to_owned(),
                        });
                    }
                }
            }
            Ok(())
        }
        Err(error) => Err(InstallerError::io(parent, error)),
    }
}

fn atomic_write_unchecked(path: &Path, bytes: &[u8]) -> Result<(), InstallerError> {
    let parent = path.parent().ok_or_else(|| InstallerError::UnsafePath {
        path: path.to_path_buf(),
        message: "destination has no parent directory".to_owned(),
    })?;
    ensure_parent_directory(parent)?;
    let temp = temporary_sibling(path);
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temp)
        .map_err(|error| InstallerError::io(&temp, error))?;
    if let Err(error) = file.write_all(bytes).and_then(|_| file.sync_all()) {
        let _ = fs::remove_file(&temp);
        return Err(InstallerError::io(&temp, error));
    }
    drop(file);
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(InstallerError::io(path, error));
    }
    Ok(())
}

fn temporary_sibling(path: &Path) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    path.with_file_name(format!(
        ".{}.krotrek-tmp-{}-{}",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("file"),
        std::process::id(),
        nonce
    ))
}

fn unique_backup_name(root: &Path) -> Result<String, InstallerError> {
    let base = timestamp_to_string();
    for suffix in 0..1000u32 {
        let name = if suffix == 0 {
            base.clone()
        } else {
            format!("{base}-{suffix}")
        };
        if !root.join(&name).exists() {
            return Ok(name);
        }
    }
    Err(InstallerError::Backup(
        "could not allocate a unique timestamped backup directory".to_owned(),
    ))
}

fn timestamp_to_string() -> String {
    // UTC-like, sortable timestamp without pulling clock formatting into the
    // installer API.  The nanosecond suffix prevents same-process collisions.
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!("{}-{:09}", duration.as_secs(), duration.subsec_nanos())
}

fn append_newline(mut bytes: Vec<u8>) -> Vec<u8> {
    if !bytes.ends_with(b"\n") {
        bytes.push(b'\n');
    }
    bytes
}

// A small dependency-free SHA-256 implementation.  The catalog already
// carries hashes, but recomputing them here prevents a stale/modified durable
// asset from being copied under a trusted filename.
fn sha256_hex(bytes: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(bytes);
    hash.finish_hex()
}

struct Sha256 {
    state: [u32; 8],
    buffer: [u8; 64],
    buffer_len: usize,
    length_bits: u64,
}

impl Sha256 {
    fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buffer: [0; 64],
            buffer_len: 0,
            length_bits: 0,
        }
    }

    fn update(&mut self, mut bytes: &[u8]) {
        self.length_bits = self.length_bits.wrapping_add((bytes.len() as u64) * 8);
        if self.buffer_len != 0 {
            let remaining = 64 - self.buffer_len;
            if bytes.len() < remaining {
                self.buffer[self.buffer_len..self.buffer_len + bytes.len()].copy_from_slice(bytes);
                self.buffer_len += bytes.len();
                return;
            }
            self.buffer[self.buffer_len..].copy_from_slice(&bytes[..remaining]);
            let block = self.buffer;
            self.compress(&block);
            self.buffer_len = 0;
            bytes = &bytes[remaining..];
        }
        while bytes.len() >= 64 {
            self.compress(&bytes[..64]);
            bytes = &bytes[64..];
        }
        if !bytes.is_empty() {
            self.buffer[..bytes.len()].copy_from_slice(bytes);
            self.buffer_len = bytes.len();
        }
    }

    fn finish_hex(mut self) -> String {
        let original_bits = self.length_bits;
        self.buffer[self.buffer_len] = 0x80;
        self.buffer_len += 1;
        if self.buffer_len > 56 {
            self.buffer[self.buffer_len..].fill(0);
            let block = self.buffer;
            self.compress(&block);
            self.buffer_len = 0;
        }
        self.buffer[self.buffer_len..56].fill(0);
        self.buffer[56..64].copy_from_slice(&original_bits.to_be_bytes());
        let block = self.buffer;
        self.compress(&block);
        let mut output = String::with_capacity(64);
        for word in self.state {
            output.push_str(&format!("{word:08x}"));
        }
        output
    }

    #[allow(clippy::chunks_exact_to_as_chunks)]
    fn compress(&mut self, block: &[u8]) {
        const K: [u32; 64] = [
            0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
            0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
            0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
            0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
            0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
            0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
            0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
            0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
            0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
            0xc67178f2,
        ];
        let mut words = [0u32; 64];
        for (index, chunk) in block.chunks_exact(4).take(16).enumerate() {
            words[index] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        for index in 16..64 {
            let s0 = words[index - 15].rotate_right(7)
                ^ words[index - 15].rotate_right(18)
                ^ (words[index - 15] >> 3);
            let s1 = words[index - 2].rotate_right(17)
                ^ words[index - 2].rotate_right(19)
                ^ (words[index - 2] >> 10);
            words[index] = words[index - 16]
                .wrapping_add(s0)
                .wrapping_add(words[index - 7])
                .wrapping_add(s1);
        }
        let mut state = self.state;
        for index in 0..64 {
            let s1 =
                state[4].rotate_right(6) ^ state[4].rotate_right(11) ^ state[4].rotate_right(25);
            let ch = (state[4] & state[5]) ^ ((!state[4]) & state[6]);
            let temp1 = state[7]
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[index])
                .wrapping_add(words[index]);
            let s0 =
                state[0].rotate_right(2) ^ state[0].rotate_right(13) ^ state[0].rotate_right(22);
            let maj = (state[0] & state[1]) ^ (state[0] & state[2]) ^ (state[1] & state[2]);
            let temp2 = s0.wrapping_add(maj);
            state[7] = state[6];
            state[6] = state[5];
            state[5] = state[4];
            state[4] = state[3].wrapping_add(temp1);
            state[3] = state[2];
            state[2] = state[1];
            state[1] = state[0];
            state[0] = temp1.wrapping_add(temp2);
        }
        for (left, right) in self.state.iter_mut().zip(state) {
            *left = left.wrapping_add(right);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn asset(dir: &Path, name: &str, bytes: &[u8]) -> InstallAsset {
        let path = dir.join(name);
        fs::write(&path, bytes).unwrap();
        InstallAsset {
            sha256: sha256_hex(bytes),
            mime_type: "image/png".to_owned(),
            size: bytes.len() as u64,
            local_path: path,
        }
    }

    fn catalog(dir: &Path) -> InstallCatalog {
        InstallCatalog {
            app_id: "480".to_owned(),
            achievements: vec![InstallAchievement {
                api_name: "ACH_WIN".to_owned(),
                display_name: "Winner".to_owned(),
                description: "Win the test".to_owned(),
                hidden: true,
                unlocked_icon: Some(asset(dir, "unlocked.png", b"unlocked")),
                locked_icon: Some(asset(dir, "locked.png", b"locked")),
            }],
        }
    }

    fn target(root: &Path) -> DetectedTarget {
        let settings = root.join("steam_settings");
        fs::create_dir_all(&settings).unwrap();
        fs::write(root.join("steam_api64.dll"), b"dll").unwrap();
        DetectedTarget {
            family: EmulatorFamily::Goldberg,
            root: root.to_path_buf(),
            config_dir: settings,
            config_path: None,
            dll_path: Some(root.join("steam_api64.dll")),
            evidence: Vec::new(),
        }
    }

    #[test]
    fn hash_matches_standard_sha256() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn inspect_reports_supported_and_unsupported_candidates() {
        let dir = TempDir::new().unwrap();
        let settings = dir.path().join("steam_settings");
        fs::create_dir_all(&settings).unwrap();
        fs::write(dir.path().join("steam_api64.dll"), b"dll").unwrap();
        fs::write(dir.path().join("SmartSteamEmu.ini"), b"[x]").unwrap();
        let inspection = inspect_target(dir.path()).unwrap();
        assert!(inspection.ambiguous);
        assert!(inspection
            .candidates
            .iter()
            .any(|target| target.family == EmulatorFamily::Goldberg));
        assert!(inspection
            .candidates
            .iter()
            .any(|target| target.family == EmulatorFamily::SmartSteamEmu));
        assert!(inspection
            .candidates
            .iter()
            .find(|target| target.family == EmulatorFamily::Goldberg)
            .unwrap()
            .supported_writer());
        assert!(!inspection
            .candidates
            .iter()
            .find(|target| target.family == EmulatorFamily::SmartSteamEmu)
            .unwrap()
            .supported_writer());
    }

    #[test]
    fn plan_is_dry_and_merges_goldberg_array_without_removing_unknown_fields() {
        let root = TempDir::new().unwrap();
        let assets = TempDir::new().unwrap();
        let settings = root.path().join("steam_settings");
        fs::create_dir_all(&settings).unwrap();
        fs::write(
            settings.join("achievements.json"),
            br#"[
              {"name":"ACH_WIN","displayName":"old","progress":{"cur":2},"custom":true},
              {"name":"ACH_OLD","description":"keep me"}
            ]"#,
        )
        .unwrap();
        let catalog = catalog(assets.path());
        let plan = plan_install(&catalog, &target(root.path())).unwrap();
        assert!(!settings.join("images").exists());
        assert_eq!(plan.writes.len(), 4); // two icons, definitions, app id
        let json_write = plan
            .writes
            .iter()
            .find(|write| write.path.ends_with("achievements.json"))
            .unwrap();
        let json: Value = serde_json::from_slice(&json_write.contents).unwrap();
        let array = json.as_array().unwrap();
        assert_eq!(array.len(), 2);
        let win = array
            .iter()
            .find(|entry| entry["name"] == "ACH_WIN")
            .unwrap();
        assert_eq!(win["progress"]["cur"], 2);
        assert_eq!(win["custom"], true);
        assert_eq!(win["hidden"], "1");
        assert!(win["icon"]
            .as_str()
            .unwrap()
            .contains(&sha256_hex(b"unlocked")));
    }

    #[test]
    fn missing_locked_icon_reuses_one_installed_unlocked_file() {
        let root = TempDir::new().unwrap();
        let assets = TempDir::new().unwrap();
        let mut catalog = catalog(assets.path());
        catalog.achievements[0].locked_icon = None;

        let plan = plan_install(&catalog, &target(root.path())).unwrap();
        let image_writes = plan
            .writes
            .iter()
            .filter(|write| {
                write
                    .path
                    .parent()
                    .is_some_and(|path| path.ends_with("images"))
            })
            .collect::<Vec<_>>();
        assert_eq!(image_writes.len(), 1);
        let json_write = plan
            .writes
            .iter()
            .find(|write| write.path.ends_with("achievements.json"))
            .unwrap();
        let json: Value = serde_json::from_slice(&json_write.contents).unwrap();
        assert_eq!(json[0]["icon"], json[0]["icongray"]);
    }

    #[test]
    fn apply_refuses_a_file_changed_after_preview() {
        let root = TempDir::new().unwrap();
        let assets = TempDir::new().unwrap();
        let settings = root.path().join("steam_settings");
        fs::create_dir_all(&settings).unwrap();
        let definitions = settings.join("achievements.json");
        fs::write(&definitions, br#"[{"name":"ACH_WIN"}]"#).unwrap();
        let plan = plan_install(&catalog(assets.path()), &target(root.path())).unwrap();
        fs::write(&definitions, br#"[{"name":"USER_EDIT"}]"#).unwrap();

        let error = apply_install(&plan).unwrap_err().to_string();
        assert!(error.contains("changed after the install preview"));
        assert_eq!(
            fs::read_to_string(&definitions).unwrap(),
            r#"[{"name":"USER_EDIT"}]"#
        );
    }

    #[test]
    fn apply_creates_backup_and_appid_then_preserves_unknown_fields() {
        let root = TempDir::new().unwrap();
        let assets = TempDir::new().unwrap();
        let settings = root.path().join("steam_settings");
        fs::create_dir_all(&settings).unwrap();
        fs::write(
            settings.join("achievements.json"),
            b"[{\"name\":\"OLD\",\"x\":1}]\n",
        )
        .unwrap();
        let plan = plan_install(&catalog(assets.path()), &target(root.path())).unwrap();
        let report = apply_install(&plan).unwrap();
        assert!(report.backup_path.join("manifest.json").is_file());
        assert_eq!(
            fs::read_to_string(root.path().join("steam_appid.txt")).unwrap(),
            "480\n"
        );
        let json: Value =
            serde_json::from_slice(&fs::read(settings.join("achievements.json")).unwrap()).unwrap();
        assert_eq!(json.as_array().unwrap().len(), 2);
        assert_eq!(json[0]["x"], 1);
        assert!(settings
            .join("images")
            .join(format!("krotrek-{}-unlocked.png", sha256_hex(b"unlocked")))
            .is_file());
    }

    #[test]
    fn refuses_appid_mismatch_before_writes() {
        let root = TempDir::new().unwrap();
        let assets = TempDir::new().unwrap();
        fs::create_dir_all(root.path().join("steam_settings")).unwrap();
        fs::write(root.path().join("steam_appid.txt"), b"481\n").unwrap();
        let result = plan_install(&catalog(assets.path()), &target(root.path()));
        assert!(matches!(result, Err(InstallerError::AppIdMismatch { .. })));
        assert!(!root
            .path()
            .join("steam_settings/achievements.json")
            .exists());
    }

    #[test]
    fn codex_merge_only_changes_achievement_icons_and_keeps_crlf() {
        let root = TempDir::new().unwrap();
        let assets = TempDir::new().unwrap();
        let ini = root.path().join("steam_emu.ini");
        let content = "[SteamAchievements]\r\nappid=480\r\n\r\n[User]\r\nName=keep\r\n\r\n[AchievementIcons]\r\nUNKNOWN=keep.png\r\n\r\n[Other]\r\nDLC=1\r\n";
        fs::write(&ini, content).unwrap();
        let target = DetectedTarget {
            family: EmulatorFamily::Codex,
            root: root.path().to_path_buf(),
            config_dir: root.path().to_path_buf(),
            config_path: Some(ini.clone()),
            dll_path: None,
            evidence: Vec::new(),
        };
        let plan = plan_install(&catalog(assets.path()), &target).unwrap();
        let ini_write = plan.writes.iter().find(|write| write.path == ini).unwrap();
        let output = String::from_utf8(ini_write.contents.clone()).unwrap();
        assert!(output.contains("Name=keep\r\n"));
        assert!(output.contains("DLC=1\r\n"));
        assert!(output.contains("UNKNOWN=keep.png\r\n"));
        assert!(output.contains("ACH_WIN Achieved=steam_settings\\images\\"));
        assert!(output.contains("ACH_WIN Unachieved=steam_settings\\images\\"));
    }

    #[test]
    fn rejects_symlinked_icon_and_target_paths() {
        let root = TempDir::new().unwrap();
        let assets = TempDir::new().unwrap();
        fs::create_dir_all(root.path().join("steam_settings")).unwrap();
        fs::write(root.path().join("steam_api64.dll"), b"dll").unwrap();
        let real = assets.path().join("real.png");
        fs::write(&real, b"icon").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, assets.path().join("link.png")).unwrap();
        #[cfg(unix)]
        {
            let mut catalog = catalog(assets.path());
            catalog.achievements[0]
                .unlocked_icon
                .as_mut()
                .unwrap()
                .local_path = assets.path().join("link.png");
            assert!(matches!(
                plan_install(&catalog, &target(root.path())),
                Err(InstallerError::Symlink(_))
            ));
        }
    }

    #[test]
    fn bounded_scan_does_not_follow_symlink_or_unbounded_tree() {
        let root = TempDir::new().unwrap();
        let nested = root.path().join("one/two/three");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("steam_api.dll"), b"dll").unwrap();
        let inspection = inspect_target_with_limits(
            root.path(),
            ScanLimits {
                max_depth: 1,
                max_entries: 16,
            },
        )
        .unwrap();
        assert!(inspection.truncated);
        assert!(inspection.candidates.is_empty());
        #[cfg(unix)]
        {
            let outside = TempDir::new().unwrap();
            fs::write(outside.path().join("steam_api.dll"), b"dll").unwrap();
            std::os::unix::fs::symlink(outside.path(), root.path().join("escape")).unwrap();
            let inspection = inspect_target(root.path()).unwrap();
            assert!(inspection
                .skipped_symlinks
                .iter()
                .any(|path| path.ends_with("escape")));
        }
    }
}
