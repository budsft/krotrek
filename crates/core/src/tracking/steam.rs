//! Official Steam client achievement state from `appcache/stats`.
//!
//! The Steam client keeps one binary KeyValues file per account and game,
//! `UserGameStats_<account>_<appid>.bin`, and one schema per game,
//! `UserGameStatsSchema_<appid>.bin`.  The schema maps each achievement's stat
//! id and bit to its API name; the user file holds each stat's bitfield and
//! per-bit unlock times.  Steam writes both on Linux the same way for native
//! and Proton games, below the Steam client's own data directory.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::achievements::{AchievementObservation, ParseError};

/// Valve's binary KeyValues type tags.
const KV_SECTION: u8 = 0x00;
const KV_STRING: u8 = 0x01;
const KV_INT32: u8 = 0x02;
const KV_FLOAT32: u8 = 0x03;
const KV_UINT64: u8 = 0x07;
const KV_END: u8 = 0x08;

/// Real files nest four or five levels; the cap only bounds hostile input.
const MAX_KV_DEPTH: usize = 32;

/// SteamID64 of account id 0 in the public universe.
const STEAM_ID64_BASE: u64 = 76_561_197_960_265_728;

const USER_STATS_PREFIX: &str = "UserGameStats_";
const STATS_SUFFIX: &str = ".bin";

#[derive(Debug, Clone, PartialEq)]
enum KvValue {
    Section(Vec<(String, KvValue)>),
    String(String),
    Int32(i32),
    Float32(f32),
    UInt64(u64),
}

/// Parse a binary KeyValues document into its top-level entries.
fn parse_kv(bytes: &[u8]) -> Result<Vec<(String, KvValue)>, ParseError> {
    let mut reader = KvReader { bytes, pos: 0 };
    let entries = reader.entries(0)?;
    if entries.is_empty() {
        return Err(ParseError::InvalidBinary(
            "Steam KeyValues file is empty".to_owned(),
        ));
    }
    Ok(entries)
}

struct KvReader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl KvReader<'_> {
    fn entries(&mut self, depth: usize) -> Result<Vec<(String, KvValue)>, ParseError> {
        if depth > MAX_KV_DEPTH {
            return Err(invalid("KeyValues nesting is too deep"));
        }
        let mut entries = Vec::new();
        loop {
            let Some(&tag) = self.bytes.get(self.pos) else {
                // The document may end without a final terminator, but a
                // nested section cut short means a partial write.
                return if depth == 0 {
                    Ok(entries)
                } else {
                    Err(invalid("KeyValues section is truncated"))
                };
            };
            self.pos += 1;
            if tag == KV_END {
                return Ok(entries);
            }
            let key = self.cstring()?;
            let value = match tag {
                KV_SECTION => KvValue::Section(self.entries(depth + 1)?),
                KV_STRING => KvValue::String(self.cstring()?),
                KV_INT32 => KvValue::Int32(i32::from_le_bytes(self.array()?)),
                KV_FLOAT32 => KvValue::Float32(f32::from_le_bytes(self.array()?)),
                KV_UINT64 => KvValue::UInt64(u64::from_le_bytes(self.array()?)),
                other => {
                    return Err(ParseError::InvalidBinary(format!(
                        "unsupported KeyValues type 0x{other:02x} for `{key}`"
                    )));
                }
            };
            entries.push((key, value));
        }
    }

    fn cstring(&mut self) -> Result<String, ParseError> {
        let rest = &self.bytes[self.pos..];
        let len = rest
            .iter()
            .position(|&byte| byte == 0)
            .ok_or_else(|| invalid("KeyValues string is truncated"))?;
        let value = String::from_utf8_lossy(&rest[..len]).into_owned();
        self.pos += len + 1;
        Ok(value)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], ParseError> {
        let bytes = self
            .bytes
            .get(self.pos..self.pos + N)
            .ok_or_else(|| invalid("KeyValues number is truncated"))?;
        self.pos += N;
        Ok(bytes.try_into().expect("slice has N bytes"))
    }
}

fn invalid(message: &str) -> ParseError {
    ParseError::InvalidBinary(message.to_owned())
}

fn child<'a>(entries: &'a [(String, KvValue)], key: &str) -> Option<&'a KvValue> {
    entries
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
        .map(|(_, value)| value)
}

fn decimal(value: &str) -> Option<u64> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

/// A stat id or bit index, which the schema stores as text or as a number.
fn index(value: &KvValue) -> Option<u32> {
    match value {
        KvValue::Int32(value) => u32::try_from(*value).ok(),
        KvValue::UInt64(value) => u32::try_from(*value).ok(),
        KvValue::String(value) => decimal(value.trim()).and_then(|value| u32::try_from(value).ok()),
        _ => None,
    }
}

fn index_key(key: &str) -> Option<u32> {
    decimal(key).and_then(|value| u32::try_from(value).ok())
}

/// The achievement bitfield of a stat; bit 31 makes the signed value negative.
fn bitfield(value: &KvValue) -> Option<u32> {
    match value {
        KvValue::Int32(value) => Some(*value as u32),
        KvValue::UInt64(value) => Some(*value as u32),
        _ => None,
    }
}

