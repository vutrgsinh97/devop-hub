//! `state.json`: the running service and build processes, so that they can be found
//! again.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::process::ProcId;
use crate::{Error, Result};

pub const STATE_FILE: &str = "state.json";
const FORMAT_VERSION: u32 = 1;

/// What was running, by service id.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct State {
    pub services: BTreeMap<String, ProcId>,
    /// Optional, so that files written before builds were recorded stay valid.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub builds: BTreeMap<String, ProcId>,
    /// When each service was last started, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub last_runs: BTreeMap<String, u64>,
}

#[derive(Serialize, Deserialize)]
struct StateFile {
    version: u32,
    #[serde(flatten)]
    state: State,
}

/// A missing file means nothing was running.
pub(crate) fn load(path: &Path) -> Result<State> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(State::default()),
        Err(error) => return Err(Error::io(path)(error)),
    };
    let file: StateFile = serde_json::from_str(&text).map_err(|source| Error::Json {
        path: path.to_owned(),
        source,
    })?;
    if file.version != FORMAT_VERSION {
        return Err(Error::UnsupportedVersion {
            path: path.to_owned(),
            version: file.version,
        });
    }
    Ok(file.state)
}

/// Replaces the file atomically (temp file and rename).
pub(crate) fn save(path: &Path, state: State) -> Result<()> {
    let file = StateFile {
        version: FORMAT_VERSION,
        state,
    };
    let text = serde_json::to_vec_pretty(&file).map_err(|source| Error::Json {
        path: path.to_owned(),
        source,
    })?;
    let temp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    fs::write(&temp, text)
        .and_then(|()| fs::rename(&temp, path))
        .map_err(|error| {
            // The temp file is useless after a failure; the original error matters more.
            let _ = fs::remove_file(&temp);
            Error::io(path)(error)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_without_builds_still_loads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(STATE_FILE);
        fs::write(
            &path,
            r#"{"version":1,"services":{"web":{"pid":7,"startTime":9}}}"#,
        )
        .unwrap();

        let mut state = load(&path).unwrap();
        let web = ProcId {
            pid: 7,
            start_time: 9,
        };
        assert_eq!(state.services["web"], web);
        assert!(state.builds.is_empty());

        assert!(state.last_runs.is_empty());

        state.builds.insert("web".into(), web);
        state.last_runs.insert("web".into(), 123);
        save(&path, state).unwrap();
        let loaded = load(&path).unwrap();
        assert_eq!(loaded.builds["web"], web);
        assert_eq!(loaded.last_runs["web"], 123);
    }
}
