//! GUI state with no egui types: the add-download form, the queue rows built from
//! engine events, and the environment checks. It mirrors the TUI's state model.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{bail, Result};
use thiserror::Error;

use crate::cli::{job_for_input, DownloadOpts};
use crate::config::{self, Config};
use crate::domain::quality::{AudioFormat, Container, Mode, Quality};
use crate::domain::template::OutputTemplate;
use crate::engine::{Event, JobId, JobSpec, Settings, Tally};
use crate::extractor::{ytdlp, Stage};
use crate::import;

/// Video quality choices, in the order the selector shows them.
pub const VIDEO_QUALITIES: [Quality; 7] = [
    Quality::Best,
    Quality::MaxHeight(2160),
    Quality::MaxHeight(1440),
    Quality::MaxHeight(1080),
    Quality::MaxHeight(720),
    Quality::MaxHeight(480),
    Quality::MaxHeight(360),
];

pub const AUDIO_FORMATS: [AudioFormat; 3] = [AudioFormat::Mp3, AudioFormat::M4a, AudioFormat::Opus];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Video,
    Audio,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum FormError {
    #[error("Paste at least one URL (or a search term), one per line.")]
    NoUrls,
    #[error("Choose an output folder.")]
    NoOutputDir,
    #[error("Invalid file name template in the config: {0}")]
    Template(String),
}

/// What the user has typed and selected.
#[derive(Debug, Clone, PartialEq)]
pub struct Form {
    /// One URL or search term per line.
    pub urls: String,
    pub kind: Kind,
    pub quality: Quality,
    pub audio_format: AudioFormat,
    pub container: Container,
    pub output_dir: String,
}

impl Form {
    pub fn from_config(config: &Config) -> Self {
        let quality = config.quality.parse().unwrap_or(Quality::Best);
        let (kind, quality) = match quality {
            Quality::AudioOnly => (Kind::Audio, Quality::Best),
            q => (Kind::Video, q),
        };
        Self {
            urls: String::new(),
            kind,
            quality,
            audio_format: config.audio_format,
            container: config.container,
            output_dir: config.output_dir.display().to_string(),
        }
    }

    pub fn mode(&self) -> Mode {
        match self.kind {
            Kind::Audio => Mode::Audio(self.audio_format),
            Kind::Video => Mode::new(self.quality, None, self.audio_format, self.container),
        }
    }

    /// One job per distinct non-empty line.
    pub fn jobs(&self) -> Result<Vec<JobSpec>, FormError> {
        if self.output_dir.trim().is_empty() {
            return Err(FormError::NoOutputDir);
        }
        let opts = DownloadOpts::default();
        let mut seen = HashSet::new();
        let jobs: Vec<JobSpec> = self
            .urls
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(|line| job_for_input(line, &opts))
            .filter(|job| seen.insert(job.target.clone()))
            .collect();
        if jobs.is_empty() {
            return Err(FormError::NoUrls);
        }
        Ok(jobs)
    }

    /// Engine settings for the current selection; everything else comes from the config.
    pub fn settings(&self, config: &Config) -> Result<Settings, FormError> {
        if self.output_dir.trim().is_empty() {
            return Err(FormError::NoOutputDir);
        }
        let template = OutputTemplate::parse(&config.template)
            .map_err(|e| FormError::Template(e.to_string()))?;
        Ok(Settings {
            output_dir: config::expand_tilde(Path::new(self.output_dir.trim())),
            template,
            organize: config.organize,
            mode: self.mode(),
            retries: config.retries,
            dry_run: false,
            playlist_limit: None,
            retry_delay: std::time::Duration::from_secs(2),
        })
    }
}

/// Jobs for an `.m3u` / `.txt` list, with the same hints and folders as `nagare import`.
pub fn import_jobs(file: &Path) -> Result<Vec<JobSpec>> {
    let list = import::read(&config::expand_tilde(file))?;
    if list.items.is_empty() {
        bail!("no entries found in {}", file.display());
    }
    Ok(list
        .items
        .into_iter()
        .map(|item| JobSpec {
            target: item.target,
            artist: item.artist,
            title: item.title,
            folder: item.category,
            playlist: Some(list.name.clone()),
            playlist_index: None,
        })
        .collect())
}

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Queued,
    Resolving,
    Downloading,
    Processing(String),
    Retrying(u32),
    Expanded,
    Planned,
    Done,
    Skipped,
    Failed,
    Cancelled,
}

impl Status {
    pub fn is_finished(&self) -> bool {
        matches!(
            self,
            Status::Expanded
                | Status::Planned
                | Status::Done
                | Status::Skipped
                | Status::Failed
                | Status::Cancelled
        )
    }

    pub fn is_active(&self) -> bool {
        matches!(
            self,
            Status::Resolving | Status::Downloading | Status::Processing(_) | Status::Retrying(_)
        )
    }

    pub fn text(&self) -> String {
        match self {
            Status::Queued => "Queued".into(),
            Status::Resolving => "Resolving".into(),
            Status::Downloading => "Downloading".into(),
            Status::Processing(step) => format!("Converting ({step})"),
            Status::Retrying(n) => format!("Retrying (attempt {n})"),
            Status::Expanded => "Expanded".into(),
            Status::Planned => "Planned".into(),
            Status::Done => "Done".into(),
            Status::Skipped => "Skipped".into(),
            Status::Failed => "Failed".into(),
            Status::Cancelled => "Cancelled".into(),
        }
    }
}

/// Engine generation + job id. Each engine numbers its jobs from 1.
pub type RowKey = (u32, JobId);

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub key: RowKey,
    pub label: String,
    pub status: Status,
    pub fraction: Option<f64>,
    /// Bytes per second.
    pub speed: Option<f64>,
    /// Seconds remaining.
    pub eta: Option<u64>,
    /// Destination path, skip reason or error.
    pub detail: String,
}

