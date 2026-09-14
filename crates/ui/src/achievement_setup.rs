//! Background workflow for credential-free achievement catalog setup.

use futures_util::{stream, StreamExt};
use krotrek_core::catalog::{
    import_local_achievements, persist_asset, persist_local_asset, save_catalog,
    AchievementAssetRef, AchievementCatalog, CatalogCompleteness, CatalogFetcher,
};
use krotrek_core::installer::{
    apply_install, inspect_target, plan_install, DetectedTarget, EmulatorFamily, InstallPlan,
    TargetInspection,
};
use krotrek_core::{AppPaths, Database};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) enum SetupCompletion {
    Catalog {
        result_json: String,
        catalog: AchievementCatalog,
        definition_path: PathBuf,
        reviewed: Box<Option<ReviewedInstall>>,
    },
    Installed {
        result_json: String,
    },
    Failed {
        result_json: String,
        message: String,
    },
}

#[derive(Default)]
pub(crate) struct SetupWorker {
    receiver: Option<Receiver<SetupCompletion>>,
    catalog: Option<AchievementCatalog>,
    reviewed: Option<ReviewedInstall>,
}

#[derive(Clone)]
pub(crate) struct ReviewedInstall {
    app_id: String,
    language: String,
    target_root: PathBuf,
    requested_family: EmulatorFamily,
    plan: InstallPlan,
}

impl SetupWorker {
    pub(crate) fn is_running(&self) -> bool {
        self.receiver.is_some()
    }

    pub(crate) fn begin_fetch(
        &mut self,
        paths: AppPaths,
        app_id: String,
        language: String,
        target_path: PathBuf,
        family: String,
    ) -> Result<(), String> {
        if self.is_running() {
            return Err("an achievement setup operation is already running".to_owned());
        }
        validate_request(&app_id, &language, &target_path)?;
        let (sender, receiver) = mpsc::channel();
        std::thread::Builder::new()
            .name("krotrek-achievement-fetch".to_owned())
            .spawn(move || {
                let completion = match fetch_catalog(paths, app_id, language, target_path, family) {
                    Ok((result_json, catalog, definition_path, reviewed)) => {
                        SetupCompletion::Catalog {
                            result_json,
                            catalog,
                            definition_path,
                            reviewed: Box::new(reviewed),
                        }
                    }
                    Err(message) => SetupCompletion::Failed {
                        result_json: error_json(&message),
                        message,
                    },
                };
                let _ = sender.send(completion);
            })
            .map_err(|error| format!("could not start achievement fetch: {error}"))?;
        self.receiver = Some(receiver);
        Ok(())
    }

    pub(crate) fn begin_install(
        &mut self,
        paths: AppPaths,
        app_id: String,
        language: String,
        target_path: PathBuf,
        family: String,
    ) -> Result<(), String> {
        if self.is_running() {
            return Err("an achievement setup operation is already running".to_owned());
        }
        validate_request(&app_id, &language, &target_path)?;
        let requested_family = parse_family(&family)?;
        if !requested_family.has_verified_writer() {
            return Err(format!(
                "{} is detected for catalog use, but Krotrek does not yet have a verified writer for it",
                requested_family
            ));
        }
        let catalog = self
            .catalog
            .clone()
            .filter(|catalog| catalog.app_id == app_id && catalog.language == language)
            .ok_or_else(|| {
                "fetch and review this app/language catalog before installing".to_owned()
            })?;
        let canonical_target = target_path
            .canonicalize()
            .map_err(|error| format!("could not resolve {}: {error}", target_path.display()))?;
        let reviewed = self.reviewed.clone().ok_or_else(|| {
            "no verified writes were available in the reviewed preview".to_owned()
        })?;
        if reviewed.app_id != app_id
            || reviewed.language != language
            || reviewed.target_root != canonical_target
            || reviewed.requested_family != requested_family
        {
            return Err(
                "the app, language, target, or emulator changed after preview; fetch again before installing"
                    .to_owned(),
            );
        }
        let plan = reviewed.plan;
        let (sender, receiver) = mpsc::channel();
        std::thread::Builder::new()
            .name("krotrek-achievement-install".to_owned())
            .spawn(move || {
                let completion = match install_catalog(&paths, &catalog, &plan) {
                    Ok(result_json) => SetupCompletion::Installed { result_json },
                    Err(message) => SetupCompletion::Failed {
                        result_json: error_json(&message),
                        message,
                    },
                };
                let _ = sender.send(completion);
            })
            .map_err(|error| format!("could not start achievement install: {error}"))?;
        self.receiver = Some(receiver);
        Ok(())
    }

