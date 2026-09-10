//! UI-side credential storage.
//!
//! Krotrek's D-Bus control interface intentionally has no token-bearing
//! method. Both the daemon and this on-demand UI use the same Secret Service
//! item, with the owner-only file as a fallback for a minimal session.

use keyring::Entry;
use krotrek_core::ConfigStore;
use tracing::warn;

const SERVICE: &str = "krotrek";
const USER: &str = "kronoir-api-token";

fn entry() -> Result<Entry, keyring::Error> {
    Entry::new(SERVICE, USER)
}

pub fn save_token(config: &ConfigStore, token: &str) -> Result<(), String> {
    if token.len() < 32 || token.len() > 256 || token.chars().any(char::is_whitespace) {
        return Err("API token must be 32 to 256 characters and contain no whitespace".to_owned());
    }
    match entry().and_then(|value| value.set_password(token)) {
        Ok(()) => Ok(()),
        Err(error) => {
            warn!(error = %error, "KDE Secret Service unavailable; writing owner-only token file");
            config
                .save_fallback_token(token)
                .map_err(|value| value.to_string())
        }
    }
}

pub fn load_token(config: &ConfigStore) -> Option<String> {
    match entry().and_then(|value| value.get_password()) {
        Ok(token) if !token.trim().is_empty() => Some(token),
        Ok(_) => None,
        Err(error) => {
            warn!(error = %error, "KDE Secret Service unavailable; trying owner-only token file");
            config.load_fallback_token().ok().flatten()
        }
    }
}

pub fn token_configured(config: &ConfigStore) -> bool {
    load_token(config).is_some()
}
