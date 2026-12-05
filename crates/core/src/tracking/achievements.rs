//! Achievement state and definition parsers.
//!
//! Runtime files and definition files are intentionally parsed separately.  A
//! runtime file tells us whether a key has been earned (and, where available,
//! when); a definition file only provides human-facing metadata.  This keeps a
//! missing or stale definition from changing the earned state we upload.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::steam;

/// The supported on-disk runtime formats.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AchievementParser {
    /// Goldberg Steam emu and GBE Fork `achievements.json` state files.
    GoldbergJson,
    /// GBE Fork's save layout uses the same JSON shape as Goldberg but is
    /// retained as a distinct profile kind for discovery/UI diagnostics.
    GbeForkJson,
    /// CODEX-compatible `achievements.ini` state files.
    CodexIni,
    /// RUNE-compatible `achievements.ini` state files.
    RuneIni,
    /// The official Steam client's binary `UserGameStats_<account>_<appid>.bin`,
    /// decoded with the `UserGameStatsSchema_<appid>.bin` beside it.
    SteamStats,
}

impl AchievementParser {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GoldbergJson => "goldberg_json",
            Self::GbeForkJson => "gbe_fork_json",
            Self::CodexIni => "codex_ini",
            Self::RuneIni => "rune_ini",
            Self::SteamStats => "steam_stats",
        }
    }
}

impl std::str::FromStr for AchievementParser {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "goldberg_json" => Ok(Self::GoldbergJson),
            "gbe_fork_json" => Ok(Self::GbeForkJson),
            "codex_ini" => Ok(Self::CodexIni),
            "rune_ini" => Ok(Self::RuneIni),
            "steam_stats" => Ok(Self::SteamStats),
            _ => Err(format!("unsupported achievement parser: {value}")),
        }
    }
}

/// A normalized runtime observation.
///
/// `unlocked_at` is a Unix timestamp in seconds (UTC).  The Krollect API uses
/// ISO timestamps, so the sync layer can format this value without requiring a
/// date/time crate in the core tracking code.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AchievementObservation {
    pub achievement_key: String,
    pub unlocked: bool,
    pub unlocked_at: Option<i64>,
}

/// The complete normalized snapshot read from one emulator state file.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AchievementSnapshot {
    pub parser: AchievementParser,
    pub achievements: Vec<AchievementObservation>,
}

impl AchievementSnapshot {
    pub fn unlocked(&self) -> impl Iterator<Item = &AchievementObservation> {
        self.achievements.iter().filter(|entry| entry.unlocked)
    }

    pub fn by_key(&self) -> BTreeMap<&str, &AchievementObservation> {
        self.achievements
            .iter()
            .map(|entry| (entry.achievement_key.as_str(), entry))
            .collect()
    }
}

/// Human-facing information from a manually supplied Goldberg-compatible
/// definition file.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AchievementDefinition {
    pub achievement_key: String,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub icon_gray: Option<String>,
}

/// Errors returned when a complete snapshot/definition cannot be trusted.
///
/// A malformed or partially written file is an error, rather than an empty
/// snapshot.  Callers should retain their previous observations and retry on a
/// later filesystem event/reconciliation pass.
#[derive(Debug)]
pub enum ParseError {
    InvalidJson(String),
    InvalidShape(String),
    InvalidIni {
        line: usize,
        message: String,
    },
    InvalidBinary(String),
    /// Steam writes a game's schema the first time it runs through Steam;
    /// without it the user file's bits cannot be named.
    MissingSchema(std::path::PathBuf),
    Io(std::io::Error),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidJson(message) => write!(f, "invalid achievement JSON: {message}"),
            Self::InvalidShape(message) => write!(f, "invalid achievement shape: {message}"),
            Self::InvalidIni { line, message } => {
                write!(f, "invalid achievement INI at line {line}: {message}")
            }
            Self::InvalidBinary(message) => write!(f, "invalid Steam stats file: {message}"),
            Self::MissingSchema(path) => write!(
                f,
                "Steam has not written the achievement schema {} yet; launch the game through Steam once",
                path.display()
            ),
            Self::Io(error) => write!(f, "could not read achievement file: {error}"),
        }
    }
}

