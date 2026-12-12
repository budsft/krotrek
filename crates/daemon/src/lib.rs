//! Resident, unprivileged Krotrek daemon services.
//!
//! Process and achievement observers can feed the [`DaemonState`] event
//! methods without knowing anything about D-Bus, Qt, or HTTP.  This keeps the
//! hot path small and gives the UI a stable, versioned control surface.

pub mod binding;
pub mod dbus;
pub mod discovery;
pub mod icons;
pub mod notifications;
pub mod observer;
pub mod sounds;
pub mod state;
#[cfg(test)]
mod test_support;
pub mod tray;

pub use state::{DaemonState, DaemonStatus};
