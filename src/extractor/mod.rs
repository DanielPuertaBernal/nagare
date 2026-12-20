//! Pluggable extraction/download backends.
//!
//! YouTube changes its player, signatures and anti-bot tokens often, so the
//! part that talks to YouTube sits behind the [`Extractor`] trait. The default
//! backend drives the `yt-dlp` binary, which is updated within days of each
//! breaking change; everything around it (queue, naming, archive, UI) is Nagare.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use thiserror::Error;

use crate::domain::media::{Collection, MediaInfo};
use crate::domain::quality::Mode;

#[cfg(feature = "native")]
pub mod native;
pub mod ytdlp;

#[derive(Debug, Error)]
pub enum ExtractError {
    #[error("{0}")]
    EngineMissing(String),
    #[error("{0}")]
    Unsupported(String),
    /// `permanent` failures (private, removed, age-gated...) are not retried.
    #[error("{message}")]
    Failed { message: String, permanent: bool },
    #[error("cancelled")]
    Cancelled,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl ExtractError {
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            ExtractError::Failed {
                permanent: false,
                ..
            } | ExtractError::Io(_)
        )
    }
}

/// Download stage reported by a backend.
#[derive(Debug, Clone, PartialEq)]
pub enum Stage {
    Downloading,
    /// Post-processing step (merge, audio extraction, metadata...).
    Processing(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Progress {
    pub stage: Stage,
    pub downloaded: Option<u64>,
    pub total: Option<u64>,
    /// Bytes per second.
    pub speed: Option<f64>,
    /// Seconds remaining.
    pub eta: Option<u64>,
}

impl Progress {
    pub fn fraction(&self) -> Option<f64> {
        match (self.downloaded, self.total) {
            (Some(done), Some(total)) if total > 0 => Some((done as f64 / total as f64).min(1.0)),
            _ => None,
        }
    }
}

/// Everything a backend needs to download one item.
#[derive(Debug, Clone)]
pub struct DownloadRequest {
    pub info: MediaInfo,
    /// Destination path without extension; the backend adds `mode.ext()`.
    pub output_stem: PathBuf,
    pub mode: Mode,
    /// Tags to embed (artist, title, album).
    pub artist: String,
    pub title: String,
    pub album: Option<String>,
}

impl DownloadRequest {
    pub fn final_path(&self) -> PathBuf {
        let mut name = self.output_stem.as_os_str().to_owned();
        name.push(".");
        name.push(self.mode.ext());
        PathBuf::from(name)
    }
}

/// A source of metadata and media.
pub trait Extractor: Send + Sync {
    fn name(&self) -> &'static str;
    /// Metadata for one video (URL or `ytsearch1:` query).
    fn info(&self, target: &str, cancel: &Cancel) -> Result<MediaInfo, ExtractError>;
    /// Metadata for naming only (dry runs): backends may skip work that only a
    /// download needs, such as resolving playable formats.
    fn metadata(&self, target: &str, cancel: &Cancel) -> Result<MediaInfo, ExtractError> {
        self.info(target, cancel)
    }
    /// Flat listing of a playlist or channel, optionally only the first `limit` entries.
    fn expand(
        &self,
        target: &str,
        limit: Option<usize>,
        cancel: &Cancel,
    ) -> Result<Collection, ExtractError>;
    /// Downloads `req`, reporting progress; returns the finished file.
    fn download(
        &self,
        req: &DownloadRequest,
        progress: &mut dyn FnMut(Progress),
        cancel: &Cancel,
    ) -> Result<PathBuf, ExtractError>;
}

/// Shared cancellation: flips a flag and kills every running child process.
#[derive(Debug, Clone, Default)]
pub struct Cancel {
    flag: Arc<AtomicBool>,
    next: Arc<AtomicU64>,
    children: Arc<Mutex<HashMap<u64, Child>>>,
}

impl Cancel {
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
        let mut children = self.children.lock().expect("children lock");
        for child in children.values_mut() {
            let _ = child.kill();
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    /// Tracks a child so [`Cancel::cancel`] can kill it. Returns a handle key.
    pub(crate) fn track(&self, child: Child) -> u64 {
        let key = self.next.fetch_add(1, Ordering::SeqCst);
        self.children
            .lock()
            .expect("children lock")
            .insert(key, child);
        if self.is_cancelled() {
            self.cancel();
        }
        key
    }

    /// Stops tracking and returns the child so it can be waited on.
    pub(crate) fn untrack(&self, key: u64) -> Option<Child> {
        self.children.lock().expect("children lock").remove(&key)
    }
}
