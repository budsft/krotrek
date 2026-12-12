//! Portable play-history files exchanged between Krotrek instances.
//!
//! An export carries completed sessions and achievement unlocks grouped by
//! game.  Importing is idempotent: sessions are keyed by their UUID, and
//! unlocks keep the earliest known time, matching Krollect's own merge rules.

use crate::Timestamp;
use crate::models::{SteamAppId, canonical_steam_app_id};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use thiserror::Error;
use uuid::Uuid;

pub const EXPORT_FORMAT: &str = "krotrek-sessions";
pub const EXPORT_VERSION: u32 = 1;
/// Upper bound on the import file the UI reads into memory.
pub const MAX_EXPORT_BYTES: u64 = 16 * 1024 * 1024;
/// The origin of sessions imported from the Steam client's own playtime
/// record, so they are listed apart from sessions recorded by Krotrek.
pub const STEAM_ORIGIN_ID: Uuid = Uuid::from_u128(0x6b72_6f74_7265_6b5f_7374_6561_6d00_0001);
pub const STEAM_ORIGIN_LABEL: &str = "Steam";
const MAX_TITLE_CHARS: usize = 256;
const MAX_LABEL_CHARS: usize = 256;
const MAX_ACHIEVEMENT_KEY_BYTES: usize = 256;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[error("{0}")]
pub struct TransferError(pub String);

