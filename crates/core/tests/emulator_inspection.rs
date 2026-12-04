use krotrek_core::emulator_inspection::{
    EmulatorFamily, InspectionError, ScanLimits, inspect_target, inspect_target_with_limits,
};
use std::fs;
use std::os::unix::fs::symlink;

#[test]
fn reports_dll_evidence_without_claiming_a_schema() {
    let game = tempfile::tempdir().unwrap();
    let dll = game.path().join("steam_api64.dll");
    fs::write(&dll, []).unwrap();

    let inspection = inspect_target(game.path()).unwrap();
    let candidate = inspection
        .candidates
        .iter()
        .find(|candidate| candidate.family == EmulatorFamily::Goldberg)
        .unwrap();
    assert_eq!(candidate.dll_path.as_deref(), Some(dll.as_path()));
    assert!(candidate.config_path.is_none());

    let settings = game.path().join("steam_settings");
    fs::create_dir(&settings).unwrap();
    let schema = settings.join("achievements.json");
    fs::write(&schema, b"{}").unwrap();
    let inspection = inspect_target(game.path()).unwrap();
    let candidate = inspection
        .candidates
        .iter()
        .find(|candidate| candidate.family == EmulatorFamily::Goldberg)
        .unwrap();
    assert_eq!(candidate.config_path.as_deref(), Some(schema.as_path()));
}

#[test]
fn rejects_symlink_roots_and_skips_nested_symlinks() {
    let game = tempfile::tempdir().unwrap();
    let links = tempfile::tempdir().unwrap();
    let linked_root = links.path().join("game");
    symlink(game.path(), &linked_root).unwrap();
    assert!(matches!(
        inspect_target(&linked_root),
        Err(InspectionError::Symlink(_))
    ));

    let nested = game.path().join("linked-settings");
    symlink(game.path(), &nested).unwrap();
    let inspection = inspect_target(game.path()).unwrap();
    assert!(inspection.skipped_symlinks.contains(&nested));
}

#[test]
fn recognizes_codex_and_rune_without_writing_to_the_game() {
    let game = tempfile::tempdir().unwrap();
    for family in ["codex", "rune"] {
        let directory = game.path().join(family);
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join("steam_emu.ini"), b"[Settings]\n").unwrap();
    }

    let inspection = inspect_target(game.path()).unwrap();
    assert!(inspection.ambiguous);
    assert!(
        inspection
            .candidates
            .iter()
            .any(|candidate| candidate.family == EmulatorFamily::Codex)
    );
    assert!(
        inspection
            .candidates
            .iter()
            .any(|candidate| candidate.family == EmulatorFamily::Rune)
    );

    let limited = inspect_target_with_limits(
        game.path(),
        ScanLimits {
            max_depth: 0,
            max_entries: 0,
        },
    )
    .unwrap();
    assert!(limited.truncated);
}