    pub(crate) fn poll(&mut self) -> Option<SetupCompletion> {
        let receiver = self.receiver.as_ref()?;
        match receiver.try_recv() {
            Ok(completion) => {
                self.receiver = None;
                if let SetupCompletion::Catalog {
                    catalog, reviewed, ..
                } = &completion
                {
                    self.catalog = Some(catalog.clone());
                    self.reviewed = reviewed.as_ref().clone();
                }
                Some(completion)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.receiver = None;
                let message = "the achievement setup worker stopped unexpectedly".to_owned();
                Some(SetupCompletion::Failed {
                    result_json: error_json(&message),
                    message,
                })
            }
        }
    }

    pub(crate) fn clear_review(&mut self) {
        if !self.is_running() {
            self.catalog = None;
            self.reviewed = None;
        }
    }
}

pub(crate) fn inspection_json(path: &Path) -> Result<String, String> {
    let inspection = inspect_target(path).map_err(|error| error.to_string())?;
    let mut value = serde_json::to_value(&inspection)
        .map_err(|error| format!("could not serialize target inspection: {error}"))?;
    if let Value::Object(object) = &mut value {
        if inspection.candidates.len() == 1 {
            object.insert(
                "family".to_owned(),
                json!(inspection.candidates[0].family.as_str()),
            );
        }
        let detected_files = inspection
            .candidates
            .iter()
            .flat_map(|candidate| candidate.evidence.iter())
            .collect::<Vec<_>>();
        object.insert("detected_files".to_owned(), json!(detected_files));
    }
    serde_json::to_string(&value)
        .map_err(|error| format!("could not serialize target inspection: {error}"))
}

fn validate_request(app_id: &str, language: &str, target_path: &Path) -> Result<(), String> {
    krotrek_core::canonical_steam_app_id(app_id).map_err(|error| error.to_string())?;
    if language.is_empty()
        || language.len() > 32
        || !language
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err("Steam language must contain only letters, digits, '-' or '_'".to_owned());
    }
    let metadata = fs::symlink_metadata(target_path)
        .map_err(|error| format!("could not inspect {}: {error}", target_path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("the selected target must be an existing, non-symlink directory".to_owned());
    }
    Ok(())
}

