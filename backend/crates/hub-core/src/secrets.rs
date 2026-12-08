//! Where secrets are kept: never in a file of devops-hub.

use keyring::{Entry, Error as KeyringError};

const SERVICE: &str = "devops-hub";

/// Why the store could not be used. It never carries a secret.
#[derive(Debug, thiserror::Error)]
#[error("Keychain: {0}")]
pub struct SecretError(pub String);

/// A trait so that tests do not touch the real Keychain.
pub trait SecretStore: Send + Sync {
    fn get(&self, account: &str) -> Result<Option<String>, SecretError>;
    fn set(&self, account: &str, secret: &str) -> Result<(), SecretError>;
    /// Removing what is not there succeeds.
    fn delete(&self, account: &str) -> Result<(), SecretError>;
}

/// The login keychain of macOS.
#[derive(Debug, Default)]
pub struct Keychain;

fn entry(account: &str) -> Result<Entry, SecretError> {
    Entry::new(SERVICE, account).map_err(failed)
}

fn failed(error: KeyringError) -> SecretError {
    SecretError(error.to_string())
}

impl SecretStore for Keychain {
    fn get(&self, account: &str) -> Result<Option<String>, SecretError> {
        match entry(account)?.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(KeyringError::NoEntry) => Ok(None),
            Err(error) => Err(failed(error)),
        }
    }

    fn set(&self, account: &str, secret: &str) -> Result<(), SecretError> {
        entry(account)?.set_password(secret).map_err(failed)
    }

    fn delete(&self, account: &str) -> Result<(), SecretError> {
        match entry(account)?.delete_credential() {
            Ok(()) | Err(KeyringError::NoEntry) => Ok(()),
            Err(error) => Err(failed(error)),
        }
    }
}
