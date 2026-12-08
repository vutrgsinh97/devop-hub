use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::{Source, ValidationError};

pub(crate) fn check_workspace_name(name: &str) -> Result<(), ValidationError> {
    if name.trim().is_empty() {
        return Err(ValidationError::EmptyWorkspaceName);
    }
    Ok(())
}

/// Checks `source` against itself and against `others`, the sources of all workspaces
/// except the one being replaced.
pub(crate) fn validate_source(source: &Source, others: &[&Source]) -> Result<(), ValidationError> {
    check_id(&source.id)?;
    if others.iter().any(|other| other.id == source.id) {
        return Err(ValidationError::DuplicateId(source.id.clone()));
    }
    let root = resolve_source_path(&source.path)?;
    // A saved folder that has gone missing cannot be resolved; its stored path still counts.
    if others.iter().any(|other| {
        other
            .path
            .canonicalize()
            .unwrap_or_else(|_| other.path.clone())
            == root
    }) {
        return Err(ValidationError::DuplicateSourcePath(source.path.clone()));
    }

    // Service ids are unique across all sources because they identify a service on their own.
    let mut service_ids: HashSet<&str> = others
        .iter()
        .flat_map(|other| &other.services)
        .map(|service| service.id.as_str())
        .collect();
    for service in &source.services {
        if service.name.trim().is_empty() {
            return Err(ValidationError::EmptyServiceName);
        }
        if service.run.trim().is_empty() {
            return Err(ValidationError::EmptyRunCommand {
                service: service.name.clone(),
            });
        }
        check_id(&service.id)?;
        if !service_ids.insert(&service.id) {
            return Err(ValidationError::DuplicateId(service.id.clone()));
        }
        check_cwd(&service.cwd, &root)?;
        service.env.keys().try_for_each(|key| check_env_key(key))?;
    }
    Ok(())
}

pub(crate) fn check_env_key(key: &str) -> Result<(), ValidationError> {
    let mut chars = key.chars();
    let valid = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    if valid {
        Ok(())
    } else {
        Err(ValidationError::InvalidEnvKey(key.to_owned()))
    }
}

// Ids end up in file names (logs) and URLs, so path characters must not get through.
fn check_id(id: &str) -> Result<(), ValidationError> {
    let safe = !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if safe {
        Ok(())
    } else {
        Err(ValidationError::InvalidId(id.to_owned()))
    }
}

fn resolve_source_path(path: &Path) -> Result<PathBuf, ValidationError> {
    if !path.is_absolute() {
        return Err(ValidationError::SourcePathNotAbsolute(path.to_owned()));
    }
    resolve_folder(path).ok_or_else(|| ValidationError::SourcePathNotFolder(path.to_owned()))
}

fn check_cwd(cwd: &Path, resolved_root: &Path) -> Result<(), ValidationError> {
    if !cwd.is_absolute() {
        return Err(ValidationError::CwdNotAbsolute(cwd.to_owned()));
    }
    let resolved =
        resolve_folder(cwd).ok_or_else(|| ValidationError::CwdNotFolder(cwd.to_owned()))?;
    if !resolved.starts_with(resolved_root) {
        return Err(ValidationError::CwdOutsideSource(cwd.to_owned()));
    }
    Ok(())
}

// Canonical form, so that `..` and symlinks cannot fake containment.
fn resolve_folder(path: &Path) -> Option<PathBuf> {
    path.canonicalize()
        .ok()
        .filter(|resolved| resolved.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_keys_are_shell_variable_names() {
        for key in ["A", "_", "_a1", "SPRING_PROFILES_ACTIVE", "lower"] {
            assert_eq!(check_env_key(key), Ok(()), "{key}");
        }
        for key in ["", "1A", "A-B", "A.B", "A B", "A=B", " A", "É", "A\0"] {
            assert_eq!(
                check_env_key(key),
                Err(ValidationError::InvalidEnvKey(key.to_owned())),
                "{key:?}"
            );
        }
    }
}
