//! Shared, UI-independent Krotrek functionality.
//!
//! The daemon owns the long-lived process and file observers.  This crate
//! deliberately contains no Qt or desktop-session code so it can be tested
//! on a headless machine and reused by future front ends.

pub mod catalog;
pub mod config;
pub mod credentials;
pub mod db;
pub mod emulator_inspection;
pub mod models;
pub mod sync;
pub mod timestamp;
pub mod tracking;
pub mod transfer;

pub use config::{
    AppConfig, AppPaths, ConfigError, ConfigStore, DiscoveryLocation, DiscoveryMode, FallbackToken,
};
pub use db::{Database, DatabaseError, PendingAsset, PendingBatch, PendingCatalog, StoredProfile};
pub use models::*;
pub use sync::{SyncClient, SyncError, SyncOutcome};
pub use timestamp::Timestamp;
