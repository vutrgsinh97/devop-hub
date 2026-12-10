//! What the hub remembers about the worktrees it created: for which ticket and by whom.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::Context;
use hub_core::fsutil::write_atomically;
use hub_git::resolve_path;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

const RECORDS_FILE: &str = "worktree-records.json";
const REMOVED_FILE: &str = "worktree-removed.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Record {
    #[schema(value_type = String)]
    pub path: PathBuf,
    /// The main worktree of the repository.
    #[schema(value_type = String)]
    pub repo: PathBuf,
    pub ticket: u64,
    #[schema(required = true)]
    pub agent: Option<String>,
    pub base: String,
    /// In seconds since the Unix epoch.
    pub created_at: u64,
    /// The links setup made in it, relative to it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(value_type = Vec<String>)]
    pub links: Vec<PathBuf>,
}

/// A ticket whose worktree was removed through the hub, and so lost its record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Removed {
    /// From `resolve_path`.
    repo: PathBuf,
    ticket: u64,
}

struct Store {
    dir: PathBuf,
    records: Vec<Record>,
    removed: Vec<Removed>,
}

/// A missing file is an empty list.
fn read_list<T: DeserializeOwned>(path: &Path) -> anyhow::Result<Vec<T>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .with_context(|| format!("invalid file {}", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error).with_context(|| format!("cannot read {}", path.display())),
    }
}

fn write_list<T: Serialize>(dir: &Path, file: &str, list: &[T]) -> anyhow::Result<()> {
    let json = serde_json::to_vec_pretty(list)?;
    fs::create_dir_all(dir)?;
    write_atomically(&dir.join(file), &json)?;
    Ok(())
}

#[derive(Clone)]
pub(crate) struct Records(Arc<Mutex<Store>>);

impl Records {
    pub(crate) fn load(dir: PathBuf) -> anyhow::Result<Self> {
        let records = read_list(&dir.join(RECORDS_FILE))?;
        let removed = read_list(&dir.join(REMOVED_FILE))?;
        Ok(Self(Arc::new(Mutex::new(Store {
            dir,
            records,
            removed,
        }))))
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

    /// The record of the folder, which must come from `resolve_path`.
    pub(crate) fn of(&self, folder: &Path) -> Option<Record> {
        let store = self.store();
        let found = store
            .records
            .iter()
            .find(|record| resolve_path(&record.path) == folder);
        found.cloned()
    }

    /// Like [`Records::forget`] after a removal through the hub, which is remembered.
    pub(crate) fn removed_by_hub(&self, folder: &Path) -> anyhow::Result<()> {
        if let Some(record) = self.of(folder) {
            let gone = Removed {
                repo: resolve_path(&record.repo),
                ticket: record.ticket,
            };
            let mut store = self.store();
            if !store.removed.contains(&gone) {
                let mut removed = store.removed.clone();
                removed.push(gone);
                write_list(&store.dir, REMOVED_FILE, &removed)?;
                store.removed = removed;
            }
        }
        self.forget(folder)
    }

    /// Whether a worktree of this ticket was ever removed through the hub. `repo` must come
    /// from `resolve_path`.
    pub(crate) fn was_removed(&self, repo: &Path, ticket: u64) -> bool {
        self.store()
            .removed
            .iter()
            .any(|gone| gone.ticket == ticket && gone.repo == repo)
    }

    fn change(&self, folder: &Path, added: Option<Record>) -> anyhow::Result<()> {
        let mut store = self.store();
        let mut records = store.records.clone();
        records.retain(|record| resolve_path(&record.path) != folder);
        records.extend(added);
        if records == store.records {
            return Ok(());
        }
        write_list(&store.dir, RECORDS_FILE, &records)?;
        store.records = records;
        Ok(())
    }
}