fn unlock_time(value: &KvValue) -> Option<i64> {
    let seconds = match value {
        KvValue::Int32(value) => i64::from(*value),
        KvValue::UInt64(value) => i64::try_from(*value).ok()?,
        KvValue::String(value) => i64::try_from(decimal(value.trim())?).ok()?,
        _ => return None,
    };
    (seconds > 0).then_some(seconds)
}

struct SchemaAchievement {
    api_name: String,
    stat_id: u32,
    bit: u32,
}

/// Collect `{ "<stat>": { "bits": { "<bit>": { "name": API, "bit": n } } } }`
/// wherever it appears below the schema root.
fn schema_achievements(entries: &[(String, KvValue)], found: &mut Vec<SchemaAchievement>) {
    for (key, value) in entries {
        let KvValue::Section(children) = value else {
            continue;
        };
        if let (Some(stat_id), Some(KvValue::Section(bits))) =
            (index_key(key), child(children, "bits"))
        {
            for (bit_key, bit_value) in bits {
                let KvValue::Section(bit_entry) = bit_value else {
                    continue;
                };
                let bit = child(bit_entry, "bit")
                    .and_then(index)
                    .or_else(|| index_key(bit_key));
                let api_name = match child(bit_entry, "name") {
                    Some(KvValue::String(name)) if !name.trim().is_empty() => name.trim(),
                    _ => continue,
                };
                if let Some(bit) = bit.filter(|bit| *bit < 32) {
                    found.push(SchemaAchievement {
                        api_name: api_name.to_owned(),
                        stat_id,
                        bit,
                    });
                }
            }
        }
        schema_achievements(children, found);
    }
}

#[derive(Default)]
struct StatState {
    bits: u32,
    times: BTreeMap<u32, i64>,
}

/// Collect every `{ "<stat>": { "data": bits, "AchievementTimes": {...} } }`.
fn user_stats(entries: &[(String, KvValue)], found: &mut BTreeMap<u32, StatState>) {
    for (key, value) in entries {
        let KvValue::Section(children) = value else {
            continue;
        };
        if let (Some(stat_id), Some(bits)) =
            (index_key(key), child(children, "data").and_then(bitfield))
        {
            let mut times = BTreeMap::new();
            let times_section = children.iter().find_map(|(name, value)| {
                let name = name.to_ascii_lowercase();
                matches!(
                    name.as_str(),
                    "achievementtimes" | "achievementstimes" | "achievement_times"
                )
                .then_some(value)
            });
            if let Some(KvValue::Section(entries)) = times_section {
                for (bit, time) in entries {
                    if let (Some(bit), Some(time)) = (index_key(bit), unlock_time(time)) {
                        times.insert(bit, time);
                    }
                }
            }
            found.entry(stat_id).or_insert(StatState { bits, times });
        }
        user_stats(children, found);
    }
}

/// Decode one user's stats file using the game's schema.
pub(crate) fn parse_steam_stats(
    stats: &[u8],
    schema: &[u8],
) -> Result<Vec<AchievementObservation>, ParseError> {
    let mut achievements = Vec::new();
    schema_achievements(&parse_kv(schema)?, &mut achievements);
    let mut stats_by_id = BTreeMap::new();
    user_stats(&parse_kv(stats)?, &mut stats_by_id);

    let mut seen = BTreeSet::new();
    let mut observations = Vec::with_capacity(achievements.len());
    for achievement in achievements {
        if !seen.insert(achievement.api_name.clone()) {
            continue;
        }
        let stat = stats_by_id.get(&achievement.stat_id);
        let unlocked = stat.is_some_and(|stat| (stat.bits >> achievement.bit) & 1 == 1);
        let unlocked_at = unlocked
            .then(|| stat.and_then(|stat| stat.times.get(&achievement.bit).copied()))
            .flatten();
        observations.push(AchievementObservation {
            achievement_key: achievement.api_name,
            unlocked,
            unlocked_at,
        });
    }
    observations.sort_by(|left, right| left.achievement_key.cmp(&right.achievement_key));
    Ok(observations)
}

/// A game's achievement definitions as its Steam schema stores them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamSchema {
    pub game_name: Option<String>,
    pub achievements: Vec<SteamSchemaAchievement>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamSchemaAchievement {
    pub api_name: String,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub hidden: bool,
    /// Steam CDN icon identifiers, usually a content hash.
    pub icon: Option<String>,
    pub icon_gray: Option<String>,
}

/// Read the achievement definitions in `UserGameStatsSchema_<appid>.bin`,
/// with text in `language` when the schema has it, else English.
pub fn read_steam_schema(path: &Path, language: &str) -> Result<SteamSchema, ParseError> {
    let entries = parse_kv(&super::achievements::read_bounded_regular_bytes(path)?)?;
    let game_name = entries.iter().find_map(|(_, value)| match value {
        KvValue::Section(children) => match child(children, "gamename") {
            Some(KvValue::String(name)) if !name.trim().is_empty() => Some(name.trim().to_owned()),
            _ => None,
        },
        _ => None,
    });
    let mut achievements = Vec::new();
    schema_definitions(&entries, language, &mut achievements);
    let mut seen = BTreeSet::new();
    achievements.retain(|entry: &SteamSchemaAchievement| seen.insert(entry.api_name.clone()));
    if achievements.is_empty() {
        return Err(ParseError::InvalidShape(
            "Steam schema has no achievements".to_owned(),
        ));
    }
    Ok(SteamSchema {
        game_name,
        achievements,
    })
}

