//! What the stores of saved data share: ids and atomic writes.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

// Time based so that the id of a removed service, and with it its log file, is not reused.
pub fn new_id(prefix: &str) -> String {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{nanos:x}-{sequence:x}")
}

/// Readers see either the old or the new content, never a partly written file.
pub fn write_atomically(target: &Path, content: &[u8]) -> io::Result<()> {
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
