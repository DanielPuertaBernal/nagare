//! EXPERIMENTAL pure-Rust backend (feature `native`), built on `rusty_ytdl`.
//!
//! It only reads metadata and lists formats. It breaks whenever YouTube
//! changes its player or anti-bot tokens, which is exactly why the default
//! backend drives yt-dlp instead. Use it for `nagare info --backend native`.

use std::path::PathBuf;

use rusty_ytdl::Video;

use super::{Cancel, DownloadRequest, ExtractError, Extractor, Progress};
use crate::domain::media::{Collection, Format, MediaInfo};

#[derive(Debug, Default, Clone)]
pub struct Native;

fn failed(e: impl std::fmt::Display) -> ExtractError {
    ExtractError::Failed {
        message: format!("native backend: {e}"),
        permanent: false,
    }
}

impl Extractor for Native {
    fn name(&self) -> &'static str {
        "native (experimental)"
    }

    fn info(&self, target: &str, _cancel: &Cancel) -> Result<MediaInfo, ExtractError> {
        if target.starts_with("ytsearch") {
            return Err(ExtractError::Unsupported(
                "native backend: search is not supported; use the yt-dlp backend".into(),
            ));
        }
        let video = Video::new(target).map_err(failed)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(failed)?;
        let info = runtime.block_on(video.get_info()).map_err(failed)?;
        let details = info.video_details;
        Ok(MediaInfo {
            id: details.video_id.clone(),
            title: details.title,
            uploader: details.author.map(|a| a.name),
            channel: Some(details.owner_channel_name).filter(|c| !c.is_empty()),
            duration: details.length_seconds.parse().ok(),
            upload_date: Some(
                details
                    .upload_date
                    .replace('-', "")
                    .chars()
                    .take(8)
                    .collect(),
            ),
            webpage_url: details.video_url,
            formats: info
                .formats
                .into_iter()
                .map(|f| Format {
                    id: f.itag.to_string(),
                    ext: f.mime_type.container.clone(),
                    height: f.height.map(|h| h as u32),
                    fps: f.fps.map(|v| v as f64),
                    vcodec: Some(if f.has_video {
                        f.mime_type
                            .video_codec
                            .clone()
                            .unwrap_or_else(|| "video".into())
                    } else {
                        "none".into()
                    }),
                    acodec: Some(if f.has_audio {
                        f.mime_type
                            .audio_codec
                            .clone()
                            .unwrap_or_else(|| "audio".into())
                    } else {
                        "none".into()
                    }),
                    bitrate_kbps: Some(f.bitrate as f64 / 1000.0),
                    filesize: f.content_length.and_then(|l| l.parse().ok()),
                    note: f.quality_label,
                })
                .collect(),
            ..Default::default()
        })
    }

    fn expand(
        &self,
        _target: &str,
        _limit: Option<usize>,
        _cancel: &Cancel,
    ) -> Result<Collection, ExtractError> {
        Err(ExtractError::Unsupported(
            "native backend: playlists and channels are not supported; use the yt-dlp backend"
                .into(),
        ))
    }

    fn download(
        &self,
        _req: &DownloadRequest,
        _progress: &mut dyn FnMut(Progress),
        _cancel: &Cancel,
    ) -> Result<PathBuf, ExtractError> {
        Err(ExtractError::Unsupported(
            "native backend is metadata-only (experimental); download with the yt-dlp backend"
                .into(),
        ))
    }
}