impl std::error::Error for ParseError {}

impl From<std::io::Error> for ParseError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

/// Parse a runtime file according to its known parser.
pub fn parse_achievement_snapshot(
    parser: AchievementParser,
    input: &str,
) -> Result<AchievementSnapshot, ParseError> {
    let achievements = match parser {
        AchievementParser::GoldbergJson | AchievementParser::GbeForkJson => {
            parse_goldberg_json(input)?
        }
        AchievementParser::CodexIni | AchievementParser::RuneIni => parse_emu_ini(input)?,
        AchievementParser::SteamStats => {
            return Err(ParseError::InvalidShape(
                "Steam stats are binary and need their schema; use parse_achievement_file"
                    .to_string(),
            ));
        }
    };
    Ok(AchievementSnapshot {
        parser,
        achievements,
    })
}

/// Parse a runtime file from disk.
pub fn parse_achievement_file(
    parser: AchievementParser,
    path: &Path,
) -> Result<AchievementSnapshot, ParseError> {
    if parser == AchievementParser::SteamStats {
        return parse_steam_stats_file(path);
    }
    let input = read_bounded_regular_file(path)?;
    parse_achievement_snapshot(parser, &input)
}

fn parse_steam_stats_file(path: &Path) -> Result<AchievementSnapshot, ParseError> {
    // Read the user file first so that its absence reports the source as
    // missing, as for every other format.
    let stats = read_bounded_regular_bytes(path)?;
    let schema_path = steam::schema_path_for(path).ok_or_else(|| {
        ParseError::InvalidShape(format!(
            "`{}` is not named UserGameStats_<account>_<appid>.bin",
            path.display()
        ))
    })?;
    let schema = match read_bounded_regular_bytes(&schema_path) {
        Err(ParseError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(ParseError::MissingSchema(schema_path));
        }
        result => result?,
    };
    Ok(AchievementSnapshot {
        parser: AchievementParser::SteamStats,
        achievements: steam::parse_steam_stats(&stats, &schema)?,
    })
}

/// Largest runtime or definition file Krotrek will read.  Real files are far
/// smaller; the cap only stops a hostile or corrupt file from exhausting memory.
pub const MAX_ACHIEVEMENT_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// Read a game-controlled file without trusting what it is.  The open is
/// non-blocking so a FIFO cannot hang the caller, only regular files are read
/// (rejecting devices such as `/dev/zero`), and the read stops at the cap.
fn read_bounded_regular_file(path: &Path) -> Result<String, ParseError> {
    String::from_utf8(read_bounded_regular_bytes(path)?).map_err(|error| {
        ParseError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, error))
    })
}

/// Byte-oriented form of [`read_bounded_regular_file`] for binary formats.
pub(crate) fn read_bounded_regular_bytes(path: &Path) -> Result<Vec<u8>, ParseError> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;

    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(ParseError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "achievement path is not a regular file",
        )));
    }
    let mut input = Vec::new();
    file.take(MAX_ACHIEVEMENT_FILE_BYTES + 1)
        .read_to_end(&mut input)?;
    if input.len() as u64 > MAX_ACHIEVEMENT_FILE_BYTES {
        return Err(ParseError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("achievement file exceeds {MAX_ACHIEVEMENT_FILE_BYTES} bytes"),
        )));
    }
    Ok(input)
}