/// Collect each `bits` entry's name, display text, and icons wherever the
/// `{ "<stat>": { "bits": { ... } } }` shape appears.
fn schema_definitions(
    entries: &[(String, KvValue)],
    language: &str,
    found: &mut Vec<SteamSchemaAchievement>,
) {
    for (key, value) in entries {
        let KvValue::Section(children) = value else {
            continue;
        };
        if let (Some(_), Some(KvValue::Section(bits))) = (index_key(key), child(children, "bits")) {
            for (_, bit_value) in bits {
                let KvValue::Section(bit_entry) = bit_value else {
                    continue;
                };
                let api_name = match child(bit_entry, "name") {
                    Some(KvValue::String(name)) if !name.trim().is_empty() => name.trim(),
                    _ => continue,
                };
                let display = match child(bit_entry, "display") {
                    Some(KvValue::Section(display)) => display.as_slice(),
                    _ => &[],
                };
                let text =
                    |key: &str| child(display, key).and_then(|value| localized(value, language));
                found.push(SteamSchemaAchievement {
                    api_name: api_name.to_owned(),
                    display_name: text("name"),
                    description: text("desc"),
                    hidden: child(display, "hidden")
                        .and_then(index)
                        .is_some_and(|value| value != 0),
                    icon: child(display, "icon").and_then(plain_text),
                    icon_gray: child(display, "icon_gray").and_then(plain_text),
                });
            }
        }
        schema_definitions(children, language, found);
    }
}

/// Text stored either directly or as `{ "<language>": text }`.
fn localized(value: &KvValue, language: &str) -> Option<String> {
    match value {
        KvValue::Section(translations) => [language, "english"]
            .iter()
            .find_map(|name| child(translations, name).and_then(plain_text))
            .or_else(|| translations.iter().find_map(|(_, text)| plain_text(text))),
        other => plain_text(other),
    }
}

fn plain_text(value: &KvValue) -> Option<String> {
    match value {
        KvValue::String(text) if !text.trim().is_empty() => Some(text.trim().to_owned()),
        _ => None,
    }
}

/// Split `UserGameStats_<account>_<appid>.bin` into its account and app ids.
pub(crate) fn parse_user_stats_file_name(name: &str) -> Option<(u64, u64)> {
    let ids = name
        .strip_prefix(USER_STATS_PREFIX)?
        .strip_suffix(STATS_SUFFIX)?;
    let (account, app_id) = ids.split_once('_')?;
    let account = decimal(account)?;
    let app_id = decimal(app_id).filter(|id| *id != 0)?;
    Some((account, app_id))
}

/// The schema written beside a user stats file.
pub(crate) fn schema_path_for(stats_path: &Path) -> Option<PathBuf> {
    let name = stats_path.file_name()?.to_str()?;
    let (_, app_id) = parse_user_stats_file_name(name)?;
    Some(stats_path.with_file_name(format!("UserGameStatsSchema_{app_id}{STATS_SUFFIX}")))
}

/// The 32-bit account id of the user marked `MostRecent` in Steam's
/// text-format `config/loginusers.vdf`.
pub(crate) fn most_recent_account_id(login_users: &str) -> Option<u64> {
    let tokens = vdf_tokens(login_users)?;
    let mut tokens = tokens.into_iter();
    let root = vdf_entries(&mut tokens, 0)?;
    let VdfValue::Section(users) = vdf_child(&root, "users")? else {
        return None;
    };
    users.iter().find_map(|(steam_id, value)| {
        let VdfValue::Section(fields) = value else {
            return None;
        };
        let most_recent =
            matches!(vdf_child(fields, "MostRecent"), Some(VdfValue::Text(flag)) if flag == "1");
        let steam_id = decimal(steam_id)?;
        (most_recent && steam_id > STEAM_ID64_BASE).then(|| steam_id - STEAM_ID64_BASE)
    })
}

/// Largest Steam library cache icon Krotrek copies.  Steam's are a few KiB.
const MAX_STEAM_ICON_BYTES: usize = 512 * 1024;

/// A game's name and icon as the local Steam client stores them, available
/// offline from the moment Steam launches it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocalSteamGame {
    pub title: Option<String>,
    pub icon: Option<SteamIcon>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SteamIcon {
    pub bytes: Vec<u8>,
    /// `jpg` or `png`, from the file's signature.
    pub extension: &'static str,
}

/// The Steam client's install directory, read from the `reaper` process that
/// Steam starts every game under: `<root>/steamrt64/reaper` (or
/// `ubuntu12_32/reaper` on older clients).  Flatpak and Snap Steam use real
/// host paths here too.
pub fn steam_root_from_command_line(command_line: &[String]) -> Option<PathBuf> {
    let reaper = Path::new(command_line.first()?);
    if !reaper.is_absolute() || reaper.file_name()? != "reaper" {
        return None;
    }
    let root = reaper.parent()?.parent()?;
    root.join("steamapps").is_dir().then(|| root.to_path_buf())
}

/// A Steam client installed for this user, found at a standard location.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct SteamInstall {
    /// How Steam was installed: `Steam`, `Steam (Flatpak)` or `Steam (Snap)`.
    pub label: &'static str,
    /// Its `appcache/stats`, with symlinks resolved.
    pub stats_path: PathBuf,
}

