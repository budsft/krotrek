//! Kronoir API token storage shared by the daemon and the UI.
//!
//! A token is stored for the exact server origin (scheme, host, and port) it
//! was entered for.  Changing the configured endpoint, including through the
//! D-Bus `SetEndpoint` method, therefore never sends an existing token to a
//! different server: the new origin simply has no token until the user enters
//! one.  KDE Secret Service/KWallet is preferred; the owner-only file is the
//! fallback when no Secret Service provider is available.

use std::collections::HashMap;
use std::sync::Arc;

use dbus_secret_service_keyring_store::Store;
use keyring_core::{CredentialStore, Entry, Error as KeyringError};
use tracing::warn;
use url::Url;

use crate::config::{ConfigError, ConfigStore, validate_api_token};

const SERVICE: &str = "krotrek";
/// Named after Krollect, the server that became part of Kronoir.  Kept, so
/// that tokens saved by earlier releases are still found.
const ACCOUNT_PREFIX: &str = "krollect-api-token";
/// Accounts used before tokens were bound to an origin.
const LEGACY_ACCOUNTS: [&str; 2] = ["krollect-api-token", "kronoir-api-token"];

/// The origin a token is bound to, for example `https://kronoir.example`.
pub fn token_origin(server_url: &Url) -> String {
    server_url.origin().ascii_serialization()
}

/// Open the Secret Service entry for one operation.  A fresh connection per
/// operation picks up a Secret Service provider that starts or restarts after
/// Krotrek does.  The store uses libdbus, so it never blocks on the daemon's
/// tokio runtime, and the timeout keeps an unresponsive bus from hanging it.
fn entry_for(account: &str) -> Result<Entry, KeyringError> {
    let store: Arc<CredentialStore> =
        Store::new_with_configuration(&HashMap::from([("connect-timeout", "5")]))?;
    Entry::new_in_store(&store, SERVICE, account)
}

fn account(origin: &str) -> String {
    format!("{ACCOUNT_PREFIX} {origin}")
}

fn entry(origin: &str) -> Result<Entry, KeyringError> {
    entry_for(&account(origin))
}

/// The Secret Service attributes that identify the token saved for `origin`.
/// Searching for them, unlike [`load_token`], never asks to unlock a wallet.
pub fn token_attributes(origin: &str) -> HashMap<&'static str, String> {
    HashMap::from([
        ("service", SERVICE.to_owned()),
        ("username", account(origin)),
    ])
}

/// Load the token saved for `origin`.
///
/// The fallback file is checked first: it exists only when the most recent
/// save could not reach Secret Service, so it is newer than any keyring item.
/// An unsafe fallback file (not an owner-only regular file) is ignored.
pub fn load_token(config: &ConfigStore, origin: &str) -> Option<String> {
    match config.load_fallback_token() {
        Ok(Some(saved)) if saved.origin.as_deref() == Some(origin) => return Some(saved.token),
        Ok(_) => {}
        Err(error) => warn!(error = %error, "ignoring the fallback API token file"),
    }
    match entry(origin).and_then(|entry| entry.get_password()) {
        Ok(token) if !token.trim().is_empty() => Some(token),
        Ok(_) | Err(KeyringError::NoEntry) => None,
        Err(error) => {
            warn!(error = %error, "KDE Secret Service unavailable while loading the API token");
            None
        }
    }
}

/// Save `token` for `origin`.  Returns `true` when Secret Service stored it and
/// `false` when the owner-only fallback file was used instead.
pub fn save_token(config: &ConfigStore, origin: &str, token: &str) -> Result<bool, ConfigError> {
    validate_api_token(token)?;
    match entry(origin).and_then(|entry| entry.set_password(token)) {
        Ok(()) => {
            // Do not leave an older plaintext copy behind.
            config.remove_fallback_token()?;
            Ok(true)
        }
        Err(error) => {
            warn!(error = %error, "KDE Secret Service unavailable; writing owner-only token file");
            config.save_fallback_token(origin, token)?;
            Ok(false)
        }
    }
}

/// Delete the token saved for `origin`.
pub fn remove_token(config: &ConfigStore, origin: &str) -> Result<(), KeyringError> {
    // The file is used only where Secret Service is not, so with one an
    // unavailable Secret Service is expected and not a failure.
    let had_file = config.paths().fallback_token_file().exists();
    if let Err(error) = config.remove_fallback_token() {
        return Err(KeyringError::PlatformFailure(Box::new(error)));
    }
    match entry(origin).and_then(|entry| entry.delete_credential()) {
        Ok(()) | Err(KeyringError::NoEntry) => Ok(()),
        Err(error) if had_file => {
            warn!(error = %error, "KDE Secret Service unavailable; removed only the token file");
            Ok(())
        }
        Err(error) => Err(error),
    }
}

pub fn token_configured(config: &ConfigStore, origin: &str) -> bool {
    load_token(config, origin).is_some()
}

/// Bind a token saved by an earlier release, which was not tied to a server,
/// to `origin`.  The daemon calls this once at startup with the endpoint read
/// from disk; it must not be called after a runtime endpoint change.
pub fn migrate_legacy_token(config: &ConfigStore, origin: &str) -> Result<(), ConfigError> {
    if load_token(config, origin).is_some() {
        return Ok(());
    }
    let from_keyring = LEGACY_ACCOUNTS.iter().find_map(|account| {
        entry_for(account)
            .and_then(|entry| entry.get_password())
            .ok()
            .filter(|token| !token.trim().is_empty())
    });
    let legacy = match from_keyring {
        Some(token) => token,
        None => match config.load_fallback_token()? {
            Some(saved) if saved.origin.is_none() => saved.token,
            _ => return Ok(()),
        },
    };
    save_token(config, origin, legacy.trim())?;
    for account in LEGACY_ACCOUNTS {
        if let Ok(entry) = entry_for(account) {
            match entry.delete_credential() {
                Ok(()) | Err(KeyringError::NoEntry) => {}
                Err(error) => warn!(error = %error, "could not remove a legacy API token"),
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_excludes_path_and_default_port() {
        let url = Url::parse("https://kronoir.example:443/root/").unwrap();
        assert_eq!(token_origin(&url), "https://kronoir.example");
        let url = Url::parse("http://localhost:3000/").unwrap();
        assert_eq!(token_origin(&url), "http://localhost:3000");
        let other = Url::parse("https://evil.example/").unwrap();
        assert_ne!(token_origin(&other), "https://kronoir.example");
    }
}
