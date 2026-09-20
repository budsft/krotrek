use anyhow::Result;
use keyring::Entry;
use krotrek_core::ConfigStore;
use tracing::warn;

const SERVICE: &str = "krotrek";
const USER: &str = "krollect-api-token";
const LEGACY_USER: &str = "kronoir-api-token";

/// Resolve a bearer token from KDE Secret Service/KWallet through keyring.
/// The owner-only file is an explicit, recoverable fallback for minimal KDE
/// sessions where no Secret Service provider is running.
pub fn load_token(config: &ConfigStore) -> Result<Option<String>> {
    match Entry::new(SERVICE, USER) {
        Ok(entry) => match entry.get_password() {
            Ok(token) if !token.trim().is_empty() => Ok(Some(token)),
            Ok(_) => load_legacy_or_file(config),
            Err(error) => {
                warn!(error = %error, "KDE Secret Service unavailable; trying legacy Krollect token or owner-only token file");
                load_legacy_or_file(config)
            }
        },
        Err(error) => {
            warn!(error = %error, "KDE Secret Service setup failed; trying owner-only token file");
            Ok(config.load_fallback_token()?)
        }
    }
}

fn load_legacy_or_file(config: &ConfigStore) -> Result<Option<String>> {
    if let Ok(entry) = Entry::new(SERVICE, LEGACY_USER) {
        if let Ok(token) = entry.get_password() {
            if !token.trim().is_empty() {
                return Ok(Some(token));
            }
        }
    }
    Ok(config.load_fallback_token()?)
}

/// Store in Secret Service first.  If the desktop keyring is unavailable,
/// write the explicit 0600 fallback file and report the degraded backend to
/// the caller through the boolean return value.
pub fn save_token(config: &ConfigStore, token: &str) -> Result<bool> {
    match Entry::new(SERVICE, USER) {
        Ok(entry) => match entry.set_password(token) {
            Ok(()) => Ok(true),
            Err(error) => {
                warn!(error = %error, "KDE Secret Service unavailable; writing owner-only token file");
                config.save_fallback_token(token)?;
                Ok(false)
            }
        },
        Err(error) => {
            warn!(error = %error, "KDE Secret Service setup failed; writing owner-only token file");
            config.save_fallback_token(token)?;
            Ok(false)
        }
    }
}

pub fn delete_token(config: &ConfigStore) -> Result<()> {
    if let Ok(entry) = Entry::new(SERVICE, USER) {
        if let Err(error) = entry.delete_credential() {
            warn!(error = %error, "could not remove token from KDE Secret Service");
        }
    }
    if let Ok(entry) = Entry::new(SERVICE, LEGACY_USER) {
        if let Err(error) = entry.delete_credential() {
            warn!(error = %error, "could not remove legacy token from KDE Secret Service");
        }
    }
    let path = config.paths().fallback_token_file();
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}
