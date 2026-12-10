use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::fsutil::{new_id, write_atomically};
use crate::validate::{check_env_key, check_workspace_name, validate_source};
use crate::{Error, Result, Source, ValidationError, Workspace};

pub const WORKSPACES_FILE: &str = "workspaces.json";
const FORMAT_VERSION: u32 = 1;

/// `~/Library/Application Support/devops-hub/` on macOS; `None` without a home folder.
pub fn default_data_dir() -> Option<PathBuf> {
    dirs::data_dir().map(|dir| dir.join("devops-hub"))
}

#[derive(Serialize, Deserialize)]
struct RegistryFile {
    version: u32,
    workspaces: Vec<Workspace>,
}

/// The saved workspaces. Every change is written to disk before it becomes visible.
///
/// Only one `Registry` should own a directory: it does not reload or lock the file.
#[derive(Debug)]
pub struct Registry {
    dir: PathBuf,
    workspaces: Vec<Workspace>,
}

impl Registry {
    /// Reads `workspaces.json` in `dir`. A missing file or directory is an empty registry.
    pub fn load(dir: impl Into<PathBuf>) -> Result<Self> {
        let dir = dir.into();
        let workspaces = read_workspaces(&dir.join(WORKSPACES_FILE))?;
        Ok(Self { dir, workspaces })
    }

    /// Writes `workspaces.json`, creating the directory if needed.
    pub fn save(&self) -> Result<()> {
        write_workspaces(&self.dir, &self.workspaces)
    }

    pub fn list(&self) -> &[Workspace] {
        &self.workspaces
    }

    pub fn get(&self, id: &str) -> Option<&Workspace> {
        self.workspaces.iter().find(|workspace| workspace.id == id)
    }

    /// Saves a new workspace without sources. Returns what was saved.
    pub fn add(&mut self, name: impl Into<String>) -> Result<Workspace> {
        let name = name.into();
        check_workspace_name(&name)?;
        let workspace = Workspace {
            id: new_id("ws"),
            name,
            ..Workspace::default()
        };

        let mut workspaces = self.workspaces.clone();
        workspaces.push(workspace.clone());
        self.commit(workspaces)?;
        Ok(workspace)
    }

    /// Changes only the name, so a source folder that has gone missing does not block it.
    pub fn rename(&mut self, id: &str, name: impl Into<String>) -> Result<Workspace> {
        let index = self.index_of(id)?;
        let name = name.into();
        check_workspace_name(&name)?;

        let mut workspaces = self.workspaces.clone();
        workspaces[index].name = name;
        let renamed = workspaces[index].clone();
        self.commit(workspaces)?;
        Ok(renamed)
    }

    /// Sets whether jobs of the workspace wait for the user's approval.
    pub fn set_needs_approval(&mut self, id: &str, needs_approval: bool) -> Result<Workspace> {
        let index = self.index_of(id)?;
        let mut workspaces = self.workspaces.clone();
        workspaces[index].needs_approval = needs_approval;
        let changed = workspaces[index].clone();
        self.commit(workspaces)?;
        Ok(changed)
    }

    /// Replaces the shared environment values of a workspace.
    pub fn set_shared_env(&mut self, id: &str, env: BTreeMap<String, String>) -> Result<Workspace> {
        let index = self.index_of(id)?;
        for key in env.keys() {
            check_env_key(key)?;
            if self.workspaces[index].secret_env_keys.contains(key) {
                return Err(ValidationError::EnvKeyAlsoSecret(key.clone()).into());
            }
        }

        let mut workspaces = self.workspaces.clone();
        workspaces[index].shared_env = env;
        let changed = workspaces[index].clone();
        self.commit(workspaces)?;
        Ok(changed)
    }

    /// Records the name of a shared secret; `false` if it was recorded already. The value
    /// is the caller's concern.
    pub fn add_secret_key(&mut self, id: &str, key: &str) -> Result<bool> {
        let index = self.index_of(id)?;
        check_env_key(key)?;
        if self.workspaces[index].shared_env.contains_key(key) {
            return Err(ValidationError::EnvKeyAlsoSecret(key.to_owned()).into());
        }

        let mut workspaces = self.workspaces.clone();
        let added = workspaces[index].secret_env_keys.insert(key.to_owned());
        if added {
            self.commit(workspaces)?;
        }
        Ok(added)
    }

    /// Forgets the name of a shared secret. Removing what is not there succeeds.
    pub fn remove_secret_key(&mut self, id: &str, key: &str) -> Result<()> {
        let index = self.index_of(id)?;
        let mut workspaces = self.workspaces.clone();
        if workspaces[index].secret_env_keys.remove(key) {
            self.commit(workspaces)?;
        }
        Ok(())
    }