/// Steam clients at the standard places under `home`, each once even when
/// several paths lead to it (`~/.steam/steam` usually links to
/// `~/.local/share/Steam`).  `data_home` is `$XDG_DATA_HOME` when set.
pub fn installed_steam_clients(home: &Path, data_home: Option<&Path>) -> Vec<SteamInstall> {
    let data_home = data_home
        .filter(|path| path.is_absolute())
        .map_or_else(|| home.join(".local/share"), Path::to_path_buf);
    let candidates = [
        ("Steam", data_home.join("Steam")),
        ("Steam", home.join(".local/share/Steam")),
        ("Steam", home.join(".steam/steam")),
        ("Steam", home.join(".steam/root")),
        (
            "Steam (Flatpak)",
            home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"),
        ),
        (
            "Steam (Flatpak)",
            home.join(".var/app/com.valvesoftware.Steam/.steam/steam"),
        ),
        (
            "Steam (Snap)",
            home.join("snap/steam/common/.local/share/Steam"),
        ),
    ];
    let mut installs: Vec<SteamInstall> = Vec::new();
    for (label, root) in candidates {
        let Ok(stats_path) = std::fs::canonicalize(root.join("appcache/stats")) else {
            continue;
        };
        if stats_path.is_dir() && !installs.iter().any(|seen| seen.stats_path == stats_path) {
            installs.push(SteamInstall { label, stats_path });
        }
    }
    installs
}

/// Read a game's name from its `appmanifest` in any Steam library, and its
/// icon from the client's library cache.  Missing or unreadable pieces are
/// left out.
pub fn local_steam_game(steam_root: &Path, app_id: &str) -> LocalSteamGame {
    if decimal(app_id).is_none_or(|id| id == 0) {
        return LocalSteamGame::default();
    }
    LocalSteamGame {
        title: local_steam_title(steam_root, app_id),
        icon: steam_icon(steam_root, app_id),
    }
}

/// A game's name from its `appmanifest` in any Steam library, or failing
/// that from the achievement schema the client wrote when it last ran.
pub fn local_steam_title(steam_root: &Path, app_id: &str) -> Option<String> {
    if decimal(app_id).is_none_or(|id| id == 0) {
        return None;
    }
    steam_libraries(steam_root)
        .iter()
        .find_map(|library| {
            let manifest = library
                .join("steamapps")
                .join(format!("appmanifest_{app_id}.acf"));
            manifest_name(&read_vdf_text(&manifest)?)
        })
        .or_else(|| {
            let schema = steam_root
                .join("appcache/stats")
                .join(format!("UserGameStatsSchema_{app_id}{STATS_SUFFIX}"));
            read_steam_schema(&schema, "english").ok()?.game_name
        })
}

/// The playtime the Steam client records for one game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SteamPlaytime {
    pub app_id: String,
    pub minutes: u64,
    /// Unix seconds of the last launch, when Steam recorded one.
    pub last_played: Option<i64>,
    /// The client install the figures were read from.
    pub steam_root: PathBuf,
}

/// Playtime per game from the `localconfig.vdf` of the most recent account
/// of every installed Steam client, read without a network request.  A game
/// found in several clients keeps the largest figure.  Games Steam records
/// no playtime for are left out.
pub fn local_steam_playtime(home: &Path, data_home: Option<&Path>) -> Vec<SteamPlaytime> {
    let mut games = BTreeMap::<String, SteamPlaytime>::new();
    for install in installed_steam_clients(home, data_home) {
        let Some(steam_root) = install.stats_path.parent().and_then(Path::parent) else {
            continue;
        };
        let Some(text) = local_config_path(steam_root).and_then(|path| read_vdf_text(&path)) else {
            continue;
        };
        for (app_id, minutes, last_played) in parse_local_playtime(&text) {
            let entry = SteamPlaytime {
                app_id: app_id.clone(),
                minutes,
                last_played,
                steam_root: steam_root.to_path_buf(),
            };
            match games.get(&app_id) {
                Some(seen) if seen.minutes >= minutes => {}
                _ => {
                    games.insert(app_id, entry);
                }
            }
        }
    }
    games.into_values().collect()
}

/// `userdata/<account>/config/localconfig.vdf` of the account marked most
/// recent in `loginusers.vdf`, otherwise the most recently written one.
fn local_config_path(steam_root: &Path) -> Option<PathBuf> {
    let userdata = steam_root.join("userdata");
    let config = |account: &str| userdata.join(account).join("config/localconfig.vdf");
    if let Some(account) = read_vdf_text(&steam_root.join("config/loginusers.vdf"))
        .and_then(|text| most_recent_account_id(&text))
    {
        let path = config(&account.to_string());
        if path.is_file() {
            return Some(path);
        }
    }
    std::fs::read_dir(&userdata)
        .ok()?
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            decimal(&name).filter(|id| *id != 0)?;
            let path = config(&name);
            let modified = path.metadata().ok()?.modified().ok()?;
            Some((modified, path))
        })
        .max()
        .map(|(_, path)| path)
}

