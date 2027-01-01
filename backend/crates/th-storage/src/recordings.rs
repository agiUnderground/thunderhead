//! Session video recordings (port of `backend/internal/storage/recordings.go`).

use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::path::Path;

use chrono::{DateTime, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::storage::sanitize_for_filename;
use crate::{StorageError, base_name, format_rfc3339, mtime_rfc3339};

/// The sub-directory of the artifacts directory where session video
/// recordings are stored.
pub const RECORDINGS_DIR_NAME: &str = "session-recording";

/// Allowed recording container extensions; anything else is stored as webm.
pub const RECORDING_EXTS: [&str; 5] = ["webm", "mp4", "mov", "ogg", "mkv"];

fn normalize_ext(ext: &str) -> &str {
    if RECORDING_EXTS.contains(&ext) { ext } else { "webm" }
}

/// Returns (and creates) the recordings directory.
pub fn get_session_recordings_dir() -> Result<String, StorageError> {
    let dir = Path::new(&th_config::get_artifacts_dir())
        .join(RECORDINGS_DIR_NAME)
        .to_string_lossy()
        .into_owned();
    fs::create_dir_all(&dir)
        .map_err(|e| StorageError::CreateRecordingsDir { path: dir.clone(), source: e })?;
    Ok(dir)
}

/// Describes a saved session recording file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingInfo {
    pub name: String,
    pub path: String,
    pub size: i64,
    #[serde(rename = "startedAt")]
    pub started_at: String,
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
}

/// The next free unique recording path in `dir`:
/// `<stamp>_<label>.<ext>`, then `-01`, `-02`, ... when taken.
fn unique_recording_path(dir: &str, stamp: &str, label: &str, ext: &str) -> String {
    let candidate = |suffix: &str| {
        Path::new(dir)
            .join(format!("{stamp}_{label}{suffix}.{ext}"))
            .to_string_lossy()
            .into_owned()
    };
    let mut dst = candidate("");
    let mut i = 1;
    while Path::new(&dst).exists() {
        dst = candidate(&format!("-{i:02}"));
        i += 1;
    }
    dst
}

fn recording_relative_path(dst: &str) -> String {
    Path::new(dst)
        .strip_prefix(Path::new(&th_config::get_artifacts_dir()))
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| dst.to_string())
}

/// Stores an uploaded recording under `<artifacts>/session-recording`. The
/// file name starts with the recording start time (UTC) so files sort
/// chronologically and stay unique; a numeric suffix is added if two
/// recordings started in the same second.
pub fn save_session_recording(
    started_at: DateTime<Utc>,
    session: &str,
    ext: &str,
    reader: &mut impl Read,
) -> Result<RecordingInfo, StorageError> {
    let dir = get_session_recordings_dir()?;

    let ext = normalize_ext(ext);
    let label = sanitize_for_filename(session);
    let stamp = started_at.format("%Y%m%d_%H%M%S").to_string();

    let dst = unique_recording_path(&dir, &stamp, &label, ext);

    let mut f = File::create(&dst)?;
    let n = std::io::copy(reader, &mut f)?;
    drop(f);

    let now = Utc::now();
    let path = recording_relative_path(&dst);
    let name = Path::new(&dst)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(RecordingInfo {
        name,
        path,
        size: n as i64,
        started_at: format_rfc3339(started_at),
        updated_at: format_rfc3339(now),
    })
}

/// Appends a media chunk to an append-only session recording file under
/// `<artifacts>/session-recording`. When `name` is empty (first chunk), a new
/// unique file is created; subsequent chunks append to that file and sync to
/// disk so a browser crash never loses already-recorded video.
pub fn append_session_recording_chunk(
    name: &str,
    started_at: DateTime<Utc>,
    session: &str,
    ext: &str,
    reader: &mut impl Read,
) -> Result<RecordingInfo, StorageError> {
    let dir = get_session_recordings_dir()?;
    let ext = normalize_ext(ext);

    let clean_name = name.trim();
    let dst = if !clean_name.is_empty() {
        let base = base_name(clean_name);
        if base == "." || base == "/" || base == ".." || base.contains('/') || base.contains('\\') {
            return Err(StorageError::InvalidRecordingName);
        }
        Path::new(&dir).join(&base).to_string_lossy().into_owned()
    } else {
        let label = sanitize_for_filename(session);
        let stamp = started_at.format("%Y%m%d_%H%M%S").to_string();
        unique_recording_path(&dir, &stamp, &label, ext)
    };

    let mut f = OpenOptions::new().create(true).append(true).open(&dst)?;
    std::io::copy(reader, &mut f)?;
    f.sync_data()?;
    let size = f.metadata().map(|m| m.len() as i64).unwrap_or(0);
    drop(f);

    let now = Utc::now();
    let path = recording_relative_path(&dst);
    let file_name = Path::new(&dst)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(RecordingInfo {
        name: file_name,
        path,
        size,
        started_at: format_rfc3339(started_at),
        updated_at: format_rfc3339(now),
    })
}