    /// Removes a workspace and its sources. Running processes are the caller's concern.
    pub fn remove(&mut self, id: &str) -> Result<Workspace> {
        let index = self.index_of(id)?;
        let mut workspaces = self.workspaces.clone();
        let removed = workspaces.remove(index);
        self.commit(workspaces)?;
        Ok(removed)
    }

    /// Validates and saves a new source, filling in empty ids and a blank name.
    pub fn add_source(&mut self, workspace_id: &str, source: Source) -> Result<Source> {
        let index = self.index_of(workspace_id)?;
        let source = prepare(source);
        validate_source(&source, &self.sources().collect::<Vec<_>>())?;

        let mut workspaces = self.workspaces.clone();
        workspaces[index].sources.push(source.clone());
        self.commit(workspaces)?;
        Ok(source)
    }

    /// Replaces the source of the workspace that has the same id, filling in ids of new
    /// services.
    pub fn update_source(&mut self, workspace_id: &str, source: Source) -> Result<Source> {
        let index = self.index_of(workspace_id)?;
        let position = self.source_position(index, &source.id)?;
        let source = prepare(source);
        let others: Vec<&Source> = self
            .sources()
            .filter(|other| other.id != source.id)
            .collect();
        validate_source(&source, &others)?;

        let mut workspaces = self.workspaces.clone();
        workspaces[index].sources[position] = source.clone();
        self.commit(workspaces)?;
        Ok(source)
    }

    /// Removes a source from a workspace. The folder itself is not touched.
    pub fn remove_source(&mut self, workspace_id: &str, source_id: &str) -> Result<Source> {
        let index = self.index_of(workspace_id)?;
        let position = self.source_position(index, source_id)?;
        let mut workspaces = self.workspaces.clone();
        let removed = workspaces[index].sources.remove(position);
        self.commit(workspaces)?;
        Ok(removed)
    }

    fn sources(&self) -> impl Iterator<Item = &Source> {
        self.workspaces
            .iter()
            .flat_map(|workspace| &workspace.sources)
    }

    fn index_of(&self, id: &str) -> Result<usize> {
        self.workspaces
            .iter()
            .position(|workspace| workspace.id == id)
            .ok_or_else(|| Error::WorkspaceNotFound(id.to_owned()))
    }

    fn source_position(&self, index: usize, source_id: &str) -> Result<usize> {
        self.workspaces[index]
            .sources
            .iter()
            .position(|source| source.id == source_id)
            .ok_or_else(|| Error::SourceNotFound(source_id.to_owned()))
    }

    fn commit(&mut self, workspaces: Vec<Workspace>) -> Result<()> {
        write_workspaces(&self.dir, &workspaces)?;
        self.workspaces = workspaces;
        Ok(())
    }
}

fn prepare(mut source: Source) -> Source {
    if source.id.is_empty() {
        source.id = new_id("src");
    }
    if source.name.trim().is_empty() {
        source.name = folder_name(&source.path);
    }
    for service in &mut source.services {
        if service.id.is_empty() {
            service.id = new_id("svc");
        }
        // A blank form field means "no build command", not an empty command to run.
        service.build = service
            .build
            .take()
            .filter(|build| !build.trim().is_empty());
    }
    source
}

// A path such as `/` or one ending in `..` has no last name; the whole path stands in.
fn folder_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn read_workspaces(path: &Path) -> Result<Vec<Workspace>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(io_error(path, source)),
    };
    let file: RegistryFile = serde_json::from_slice(&bytes).map_err(|source| Error::Json {
        path: path.to_owned(),
        source,
    })?;
    if file.version != FORMAT_VERSION {
        return Err(Error::UnsupportedVersion {
            path: path.to_owned(),
            version: file.version,
        });
    }
    Ok(file.workspaces)
}

fn write_workspaces(dir: &Path, workspaces: &[Workspace]) -> Result<()> {
    let target = dir.join(WORKSPACES_FILE);
    let file = RegistryFile {
        version: FORMAT_VERSION,
        workspaces: workspaces.to_vec(),
    };
    let json = serde_json::to_vec_pretty(&file).map_err(|source| Error::Json {
        path: target.clone(),
        source,
    })?;
    fs::create_dir_all(dir).map_err(|source| io_error(dir, source))?;
    write_atomically(&target, &json).map_err(|source| io_error(&target, source))
}

fn io_error(path: &Path, source: io::Error) -> Error {
    Error::Io {
        path: path.to_owned(),
        source,
    }
}
