use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::validate::{check_workspace_name, validate_source};
use crate::{Error, Result, Source, Workspace};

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
            sources: Vec::new(),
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

// Time based so that the id of a removed service, and with it its log file, is not reused.
fn new_id(prefix: &str) -> String {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{nanos:x}-{sequence:x}")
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

/// Readers see either the old or the new content, never a partly written file.
fn write_atomically(target: &Path, content: &[u8]) -> io::Result<()> {
    // Same directory as the target: a rename is only atomic within one file system.
    let temp = target.with_extension(format!("json.{}.tmp", std::process::id()));
    let result = File::create(&temp)
        .and_then(|mut file| {
            file.write_all(content)?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&temp, target));
    if result.is_err() {
        // Best effort: the write error is the one worth reporting.
        let _ = fs::remove_file(&temp);
    }
    result
}

fn io_error(path: &Path, source: io::Error) -> Error {
    Error::Io {
        path: path.to_owned(),
        source,
    }
}
