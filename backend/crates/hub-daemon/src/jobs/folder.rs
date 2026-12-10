//! The run folder of a repository, `_run/<folder>` next to the main worktree: the one
//! place a ticket's code is copied to, to be built and run there. Build caches stay in it
//! from one ticket to the next.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use hub_git::resolve_path;
use tokio::process::Command;
use tokio::time::timeout;

use super::install;
use crate::App;
use crate::error::{ApiError, blocking};
use crate::setup;

const RUN_FOLDER: &str = "_run";
const RSYNC: &str = "/usr/bin/rsync";
/// Neither copied from the worktree nor deleted from the run folder, at any depth.
const KEPT: [&str; 6] = [".git", "node_modules", ".next", "target", "build", "dist"];
const COPY_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// `None` for a main worktree without a folder around it.
pub(super) fn of(main: &Path) -> Option<PathBuf> {
    Some(main.parent()?.join(RUN_FOLDER).join(main.file_name()?))
}

/// Makes the run folder of `main` hold the files of `worktree`. Its `node_modules` are
/// installed by pnpm if the code has a pnpm lockfile, else linked to those of `main`.
pub(super) async fn fill(
    app: &App,
    job_id: &str,
    main: &Path,
    worktree: &Path,
) -> Result<(), String> {
    let folder = of(main).ok_or_else(|| format!("no run folder for {}", main.display()))?;
    let (from, to) = (worktree.to_owned(), folder.clone());
    on_disk(move || {
        prepare(&from, &to)?;
        make_way(&from, &to, Path::new(""))
    })
    .await?;
    copy(worktree, &folder).await?;
    if install::wanted(&folder) {
        let to = folder.clone();
        // First, or pnpm would write through a link into the main worktree.
        on_disk(move || setup::unlink_modules(&to)).await?;
        return install::run(app, job_id, &folder).await;
    }
    let main = main.to_owned();
    on_disk(move || {
        let steps = setup::link_modules(&main, &folder);
        match steps.iter().find_map(setup::Step::failure) {
            Some(why) => Err(format!("cannot link {why}")),
            None => Ok(()),
        }
    })
    .await
}

async fn on_disk(work: impl FnOnce() -> Result<(), String> + Send + 'static) -> Result<(), String> {
    blocking(move || work().map_err(ApiError::refused))
        .await
        .map_err(|error| error.message().to_owned())
}

/// Removes each folder of the run folder that stands where the worktree has a link (the
/// copy cannot replace one that holds kept build output), and each link of the run folder
/// that stands where the worktree has a folder (so that the copy cannot write through
/// it). Links are never followed, so nothing outside the run folder is touched.
fn make_way(worktree: &Path, folder: &Path, relative: &Path) -> Result<(), String> {
    let from = worktree.join(relative);
    let unread = |error| format!("cannot read {}: {error}", from.display());
    for entry in fs::read_dir(&from).map_err(unread)? {
        let entry = entry.map_err(unread)?;
        let name = entry.file_name();
        if KEPT.iter().any(|kept| name == *kept) {
            continue;
        }
        let path = relative.join(&name);
        let kind = entry.file_type().map_err(unread)?;
        let target = folder.join(&path);
        // What is missing there is for the copy to make.
        let Ok(found) = target.symlink_metadata() else {
            continue;
        };
        let unremoved = |error| format!("cannot remove {}: {error}", target.display());
        if kind.is_dir() && found.is_symlink() {
            fs::remove_file(&target).map_err(unremoved)?;
        } else if kind.is_dir() && found.is_dir() {
            make_way(worktree, folder, &path)?;
        } else if kind.is_symlink() && found.is_dir() {
            fs::remove_dir_all(&target).map_err(unremoved)?;
        }
    }
    Ok(())
}

