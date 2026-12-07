//! Where secrets of the sources are kept: never in a file of devops-hub.

use keyring::{Entry, Error as KeyringError};

use crate::{Error, Result};

const SERVICE: &str = "devops-hub";

/// A trait so that tests do not touch the real Keychain.
pub trait SecretStore: Send + Sync {
    fn get(&self, account: &str) -> Result<Option<String>>;
    fn set(&self, account: &str, secret: &str) -> Result<()>;
    /// Removing what is not there succeeds.
    fn delete(&self, account: &str) -> Result<()>;
}

/// The login keychain of macOS.
#[derive(Debug, Default)]
pub struct Keychain;

fn entry(account: &str) -> Result<Entry> {
    Entry::new(SERVICE, account).map_err(failed)
}

fn failed(error: KeyringError) -> Error {
    Error::Secret(error.to_string())
}

impl SecretStore for Keychain {
    fn get(&self, account: &str) -> Result<Option<String>> {
        match entry(account)?.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(KeyringError::NoEntry) => Ok(None),
            Err(error) => Err(failed(error)),
        }
    }

    fn set(&self, account: &str, secret: &str) -> Result<()> {
        entry(account)?.set_password(secret).map_err(failed)
    }

    fn delete(&self, account: &str) -> Result<()> {
        match entry(account)?.delete_credential() {
            Ok(()) | Err(KeyringError::NoEntry) => Ok(()),
            Err(error) => Err(failed(error)),
        }
    }
}
