use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

/// Dependencies and build output. Hidden folders (`.git`, `.next`, ...) are skipped too.
const SKIPPED_DIRS: [&str; 6] = ["node_modules", "target", "dist", "build", "out", "coverage"];

/// The folders in `dir` worth searching, sorted for a stable order.
///
/// Symlinks are not followed: they can loop or leave the starting folder.
pub(crate) fn child_dirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut children: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| !is_skipped(&entry.file_name()))
        .map(|entry| entry.path())
        .collect();
    children.sort();
    children
}

fn is_skipped(name: &OsStr) -> bool {
    name.as_encoded_bytes().starts_with(b".") || SKIPPED_DIRS.iter().any(|skipped| name == *skipped)
}