/// Parse a manually supplied Goldberg-compatible definitions JSON document.
pub fn parse_definitions(input: &str) -> Result<Vec<AchievementDefinition>, ParseError> {
    let root: Value =
        serde_json::from_str(input).map_err(|error| ParseError::InvalidJson(error.to_string()))?;
    let object = root.as_object().ok_or_else(|| {
        ParseError::InvalidShape("definition root must be a JSON object".to_string())
    })?;

    // Steam/GSE definition files normally wrap entries in `achievements`, but
    // accepting a direct map makes the parser useful with older generated
    // files as well.
    let entries = object.get("achievements").unwrap_or(&root);
    let mut definitions = Vec::new();
    match entries {
        Value::Object(map) => {
            for (key, value) in map {
                // Root metadata (`appid`, `version`, ...) is not an entry.  A
                // real entry must be an object.
                let Some(entry) = value.as_object() else {
                    continue;
                };
                let key = entry
                    .get("name")
                    .and_then(Value::as_str)
                    .or_else(|| entry.get("key").and_then(Value::as_str))
                    .unwrap_or(key)
                    .trim();
                if key.is_empty() {
                    continue;
                }
                definitions.push(definition_from_object(key, entry));
            }
        }
        Value::Array(entries) => {
            for (index, value) in entries.iter().enumerate() {
                let Some(entry) = value.as_object() else {
                    return Err(ParseError::InvalidShape(format!(
                        "definition entry {index} must be an object"
                    )));
                };
                let key = entry
                    .get("name")
                    .and_then(Value::as_str)
                    .or_else(|| entry.get("key").and_then(Value::as_str))
                    .or_else(|| entry.get("achievement_key").and_then(Value::as_str))
                    .map(str::trim)
                    .filter(|key| !key.is_empty())
                    .ok_or_else(|| {
                        ParseError::InvalidShape(format!(
                            "definition entry {index} has no nonempty name/key"
                        ))
                    })?;
                definitions.push(definition_from_object(key, entry));
            }
        }
        _ => {
            return Err(ParseError::InvalidShape(
                "`achievements` must be an object or array".to_string(),
            ));
        }
    }

    definitions.sort_by(|left, right| left.achievement_key.cmp(&right.achievement_key));
    definitions.dedup_by(|left, right| left.achievement_key == right.achievement_key);
    Ok(definitions)
}

/// Parse definitions from disk.
pub fn parse_definition_file(path: &Path) -> Result<Vec<AchievementDefinition>, ParseError> {
    parse_definitions(&read_bounded_regular_file(path)?)
}

fn definition_from_object(
    key: &str,
    entry: &serde_json::Map<String, Value>,
) -> AchievementDefinition {
    AchievementDefinition {
        achievement_key: key.to_string(),
        display_name: first_string(entry, &["displayName", "display_name", "name_display"]),
        description: first_string(entry, &["description", "desc"]),
        icon: first_string(entry, &["icon", "iconPath", "icon_path"]),
        icon_gray: first_string(
            entry,
            &["icongray", "iconGray", "icon_gray", "icon_gray_path"],
        ),
    }
}

fn first_string(map: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|key| map.get(*key).and_then(Value::as_str).map(ToOwned::to_owned))
}

fn parse_goldberg_json(input: &str) -> Result<Vec<AchievementObservation>, ParseError> {
    let root: Value =
        serde_json::from_str(input).map_err(|error| ParseError::InvalidJson(error.to_string()))?;
    let object = root.as_object().ok_or_else(|| {
        ParseError::InvalidShape("Goldberg root must be a JSON object".to_string())
    })?;
    let entries = object.get("achievements").unwrap_or(&root);
    let map = entries.as_object().ok_or_else(|| {
        ParseError::InvalidShape("Goldberg `achievements` must be an object".to_string())
    })?;

    let mut observations = Vec::with_capacity(map.len());
    for (key, value) in map {
        let key = key.trim();
        if key.is_empty() {
            return Err(ParseError::InvalidShape(
                "achievement keys must not be empty".to_string(),
            ));
        }
        let entry = value.as_object().ok_or_else(|| {
            ParseError::InvalidShape(format!("achievement `{key}` must be an object"))
        })?;
        let unlocked = entry
            .get("earned")
            .or_else(|| entry.get("unlocked"))
            .or_else(|| entry.get("achieved"))
            .map(parse_flag)
            .transpose()?
            .unwrap_or(false);
        let unlocked_at = if unlocked {
            entry
                .get("earned_time")
                .or_else(|| entry.get("unlock_time"))
                .or_else(|| entry.get("unlockTime"))
                .or_else(|| entry.get("unlocked_at"))
                .map(parse_epoch_seconds)
                .transpose()?
                .flatten()
        } else {
            None
        };
        observations.push(AchievementObservation {
            achievement_key: key.to_string(),
            unlocked,
            unlocked_at,
        });
    }
    observations.sort_by(|left, right| left.achievement_key.cmp(&right.achievement_key));
    Ok(observations)
}

