//! Download archive: remembers finished video ids so they are skipped next time.
//!
//! The file format is yt-dlp's `--download-archive` format (`youtube <id>` per
//! line), so the same archive can be shared with yt-dlp itself.

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};

const EXTRACTOR: &str = "youtube";

#[derive(Debug)]
pub struct Archive {
    path: Option<PathBuf>,
    ids: Mutex<HashSet<String>>,
}

impl Archive {
    /// An archive that remembers nothing (used with `--no-archive`).
    pub fn disabled() -> Self {
        Self {
            path: None,
            ids: Mutex::new(HashSet::new()),
        }
    }

    /// Loads the archive at `path`; a missing file is an empty archive.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        let ids = match fs::read_to_string(&path) {
            Ok(text) => parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => HashSet::new(),
            Err(e) => return Err(e).with_context(|| format!("reading archive {}", path.display())),
        };
        Ok(Self {
            path: Some(path),
            ids: Mutex::new(ids),
        })
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn contains(&self, id: &str) -> bool {
        self.path.is_some() && self.ids.lock().expect("archive lock").contains(id)
    }

    pub fn len(&self) -> usize {
        self.ids.lock().expect("archive lock").len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Records `id`; appends to the file only the first time it is seen.
    pub fn record(&self, id: &str) -> Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let mut ids = self.ids.lock().expect("archive lock");
        if !ids.insert(id.to_string()) {
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).ok();
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .with_context(|| format!("opening archive {}", path.display()))?;
        writeln!(file, "{EXTRACTOR} {id}").context("writing archive")?;
        Ok(())
    }
}

fn parse(text: &str) -> HashSet<String> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let extractor = parts.next()?;
            let id = parts.next()?;
            extractor
                .eq_ignore_ascii_case(EXTRACTOR)
                .then(|| id.to_string())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_is_empty_and_records_append() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/archive.txt");
        let archive = Archive::open(&path).unwrap();
        assert!(archive.is_empty());
        assert!(!archive.contains("aqz-KE-bpKQ"));

        archive.record("aqz-KE-bpKQ").unwrap();
        archive.record("aqz-KE-bpKQ").unwrap();
        archive.record("l2_uuh5u_68").unwrap();
        assert!(archive.contains("aqz-KE-bpKQ"));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "youtube aqz-KE-bpKQ\nyoutube l2_uuh5u_68\n"
        );

        let reloaded = Archive::open(&path).unwrap();
        assert_eq!(reloaded.len(), 2);
        assert!(reloaded.contains("l2_uuh5u_68"));
    }

    #[test]
    fn reads_yt_dlp_archives_and_ignores_other_sites() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("archive.txt");
        fs::write(&path, "youtube abc\nvimeo 123\n\nYoutube def  \ngarbage\n").unwrap();
        let archive = Archive::open(&path).unwrap();
        assert!(archive.contains("abc"));
        assert!(archive.contains("def"));
        assert!(!archive.contains("123"));
        assert_eq!(archive.len(), 2);
    }

    #[test]
    fn disabled_archive_never_skips_or_writes() {
        let archive = Archive::disabled();
        archive.record("abc").unwrap();
        assert!(!archive.contains("abc"));
        assert!(archive.path().is_none());
    }
}