fn fetch_catalog(
    paths: AppPaths,
    app_id: String,
    language: String,
    target_path: PathBuf,
    family: String,
) -> Result<(String, AchievementCatalog, PathBuf, Option<ReviewedInstall>), String> {
    let cached = Database::open(paths.database_file())
        .map_err(|error| error.to_string())?
        .achievement_catalog(&app_id, &language)
        .map_err(|error| error.to_string())?;
    let fetcher = CatalogFetcher::new().map_err(|error| error.to_string())?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("could not start catalog network runtime: {error}"))?;
    let (mut catalog, from_cache, mut warnings) = match runtime
        .block_on(fetcher.fetch(&app_id, &language))
    {
        Ok(catalog) => (catalog, false, Vec::new()),
        Err(network_error) => {
            if let Some(catalog) = cached {
                (
                    catalog,
                    true,
                    vec![format!(
                        "network refresh failed; using saved catalog: {network_error}"
                    )],
                )
            } else if let Some(local_path) = local_catalog_path(&target_path) {
                let catalog = import_local_achievements(local_path, &app_id, &language).map_err(
                    |local_error| format!("{network_error}; local import failed: {local_error}"),
                )?;
                (
                    catalog,
                    false,
                    vec![
                        "imported achievement definitions already present in the selected target"
                            .to_owned(),
                    ],
                )
            } else {
                return Err(network_error.to_string());
            }
        }
    };

    let icon_warnings = runtime.block_on(persist_catalog_icons(
        &fetcher,
        &paths,
        &mut catalog,
        !from_cache,
    ));
    warnings.extend(icon_warnings);
    let mut database = Database::open(paths.database_file()).map_err(|error| error.to_string())?;
    catalog = database
        .upsert_achievement_catalog(&catalog)
        .map_err(|error| error.to_string())?;
    let icons_total = catalog.achievements.len().saturating_mul(2);
    let icons_available = durable_icon_count(&catalog);
    if icons_available < icons_total && catalog.completeness == CatalogCompleteness::Complete {
        catalog.completeness = CatalogCompleteness::Partial;
        catalog = database
            .upsert_achievement_catalog(&catalog)
            .map_err(|error| error.to_string())?;
    }
    let catalog_path = paths
        .achievement_catalogs_dir()
        .join(&language)
        .join(&app_id)
        .join("catalog.json");
    save_catalog(&catalog_path, &catalog).map_err(|error| error.to_string())?;

    let definition_path = paths
        .achievement_catalogs_dir()
        .join(&language)
        .join(&app_id)
        .join("achievements.json");
    atomic_write_definition(
        &definition_path,
        &catalog
            .to_goldberg_json_bytes()
            .map_err(|e| e.to_string())?,
    )?;

    let (install_plan, requested_family) = match parse_family(&family) {
        Ok(requested) if requested.has_verified_writer() => {
            let plan = inspect_target(&target_path)
                .map_err(|error| error.to_string())
                .and_then(|inspection| select_target(&inspection, requested))
                .and_then(|target| {
                    plan_install(&catalog, &target).map_err(|error| error.to_string())
                })
                .map_err(|error| warnings.push(format!("install preview unavailable: {error}")))
                .ok();
            (plan, Some(requested))
        }
        Ok(requested) => {
            warnings.push(format!(
                "{} is recognized, but no verified native writer is available yet",
                requested
            ));
            (None, Some(requested))
        }
        Err(error) => {
            warnings.push(error);
            (None, None)
        }
    };
    let reviewed = install_plan.clone().and_then(|plan| {
        Some(ReviewedInstall {
            app_id: app_id.clone(),
            language: language.clone(),
            target_root: target_path.canonicalize().ok()?,
            requested_family: requested_family?,
            plan,
        })
    });
    let result = json!({
        "status": "ready",
        "catalog": catalog,
        "source": catalog.source.as_str(),
        "achievement_count": catalog.achievements.len(),
        "icons": { "available": icons_available, "total": icons_total },
        "completeness": catalog.completeness,
        "from_cache": from_cache,
        "fetched_at": catalog.fetched_at,
        "definition_path": definition_path,
        "install_plan": install_plan,
        "warnings": warnings,
    });
    let result_json = serde_json::to_string(&result)
        .map_err(|error| format!("could not serialize catalog result: {error}"))?;
    Ok((result_json, catalog, definition_path, reviewed))
}