/// `(app id, minutes, last played)` for each game under
/// `UserLocalConfigStore/Software/Valve/Steam/apps` with a playtime.
fn parse_local_playtime(local_config: &str) -> Vec<(String, u64, Option<i64>)> {
    let Some(root) = vdf_tokens(local_config).and_then(|tokens| {
        let mut tokens = tokens.into_iter();
        vdf_entries(&mut tokens, 0)
    }) else {
        return Vec::new();
    };
    let mut node = &root;
    for key in ["UserLocalConfigStore", "Software", "Valve", "Steam", "apps"] {
        match vdf_child(node, key) {
            Some(VdfValue::Section(children)) => node = children,
            _ => return Vec::new(),
        }
    }
    let number = |fields: &[(String, VdfValue)], key: &str| match vdf_child(fields, key) {
        Some(VdfValue::Text(text)) => decimal(text.trim()),
        _ => None,
    };
    node.iter()
        .filter_map(|(app_id, value)| {
            let VdfValue::Section(fields) = value else {
                return None;
            };
            decimal(app_id).filter(|id| *id != 0)?;
            let minutes = number(fields, "Playtime").filter(|minutes| *minutes > 0)?;
            let last_played = number(fields, "LastPlayed")
                .filter(|seconds| *seconds > 0)
                .and_then(|seconds| i64::try_from(seconds).ok());
            Some((app_id.clone(), minutes, last_played))
        })
        .collect()
}

fn read_vdf_text(path: &Path) -> Option<String> {
    String::from_utf8(super::achievements::read_bounded_regular_bytes(path).ok()?).ok()
}

/// The client's own library followed by those in `libraryfolders.vdf`.
fn steam_libraries(steam_root: &Path) -> Vec<PathBuf> {
    let mut libraries = vec![steam_root.to_path_buf()];
    let folders = read_vdf_text(&steam_root.join("steamapps/libraryfolders.vdf"))
        .and_then(|text| {
            let mut tokens = vdf_tokens(&text)?.into_iter();
            vdf_entries(&mut tokens, 0)
        })
        .unwrap_or_default();
    if let Some(VdfValue::Section(entries)) = vdf_child(&folders, "libraryfolders") {
        for (_, value) in entries {
            if let VdfValue::Section(fields) = value
                && let Some(VdfValue::Text(path)) = vdf_child(fields, "path")
            {
                let path = PathBuf::from(path);
                if path.is_absolute() && !libraries.contains(&path) {
                    libraries.push(path);
                }
            }
        }
    }
    libraries
}

/// `"AppState" { "name" "..." }` from an `appmanifest_<appid>.acf`.
fn manifest_name(manifest: &str) -> Option<String> {
    let mut tokens = vdf_tokens(manifest)?.into_iter();
    let root = vdf_entries(&mut tokens, 0)?;
    let VdfValue::Section(state) = vdf_child(&root, "AppState")? else {
        return None;
    };
    let VdfValue::Text(name) = vdf_child(state, "name")? else {
        return None;
    };
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// Current clients keep the icon as `librarycache/<appid>/<sha1>.jpg` beside
/// named artwork such as `logo.png`; older ones as
/// `librarycache/<appid>_icon.jpg`.
fn steam_icon(steam_root: &Path, app_id: &str) -> Option<SteamIcon> {
    let cache = steam_root.join("appcache/librarycache");
    let mut candidates = std::fs::read_dir(cache.join(app_id))
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.file_stem()
                .and_then(|stem| stem.to_str())
                .is_some_and(|stem| stem.len() == 40 && stem.bytes().all(|b| b.is_ascii_hexdigit()))
        })
        .collect::<Vec<_>>();
    candidates.sort();
    candidates.push(cache.join(format!("{app_id}_icon.jpg")));
    candidates.iter().find_map(|path| {
        let bytes = super::achievements::read_bounded_regular_bytes(path).ok()?;
        let extension = if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
            "jpg"
        } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            "png"
        } else {
            return None;
        };
        (bytes.len() <= MAX_STEAM_ICON_BYTES).then_some(SteamIcon { bytes, extension })
    })
}

enum VdfToken {
    Text(String),
    Open,
    Close,
}

enum VdfValue {
    Text(String),
    Section(Vec<(String, VdfValue)>),
}

fn vdf_tokens(input: &str) -> Option<Vec<VdfToken>> {
    let mut tokens = Vec::new();
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '{' => tokens.push(VdfToken::Open),
            '}' => tokens.push(VdfToken::Close),
            '"' => {
                let mut text = String::new();
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => text.push(chars.next()?),
                        other => text.push(other),
                    }
                }
                tokens.push(VdfToken::Text(text));
            }
            '/' if chars.peek() == Some(&'/') => {
                for next in chars.by_ref() {
                    if next == '\n' {
                        break;
                    }
                }
            }
            // Whitespace and conditionals such as `[$WIN32]` carry no data.
            _ => {}
        }
    }
    Some(tokens)
}

fn vdf_entries(
    tokens: &mut impl Iterator<Item = VdfToken>,
    depth: usize,
) -> Option<Vec<(String, VdfValue)>> {
    if depth > MAX_KV_DEPTH {
        return None;
    }
    let mut entries = Vec::new();
    loop {
        let key = match tokens.next() {
            None if depth == 0 => return Some(entries),
            Some(VdfToken::Close) if depth > 0 => return Some(entries),
            Some(VdfToken::Text(key)) => key,
            _ => return None,
        };
        let value = match tokens.next()? {
            VdfToken::Text(text) => VdfValue::Text(text),
            VdfToken::Open => VdfValue::Section(vdf_entries(tokens, depth + 1)?),
            VdfToken::Close => return None,
        };
        entries.push((key, value));
    }
}

