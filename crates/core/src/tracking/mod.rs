//! Pure, host-side tracking primitives used by the Krotrek daemon.
//!
//! The tracking module deliberately has no Tokio, D-Bus, filesystem watcher, or
//! database dependency.  The daemon can call these small pieces from whatever
//! scheduling and persistence layer it uses, while tests can exercise the
//! parsers and process/session invariants without a desktop session.

mod achievements;
mod discovery;
mod process;
mod session;
pub(crate) mod steam;

pub use achievements::{
    AchievementDefinition, AchievementObservation, AchievementParser, AchievementSnapshot,
    ParseError, parse_achievement_file, parse_achievement_snapshot, parse_definition_file,
    parse_definitions,
};
pub use discovery::{
    AchievementSource, DiscoveredSource, DiscoveryIssue, DiscoveryReport, ParserKind,
    discover_selected_context, discover_selected_root, discover_selected_roots,
    faugus_executable_for_prefix,
};
pub use process::{
    ProcScanner, ProcessCandidate, ProcessIdentity, ProcessMatcher, ProcessScanError,
    resolve_wine_drive_path,
};
pub use session::{
    CompletedSession, OpenSessionCheckpoint, SessionEvent, SessionTracker, SessionTrackerState,
};
pub use steam::{
    LocalSteamGame, SteamIcon, SteamInstall, SteamPlaytime, SteamSchema, SteamSchemaAchievement,
    installed_steam_clients, local_steam_game, local_steam_playtime, local_steam_title,
    read_steam_schema, steam_root_from_command_line,
};