async fn persist_catalog_icons(
    fetcher: &CatalogFetcher,
    paths: &AppPaths,
    catalog: &mut AchievementCatalog,
    allow_download: bool,
) -> Vec<String> {
    let mut warnings = Vec::new();
    for achievement in &mut catalog.achievements {
        for (role, slot) in [
            ("unlocked", &mut achievement.unlocked_asset),
            ("locked", &mut achievement.locked_asset),
        ] {
            let Some(reference) = slot.as_mut() else {
                continue;
            };
            if let Some(local_path) = reference.local_path.clone().filter(|path| path.is_file()) {
                match persist_local_asset(paths.achievement_assets_dir(), &local_path) {
                    Ok(asset) => {
                        *reference = asset.as_ref();
                        continue;
                    }
                    Err(error) => {
                        warnings.push(format!(
                            "could not retain imported {} icon for `{}`: {error}",
                            role, achievement.api_name
                        ));
                        reference.local_path = None;
                        reference.sha256 = None;
                        reference.mime_type = None;
                    }
                }
            }
        }
    }
    if !allow_download {
        return warnings;
    }

    let mut identifiers = HashMap::<String, Vec<String>>::new();
    for achievement in &catalog.achievements {
        for (role, slot) in [
            ("unlocked", &achievement.unlocked_asset),
            ("locked", &achievement.locked_asset),
        ] {
            let Some(reference) = slot else {
                continue;
            };
            if reference
                .local_path
                .as_ref()
                .is_some_and(|path| path.is_file())
            {
                continue;
            }
            if let Some(identifier) = icon_identifier(reference) {
                identifiers
                    .entry(identifier)
                    .or_default()
                    .push(format!("{role} icon for `{}`", achievement.api_name));
            } else {
                warnings.push(format!(
                    "{role} icon for `{}` did not expose a supported Steam CDN filename",
                    achievement.api_name
                ));
            }
        }
    }
    let app_id = catalog.app_id.clone();
    let downloads = stream::iter(identifiers.keys().cloned())
        .map(|identifier| {
            let fetcher = fetcher.clone();
            let app_id = app_id.clone();
            async move {
                let result = fetcher.fetch_asset(&app_id, &identifier).await;
                (identifier, result)
            }
        })
        .buffer_unordered(4)
        .collect::<Vec<_>>()
        .await;
    let mut saved = HashMap::<String, AchievementAssetRef>::new();
    for (identifier, result) in downloads {
        match result.and_then(|asset| persist_asset(paths.achievement_assets_dir(), &asset)) {
            Ok(asset) => {
                saved.insert(identifier, asset.as_ref());
            }
            Err(error) => warnings.push(format!(
                "could not download or retain {}: {error}",
                identifiers
                    .get(&identifier)
                    .map(|labels| labels.join(", "))
                    .unwrap_or(identifier)
            )),
        }
    }
    for achievement in &mut catalog.achievements {
        for slot in [
            &mut achievement.unlocked_asset,
            &mut achievement.locked_asset,
        ] {
            let Some(reference) = slot.as_mut() else {
                continue;
            };
            if let Some(durable) = icon_identifier(reference).and_then(|id| saved.get(&id)) {
                *reference = durable.clone();
            }
        }
    }
    warnings
}

fn icon_identifier(reference: &AchievementAssetRef) -> Option<String> {
    let segment = reference
        .source_url
        .as_ref()?
        .path_segments()?
        .next_back()?;
    let (stem, extension) = segment.rsplit_once('.')?;
    let valid_stem = !stem.is_empty()
        && stem.len() <= 128
        && stem
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'));
    let valid_extension = matches!(
        extension.to_ascii_lowercase().as_str(),
        "jpg" | "jpeg" | "png"
    );
    (valid_stem && valid_extension).then(|| segment.to_owned())
}

fn durable_icon_count(catalog: &AchievementCatalog) -> usize {
    catalog
        .achievements
        .iter()
        .flat_map(|achievement| [&achievement.unlocked_asset, &achievement.locked_asset])
        .flatten()
        .filter(|asset| asset.local_path.as_ref().is_some_and(|path| path.is_file()))
        .count()
}

fn local_catalog_path(target_path: &Path) -> Option<PathBuf> {
    [
        target_path.join("steam_settings/achievements.json"),
        target_path.join("achievements.json"),
    ]
    .into_iter()
    .find(|path| path.is_file())
}