/// Makes the folder, unless copying there could delete what is not a copy.
fn prepare(worktree: &Path, folder: &Path) -> Result<(), String> {
    // Without it, an empty or missing source would empty the run folder.
    if !worktree.join(".git").exists() {
        return Err(format!("the worktree is not there: {}", worktree.display()));
    }
    for path in folder.parent().into_iter().chain([folder]) {
        match path.symlink_metadata() {
            Ok(found) if !found.is_dir() => {
                return Err(format!(
                    "not a folder of its own, so not copied into: {}",
                    path.display()
                ));
            }
            _ => {}
        }
        if path.join(".git").symlink_metadata().is_ok() {
            return Err(format!(
                "a checkout, so not copied into: {}",
                path.display()
            ));
        }
    }
    let (source, target) = (resolve_path(worktree), resolve_path(folder));
    if source.starts_with(&target) || target.starts_with(&source) {
        return Err(format!(
            "the worktree and the run folder lie in each other: {}",
            worktree.display()
        ));
    }
    fs::create_dir_all(folder).map_err(|error| format!("cannot make {}: {error}", folder.display()))
}

async fn copy(worktree: &Path, folder: &Path) -> Result<(), String> {
    let mut rsync = Command::new(RSYNC);
    // Only what differs in content, and without its time: a copied file is then newer than
    // what was built before, so build tools that go by the time build it again.
    rsync.args(["-r", "-l", "-p", "--checksum", "--delete"]);
    for kept in KEPT {
        rsync.arg(format!("--exclude={kept}"));
    }
    // With the slash, what is in the folder is copied, not the folder.
    rsync
        .arg(worktree.join(""))
        .arg(folder.join(""))
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let output = timeout(COPY_TIMEOUT, rsync.output())
        .await
        .map_err(|_| "the copy into the run folder took too long".to_owned())?
        .map_err(|error| format!("cannot run {RSYNC}: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&output.stderr);
    Err(format!(
        "the copy into the run folder failed: {}",
        said.trim()
    ))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    /// A worktree, a run folder and a folder outside both, with one file in it.
    fn folders() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let [worktree, run, outside] = ["worktree", "run", "outside"].map(|name| {
            let path = dir.path().join(name);
            fs::create_dir(&path).unwrap();
            path
        });
        fs::write(outside.join("keep"), "kept").unwrap();
        (dir, worktree, run, outside)
    }

    fn untouched(outside: &Path) {
        assert_eq!(fs::read_to_string(outside.join("keep")).unwrap(), "kept");
        assert_eq!(fs::read_dir(outside).unwrap().count(), 1);
    }

    #[test]
    fn a_link_gives_way_to_a_folder_of_the_ticket_without_its_target() {
        let (_dir, worktree, run, outside) = folders();
        fs::create_dir_all(worktree.join("sub/thing")).unwrap();
        fs::create_dir(worktree.join("thing")).unwrap();
        fs::create_dir(run.join("sub")).unwrap();
        for link in ["thing", "sub/thing"] {
            symlink(&outside, run.join(link)).unwrap();
        }
        // A kept name is the run folder's own, whatever it is.
        fs::create_dir(worktree.join("node_modules")).unwrap();
        symlink(&outside, run.join("node_modules")).unwrap();

        make_way(&worktree, &run, Path::new("")).unwrap();

        for link in ["thing", "sub/thing"] {
            assert!(run.join(link).symlink_metadata().is_err(), "{link}");
        }
        assert!(run.join("node_modules").is_symlink());
        untouched(&outside);
    }

    #[test]
    fn a_folder_gives_way_to_a_link_of_the_ticket_without_following_links() {
        let (_dir, worktree, run, outside) = folders();
        symlink(&outside, worktree.join("thing")).unwrap();
        fs::create_dir_all(run.join("thing/dist")).unwrap();
        symlink(&outside, run.join("thing/out")).unwrap();

        make_way(&worktree, &run, Path::new("")).unwrap();

        assert!(run.join("thing").symlink_metadata().is_err());
        untouched(&outside);
    }
}
