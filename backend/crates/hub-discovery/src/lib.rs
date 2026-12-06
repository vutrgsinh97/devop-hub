//! Finds repositories, reads their current branch and suggests run and build commands
//! for a source folder (Node, Maven). Nothing is executed.

mod branch;
mod maven;
mod node;
mod repos;
mod walk;

use std::path::{Path, PathBuf};

use hub_core::Service;

pub use branch::{current_branch, nested_branch, repository_root};
pub use repos::find_repos;

const MAX_SCAN_DEPTH: usize = 2;

/// Suggests services for `source_path` and its folders up to two levels down.
///
/// Suggestions have no id, and `run` is empty when no run command could be guessed.
/// A multi-module Maven build is one Maven suggestion; its modules get none of their own.
/// Folders that cannot be read, including a missing `source_path`, give no suggestions.
pub fn scan(source_path: &Path) -> Vec<Service> {
    let mut services = Vec::new();
    visit(source_path, source_path, 0, &mut Vec::new(), &mut services);
    services
}

fn visit(
    root: &Path,
    dir: &Path,
    depth: usize,
    modules: &mut Vec<PathBuf>,
    services: &mut Vec<Service>,
) {
    services.extend(node::suggest(root, dir));
    let in_module = modules.iter().any(|module| dir.starts_with(module));
    if !in_module && let Some(maven) = maven::suggest(dir) {
        services.push(maven.service);
        modules.extend(maven.modules);
    }
    if depth == MAX_SCAN_DEPTH {
        return;
    }
    for child in walk::child_dirs(dir) {
        visit(root, &child, depth + 1, modules, services);
    }
}

fn suggestion(dir: &Path, run: String, build: Option<String>) -> Service {
    let name = dir
        .file_name()
        .unwrap_or(dir.as_os_str())
        .to_string_lossy()
        .into_owned();
    Service {
        name,
        cwd: dir.to_owned(),
        run,
        build,
        ..Service::default()
    }
}
