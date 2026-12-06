use std::fs;
use std::path::Path;

use hub_core::Service;
use serde_json::Value;

use crate::suggestion;

/// `dir` is `root`, the source folder, or a folder below it.
pub(crate) fn suggest(root: &Path, dir: &Path) -> Option<Service> {
    let manifest = dir.join("package.json");
    if !manifest.is_file() {
        return None;
    }
    // A broken manifest is still listed, so the user can type the commands.
    let json: Value = fs::read(&manifest)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();

    let manager = package_manager(root, dir);
    let command = |script: &str| {
        json["scripts"][script]
            .is_string()
            .then(|| format!("{manager} run {script}"))
    };
    let run = command("dev")
        .or_else(|| command("start"))
        .unwrap_or_default();
    Some(suggestion(dir, run, command("build")))
}

// Workspace packages share a lockfile higher up, but nothing above the source folder counts.
fn package_manager(root: &Path, dir: &Path) -> &'static str {
    dir.ancestors()
        .take_while(|folder| folder.starts_with(root))
        .find_map(lockfile_manager)
        .unwrap_or("npm")
}

fn lockfile_manager(dir: &Path) -> Option<&'static str> {
    [
        ("pnpm-lock.yaml", "pnpm"),
        ("yarn.lock", "yarn"),
        ("package-lock.json", "npm"),
    ]
    .into_iter()
    .find(|(lockfile, _)| dir.join(lockfile).is_file())
    .map(|(_, manager)| manager)
}
