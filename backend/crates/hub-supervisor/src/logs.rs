//! Service log files: size cap with one older file, last lines and new lines.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

const READ_CHUNK: u64 = 1024 * 1024;
/// A longer line is passed on in pieces instead of waiting for its end.
const MAX_LINE: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, Default)]
struct Rotation {
    count: u64,
    /// Bytes at the start of the rotated file that did not fit into the older file.
    dropped: u64,
}

/// How far a reader of new lines has come.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Cursor {
    offset: u64,
    rotation: u64,
}

#[derive(Debug)]
pub(crate) struct Logs {
    dir: PathBuf,
    cap: u64,
    /// Also keeps readers away while a file is being rotated.
    rotations: Mutex<HashMap<String, Rotation>>,
}

impl Logs {
    pub fn create(dir: PathBuf, cap: u64) -> io::Result<Self> {
        fs::create_dir_all(&dir)?;
        Ok(Self {
            dir,
            cap,
            rotations: Mutex::default(),
        })
    }

    pub fn path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.log"))
    }

    fn older_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.log.1"))
    }

    /// Opened for appending, so that a writer continues at the start after a rotation.
    pub fn open_append(&self, id: &str) -> io::Result<File> {
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.path(id))
    }

    /// Adds a line of the supervisor's own, on a line of its own even if the service
    /// left its last one unfinished.
    pub fn append_line(&self, id: &str, line: &str) -> io::Result<()> {
        let mut file = self.open_append(id)?;
        let path = self.path(id);
        let length = length_of(&path)?;
        let unfinished = length > 0 && read_range(&path, length - 1, 1)? != b"\n";
        let start = if unfinished { "\n" } else { "" };
        file.write_all(format!("{start}{line}\n").as_bytes())
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Rotation>> {
        self.rotations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Moves a log above the cap to the older file. The file is copied and emptied, not
    /// renamed, because running processes keep writing to the file they opened.
    pub fn rotate_if_needed(&self, id: &str) -> io::Result<()> {
        let mut rotations = self.lock();
        let path = self.path(id);
        let length = length_of(&path)?;
        if length <= self.cap {
            return Ok(());
        }
        let dropped = length - self.cap;
        let kept = read_range(&path, dropped, self.cap)?;
        fs::write(self.older_path(id), kept)?;
        OpenOptions::new().write(true).open(&path)?.set_len(0)?;

        let rotation = rotations.entry(id.to_owned()).or_default();
        rotation.count += 1;
        rotation.dropped = dropped;
        Ok(())
    }

    /// The last `count` lines, reaching into the older file when needed.
    pub fn tail(&self, id: &str, count: usize) -> io::Result<Vec<String>> {
        let _guard = self.lock();
        let current = self.read_end(&self.path(id))?;
        self.last_lines(id, &current, count)
    }

    /// Like `tail`, but without an unfinished last line, together with the position from
    /// which `read_new` continues.
    pub fn start_following(&self, id: &str, count: usize) -> io::Result<(Vec<String>, Cursor)> {
        let rotations = self.lock();
        let path = self.path(id);
        let length = length_of(&path)?;
        let start = length.saturating_sub(self.cap);
        let current = read_range(&path, start, length - start)?;
        let complete = complete_length(&current);
        let cursor = Cursor {
            offset: start + complete as u64,
            rotation: rotations.get(id).map_or(0, |r| r.count),
        };
        Ok((self.last_lines(id, &current[..complete], count)?, cursor))
    }

    /// The lines completed since the cursor was last moved.
    pub fn read_new(&self, id: &str, cursor: &mut Cursor) -> io::Result<Vec<String>> {
        let rotations = self.lock();
        let rotation = rotations.get(id).copied().unwrap_or_default();
        let path = self.path(id);
        let mut lines = Vec::new();
        if rotation.count != cursor.rotation {
            // What was not read before the rotation is now in the older file.
            if rotation.count == cursor.rotation + 1 {
                let unread = cursor.offset.saturating_sub(rotation.dropped);
                let older = self.older_path(id);
                let rest = length_of(&older)?.saturating_sub(unread);
                lines = split_lines(&read_range(&older, unread, rest)?);
            }
            cursor.offset = 0;
            cursor.rotation = rotation.count;
        }

        let length = length_of(&path)?;
        if length < cursor.offset {
            cursor.offset = 0;
        }
        let chunk = read_range(
            &path,
            cursor.offset,
            (length - cursor.offset).min(READ_CHUNK),
        )?;
        let mut complete = complete_length(&chunk);
        if complete == 0 && chunk.len() >= MAX_LINE {
            complete = chunk.len();
        }
        cursor.offset += complete as u64;
        lines.extend(split_lines(&chunk[..complete]));
        Ok(lines)
    }

    /// At most the last `cap` bytes of a file.
    fn read_end(&self, path: &Path) -> io::Result<Vec<u8>> {
        let length = length_of(path)?;
        let start = length.saturating_sub(self.cap);
        read_range(path, start, length - start)
    }

    fn last_lines(&self, id: &str, current: &[u8], count: usize) -> io::Result<Vec<String>> {
        let mut lines = split_lines(current);
        if lines.len() < count {
            let mut all = split_lines(&self.read_end(&self.older_path(id))?);
            all.append(&mut lines);
            lines = all;
        }
        let skipped = lines.len().saturating_sub(count);
        Ok(lines.split_off(skipped))
    }
}

/// The size of a file; a missing file is empty.
fn length_of(path: &Path) -> io::Result<u64> {
    match fs::metadata(path) {
        Ok(metadata) => Ok(metadata.len()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(0),
        Err(error) => Err(error),
    }
}

fn read_range(path: &Path, start: u64, length: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    if length == 0 {
        return Ok(bytes);
    }
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(start))?;
    file.take(length).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Length up to and including the last line break.
fn complete_length(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |position| position + 1)
}

fn split_lines(bytes: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn logs(cap: u64) -> (tempfile::TempDir, Logs) {
        let dir = tempfile::tempdir().unwrap();
        let logs = Logs::create(dir.path().join("logs"), cap).unwrap();
        (dir, logs)
    }

    #[test]
    fn a_log_above_the_cap_moves_to_one_older_file() {
        let (_dir, logs) = logs(8);
        let mut writer = logs.open_append("s").unwrap();

        writer.write_all(b"aaa\nbbb\n").unwrap();
        logs.rotate_if_needed("s").unwrap();
        assert!(!logs.older_path("s").exists());

        writer.write_all(b"ccc\n").unwrap();
        logs.rotate_if_needed("s").unwrap();
        assert_eq!(fs::read(logs.older_path("s")).unwrap(), b"bbb\nccc\n");

        // The same writer goes on at the start of the emptied file.
        writer.write_all(b"ddd\n").unwrap();
        assert_eq!(fs::read(logs.path("s")).unwrap(), b"ddd\n");

        writer.write_all(b"eee\nfff\n").unwrap();
        logs.rotate_if_needed("s").unwrap();
        assert_eq!(fs::read(logs.older_path("s")).unwrap(), b"eee\nfff\n");
        assert_eq!(fs::read_dir(&logs.dir).unwrap().count(), 2);
    }

    #[test]
    fn the_last_lines_reach_into_the_older_file() {
        let (_dir, logs) = logs(1024);
        assert!(logs.tail("s", 3).unwrap().is_empty());

        fs::write(logs.older_path("s"), "1\n2\n").unwrap();
        fs::write(logs.path("s"), "3\n4").unwrap();

        assert_eq!(logs.tail("s", 3).unwrap(), ["2", "3", "4"]);
        assert_eq!(logs.tail("s", 1).unwrap(), ["4"]);
        assert_eq!(logs.tail("s", 9).unwrap(), ["1", "2", "3", "4"]);
    }

    #[test]
    fn following_yields_each_finished_line_once_also_across_a_rotation() {
        let (_dir, logs) = logs(8);
        let mut writer = logs.open_append("s").unwrap();
        writer.write_all(b"a\nb").unwrap();

        let (first, mut cursor) = logs.start_following("s", 10).unwrap();
        assert_eq!(first, ["a"]);
        assert!(logs.read_new("s", &mut cursor).unwrap().is_empty());

        writer.write_all(b"b\n").unwrap();
        assert_eq!(logs.read_new("s", &mut cursor).unwrap(), ["bb"]);

        writer.write_all(b"cc\ndd\n").unwrap();
        logs.rotate_if_needed("s").unwrap();
        writer.write_all(b"ee\n").unwrap();
        assert_eq!(logs.read_new("s", &mut cursor).unwrap(), ["cc", "dd", "ee"]);
        assert!(logs.read_new("s", &mut cursor).unwrap().is_empty());
    }
}
