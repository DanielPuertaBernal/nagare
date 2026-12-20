//! What to download: video at a given quality, or audio in a given format.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Requested quality for `nagare get -q`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quality {
    Best,
    /// Video capped at this height (1080, 720, ...).
    MaxHeight(u32),
    /// Audio only, in the configured audio format.
    AudioOnly,
}

impl FromStr for Quality {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim().to_ascii_lowercase();
        match s.as_str() {
            "best" | "max" => Ok(Quality::Best),
            "audio" | "audio-only" | "audioonly" => Ok(Quality::AudioOnly),
            "4k" => Ok(Quality::MaxHeight(2160)),
            other => other
                .trim_end_matches('p')
                .parse::<u32>()
                .ok()
                .filter(|h| (144..=4320).contains(h))
                .map(Quality::MaxHeight)
                .ok_or_else(|| {
                    format!("invalid quality '{s}': use best, 2160p, 1440p, 1080p, 720p, 480p, 360p or audio")
                }),
        }
    }
}

impl fmt::Display for Quality {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Quality::Best => write!(f, "best"),
            Quality::MaxHeight(h) => write!(f, "{h}p"),
            Quality::AudioOnly => write!(f, "audio"),
        }
    }
}

/// Audio formats produced through ffmpeg.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum AudioFormat {
    Mp3,
    M4a,
    Opus,
}

impl AudioFormat {
    pub fn ext(self) -> &'static str {
        match self {
            AudioFormat::Mp3 => "mp3",
            AudioFormat::M4a => "m4a",
            AudioFormat::Opus => "opus",
        }
    }
}

/// Container for video downloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Container {
    Mp4,
    Mkv,
    Webm,
}

impl Container {
    pub fn ext(self) -> &'static str {
        match self {
            Container::Mp4 => "mp4",
            Container::Mkv => "mkv",
            Container::Webm => "webm",
        }
    }
}

/// Final decision about what one job produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Video {
        max_height: Option<u32>,
        container: Container,
    },
    Audio(AudioFormat),
}

impl Mode {
    pub fn new(
        quality: Quality,
        audio: Option<AudioFormat>,
        default_audio: AudioFormat,
        container: Container,
    ) -> Mode {
        match (audio, quality) {
            (Some(format), _) => Mode::Audio(format),
            (None, Quality::AudioOnly) => Mode::Audio(default_audio),
            (None, Quality::Best) => Mode::Video {
                max_height: None,
                container,
            },
            (None, Quality::MaxHeight(h)) => Mode::Video {
                max_height: Some(h),
                container,
            },
        }
    }

    /// Extension of the finished file.
    pub fn ext(self) -> &'static str {
        match self {
            Mode::Video { container, .. } => container.ext(),
            Mode::Audio(format) => format.ext(),
        }
    }

    /// Short label for templates and progress output.
    pub fn label(self) -> String {
        match self {
            Mode::Video {
                max_height: Some(h),
                ..
            } => format!("{h}p"),
            Mode::Video { .. } => "best".into(),
            Mode::Audio(f) => f.ext().into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_qualities() {
        assert_eq!("best".parse(), Ok(Quality::Best));
        assert_eq!("1080p".parse(), Ok(Quality::MaxHeight(1080)));
        assert_eq!("720".parse(), Ok(Quality::MaxHeight(720)));
        assert_eq!("4K".parse(), Ok(Quality::MaxHeight(2160)));
        assert_eq!("audio-only".parse(), Ok(Quality::AudioOnly));
        assert!("12p".parse::<Quality>().is_err());
        assert!("ultra".parse::<Quality>().is_err());
    }

    #[test]
    fn audio_flag_wins_over_quality() {
        let mode = Mode::new(
            Quality::MaxHeight(720),
            Some(AudioFormat::Opus),
            AudioFormat::Mp3,
            Container::Mp4,
        );
        assert_eq!(mode, Mode::Audio(AudioFormat::Opus));
        assert_eq!(mode.ext(), "opus");
    }

    #[test]
    fn audio_only_uses_the_default_format() {
        let mode = Mode::new(Quality::AudioOnly, None, AudioFormat::M4a, Container::Mp4);
        assert_eq!(mode, Mode::Audio(AudioFormat::M4a));
    }

    #[test]
    fn video_modes_use_the_container_extension() {
        let mode = Mode::new(
            Quality::MaxHeight(1080),
            None,
            AudioFormat::Mp3,
            Container::Mkv,
        );
        assert_eq!(mode.ext(), "mkv");
        assert_eq!(mode.label(), "1080p");
        assert_eq!(
            Mode::new(Quality::Best, None, AudioFormat::Mp3, Container::Mp4).label(),
            "best"
        );
    }
}
