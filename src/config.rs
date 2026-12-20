//! User configuration: `~/.config/nagare/config.toml` (Linux/macOS) or
//! `%APPDATA%\nagare\config.toml` (Windows).

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::domain::quality::{AudioFormat, Container};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Where downloads go. `~` expands to the home directory.
    pub output_dir: PathBuf,
    /// File name template, e.g. `{artist} - {title}.{ext}`. `/` creates folders.
    pub template: String,
    /// Put playlist/channel/import items in a folder named after the list or category.
    pub organize: bool,
    /// Entries looked up and downloaded at once.
    pub concurrency: usize,
    /// Attempts per item after the first failure.
    pub retries: u32,
    /// Default quality: best, 1080p, 720p, ... or audio.
    pub quality: String,
    /// Default audio format for audio downloads.
    pub audio_format: AudioFormat,
    /// Container for video downloads.
    pub container: Container,
    pub embed_metadata: bool,
    pub embed_thumbnail: bool,
    /// Remember finished ids and skip them next time.
    pub archive: bool,
    /// Archive file; defaults to the data directory.
    pub archive_file: Option<PathBuf>,
    /// Extraction backend: "yt-dlp" (default) or "native" (experimental, metadata only).
    pub backend: String,
    /// Explicit yt-dlp binary. Otherwise Nagare's managed copy, then PATH.
    pub ytdlp_path: Option<PathBuf>,
    /// Explicit ffmpeg binary or folder (passed to yt-dlp as --ffmpeg-location).
    pub ffmpeg_path: Option<PathBuf>,
    /// JavaScript runtime yt-dlp uses for YouTube: "auto", "deno", "node", "bun" or "none".
    pub js_runtime: String,
    /// Extra raw arguments for yt-dlp, e.g. ["--cookies-from-browser", "firefox"].
    pub extra_args: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            output_dir: default_output_dir(),
            template: "{artist} - {title}.{ext}".into(),
            organize: true,
            concurrency: 3,
            retries: 3,
            quality: "best".into(),
            audio_format: AudioFormat::Mp3,
            container: Container::Mp4,
            embed_metadata: true,
            embed_thumbnail: true,
            archive: true,
            archive_file: None,
            backend: "yt-dlp".into(),
            ytdlp_path: None,
            ffmpeg_path: None,
            js_runtime: "auto".into(),
            extra_args: Vec::new(),
        }
    }
}

impl Config {
    /// Loads `path`, or the default location; a missing file yields defaults.
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let path = match path {
            Some(p) => p.to_path_buf(),
            None => match config_file() {
                Some(p) => p,
                None => return Ok(Self::default()),
            },
        };
        match fs::read_to_string(&path) {
            Ok(text) => {
                Self::from_toml(&text).with_context(|| format!("invalid config {}", path.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    pub fn from_toml(text: &str) -> Result<Self> {
        let mut config: Config = toml::from_str(text)?;
        config.output_dir = expand_tilde(&config.output_dir);
        config.archive_file = config.archive_file.map(|p| expand_tilde(&p));
        config.ytdlp_path = config.ytdlp_path.map(|p| expand_tilde(&p));
        config.ffmpeg_path = config.ffmpeg_path.map(|p| expand_tilde(&p));
        config.concurrency = config.concurrency.clamp(1, 16);
        Ok(config)
    }

    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).expect("config serializes")
    }

    /// Archive path in effect (None when the archive is disabled).
    pub fn archive_path(&self) -> Option<PathBuf> {
        if !self.archive {
            return None;
        }
        self.archive_file
            .clone()
            .or_else(|| data_dir().map(|d| d.join("archive.txt")))
    }
}

/// `~/.config/nagare` on Linux, `%APPDATA%\nagare` on Windows.
pub fn config_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("nagare"))
}

pub fn config_file() -> Option<PathBuf> {
    config_dir().map(|d| d.join("config.toml"))
}

/// `~/.local/share/nagare` on Linux, `%APPDATA%\nagare` on Windows.
pub fn data_dir() -> Option<PathBuf> {
    dirs::data_dir().map(|d| d.join("nagare"))
}

fn default_output_dir() -> PathBuf {
    dirs::download_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Nagare")
}

/// Expands a leading `~` to the home directory.
pub fn expand_tilde(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    let rest = if text == "~" {
        Some("")
    } else {
        text.strip_prefix("~/").or_else(|| text.strip_prefix("~\\"))
    };
    match (rest, dirs::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => path.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_file_gives_defaults() {
        let config = Config::from_toml("").unwrap();
        assert_eq!(config, {
            let mut d = Config::default();
            d.output_dir = expand_tilde(&d.output_dir);
            d
        });
        assert_eq!(config.concurrency, 3);
        assert_eq!(config.template, "{artist} - {title}.{ext}");
    }

    #[test]
    fn parses_overrides_and_expands_home() {
        let config = Config::from_toml(
            r#"
            output_dir = "~/Música/Nagare"
            concurrency = 99
            audio_format = "opus"
            container = "mkv"
            archive = false
            extra_args = ["--cookies-from-browser", "firefox"]
            "#,
        )
        .unwrap();
        assert!(config.output_dir.ends_with("Música/Nagare"));
        assert!(!config.output_dir.starts_with("~"));
        assert_eq!(config.concurrency, 16);
        assert_eq!(config.audio_format, AudioFormat::Opus);
        assert_eq!(config.container, Container::Mkv);
        assert_eq!(config.archive_path(), None);
        assert_eq!(config.extra_args.len(), 2);
    }

    #[test]
    fn rejects_unknown_keys() {
        assert!(Config::from_toml("concurency = 2").is_err());
    }

    #[test]
    fn round_trips_through_toml() {
        let config = Config::default();
        let again = Config::from_toml(&config.to_toml()).unwrap();
        assert_eq!(again.template, config.template);
        assert_eq!(again.audio_format, config.audio_format);
    }

    #[test]
    fn missing_file_loads_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::load(Some(&dir.path().join("nope.toml"))).unwrap();
        assert_eq!(config.retries, 3);
    }
}
