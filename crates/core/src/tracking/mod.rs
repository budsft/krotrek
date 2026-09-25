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

pub use achievements::{
    parse_achievement_file, parse_achievement_snapshot, parse_definition_file, parse_definitions,
    AchievementDefinition, AchievementObservation, AchievementParser, AchievementSnapshot,
    ParseError,
};
pub use discovery::{
    discover_selected_context, discover_selected_root, discover_selected_roots,
    faugus_executable_for_prefix, AchievementSource, DiscoveredSource, DiscoveryIssue,
    DiscoveryReport, ParserKind,
};
pub use process::{
    resolve_wine_drive_path, ProcScanner, ProcessCandidate, ProcessIdentity, ProcessMatcher,
    ProcessScanError,
};
pub use session::{
    CompletedSession, OpenSessionCheckpoint, SessionEvent, SessionTracker, SessionTrackerState,
};