/// Lists saved recordings, newest first.
pub fn list_session_recordings() -> Result<Vec<RecordingInfo>, StorageError> {
    let dir = Path::new(&th_config::get_artifacts_dir()).join(RECORDINGS_DIR_NAME);
    let entries = match fs::read_dir(&dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            eprintln!("Error reading recordings dir: {e}");
            return Err(e.into());
        }
    };

    let mut results = Vec::new();
    for entry in entries.flatten() {
        if entry.path().is_dir() {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        results.push(RecordingInfo {
            path: format!("{RECORDINGS_DIR_NAME}/{name}"),
            started_at: parse_recording_start(&name),
            updated_at: mtime_rfc3339(&meta),
            size: meta.len() as i64,
            name,
        });
    }

    results.sort_by(|a, b| b.name.cmp(&a.name));
    Ok(results)
}

/// Extracts the leading UTC timestamp of a recording file name, as an
/// RFC 3339 string ("" when the name carries no timestamp).
pub fn parse_recording_start(name: &str) -> String {
    if name.len() < 15 {
        return String::new();
    }
    let Some(prefix) = name.get(..15) else {
        return String::new();
    };
    match NaiveDateTime::parse_from_str(prefix, "%Y%m%d_%H%M%S") {
        Ok(dt) => format_rfc3339(dt.and_utc()),
        Err(_) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{TempDir, configure};

    fn started() -> DateTime<Utc> {
        DateTime::from_timestamp(1_735_689_600, 0).unwrap() // 2025-01-01T00:00:00Z
    }

    #[test]
    fn save_recording_names_and_lists() {
        let root = TempDir::new("rec");
        let _cfg = configure(&root);
        crate::storage::init_storage().unwrap();

        // Unknown extensions fall back to webm.
        let info = save_session_recording(started(), "Session: 1", "exe", &mut &b"abc"[..]).unwrap();
        assert_eq!(info.name, "20250101_000000_Session-_1.webm");
        assert_eq!(info.path, "session-recording/20250101_000000_Session-_1.webm");
        assert_eq!(info.size, 3);
        assert_eq!(info.started_at, "2025-01-01T00:00:00Z");

        // Same second gets a numeric suffix.
        let info2 = save_session_recording(started(), "Session: 1", "webm", &mut &b"de"[..]).unwrap();
        assert_eq!(info2.name, "20250101_000000_Session-_1-01.webm");
        assert_eq!(info2.size, 2);

        let info3 = save_session_recording(started(), "Session: 1", "mp4", &mut &b""[..]).unwrap();
        assert_eq!(info3.name, "20250101_000000_Session-_1.mp4");

        let list = list_session_recordings().unwrap();
        assert_eq!(list.len(), 3);
        // Newest first: lexicographic descending by name.
        let names: Vec<&str> = list.iter().map(|r| r.name.as_str()).collect();
        assert!(names.windows(2).all(|w| w[0] >= w[1]));
        assert_eq!(names[0], "20250101_000000_Session-_1.webm");
        assert_eq!(names[1], "20250101_000000_Session-_1.mp4");
        assert_eq!(names[2], "20250101_000000_Session-_1-01.webm");
        for r in &list {
            assert_eq!(r.started_at, "2025-01-01T00:00:00Z");
            assert!(r.path.starts_with("session-recording/"));
        }
    }

    #[test]
    fn append_recording_chunks() {
        let root = TempDir::new("append");
        let _cfg = configure(&root);
        crate::storage::init_storage().unwrap();

        let first = append_session_recording_chunk("", started(), "sess", "webm", &mut &b"aa"[..]).unwrap();
        assert_eq!(first.name, "20250101_000000_sess.webm");
        assert_eq!(first.size, 2);

        let second =
            append_session_recording_chunk(&first.name, started(), "sess", "webm", &mut &b"bb"[..]).unwrap();
        assert_eq!(second.name, first.name);
        assert_eq!(second.size, 4);

        let content = fs::read(th_config::get_artifacts_dir() + "/" + &second.path).unwrap();
        assert_eq!(content, b"aabb");

        // A leading path is reduced to its basename.
        let third = append_session_recording_chunk(
            "sub/dir/other.webm",
            started(),
            "sess",
            "webm",
            &mut &b"cc"[..],
        )
        .unwrap();
        assert_eq!(third.name, "other.webm");

        // Traversal names are rejected.
        assert!(matches!(
            append_session_recording_chunk("..", started(), "sess", "webm", &mut &b"x"[..]),
            Err(StorageError::InvalidRecordingName)
        ));
        assert!(matches!(
            append_session_recording_chunk("a\\b", started(), "sess", "webm", &mut &b"x"[..]),
            Err(StorageError::InvalidRecordingName)
        ));
        assert!(matches!(
            append_session_recording_chunk("/", started(), "sess", "webm", &mut &b"x"[..]),
            Err(StorageError::InvalidRecordingName)
        ));
    }

    #[test]
    fn parse_recording_start_extracts_timestamp() {
        assert_eq!(parse_recording_start("20250101_000000_sess.webm"), "2025-01-01T00:00:00Z");
        assert_eq!(parse_recording_start("short"), "");
        assert_eq!(parse_recording_start("not-a-timestamp-at-all.webm"), "");
        assert_eq!(parse_recording_start("20251399_000000_bad.webm"), "");
    }

    #[test]
    fn list_recordings_missing_dir_is_empty() {
        let root = TempDir::new("rec-empty");
        let _cfg = configure(&root);
        // The recordings directory does not exist yet.
        let list = list_session_recordings().unwrap();
        assert!(list.is_empty());
    }
}
