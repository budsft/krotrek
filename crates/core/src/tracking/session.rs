//! Monotonic play-session accounting.
//!
//! A tracker receives the set of matching process identities from each `/proc`
//! scan.  It accounts for the union of that set, so a game helper process or a
//! second matching instance cannot multiply playtime.  The daemon persists the
//! returned checkpoint every ~15 seconds and can close it after a crash/reboot
//! without using wall-clock deltas for duration.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::process::ProcessIdentity;

/// A completed session ready for local persistence or Krollect sync.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CompletedSession {
    pub session_id: Uuid,
    pub game_id: String,
    pub duration_seconds: u64,
    /// Unix seconds supplied by the daemon's wall clock at close/checkpoint.
    /// It is not used to calculate `duration_seconds`.
    pub ended_at_unix: i64,
}

/// Durable representation of a still-open session.
///
/// `duration_millis` is cumulative monotonic time already observed.  The
/// checkpoint timestamp is informational/recovery metadata only; after a
/// crash, callers close the session at that checkpoint and never infer extra
/// playtime from the wall clock.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct OpenSessionCheckpoint {
    pub session_id: Uuid,
    pub game_id: String,
    pub started_at_unix: i64,
    pub duration_millis: u64,
    pub checkpointed_at_unix: i64,
    pub active_processes: Vec<ProcessIdentity>,
}

impl OpenSessionCheckpoint {
    pub fn duration_seconds(&self) -> u64 {
        self.duration_millis / 1_000
    }

    /// Close a persisted checkpoint after daemon restart.  A zero-second
    /// checkpoint is intentionally discarded.
    pub fn recover(&self) -> Option<CompletedSession> {
        let duration_seconds = self.duration_seconds();
        (duration_seconds > 0).then(|| CompletedSession {
            session_id: self.session_id,
            game_id: self.game_id.clone(),
            duration_seconds,
            ended_at_unix: self.checkpointed_at_unix,
        })
    }
}

/// Full in-memory state useful to a daemon's persistence adapter.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SessionTrackerState {
    pub game_id: String,
    pub paused: bool,
    pub active_session: Option<OpenSessionCheckpoint>,
}

/// Notifications emitted by an observation tick.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum SessionEvent {
    Started { session_id: Uuid, game_id: String },
    Completed(CompletedSession),
}

struct OpenSession {
    session_id: Uuid,
    started_at_unix: i64,
    accumulated: Duration,
    last_tick: Instant,
    active_processes: BTreeSet<ProcessIdentity>,
}

/// Per-game tracker.  Keep one instance for each enabled profile.
pub struct SessionTracker {
    game_id: String,
    paused: bool,
    active: Option<OpenSession>,
}

impl std::fmt::Debug for SessionTracker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionTracker")
            .field("game_id", &self.game_id)
            .field("paused", &self.paused)
            .field("state", &self.state())
            .finish()
    }
}

impl SessionTracker {
    pub fn new(game_id: impl Into<String>) -> Self {
        Self {
            game_id: game_id.into(),
            paused: false,
            active: None,
        }
    }