fn atomic_write_definition(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "generated definition path has no parent".to_owned())?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("could not create {}: {error}", parent.display()))?;
    if fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        return Err(format!("refusing to replace symlink {}", path.display()));
    }
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temp = path.with_extension(format!("json.{}.{}.tmp", std::process::id(), nonce));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temp)
        .map_err(|error| format!("could not create {}: {error}", temp.display()))?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|error| format!("could not write {}: {error}", temp.display()))?;
    drop(file);
    fs::rename(&temp, path)
        .map_err(|error| format!("could not publish {}: {error}", path.display()))
}

fn install_catalog(
    paths: &AppPaths,
    catalog: &AchievementCatalog,
    plan: &InstallPlan,
) -> Result<String, String> {
    let report = apply_install(plan).map_err(|error| error.to_string())?;
    let report_json = serde_json::to_string(&report)
        .map_err(|error| format!("could not serialize install report: {error}"))?;
    let mut database = Database::open(paths.database_file()).map_err(|error| error.to_string())?;
    database
        .record_achievement_generation(
            &catalog.app_id,
            report.family.as_str(),
            &report.target_root,
            Some(&report.backup_path),
            &report_json,
        )
        .map_err(|error| error.to_string())?;
    serde_json::to_string(&json!({
        "status": "installed",
        "message": "Achievement metadata installed successfully",
        "report": report,
        "catalog": catalog,
        "achievement_count": catalog.achievements.len(),
        "icons": {
            "available": durable_icon_count(catalog),
            "total": catalog.achievements.len().saturating_mul(2),
        },
        "completeness": catalog.completeness,
        "source": catalog.source.as_str(),
    }))
    .map_err(|error| format!("could not serialize install result: {error}"))
}

fn select_target(
    inspection: &TargetInspection,
    requested: EmulatorFamily,
) -> Result<DetectedTarget, String> {
    let matches = inspection
        .candidates
        .iter()
        .filter(|candidate| family_matches(requested, candidate.family))
        .cloned()
        .collect::<Vec<_>>();
    match matches.as_slice() {
        [target] => Ok(target.clone()),
        [] if matches!(
            requested,
            EmulatorFamily::Goldberg | EmulatorFamily::GbeFork
        ) =>
        {
            let root = inspection.selected_root.clone();
            let settings = if root.file_name().is_some_and(|name| {
                name.to_string_lossy()
                    .eq_ignore_ascii_case("steam_settings")
            }) {
                root.clone()
            } else {
                root.join("steam_settings")
            };
            Ok(DetectedTarget::new(requested, root, settings))
        }
        [] => Err(format!(
            "no {} configuration was detected below {}",
            requested,
            inspection.selected_root.display()
        )),
        _ => Err(format!(
            "multiple {} configurations were detected; select a narrower folder",
            requested
        )),
    }
}

fn family_matches(requested: EmulatorFamily, detected: EmulatorFamily) -> bool {
    requested == detected
        || (matches!(
            requested,
            EmulatorFamily::Goldberg | EmulatorFamily::GbeFork
        ) && matches!(detected, EmulatorFamily::Goldberg | EmulatorFamily::GbeFork))
}

fn parse_family(value: &str) -> Result<EmulatorFamily, String> {
    match value
        .trim()
        .to_ascii_lowercase()
        .replace([' ', '-'], "_")
        .as_str()
    {
        "goldberg" => Ok(EmulatorFamily::Goldberg),
        "gbe" | "gbe_fork" | "gse" => Ok(EmulatorFamily::GbeFork),
        "codex" => Ok(EmulatorFamily::Codex),
        "rune" => Ok(EmulatorFamily::Rune),
        "smartsteamemu" | "smart_steam_emu" => Ok(EmulatorFamily::SmartSteamEmu),
        "ali213" => Ok(EmulatorFamily::Ali213),
        "cpy" => Ok(EmulatorFamily::Cpy),
        "tenoke" => Ok(EmulatorFamily::Tenoke),
        "empress" => Ok(EmulatorFamily::Empress),
        "online_fix" | "onlinefix" => Ok(EmulatorFamily::OnlineFix),
        _ => Err(format!("unsupported emulator family `{}`", value.trim())),
    }
}