fn vdf_child<'a>(entries: &'a [(String, VdfValue)], key: &str) -> Option<&'a VdfValue> {
    entries
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
        .map(|(_, value)| value)
}

#[cfg(test)]
pub(crate) mod test_support {
    //! Builders for synthetic binary KeyValues files with the shapes that
    //! Steam writes.

    use super::*;

    pub enum Kv<'a> {
        Section(&'a str, Vec<Kv<'a>>),
        Str(&'a str, &'a str),
        Int(&'a str, i32),
    }

    pub fn encode(entries: &[Kv<'_>]) -> Vec<u8> {
        let mut out = Vec::new();
        write_entries(&mut out, entries);
        out
    }

    fn write_entries(out: &mut Vec<u8>, entries: &[Kv<'_>]) {
        for entry in entries {
            let (tag, key) = match entry {
                Kv::Section(key, _) => (KV_SECTION, key),
                Kv::Str(key, _) => (KV_STRING, key),
                Kv::Int(key, _) => (KV_INT32, key),
            };
            out.push(tag);
            out.extend_from_slice(key.as_bytes());
            out.push(0);
            match entry {
                Kv::Section(_, children) => write_entries(out, children),
                Kv::Str(_, value) => {
                    out.extend_from_slice(value.as_bytes());
                    out.push(0);
                }
                Kv::Int(_, value) => out.extend_from_slice(&value.to_le_bytes()),
            }
        }
        out.push(KV_END);
    }

    fn bit_entry<'a>(bit: &'a str, name: &'a str) -> Kv<'a> {
        Kv::Section(
            bit,
            vec![
                Kv::Str("name", name),
                Kv::Section(
                    "display",
                    vec![
                        Kv::Section(
                            "name",
                            vec![Kv::Str("english", name), Kv::Str("german", "Deutsch")],
                        ),
                        Kv::Section("desc", vec![Kv::Str("english", "Do it")]),
                        Kv::Int("hidden", i32::from(name == "ACH_D")),
                        Kv::Str("icon", "0123456789abcdef0123456789abcdef01234567"),
                        Kv::Str("icon_gray", "89abcdef0123456789abcdef0123456789abcdef"),
                    ],
                ),
            ],
        )
    }

    /// Schema with `ACH_A`..`ACH_C` in stat 1 bits 0..2 and `ACH_D` in stat 2.
    pub fn schema_file() -> Vec<u8> {
        encode(&[Kv::Section(
            "480",
            vec![
                Kv::Str("gamename", "Spacewar"),
                Kv::Section(
                    "stats",
                    vec![
                        Kv::Section(
                            "1",
                            vec![
                                Kv::Str("type", "4"),
                                Kv::Section(
                                    "bits",
                                    vec![
                                        bit_entry("0", "ACH_A"),
                                        bit_entry("1", "ACH_B"),
                                        bit_entry("2", "ACH_C"),
                                    ],
                                ),
                            ],
                        ),
                        Kv::Section(
                            "2",
                            vec![
                                Kv::Str("type", "ACHIEVEMENTS"),
                                Kv::Section("bits", vec![bit_entry("0", "ACH_D")]),
                            ],
                        ),
                        Kv::Section(
                            "3",
                            vec![Kv::Str("type", "1"), Kv::Str("name", "STAT_KILLS")],
                        ),
                    ],
                ),
            ],
        )])
    }

    /// `ACH_A` unlocked with a time, `ACH_C` unlocked without one, and
    /// `ACH_D` unlocked through bit 0 of stat 2.
    pub fn user_stats_file() -> Vec<u8> {
        encode(&[Kv::Section(
            "cache",
            vec![
                Kv::Int("crc", 12345),
                Kv::Int("PendingChanges", 0),
                Kv::Section(
                    "1",
                    vec![
                        Kv::Int("data", 0b101),
                        Kv::Section("AchievementTimes", vec![Kv::Int("0", 1_700_000_000)]),
                    ],
                ),
                Kv::Section(
                    "2",
                    vec![
                        Kv::Int("data", 1),
                        Kv::Section("AchievementTimes", vec![Kv::Int("0", 1_700_000_500)]),
                    ],
                ),
                Kv::Section("3", vec![Kv::Int("data", 42)]),
            ],
        )])
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;

    fn by_key(observations: &[AchievementObservation]) -> BTreeMap<&str, &AchievementObservation> {
        observations
            .iter()
            .map(|entry| (entry.achievement_key.as_str(), entry))
            .collect()
    }

    #[test]
    fn decodes_unlocks_and_times_through_the_schema() {
        let observations = parse_steam_stats(&user_stats_file(), &schema_file()).unwrap();
        let keys: Vec<_> = observations
            .iter()
            .map(|entry| entry.achievement_key.as_str())
            .collect();
        assert_eq!(keys, ["ACH_A", "ACH_B", "ACH_C", "ACH_D"]);
        let by_key = by_key(&observations);
        assert!(by_key["ACH_A"].unlocked);
        assert_eq!(by_key["ACH_A"].unlocked_at, Some(1_700_000_000));
        assert!(!by_key["ACH_B"].unlocked);
        assert!(by_key["ACH_C"].unlocked);
        assert_eq!(by_key["ACH_C"].unlocked_at, None);
        assert!(by_key["ACH_D"].unlocked);
        assert_eq!(by_key["ACH_D"].unlocked_at, Some(1_700_000_500));
    }

    #[test]
    fn reads_definitions_and_icons_from_the_schema() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("UserGameStatsSchema_480.bin");
        std::fs::write(&path, schema_file()).unwrap();

        let schema = read_steam_schema(&path, "german").unwrap();
        assert_eq!(schema.game_name.as_deref(), Some("Spacewar"));
        let names: Vec<_> = schema
            .achievements
            .iter()
            .map(|entry| entry.api_name.as_str())
            .collect();
        assert_eq!(names, ["ACH_A", "ACH_B", "ACH_C", "ACH_D"]);
        let first = &schema.achievements[0];
        assert_eq!(first.display_name.as_deref(), Some("Deutsch"));
        // German has no description, so English is used.
        assert_eq!(first.description.as_deref(), Some("Do it"));
        assert_eq!(
            first.icon.as_deref(),
            Some("0123456789abcdef0123456789abcdef01234567")
        );
        assert!(!first.hidden && schema.achievements[3].hidden);

        let english = read_steam_schema(&path, "english").unwrap();
        assert_eq!(
            english.achievements[0].display_name.as_deref(),
            Some("ACH_A")
        );
        std::fs::write(&path, encode(&[Kv::Section("480", vec![])])).unwrap();
        assert!(read_steam_schema(&path, "english").is_err());
    }

    #[test]
    fn stat_missing_from_user_file_means_locked() {
        let stats = encode(&[Kv::Section("cache", vec![Kv::Int("crc", 1)])]);
        let observations = parse_steam_stats(&stats, &schema_file()).unwrap();
        assert_eq!(observations.len(), 4);
        assert!(observations.iter().all(|entry| !entry.unlocked));
    }

    #[test]
    fn bit_31_is_read_from_a_negative_bitfield() {
        let schema = encode(&[Kv::Section(
            "1",
            vec![Kv::Section(
                "bits",
                vec![Kv::Section("31", vec![Kv::Str("name", "ACH_TOP")])],
            )],
        )]);
        let stats = encode(&[Kv::Section("1", vec![Kv::Int("data", i32::MIN)])]);
        let observations = parse_steam_stats(&stats, &schema).unwrap();
        assert!(observations[0].unlocked);
    }

    #[test]
    fn explicit_bit_overrides_the_entry_key() {
        let schema = encode(&[Kv::Section(
            "1",
            vec![Kv::Section(
                "bits",
                vec![Kv::Section(
                    "0",
                    vec![Kv::Str("name", "ACH_X"), Kv::Int("bit", 3)],
                )],
            )],
        )]);
        let stats = encode(&[Kv::Section("1", vec![Kv::Int("data", 0b1000)])]);
        assert!(parse_steam_stats(&stats, &schema).unwrap()[0].unlocked);
    }

    #[test]
    fn truncated_or_empty_files_are_errors() {
        let full = user_stats_file();
        for len in [0, 1, 5, full.len() / 2, full.len() - 2] {
            assert!(
                parse_steam_stats(&full[..len], &schema_file()).is_err(),
                "length {len} should be rejected"
            );
        }
        assert!(parse_steam_stats(&full, &[]).is_err());
    }

    #[test]
    fn unknown_type_tags_are_errors() {
        let mut stats = user_stats_file();
        stats[0] = 0x05;
        assert!(matches!(
            parse_steam_stats(&stats, &schema_file()),
            Err(ParseError::InvalidBinary(_))
        ));
    }

    #[test]
    fn deep_nesting_is_rejected() {
        let mut bytes = Vec::new();
        for _ in 0..=MAX_KV_DEPTH + 1 {
            bytes.extend_from_slice(&[KV_SECTION, b'a', 0]);
        }
        assert!(parse_kv(&bytes).is_err());
    }

    #[test]
    fn parses_user_stats_file_names() {
        assert_eq!(
            parse_user_stats_file_name("UserGameStats_12345_480.bin"),
            Some((12345, 480))
        );
        assert_eq!(
            parse_user_stats_file_name("UserGameStatsSchema_480.bin"),
            None
        );
        assert_eq!(
            parse_user_stats_file_name("UserGameStats_12345_0.bin"),
            None
        );
        assert_eq!(parse_user_stats_file_name("UserGameStats_x_480.bin"), None);
        assert_eq!(
            schema_path_for(Path::new("/s/UserGameStats_7_480.bin")),
            Some(PathBuf::from("/s/UserGameStatsSchema_480.bin"))
        );
    }

    #[test]
    fn finds_most_recent_login_user() {
        let vdf = r#""users"
{
	"76561197960265729"
	{
		"AccountName"		"first"
		"MostRecent"		"0"
	}
	"76561197960265738"
	{
		"AccountName"		"sec\"ond"
		"mostrecent"		"1"
	}
}
"#;
        assert_eq!(most_recent_account_id(vdf), Some(10));
        assert_eq!(most_recent_account_id("\"users\" { \"1\" {"), None);
        assert_eq!(most_recent_account_id(""), None);
    }

    #[test]
    fn installed_steam_clients_are_found_once_each() {
        use std::fs;
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let native = home.join(".local/share/Steam");
        fs::create_dir_all(native.join("appcache/stats")).unwrap();
        fs::create_dir_all(home.join(".steam")).unwrap();
        std::os::unix::fs::symlink(&native, home.join(".steam/steam")).unwrap();
        let flatpak = home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam");
        fs::create_dir_all(flatpak.join("appcache/stats")).unwrap();
        // A Snap folder without the client's stats is not an install.
        fs::create_dir_all(home.join("snap/steam/common/.local/share/Steam")).unwrap();

        let found = installed_steam_clients(home, None);
        assert_eq!(
            found,
            [
                SteamInstall {
                    label: "Steam",
                    stats_path: fs::canonicalize(native.join("appcache/stats")).unwrap(),
                },
                SteamInstall {
                    label: "Steam (Flatpak)",
                    stats_path: fs::canonicalize(flatpak.join("appcache/stats")).unwrap(),
                },
            ]
        );
        assert!(installed_steam_clients(&home.join("nobody"), None).is_empty());
    }

    #[test]
    fn launched_game_name_and_icon_come_from_the_local_steam_client() {
        use std::fs;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Steam");
        let library = dir.path().join("games");
        fs::create_dir_all(root.join("steamrt64")).unwrap();
        fs::create_dir_all(root.join("steamapps")).unwrap();
        fs::create_dir_all(library.join("steamapps")).unwrap();
        fs::write(
            root.join("steamapps/libraryfolders.vdf"),
            format!(
                "\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n}}\n",
                root.display(),
                library.display()
            ),
        )
        .unwrap();
        fs::write(
            library.join("steamapps/appmanifest_480.acf"),
            "\"AppState\"\n{\n\t\"appid\"\t\t\"480\"\n\t\"name\"\t\t\"Spacewar\"\n}\n",
        )
        .unwrap();
        let cache = root.join("appcache/librarycache");
        fs::create_dir_all(cache.join("480")).unwrap();
        fs::write(cache.join("480/logo.png"), b"\x89PNG\r\n\x1a\nlogo").unwrap();
        fs::write(
            cache.join("480/59b07284b33b50896e1f107501d56db5daa166dd.jpg"),
            b"\xff\xd8\xff\xe0icon",
        )
        .unwrap();
        fs::write(cache.join("570_icon.jpg"), b"\xff\xd8\xff\xe0old").unwrap();

        let reaper = root.join("steamrt64/reaper").display().to_string();
        let found = steam_root_from_command_line(&[reaper, "SteamLaunch".into()]).unwrap();
        assert_eq!(found, root);
        assert_eq!(
            local_steam_game(&found, "480"),
            LocalSteamGame {
                title: Some("Spacewar".to_owned()),
                icon: Some(SteamIcon {
                    bytes: b"\xff\xd8\xff\xe0icon".to_vec(),
                    extension: "jpg",
                }),
            }
        );
        // Not installed, but an older client cached its icon.
        let legacy = local_steam_game(&found, "570");
        assert_eq!(legacy.title, None);
        assert_eq!(legacy.icon.unwrap().bytes, b"\xff\xd8\xff\xe0old");
        assert_eq!(
            local_steam_game(&found, "../480"),
            LocalSteamGame::default()
        );
        assert_eq!(
            steam_root_from_command_line(&["/usr/bin/game".into()]),
            None
        );
    }

    #[test]
    fn local_playtime_comes_from_the_most_recent_account() {
        use std::fs;
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join(".local/share/Steam");
        fs::create_dir_all(root.join("appcache/stats")).unwrap();
        fs::create_dir_all(root.join("config")).unwrap();
        fs::write(
            root.join("config/loginusers.vdf"),
            format!(
                "\"users\" {{ \"{}\" {{ \"MostRecent\" \"1\" }} }}",
                STEAM_ID64_BASE + 22
            ),
        )
        .unwrap();
        let local_config = |account: &str, body: &str| {
            let dir = root.join("userdata").join(account).join("config");
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                dir.join("localconfig.vdf"),
                format!(
                    "\"UserLocalConfigStore\" {{ \"Software\" {{ \"Valve\" {{ \"Steam\" {{ \"apps\" {{ {body} }} }} }} }} }}"
                ),
            )
            .unwrap();
        };
        local_config("11", "\"620\" { \"Playtime\" \"999\" }");
        local_config(
            "22",
            "\"480\" { \"LastPlayed\" \"1796556451\" \"Playtime2wks\" \"12\" \"Playtime\" \"125\" }
             \"570\" { \"LastPlayed\" \"1796551549\" }
             \"0\" { \"Playtime\" \"5\" }
             \"730\" { \"Playtime\" \"3\" \"LastPlayed\" \"0\" }",
        );
        let games = local_steam_playtime(home.path(), None);
        let root = fs::canonicalize(&root).unwrap();
        assert_eq!(
            games,
            vec![
                SteamPlaytime {
                    app_id: "480".into(),
                    minutes: 125,
                    last_played: Some(1_796_556_451),
                    steam_root: root.clone(),
                },
                SteamPlaytime {
                    app_id: "730".into(),
                    minutes: 3,
                    last_played: None,
                    steam_root: root,
                },
            ]
        );
    }
}