    pub fn game_id(&self) -> &str {
        &self.game_id
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    pub fn active_session_id(&self) -> Option<Uuid> {
        self.active.as_ref().map(|active| active.session_id)
    }

    /// Observe the complete set of matching identities at one monotonic time.
    ///
    /// The first nonempty observation starts a session at `now`; no time before
    /// that observation is guessed.  If the next set is empty, elapsed time up
    /// to `now` is included and the session is closed.
    pub fn observe<I>(
        &mut self,
        now: Instant,
        observed_at_unix: i64,
        process_ids: I,
    ) -> Option<SessionEvent>
    where
        I: IntoIterator<Item = ProcessIdentity>,
    {
        let process_ids: BTreeSet<_> = process_ids.into_iter().collect();
        if self.paused {
            return None;
        }

        let Some(active) = self.active.as_mut() else {
            if process_ids.is_empty() {
                return None;
            }
            let session_id = Uuid::new_v4();
            self.active = Some(OpenSession {
                session_id,
                started_at_unix: observed_at_unix,
                accumulated: Duration::ZERO,
                last_tick: now,
                active_processes: process_ids,
            });
            return Some(SessionEvent::Started {
                session_id,
                game_id: self.game_id.clone(),
            });
        };

        add_elapsed(active, now);
        active.active_processes = process_ids.clone();
        if process_ids.is_empty() {
            let completed = self.finish_active(observed_at_unix);
            return completed.map(SessionEvent::Completed);
        }
        None
    }

    /// Persist a crash-recovery checkpoint without ending the current session.
    pub fn checkpoint(
        &mut self,
        now: Instant,
        checkpointed_at_unix: i64,
    ) -> Option<OpenSessionCheckpoint> {
        let active = self.active.as_mut()?;
        add_elapsed(active, now);
        Some(OpenSessionCheckpoint {
            session_id: active.session_id,
            game_id: self.game_id.clone(),
            started_at_unix: active.started_at_unix,
            duration_millis: duration_millis(active.accumulated),
            checkpointed_at_unix,
            active_processes: active.active_processes.iter().cloned().collect(),
        })
    }

    /// Pause tracking.  An active session is closed at the pause instant; a
    /// later resume starts a fresh stable-UUID session on the next observation.
    pub fn pause(&mut self, now: Instant, paused_at_unix: i64) -> Option<CompletedSession> {
        if self.paused {
            return None;
        }
        self.paused = true;
        let active = self.active.as_mut()?;
        add_elapsed(active, now);
        self.finish_active(paused_at_unix)
    }

    pub fn resume(&mut self) {
        self.paused = false;
    }

    /// Close at shutdown or an explicit profile disable.  This does not set
    /// the paused bit, so the caller can continue observing if desired.
    pub fn close(&mut self, now: Instant, ended_at_unix: i64) -> Option<CompletedSession> {
        let active = self.active.as_mut()?;
        add_elapsed(active, now);
        self.finish_active(ended_at_unix)
    }

    pub fn state(&self) -> SessionTrackerState {
        SessionTrackerState {
            game_id: self.game_id.clone(),
            paused: self.paused,
            active_session: self.active.as_ref().map(|active| OpenSessionCheckpoint {
                session_id: active.session_id,
                game_id: self.game_id.clone(),
                started_at_unix: active.started_at_unix,
                duration_millis: duration_millis(active.accumulated),
                // This is only an in-memory diagnostic projection.  A real
                // checkpoint should use `checkpoint()` with the daemon wall
                // clock, so zero is less misleading than a fake timestamp.
                checkpointed_at_unix: 0,
                active_processes: active.active_processes.iter().cloned().collect(),
            }),
        }
    }

    fn finish_active(&mut self, ended_at_unix: i64) -> Option<CompletedSession> {
        let active = self.active.take()?;
        let duration_seconds = active.accumulated.as_secs();
        (duration_seconds > 0).then(|| CompletedSession {
            session_id: active.session_id,
            game_id: self.game_id.clone(),
            duration_seconds,
            ended_at_unix,
        })
    }
}

fn add_elapsed(active: &mut OpenSession, now: Instant) {
    let elapsed = now
        .checked_duration_since(active.last_tick)
        .unwrap_or(Duration::ZERO);
    active.accumulated = active.accumulated.saturating_add(elapsed);
    active.last_tick = now;
}

fn duration_millis(duration: Duration) -> u64 {
    duration.as_millis().min(u64::MAX as u128) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(pid: u32, start_ticks: u64) -> ProcessIdentity {
        ProcessIdentity {
            boot_id: "boot".to_string(),
            pid,
            start_ticks,
        }
    }

    #[test]
    fn accounts_union_without_double_counting_helpers_or_instances() {
        let start = Instant::now();
        let one = identity(10, 1);
        let helper = identity(11, 2);
        let mut tracker = SessionTracker::new("480");
        assert!(matches!(
            tracker.observe(start, 1_700_000_000, [one.clone()]),
            Some(SessionEvent::Started { .. })
        ));
        assert!(
            tracker
                .observe(
                    start + Duration::from_secs(3),
                    1_700_000_003,
                    [one.clone(), helper.clone()]
                )
                .is_none()
        );
        let checkpoint = tracker
            .checkpoint(start + Duration::from_secs(10), 1_700_000_010)
            .unwrap();
        assert_eq!(checkpoint.duration_millis, 10_000);
        assert_eq!(
            checkpoint.active_processes,
            vec![one.clone(), helper.clone()]
        );

        // Replacing one process with another keeps one union interval.
        assert!(
            tracker
                .observe(start + Duration::from_secs(12), 1_700_000_012, [helper])
                .is_none()
        );
        let completed = match tracker.observe(
            start + Duration::from_secs(15),
            1_700_000_015,
            std::iter::empty(),
        ) {
            Some(SessionEvent::Completed(session)) => session,
            other => panic!("expected completion, got {other:?}"),
        };
        assert_eq!(completed.duration_seconds, 15);
        assert_eq!(completed.ended_at_unix, 1_700_000_015);
    }

    #[test]
    fn checkpoint_recovery_uses_exact_persisted_duration_and_end_time() {
        let start = Instant::now();
        let mut tracker = SessionTracker::new("480");
        let process = identity(20, 10);
        let started = tracker.observe(start, 100, [process]).unwrap();
        let session_id = match started {
            SessionEvent::Started { session_id, .. } => session_id,
            _ => unreachable!(),
        };
        let checkpoint = tracker
            .checkpoint(start + Duration::from_millis(5_900), 200)
            .unwrap();
        assert_eq!(checkpoint.session_id, session_id);
        assert_eq!(checkpoint.duration_millis, 5_900);
        let recovered = checkpoint.recover().unwrap();
        assert_eq!(recovered.session_id, session_id);
        assert_eq!(recovered.duration_seconds, 5);
        assert_eq!(recovered.ended_at_unix, 200);
    }

    #[test]
    fn clock_jumps_do_not_change_monotonic_duration() {
        let start = Instant::now();
        let process = identity(30, 3);
        let mut tracker = SessionTracker::new("480");
        tracker.observe(start, 1_000, [process]).unwrap();
        let completed = tracker
            .close(start + Duration::from_secs(2), 9_999_999)
            .unwrap();
        assert_eq!(completed.duration_seconds, 2);
        assert_eq!(completed.ended_at_unix, 9_999_999);
    }

    #[test]
    fn pause_closes_and_resume_waits_for_a_new_observation() {
        let start = Instant::now();
        let process = identity(40, 4);
        let mut tracker = SessionTracker::new("480");
        tracker.observe(start, 1, [process.clone()]).unwrap();
        let paused = tracker.pause(start + Duration::from_secs(2), 3).unwrap();
        assert_eq!(paused.duration_seconds, 2);
        assert!(tracker.is_paused());
        assert!(
            tracker
                .observe(start + Duration::from_secs(8), 9, [process.clone()])
                .is_none()
        );
        tracker.resume();
        assert!(matches!(
            tracker.observe(start + Duration::from_secs(9), 10, [process]),
            Some(SessionEvent::Started { .. })
        ));
    }

    #[test]
    fn zero_second_sessions_are_discarded() {
        let start = Instant::now();
        let process = identity(50, 5);
        let mut tracker = SessionTracker::new("480");
        tracker.observe(start, 1, [process]).unwrap();
        assert!(tracker.close(start, 1).is_none());
        assert!(!tracker.is_active());
    }
}