fn parse_emu_ini(input: &str) -> Result<Vec<AchievementObservation>, ParseError> {
    #[derive(Default)]
    struct MutableAchievement {
        unlocked: bool,
        unlocked_at: Option<i64>,
        saw_state: bool,
    }

    let mut current_section: Option<String> = None;
    let mut entries: BTreeMap<String, MutableAchievement> = BTreeMap::new();
    let mut saw_section = false;

    for (line_index, raw_line) in input.lines().enumerate() {
        let line_number = line_index + 1;
        let line = raw_line.trim_start_matches('\u{feff}').trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }

        if line.starts_with('[') {
            if !line.ends_with(']') {
                return Err(ParseError::InvalidIni {
                    line: line_number,
                    message: "unterminated section header".to_string(),
                });
            }
            let name = line[1..line.len() - 1].trim();
            if name.is_empty() {
                return Err(ParseError::InvalidIni {
                    line: line_number,
                    message: "section name must not be empty".to_string(),
                });
            }
            saw_section = true;
            if is_metadata_section(name) {
                current_section = None;
            } else {
                current_section = Some(name.to_string());
                entries.entry(name.to_string()).or_default();
            }
            continue;
        }

        let Some(section) = current_section.as_deref() else {
            // Metadata before the first achievement section is expected.  A
            // free-form key outside a section, however, means the file was
            // likely only partially written.
            if line.contains('=') {
                continue;
            }
            return Err(ParseError::InvalidIni {
                line: line_number,
                message: "key/value pair is outside a section".to_string(),
            });
        };

        let Some((key, value)) = line.split_once('=') else {
            return Err(ParseError::InvalidIni {
                line: line_number,
                message: "expected key=value".to_string(),
            });
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        let entry = entries.get_mut(section).expect("section inserted above");
        match key.as_str() {
            "achieved" | "unlocked" | "earned" | "is_unlocked" => {
                let unlocked = parse_ini_flag(value).ok_or_else(|| ParseError::InvalidIni {
                    line: line_number,
                    message: format!("invalid unlock flag `{value}`"),
                })?;
                // Achievement state is additive.  Duplicate sections occur
                // in a few emulator rewrites; a later transient `0` must not
                // relock an achievement that was already observed as earned.
                entry.unlocked |= unlocked;
                entry.saw_state = true;
            }
            "unlocktime" | "unlock_time" | "earnedtime" | "earned_time" | "unlocked_at" => {
                let timestamp =
                    parse_ini_epoch_seconds(value).ok_or_else(|| ParseError::InvalidIni {
                        line: line_number,
                        message: format!("invalid unlock timestamp `{value}`"),
                    })?;
                entry.unlocked_at = match (entry.unlocked_at, timestamp) {
                    (Some(existing), Some(candidate)) => Some(existing.min(candidate)),
                    (None, candidate) => candidate,
                    (existing, None) => existing,
                };
                entry.saw_state = true;
            }
            // Progress fields are useful to emulators but do not affect the
            // normalized unlock state.  Treat them as valid keys so a parser
            // can consume a complete file without throwing them away.
            "curprogress" | "maxprogress" | "progress" | "max_progress" => {}
            _ => {}
        }
    }

    if !saw_section {
        return Err(ParseError::InvalidShape(
            "achievement INI contains no sections".to_string(),
        ));
    }

    let mut observations = Vec::with_capacity(entries.len());
    for (key, entry) in entries {
        if !entry.saw_state {
            return Err(ParseError::InvalidShape(format!(
                "achievement section `{key}` contains no unlock state"
            )));
        }
        observations.push(AchievementObservation {
            achievement_key: key,
            unlocked: entry.unlocked,
            unlocked_at: if entry.unlocked {
                entry.unlocked_at
            } else {
                None
            },
        });
    }
    Ok(observations)
}