fn error_json(message: &str) -> String {
    serde_json::to_string(&json!({ "status": "error", "error": message }))
        .unwrap_or_else(|_| "{\"status\":\"error\"}".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn catalog() -> AchievementCatalog {
        serde_json::from_value(json!({
            "app_id": "480",
            "language": "english",
            "source": "local",
            "fetched_at": "2026-09-14T00:00:00Z",
            "completeness": "partial",
            "achievements": [{ "api_name": "ACH_ONE" }]
        }))
        .unwrap()
    }

    #[test]
    fn family_aliases_are_explicit() {
        assert_eq!(
            parse_family("Online-Fix").unwrap(),
            EmulatorFamily::OnlineFix
        );
        assert_eq!(parse_family("GBE Fork").unwrap(), EmulatorFamily::GbeFork);
        assert!(parse_family("unknown").is_err());
    }

    #[test]
    fn icon_identifier_accepts_hashes_and_legacy_safe_filenames() {
        let valid = AchievementAssetRef {
            source_url: Some(
                "https://cdn.cloudflare.steamstatic.com/a/0123456789abcdef.jpg"
                    .parse()
                    .unwrap(),
            ),
            ..Default::default()
        };
        assert_eq!(
            icon_identifier(&valid).as_deref(),
            Some("0123456789abcdef.jpg")
        );
        let legacy = AchievementAssetRef {
            source_url: Some("https://example.com/winner_bw.jpg".parse().unwrap()),
            ..Default::default()
        };
        assert_eq!(icon_identifier(&legacy).as_deref(), Some("winner_bw.jpg"));
        let invalid = AchievementAssetRef {
            source_url: Some("https://example.com/icon.exe".parse().unwrap()),
            ..Default::default()
        };
        assert!(icon_identifier(&invalid).is_none());
    }

    #[test]
    fn install_requires_the_exact_reviewed_target() {
        let storage = tempdir().unwrap();
        let first = tempdir().unwrap();
        let second = tempdir().unwrap();
        let catalog = catalog();
        let plan = InstallPlan {
            app_id: "480".to_owned(),
            family: EmulatorFamily::Goldberg,
            target_root: first.path().canonicalize().unwrap(),
            config_dir: first.path().join("steam_settings"),
            writes: Vec::new(),
            degraded: false,
            warnings: Vec::new(),
        };
        let mut worker = SetupWorker {
            receiver: None,
            catalog: Some(catalog),
            reviewed: Some(ReviewedInstall {
                app_id: "480".to_owned(),
                language: "english".to_owned(),
                target_root: first.path().canonicalize().unwrap(),
                requested_family: EmulatorFamily::Goldberg,
                plan,
            }),
        };
        let error = worker
            .begin_install(
                AppPaths::with_root(storage.path()),
                "480".to_owned(),
                "english".to_owned(),
                second.path().to_path_buf(),
                "goldberg".to_owned(),
            )
            .unwrap_err();
        assert!(error.contains("changed after preview"));
        assert!(!worker.is_running());
    }

    #[test]
    #[ignore = "requires Steam's public endpoint"]
    fn live_fetch_persists_an_offline_catalog_and_reviewed_plan() {
        let storage = tempdir().unwrap();
        let game = tempdir().unwrap();
        let paths = AppPaths::with_root(storage.path());
        let (_, catalog, definition_path, reviewed) = fetch_catalog(
            paths.clone(),
            "480".to_owned(),
            "english".to_owned(),
            game.path().to_path_buf(),
            "goldberg".to_owned(),
        )
        .unwrap();
        assert_eq!(catalog.achievements.len(), 5);
        assert!(definition_path.is_file());
        assert!(reviewed.is_some());
        assert!(durable_icon_count(&catalog) >= 5);
        assert!(Database::open(paths.database_file())
            .unwrap()
            .achievement_catalog("480", "english")
            .unwrap()
            .is_some());
    }
}