/// Queue rows built from engine events.
#[derive(Debug, Default)]
pub struct Queue {
    rows: Vec<Row>,
    index: HashMap<RowKey, usize>,
    tally: Tally,
}

impl Queue {
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn tally(&self) -> Tally {
        self.tally
    }

    pub fn active(&self) -> usize {
        self.rows.iter().filter(|r| r.status.is_active()).count()
    }

    pub fn waiting(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| r.status == Status::Queued)
            .count()
    }

    /// True while any row has not reached a final state.
    pub fn is_busy(&self) -> bool {
        self.rows.iter().any(|r| !r.status.is_finished())
    }

    pub fn summary(&self) -> String {
        if self.rows.is_empty() {
            "Nothing queued".into()
        } else if self.is_busy() {
            format!("{} active, {} waiting", self.active(), self.waiting())
        } else {
            format!(
                "Finished: {} done, {} skipped, {} failed",
                self.tally.done, self.tally.skipped, self.tally.failed
            )
        }
    }

    pub fn apply(&mut self, generation: u32, event: Event) {
        self.tally.observe(&event);
        let key = (generation, event.id());
        if let Event::Queued { label, .. } = &event {
            self.index.insert(key, self.rows.len());
            self.rows.push(Row {
                key,
                label: label.clone(),
                status: Status::Queued,
                fraction: None,
                speed: None,
                eta: None,
                detail: String::new(),
            });
            return;
        }
        let Some(row) = self.index.get(&key).and_then(|&i| self.rows.get_mut(i)) else {
            return;
        };
        if row.status == Status::Cancelled {
            return;
        }
        match event {
            Event::Queued { .. } => {}
            Event::Started { .. } => row.status = Status::Resolving,
            Event::Resolved { title, path, .. } => {
                row.label = title;
                row.detail = path.display().to_string();
            }
            Event::Progress { progress, .. } => match progress.stage {
                Stage::Downloading => {
                    row.status = Status::Downloading;
                    row.fraction = progress.fraction().or(row.fraction);
                    row.speed = progress.speed;
                    row.eta = progress.eta;
                }
                Stage::Processing(step) => {
                    row.status = Status::Processing(step);
                    row.fraction = Some(1.0);
                    row.speed = None;
                    row.eta = None;
                }
            },
            Event::Retrying { attempt, error, .. } => {
                row.status = Status::Retrying(attempt);
                row.detail = error;
            }
            Event::Expanded { title, count, .. } => {
                row.status = Status::Expanded;
                row.label = format!("{title} ({count} items)");
            }
            Event::Skipped { reason, .. } => {
                row.status = Status::Skipped;
                row.detail = reason;
            }
            Event::Planned { path, .. } => {
                row.status = Status::Planned;
                row.detail = path.display().to_string();
            }
            Event::Done { path, .. } => {
                row.status = Status::Done;
                row.fraction = Some(1.0);
                row.speed = None;
                row.eta = None;
                row.detail = path.display().to_string();
            }
            Event::Failed { error, .. } => {
                row.status = Status::Failed;
                row.detail = error;
            }
        }
    }

    /// Marks every unfinished row as cancelled; late engine events for them are ignored.
    pub fn cancel_all(&mut self) {
        for row in self.rows.iter_mut().filter(|r| !r.status.is_finished()) {
            row.status = Status::Cancelled;
            row.speed = None;
            row.eta = None;
        }
    }

    /// Removes finished rows except failures, which stay for inspection.
    pub fn clear_finished(&mut self) {
        self.rows
            .retain(|r| !r.status.is_finished() || r.status == Status::Failed);
        self.index = self
            .rows
            .iter()
            .enumerate()
            .map(|(i, r)| (r.key, i))
            .collect();
    }
}

/// Which external programs were found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolCheck {
    pub ytdlp: bool,
    pub ffmpeg: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolIssue {
    pub title: String,
    pub hint: String,
}

impl ToolCheck {
    /// Same lookup order the downloads use (`nagare doctor`).
    pub fn detect(config: &Config) -> Self {
        Self {
            ytdlp: ytdlp::locate(config.ytdlp_path.as_deref()).is_some(),
            ffmpeg: config.ffmpeg_path.is_some() || which::which("ffmpeg").is_ok(),
        }
    }

    /// Without yt-dlp nothing can be downloaded; a missing ffmpeg only limits
    /// audio conversion and merging video with audio.
    pub fn blocks_downloads(&self) -> bool {
        !self.ytdlp
    }

    pub fn issues(&self) -> Vec<ToolIssue> {
        let mut issues = Vec::new();
        if !self.ytdlp {
            issues.push(ToolIssue {
                title: "yt-dlp was not found".into(),
                hint:
                    "Click \"Install yt-dlp\" to let Nagare download its own copy, or install it \
                       yourself and make sure it is on your PATH."
                        .into(),
            });
        }
        if !self.ffmpeg {
            let how = if cfg!(windows) {
                "winget install ffmpeg"
            } else {
                "your package manager (for example `sudo apt install ffmpeg` or `sudo pacman -S ffmpeg`)"
            };
            issues.push(ToolIssue {
                title: "ffmpeg was not found".into(),
                hint: format!(
                    "It is needed for audio conversion and for merging video with audio. \
                     Install it with {how}, then restart Nagare, or set `ffmpeg_path` in the \
                     config. It must be on your PATH."
                ),
            });
        }
        issues
    }
}

/// Folder shown by "Open folder": the configured output directory, created if needed.
pub fn resolved_output_dir(form: &Form) -> PathBuf {
    config::expand_tilde(Path::new(form.output_dir.trim()))
}