fn invalid(message: impl Into<String>) -> TransferError {
    TransferError(message.into())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportOrigin {
    pub instance_id: Uuid,
    #[serde(default)]
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportSession {
    pub session_id: Uuid,
    pub duration_seconds: u64,
    pub ended_at: Timestamp,
    pub origin: ExportOrigin,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportAchievement {
    pub achievement_key: String,
    #[serde(default)]
    pub unlocked_at: Option<Timestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportGame {
    pub app_id: SteamAppId,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub sessions: Vec<ExportSession>,
    #[serde(default)]
    pub achievements: Vec<ExportAchievement>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionExport {
    pub format: String,
    pub version: u32,
    pub exported_at: Timestamp,
    pub exporter: ExportOrigin,
    #[serde(default)]
    pub games: Vec<ExportGame>,
}

/// What the UI asks the daemon to put into an export file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportRequest {
    #[serde(default)]
    pub session_ids: Vec<Uuid>,
    /// Games whose achievement unlocks are included, with or without sessions.
    #[serde(default)]
    pub achievement_app_ids: Vec<SteamAppId>,
}

/// One completed session as listed on the Transfer page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferSession {
    pub session_id: Uuid,
    pub profile_id: Uuid,
    pub app_id: SteamAppId,
    pub title: String,
    pub duration_seconds: u64,
    pub ended_at: Timestamp,
    /// `None` when the session was recorded on this machine.
    pub origin_label: Option<String>,
    pub imported_at: Option<Timestamp>,
    pub exported_at: Option<Timestamp>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportGameReport {
    pub app_id: SteamAppId,
    pub title: String,
    pub creates_game: bool,
    pub sessions_new: u64,
    pub sessions_duplicate: u64,
    pub sessions_conflict: u64,
    pub unlocks_new: u64,
    pub unlocks_updated: u64,
    pub unlocks_unchanged: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportReport {
    pub exporter_label: String,
    pub exported_at: Option<Timestamp>,
    pub games: Vec<ImportGameReport>,
    pub games_created: u64,
    pub sessions_new: u64,
    pub sessions_duplicate: u64,
    pub sessions_conflict: u64,
    pub unlocks_new: u64,
    pub unlocks_updated: u64,
}

impl ImportReport {
    pub fn push(&mut self, game: ImportGameReport) {
        self.games_created += u64::from(game.creates_game);
        self.sessions_new += game.sessions_new;
        self.sessions_duplicate += game.sessions_duplicate;
        self.sessions_conflict += game.sessions_conflict;
        self.unlocks_new += game.unlocks_new;
        self.unlocks_updated += game.unlocks_updated;
        self.games.push(game);
    }
}

impl SessionExport {
    pub fn new(exporter: ExportOrigin) -> Self {
        Self {
            format: EXPORT_FORMAT.to_owned(),
            version: EXPORT_VERSION,
            exported_at: Timestamp::now(),
            exporter,
            games: Vec::new(),
        }
    }

    /// Parse and validate a whole document; an invalid file is rejected as a
    /// whole so an import never applies half of a malformed export.
    pub fn from_json(json: &str) -> Result<Self, TransferError> {
        if json.len() as u64 > MAX_EXPORT_BYTES {
            return Err(invalid("the export file is larger than 16 MiB"));
        }
        let header: serde_json::Value = serde_json::from_str(json)
            .map_err(|error| invalid(format!("the file is not valid JSON: {error}")))?;
        if header.get("format").and_then(|value| value.as_str()) != Some(EXPORT_FORMAT) {
            return Err(invalid("the file is not a Krotrek session export"));
        }
        match header.get("version").and_then(|value| value.as_u64()) {
            Some(version) if version == u64::from(EXPORT_VERSION) => {}
            Some(version) if version > u64::from(EXPORT_VERSION) => {
                return Err(invalid(format!(
                    "the export uses format version {version}; update Krotrek to import it"
                )));
            }
            _ => return Err(invalid("the export has an unsupported format version")),
        }
        let mut export: Self = serde_json::from_value(header)
            .map_err(|error| invalid(format!("the export is malformed: {error}")))?;
        export.normalize()?;
        Ok(export)
    }

    fn normalize(&mut self) -> Result<(), TransferError> {
        let latest_end = Timestamp::now() + time::Duration::hours(24);
        self.exporter.label = clean_label(&self.exporter.label);
        let mut app_ids = HashSet::new();
        let mut session_ids = HashSet::new();
        for game in &mut self.games {
            game.app_id = canonical_steam_app_id(&game.app_id)
                .map_err(|_| invalid(format!("invalid Steam app id: {:?}", game.app_id)))?;
            if !app_ids.insert(game.app_id.clone()) {
                return Err(invalid(format!(
                    "game {} appears more than once",
                    game.app_id
                )));
            }
            let title = game.title.trim();
            game.title = if title.is_empty() {
                format!("Steam {}", game.app_id)
            } else {
                title.chars().take(MAX_TITLE_CHARS).collect()
            };
            for session in &mut game.sessions {
                if session.duration_seconds == 0 || i64::try_from(session.duration_seconds).is_err()
                {
                    return Err(invalid(format!(
                        "session {} has an invalid duration",
                        session.session_id
                    )));
                }
                if session.ended_at > latest_end {
                    return Err(invalid(format!(
                        "session {} ends in the future",
                        session.session_id
                    )));
                }
                if !session_ids.insert(session.session_id) {
                    return Err(invalid(format!(
                        "session {} appears more than once",
                        session.session_id
                    )));
                }
                session.origin.label = clean_label(&session.origin.label);
            }
            let mut keys = HashSet::new();
            for achievement in &game.achievements {
                let key = &achievement.achievement_key;
                if key.is_empty() || key.len() > MAX_ACHIEVEMENT_KEY_BYTES || key.trim() != key {
                    return Err(invalid(format!(
                        "game {} has an invalid achievement key",
                        game.app_id
                    )));
                }
                if !keys.insert(key.clone()) {
                    return Err(invalid(format!(
                        "achievement {key} appears more than once for game {}",
                        game.app_id
                    )));
                }
            }
        }
        Ok(())
    }
}

fn clean_label(value: &str) -> String {
    value
        .trim()
        .chars()
        .filter(|character| !character.is_control())
        .take(MAX_LABEL_CHARS)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document() -> serde_json::Value {
        serde_json::json!({
            "format": "krotrek-sessions",
            "version": 1,
            "exported_at": "2026-12-05T10:00:00Z",
            "exporter": {"instance_id": Uuid::nil(), "label": " laptop "},
            "games": [{
                "app_id": "480",
                "title": "",
                "sessions": [{
                    "session_id": Uuid::from_u128(1),
                    "duration_seconds": 60,
                    "ended_at": "2026-12-03T22:30:00Z",
                    "origin": {"instance_id": Uuid::nil(), "label": "laptop"}
                }],
                "achievements": [{"achievement_key": "WIN", "unlocked_at": null}],
                "future_field": true
            }]
        })
    }

    type DocumentEdit = Box<dyn Fn(&mut serde_json::Value)>;

    fn parse(value: &serde_json::Value) -> Result<SessionExport, TransferError> {
        SessionExport::from_json(&value.to_string())
    }

    #[test]
    fn valid_document_is_normalized() {
        let export = parse(&document()).unwrap();
        assert_eq!(export.exporter.label, "laptop");
        assert_eq!(export.games[0].title, "Steam 480");
        assert_eq!(export.games[0].sessions[0].duration_seconds, 60);
    }

    #[test]
    fn exported_document_round_trips() {
        let mut export = SessionExport::new(ExportOrigin {
            instance_id: Uuid::nil(),
            label: "desk".into(),
        });
        export.games.push(ExportGame {
            app_id: "620".into(),
            title: "Portal 2".into(),
            sessions: Vec::new(),
            achievements: vec![ExportAchievement {
                achievement_key: "A".into(),
                unlocked_at: None,
            }],
        });
        let json = serde_json::to_string(&export).unwrap();
        assert_eq!(SessionExport::from_json(&json).unwrap(), export);
    }

    #[test]
    fn invalid_documents_are_rejected_whole() {
        let cases: Vec<(&str, DocumentEdit)> = vec![
            ("format", Box::new(|doc| doc["format"] = "other".into())),
            ("version", Box::new(|doc| doc["version"] = 2.into())),
            (
                "app id",
                Box::new(|doc| doc["games"][0]["app_id"] = "0480".into()),
            ),
            (
                "duration",
                Box::new(|doc| doc["games"][0]["sessions"][0]["duration_seconds"] = 0.into()),
            ),
            (
                "future",
                Box::new(|doc| {
                    doc["games"][0]["sessions"][0]["ended_at"] = "2999-01-01T00:00:00Z".into()
                }),
            ),
            (
                "duplicate session",
                Box::new(|doc| {
                    let session = doc["games"][0]["sessions"][0].clone();
                    doc["games"][0]["sessions"]
                        .as_array_mut()
                        .unwrap()
                        .push(session);
                }),
            ),
            (
                "duplicate game",
                Box::new(|doc| {
                    let game = doc["games"][0].clone();
                    doc["games"].as_array_mut().unwrap().push(game);
                }),
            ),
            (
                "untrimmed key",
                Box::new(|doc| {
                    doc["games"][0]["achievements"][0]["achievement_key"] = " WIN".into()
                }),
            ),
        ];
        for (name, edit) in cases {
            let mut value = document();
            edit(&mut value);
            assert!(parse(&value).is_err(), "{name} should be rejected");
        }
        assert!(SessionExport::from_json("not json").is_err());
    }
}