fn is_metadata_section(section: &str) -> bool {
    section.eq_ignore_ascii_case("SteamAchievements")
        || section.eq_ignore_ascii_case("SteamAchievement")
        || section.eq_ignore_ascii_case("Metadata")
}

fn parse_flag(value: &Value) -> Result<bool, ParseError> {
    match value {
        Value::Bool(value) => Ok(*value),
        Value::Number(value) => {
            if let Some(value) = value.as_i64() {
                Ok(value != 0)
            } else if let Some(value) = value.as_u64() {
                Ok(value != 0)
            } else {
                Err(ParseError::InvalidShape(
                    "unlock flag must be a boolean or integer".to_string(),
                ))
            }
        }
        Value::String(value) => parse_ini_flag(value)
            .ok_or_else(|| ParseError::InvalidShape(format!("invalid unlock flag `{value}`"))),
        _ => Err(ParseError::InvalidShape(
            "unlock flag must be a boolean, integer, or string".to_string(),
        )),
    }
}

fn parse_ini_flag(value: &str) -> Option<bool> {
    match value.trim().trim_matches('"').to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" | "unlocked" | "earned" | "achieved" => Some(true),
        "0" | "false" | "no" | "off" | "locked" | "unearned" => Some(false),
        _ => None,
    }
}

fn parse_epoch_seconds(value: &Value) -> Result<Option<i64>, ParseError> {
    let number = match value {
        Value::Number(value) => value.as_i64().or_else(|| value.as_u64()?.try_into().ok()),
        Value::String(value) => value.trim().parse::<i64>().ok(),
        _ => None,
    };
    let Some(number) = number else {
        return Err(ParseError::InvalidShape(
            "unlock timestamp must be an integer or integer string".to_string(),
        ));
    };
    Ok(normalize_epoch_seconds(number))
}

fn parse_ini_epoch_seconds(value: &str) -> Option<Option<i64>> {
    let value = value.trim().trim_matches('"');
    if value.is_empty() {
        return None;
    }
    value.parse::<i64>().ok().map(normalize_epoch_seconds)
}

