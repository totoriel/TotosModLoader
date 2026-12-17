//! The game's log: BepInEx writes it to <profile>\BepInEx\LogOutput.log while the
//! game runs. The UI asks for whatever was added since it last looked.

use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

use serde::Serialize;

/// At most this much text per read, so a huge log doesn't freeze the UI.
const MAX_CHUNK: u64 = 256 * 1024;

#[derive(Serialize)]
pub struct LogChunk {
    exists: bool,
    /// New text since `offset`.
    text: String,
    /// Where the next read starts.
    offset: u64,
    /// The log started over (a new game session): forget what was shown.
    reset: bool,
}

pub fn read(profile_dir: &Path, offset: u64) -> LogChunk {
    let path = profile_dir.join("BepInEx").join("LogOutput.log");
    let Ok(mut file) = File::open(&path) else {
        return LogChunk {
            exists: false,
            text: String::new(),
            offset: 0,
            reset: offset > 0,
        };
    };
    let len = file.metadata().map_or(0, |m| m.len());
    let reset = len < offset;
    // Start over on reset; on a first read of a big log, show only its end.
    let mut start = if reset { 0 } else { offset };
    if len - start > MAX_CHUNK {
        start = len - MAX_CHUNK;
    }
    let mut bytes = Vec::new();
    if file.seek(SeekFrom::Start(start)).is_ok() {
        let _ = file.take(len - start).read_to_end(&mut bytes);
    }
    LogChunk {
        exists: true,
        text: String::from_utf8_lossy(&bytes).into_owned(),
        offset: start + bytes.len() as u64,
        reset: reset || start > offset,
    }
}
