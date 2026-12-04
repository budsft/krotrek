//! A real [`DaemonState`] on temporary directories, for unit tests.
//!
//! Notifications go to a peer-to-peer D-Bus connection instead of the session
//! bus, so tests run headless. Nothing serves notification calls on that peer:
//! tests that would send one must disable notifications first.

use crate::DaemonState;
use krotrek_core::{AppConfig, AppPaths, Database};
use std::fs;
use std::sync::Arc;
use tempfile::{TempDir, tempdir};

pub(crate) struct Fixture {
    pub(crate) state: Arc<DaemonState>,
    pub(crate) root: TempDir,
    _peer: zbus::Connection,
}

impl Fixture {
    pub(crate) async fn new() -> Self {
        let root = tempdir().unwrap();
        let paths = AppPaths {
            config_dir: root.path().join("config"),
            data_dir: root.path().join("data"),
            cache_dir: root.path().join("cache"),
            runtime_dir: root.path().join("runtime"),
        };
        let (server, client) = std::os::unix::net::UnixStream::pair().unwrap();
        let (connection, peer) = tokio::try_join!(
            zbus::connection::Builder::unix_stream(server)
                .server(zbus::Guid::generate())
                .p2p()
                .build(),
            zbus::connection::Builder::unix_stream(client).p2p().build(),
        )
        .unwrap();
        let state = DaemonState::new(
            paths,
            AppConfig::default(),
            Database::open_in_memory().unwrap(),
            connection,
        )
        .unwrap();
        Self {
            state,
            root,
            _peer: peer,
        }
    }

    pub(crate) fn saved_config(&self) -> AppConfig {
        self.state.config_store.load().unwrap()
    }

    pub(crate) fn memory_config(&self) -> AppConfig {
        self.state.config.read().unwrap().clone()
    }

    /// Replaces the configuration directory with a file so saving fails.
    /// Returns the configuration that was saved before.
    pub(crate) fn break_config_store(&self) -> AppConfig {
        let saved = self.state.config_store.load().unwrap();
        let config_dir = &self.state.paths.config_dir;
        if config_dir.is_dir() {
            fs::remove_dir_all(config_dir).unwrap();
        }
        fs::write(config_dir, b"").unwrap();
        saved
    }

    pub(crate) fn repair_config_store(&self, saved: &AppConfig) {
        fs::remove_file(&self.state.paths.config_dir).unwrap();
        self.state.config_store.save(saved).unwrap();
    }
}