fn normalize_epoch_seconds(value: i64) -> Option<i64> {
    if value <= 0 {
        return None;
    }
    // A few forks have emitted Unix milliseconds despite using the Goldberg
    // field name.  Keep normal second timestamps untouched and conservatively
    // convert only values large enough to be unambiguously milliseconds.
    if value >= 100_000_000_000 {
        value.checked_div(1_000)
    } else {
        Some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_steam_stats_with_the_schema_beside_them() {
        let dir = tempfile::tempdir().unwrap();
        let stats_path = dir.path().join("UserGameStats_7_480.bin");
        let missing = parse_achievement_file(AchievementParser::SteamStats, &stats_path);
        assert!(
            matches!(missing, Err(ParseError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound)
        );

        fs::write(&stats_path, steam::test_support::user_stats_file()).unwrap();
        let no_schema = parse_achievement_file(AchievementParser::SteamStats, &stats_path);
        assert!(matches!(no_schema, Err(ParseError::MissingSchema(_))));

        fs::write(
            dir.path().join("UserGameStatsSchema_480.bin"),
            steam::test_support::schema_file(),
        )
        .unwrap();
        let snapshot = parse_achievement_file(AchievementParser::SteamStats, &stats_path).unwrap();
        assert_eq!(snapshot.parser, AchievementParser::SteamStats);
        assert_eq!(snapshot.unlocked().count(), 3);
        assert!(
            parse_achievement_snapshot(AchievementParser::SteamStats, "").is_err(),
            "binary Steam stats cannot be parsed from text"
        );
    }

    #[test]
    fn parses_goldberg_wrapped_runtime_json() {
        let snapshot = parse_achievement_snapshot(
            AchievementParser::GoldbergJson,
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/goldberg-achievements.json"
            )),
        )
        .expect("fixture should parse");

        assert_eq!(snapshot.achievements.len(), 3);
        let by_key = snapshot.by_key();
        let first = by_key["ACH_FIRST"];
        assert!(first.unlocked);
        assert_eq!(first.unlocked_at, Some(1_700_000_000));
        assert!(!by_key["ACH_LOCKED"].unlocked);
    }

    #[test]
    fn parses_codex_and_rune_ini_aliases() {
        let input = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/codex-achievements.ini"
        ));
        let codex = parse_achievement_snapshot(AchievementParser::CodexIni, input).unwrap();
        let rune = parse_achievement_snapshot(AchievementParser::RuneIni, input).unwrap();
        assert_eq!(codex.achievements, rune.achievements);
        assert_eq!(codex.achievements.len(), 2);
        assert!(codex.achievements.iter().any(|entry| {
            entry.achievement_key == "ACH_WIN"
                && entry.unlocked
                && entry.unlocked_at == Some(1_700_000_001)
        }));
        assert!(codex.achievements.iter().any(|entry| {
            entry.achievement_key == "ACH_LOCKED" && !entry.unlocked && entry.unlocked_at.is_none()
        }));
    }

    #[test]
    fn rejects_partial_or_malformed_runtime_files() {
        assert!(
            parse_achievement_snapshot(AchievementParser::GoldbergJson, "{\"achievements\":")
                .is_err()
        );
        assert!(
            parse_achievement_snapshot(AchievementParser::CodexIni, "[ACH]\nAchieved=wat\n",)
                .is_err()
        );
        assert!(
            parse_achievement_snapshot(AchievementParser::CodexIni, "[ACH\nAchieved=1\n",).is_err()
        );
    }

    #[test]
    fn parses_definition_map_and_array_shapes() {
        let wrapped = r#"{
            "appid": 480,
            "achievements": {
                "ACH_WIN": {"displayName": "Winner", "description": "Win", "icon": "win.png", "icongray": "gray.png"}
            }
        }"#;
        let definitions = parse_definitions(wrapped).unwrap();
        assert_eq!(
            definitions,
            vec![AchievementDefinition {
                achievement_key: "ACH_WIN".to_string(),
                display_name: Some("Winner".to_string()),
                description: Some("Win".to_string()),
                icon: Some("win.png".to_string()),
                icon_gray: Some("gray.png".to_string()),
            }]
        );

        let array = r#"{"achievements":[{"name":"ACH_ARRAY","display_name":"Array entry"}]}"#;
        assert_eq!(
            parse_definitions(array).unwrap()[0].achievement_key,
            "ACH_ARRAY"
        );
    }

    #[test]
    fn timestamp_zero_and_locked_times_are_not_unlocks() {
        let input = r#"{"ACH_ZERO":{"earned":1,"earned_time":0},"ACH_MS":{"earned":true,"earned_time":1700000000000}}"#;
        let snapshot = parse_achievement_snapshot(AchievementParser::GoldbergJson, input).unwrap();
        let by_key = snapshot.by_key();
        assert_eq!(by_key["ACH_MS"].unlocked_at, Some(1_700_000_000));
        assert_eq!(by_key["ACH_ZERO"].unlocked_at, None);
    }

    #[test]
    fn untrusted_files_are_rejected_without_blocking() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("achievements.json");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(status.success());
        // A FIFO with no writer would block a plain open forever.
        assert!(parse_achievement_file(AchievementParser::GoldbergJson, &fifo).is_err());

        let device = dir.path().join("device.json");
        std::os::unix::fs::symlink("/dev/zero", &device).unwrap();
        assert!(parse_definition_file(&device).is_err());

        let large = dir.path().join("large.json");
        fs::File::create(&large)
            .unwrap()
            .set_len(MAX_ACHIEVEMENT_FILE_BYTES + 1)
            .unwrap();
        let error = parse_achievement_file(AchievementParser::GoldbergJson, &large).unwrap_err();
        assert!(error.to_string().contains("exceeds"));

        let valid = dir.path().join("valid.json");
        fs::write(
            &valid,
            r#"{"ACH":{"earned":true,"earned_time":1700000000}}"#,
        )
        .unwrap();
        assert!(parse_achievement_file(AchievementParser::GoldbergJson, &valid).is_ok());
    }
}
