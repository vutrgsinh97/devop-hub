//! What the hub remembers about the worktrees it created: for which ticket and by whom.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::Context;
use hub_core::fsutil::write_atomically;
use hub_git::resolve_path;
use serde::{Deserialize, Serialize};

const RECORDS_FILE: &str = "worktree-records.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Record {
    pub path: PathBuf,
    /// The main worktree of the repository.
    pub repo: PathBuf,
    pub ticket: u64,
    pub agent: Option<String>,
    pub base: String,
    /// In seconds since the Unix epoch.
    pub created_at: u64,
}

struct Store {
    dir: PathBuf,
    records: Vec<Record>,
}

#[derive(Clone)]
pub(crate) struct Records(Arc<Mutex<Store>>);

impl Records {
    /// A missing file is an empty list.
    pub(crate) fn load(dir: PathBuf) -> anyhow::Result<Self> {
        let path = dir.join(RECORDS_FILE);
        let records = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("invalid file {}", path.display()))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => {
                return Err(error).with_context(|| format!("cannot read {}", path.display()));
            }
        };
        Ok(Self(Arc::new(Mutex::new(Store { dir, records }))))
    }

    fn store(&self) -> MutexGuard<'_, Store> {
        // It only changes after a successful write, so it stays consistent.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn all(&self) -> Vec<Record> {
        self.store().records.clone()
    }

    /// Takes the place of an older record of the same folder.
    pub(crate) fn add(&self, record: Record) -> anyhow::Result<()> {
        let folder = resolve_path(&record.path);
        self.change(&folder, Some(record))
    }

    /// `folder` must come from `resolve_path`.
    pub(crate) fn forget(&self, folder: &Path) -> anyhow::Result<()> {
        self.change(folder, None)
    }

    fn change(&self, folder: &Path, added: Option<Record>) -> anyhow::Result<()> {
        let mut store = self.store();
        let mut records = store.records.clone();
        records.retain(|record| resolve_path(&record.path) != folder);
        records.extend(added);
        if records == store.records {
            return Ok(());
        }
        let json = serde_json::to_vec_pretty(&records)?;
        fs::create_dir_all(&store.dir)?;
        write_atomically(&store.dir.join(RECORDS_FILE), &json)?;
        store.records = records;
        Ok(())
    }
}
