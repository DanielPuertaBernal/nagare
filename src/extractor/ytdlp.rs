//! Default backend: drives the `yt-dlp` binary.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;

use serde::Deserialize;
use serde_json::Value;

use super::{Cancel, DownloadRequest, ExtractError, Extractor, Progress, Stage};
use crate::config::{self, Config};
use crate::domain::media::{Collection, Entry, Format, MediaInfo};
use crate::domain::quality::{AudioFormat, Container, Mode};
use crate::domain::source::watch_url;

const PROGRESS_TAG: &str = "nagare-progress";
const POST_TAG: &str = "nagare-post";

/// Name of the yt-dlp executable on this platform.
pub fn binary_name() -> &'static str {
    if cfg!(windows) {
        "yt-dlp.exe"
    } else {
        "yt-dlp"
    }
}

/// Where `nagare update-engine --install` keeps its own yt-dlp copy.
pub fn managed_path() -> Option<PathBuf> {
    config::data_dir().map(|d| d.join("bin").join(binary_name()))
}

/// Finds yt-dlp: explicit config, Nagare's managed copy, then PATH.
pub fn locate(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = explicit {
        return Some(path.to_path_buf());
    }
    if let Some(managed) = managed_path().filter(|p| p.is_file()) {
        return Some(managed);
    }
    which::which("yt-dlp").ok()
}

/// `yt-dlp --version`, if the binary runs.
pub fn version(program: &Path) -> Option<String> {
    let output = Command::new(program).arg("--version").output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Arguments enabling a JavaScript runtime for YouTube's player challenges.
/// yt-dlp enables deno by default; node/bun must be opted into.
pub fn js_runtime_args(setting: &str, available: impl Fn(&str) -> bool) -> Vec<String> {
    match setting.trim().to_ascii_lowercase().as_str() {
        "none" | "" => vec![],
        "auto" => {
            if available("deno") {
                vec![]
            } else if let Some(rt) = ["node", "bun"].into_iter().find(|rt| available(rt)) {
                vec!["--js-runtimes".into(), rt.into()]
            } else {
                vec![]
            }
        }
        other => vec!["--js-runtimes".into(), other.into()],
    }
}

#[derive(Debug, Clone)]
pub struct YtDlp {
    program: PathBuf,
    base_args: Vec<String>,
    embed_metadata: bool,
    embed_thumbnail: bool,
}

impl YtDlp {
    pub fn from_config(config: &Config) -> Result<Self, ExtractError> {
        let program = locate(config.ytdlp_path.as_deref()).ok_or_else(|| {
            ExtractError::EngineMissing(
                "yt-dlp was not found. Install it with `nagare update-engine --install`, \
                 your package manager, or set `ytdlp_path` in the config."
                    .into(),
            )
        })?;
        let mut base_args = vec!["--ignore-config".to_string()];
        base_args.extend(js_runtime_args(&config.js_runtime, |rt| {
            which::which(rt).is_ok()
        }));
        if let Some(ffmpeg) = &config.ffmpeg_path {
            base_args.push("--ffmpeg-location".into());
            base_args.push(ffmpeg.to_string_lossy().into_owned());
        }
        base_args.extend(config.extra_args.iter().cloned());
        Ok(Self {
            program,
            base_args,
            embed_metadata: config.embed_metadata,
            embed_thumbnail: config.embed_thumbnail,
        })
    }

    pub fn program(&self) -> &Path {
        &self.program
    }

    fn json(&self, args: &[&str], target: &str, cancel: &Cancel) -> Result<String, ExtractError> {
        let mut cmd = Command::new(&self.program);
        cmd.args(&self.base_args).args(args).arg("--").arg(target);
        let out = run(cmd, cancel, |_| {})?;
        if !out.success {
            return Err(failure(&out.stderr));
        }
        Ok(out.stdout)
    }
}

impl Extractor for YtDlp {
    fn name(&self) -> &'static str {
        "yt-dlp"
    }

    fn info(&self, target: &str, cancel: &Cancel) -> Result<MediaInfo, ExtractError> {
        let json = self.json(&["-J", "--no-playlist", "--no-warnings"], target, cancel)?;
        parse_media_info(&json)
    }

    /// Without a JS runtime yt-dlp skips YouTube's player challenges, which
    /// only playable formats need; naming needs the rest. That halves a lookup
    /// and its CPU (node spends seconds per video). Any failure is retried as a
    /// full lookup, so a dry run reports the same errors as a real run.
    fn metadata(&self, target: &str, cancel: &Cancel) -> Result<MediaInfo, ExtractError> {
        let fast = self
            .json(
                &["-J", "--no-playlist", "--no-warnings", "--no-js-runtimes"],
                target,
                cancel,
            )
            .and_then(|json| parse_media_info(&json));
        match fast {
            Err(e) if !matches!(e, ExtractError::Cancelled) => self.info(target, cancel),
            result => result,
        }
    }

    fn expand(
        &self,
        target: &str,
        limit: Option<usize>,
        cancel: &Cancel,
    ) -> Result<Collection, ExtractError> {
        let end = limit.map(|n| n.to_string());
        let mut args = vec!["-J", "--flat-playlist", "--yes-playlist", "--no-warnings"];
        if let Some(end) = &end {
            args.extend(["--playlist-end", end.as_str()]);
        }
        let json = self.json(&args, target, cancel)?;
        let mut collection = parse_collection(&json)?;
        if let Some(n) = limit {
            collection.entries.truncate(n);
        }
        Ok(collection)
    }

    fn download(
        &self,
        req: &DownloadRequest,
        progress: &mut dyn FnMut(Progress),
        cancel: &Cancel,
    ) -> Result<PathBuf, ExtractError> {
        if let Some(parent) = req.output_stem.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // Reuse the metadata we already fetched (with our tags) instead of extracting twice.
        let info_file = match &req.info.raw {
            Some(raw) => Some(write_info_json(raw, req)?),
            None => None,
        };
        let mut cmd = Command::new(&self.program);
        cmd.args(&self.base_args);
        cmd.args(download_args(
            req,
            self.embed_metadata,
            self.embed_thumbnail,
        ));
        match &info_file {
            Some(file) => {
                cmd.arg("--load-info-json").arg(file.path());
            }
            None => {
                cmd.arg("--").arg(&req.info.webpage_url);
            }
        }
        let mut printed: Option<PathBuf> = None;
        let out = run(cmd, cancel, |line| {
            if let Some(p) = parse_progress_line(line) {
                progress(p);
            } else if let Some(path) = line.strip_prefix("nagare-file ") {
                printed = Some(PathBuf::from(path.trim()));
            }
        })?;
        drop(info_file);
        if !out.success {
            return Err(failure(&out.stderr));
        }
        let expected = req.final_path();
        if expected.is_file() {
            return Ok(expected);
        }
        match printed.filter(|p| p.is_file()) {
            Some(path) => Ok(path),
            None => Err(ExtractError::Failed {
                message: format!("yt-dlp finished but {} was not created", expected.display()),
                permanent: false,
            }),
        }
    }
}

/// Writes the info JSON with our naming tags, for `--load-info-json`.
fn write_info_json(
    raw: &str,
    req: &DownloadRequest,
) -> Result<tempfile_lite::TempFile, ExtractError> {
    let mut value: Value = serde_json::from_str(raw).map_err(|e| ExtractError::Failed {
        message: format!("invalid cached metadata: {e}"),
        permanent: false,
    })?;
    if let Some(obj) = value.as_object_mut() {
        obj.insert("artist".into(), Value::from(req.artist.clone()));
        obj.insert("artists".into(), Value::from(vec![req.artist.clone()]));
        obj.insert("track".into(), Value::from(req.title.clone()));
        if let Some(album) = &req.album {
            if obj.get("album").is_none_or(Value::is_null) {
                obj.insert("album".into(), Value::from(album.clone()));
            }
        }
    }
    let file = tempfile_lite::TempFile::new("nagare-info", ".json")?;
    std::fs::write(file.path(), serde_json::to_vec(&value).unwrap_or_default())?;
    Ok(file)
}

/// yt-dlp arguments for one download (excluding the source).
pub fn download_args(
    req: &DownloadRequest,
    embed_metadata: bool,
    embed_thumbnail: bool,
) -> Vec<String> {
    let mut args: Vec<String> = [
        "--no-playlist",
        "--newline",
        "--progress",
        "--no-warnings",
        "--continue",
        "--no-overwrites",
        "--progress-template",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    args.push(format!(
        "download:{PROGRESS_TAG} %(progress.status)s %(progress.downloaded_bytes)s \
         %(progress.total_bytes)s %(progress.total_bytes_estimate)s %(progress.speed)s %(progress.eta)s"
    ));
    args.push("--progress-template".into());
    args.push(format!(
        "postprocess:{POST_TAG} %(progress.postprocessor)s %(progress.status)s"
    ));
    args.push("--print".into());
    args.push("after_move:nagare-file %(filepath)s".into());

    let can_embed_thumbnail = match req.mode {
        Mode::Video {
            max_height,
            container,
        } => {
            args.push("-f".into());
            args.push(match max_height {
                None => "bv*+ba/b".into(),
                Some(h) => format!("bv*[height<={h}]+ba/b[height<={h}]/wv*+ba/w"),
            });
            if container == Container::Mp4 {
                // Same resolution, but prefer H.264/AAC: plays everywhere inside MP4.
                args.push("-S".into());
                args.push("res,fps,vcodec:h264,acodec:aac".into());
            }
            args.push("--merge-output-format".into());
            args.push(container.ext().into());
            args.push("--remux-video".into());
            args.push(container.ext().into());
            container != Container::Webm
        }
        Mode::Audio(format) => {
            args.push("-f".into());
            args.push(
                match format {
                    AudioFormat::M4a => "ba[ext=m4a]/ba/b",
                    AudioFormat::Opus => "ba[acodec=opus]/ba/b",
                    AudioFormat::Mp3 => "ba/b",
                }
                .into(),
            );
            args.extend(
                ["-x", "--audio-format", format.ext(), "--audio-quality", "0"].map(String::from),
            );
            // Opus thumbnails need the optional mutagen module in yt-dlp.
            format != AudioFormat::Opus
        }
    };
    if embed_metadata {
        args.push("--embed-metadata".into());
    }
    if embed_thumbnail && can_embed_thumbnail {
        args.push("--embed-thumbnail".into());
    }
    args.push("-o".into());
    args.push(format!(
        "{}.%(ext)s",
        req.output_stem.to_string_lossy().replace('%', "%%")
    ));
    args
}

/// Parses one line printed through our `--progress-template`s.
pub fn parse_progress_line(line: &str) -> Option<Progress> {
    let line = line.trim();
    if let Some(rest) = line.strip_prefix(PROGRESS_TAG) {
        let f: Vec<&str> = rest.split_whitespace().collect();
        let num = |i: usize| f.get(i).and_then(|v| v.parse::<f64>().ok());
        let total = num(2).or_else(|| num(3)).map(|v| v as u64);
        return Some(Progress {
            stage: Stage::Downloading,
            downloaded: num(1).map(|v| v as u64),
            total,
            speed: num(4),
            eta: num(5).map(|v| v as u64),
        });
    }
    if let Some(rest) = line.strip_prefix(POST_TAG) {
        let name = rest.split_whitespace().next().unwrap_or("post-processing");
        return Some(Progress {
            stage: Stage::Processing(postprocessor_label(name).into()),
            downloaded: None,
            total: None,
            speed: None,
            eta: None,
        });
    }
    None
}

fn postprocessor_label(name: &str) -> &str {
    match name {
        "Merger" => "merging",
        "ExtractAudio" => "converting audio",
        "VideoRemuxer" | "VideoConvertor" => "remuxing",
        "Metadata" | "FFmpegMetadata" => "tagging",
        "EmbedThumbnail" => "embedding thumbnail",
        "MoveFiles" => "finishing",
        other => other,
    }
}

const PERMANENT_ERRORS: &[&str] = &[
    "video unavailable",
    "private video",
    "this video is not available",
    "has been removed",
    "sign in to confirm your age",
    "members-only",
    "join this channel",
    "copyright",
    "unsupported url",
    "is not a valid url",
    "incomplete youtube id",
    "this live event will begin",
    "premieres in",
    "no video formats found",
];

/// Builds a [`ExtractError::Failed`] from yt-dlp's stderr.
pub fn failure(stderr: &str) -> ExtractError {
    let message = stderr
        .lines()
        .rev()
        .find(|l| l.starts_with("ERROR:"))
        .map(|l| l.trim_start_matches("ERROR:").trim().to_string())
        .or_else(|| {
            stderr
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .map(|l| l.trim().to_string())
        })
        .unwrap_or_else(|| "yt-dlp failed without an error message".into());
    let lower = message.to_lowercase();
    let permanent = PERMANENT_ERRORS.iter().any(|p| lower.contains(p));
    ExtractError::Failed { message, permanent }
}

#[derive(Debug, Deserialize)]
struct RawInfo {
    #[serde(rename = "_type")]
    kind: Option<String>,
    id: Option<String>,
    title: Option<String>,
    uploader: Option<String>,
    channel: Option<String>,
    artist: Option<String>,
    #[serde(default)]
    artists: Vec<String>,
    track: Option<String>,
    duration: Option<f64>,
    upload_date: Option<String>,
    thumbnail: Option<String>,
    webpage_url: Option<String>,
    url: Option<String>,
    #[serde(default)]
    formats: Vec<RawFormat>,
    #[serde(default)]
    entries: Vec<Value>,
}

#[derive(Debug, Deserialize)]
struct RawFormat {
    format_id: String,
    #[serde(default)]
    ext: String,
    height: Option<u32>,
    fps: Option<f64>,
    vcodec: Option<String>,
    acodec: Option<String>,
    tbr: Option<f64>,
    filesize: Option<u64>,
    filesize_approx: Option<u64>,
    format_note: Option<String>,
}

fn invalid(e: impl std::fmt::Display) -> ExtractError {
    ExtractError::Failed {
        message: format!("could not read yt-dlp output: {e}"),
        permanent: false,
    }
}

/// Parses `yt-dlp -J` for one video. Search results (a playlist with one
/// entry) resolve to their first entry.
pub fn parse_media_info(json: &str) -> Result<MediaInfo, ExtractError> {
    let value: Value = serde_json::from_str(json).map_err(invalid)?;
    let value = if value.get("_type").and_then(Value::as_str) == Some("playlist") {
        value
            .get("entries")
            .and_then(Value::as_array)
            .and_then(|e| e.iter().find(|v| !v.is_null()))
            .cloned()
            .ok_or_else(|| ExtractError::Failed {
                message: "no results found".into(),
                permanent: true,
            })?
    } else {
        value
    };
    let raw: RawInfo = serde_json::from_value(value.clone()).map_err(invalid)?;
    let id = raw.id.ok_or_else(|| invalid("missing id"))?;
    let artist = raw
        .artist
        .or_else(|| (!raw.artists.is_empty()).then(|| raw.artists.join(", ")));
    Ok(MediaInfo {
        title: raw.title.unwrap_or_else(|| id.clone()),
        webpage_url: raw.webpage_url.unwrap_or_else(|| watch_url(&id)),
        uploader: raw.uploader,
        channel: raw.channel,
        artist,
        track: raw.track,
        duration: raw.duration.map(|d| d.round() as u64),
        upload_date: raw.upload_date,
        thumbnail: raw.thumbnail,
        formats: raw
            .formats
            .into_iter()
            .map(|f| Format {
                id: f.format_id,
                ext: f.ext,
                height: f.height,
                fps: f.fps,
                vcodec: f.vcodec,
                acodec: f.acodec,
                bitrate_kbps: f.tbr,
                filesize: f.filesize.or(f.filesize_approx),
                note: f.format_note,
            })
            .collect(),
        raw: Some(Arc::from(value.to_string())),
        id,
    })
}

/// Parses `yt-dlp -J --flat-playlist` for a playlist or channel tab.
/// Nested playlists (a channel's tabs) are flattened one level.
pub fn parse_collection(json: &str) -> Result<Collection, ExtractError> {
    let raw: RawInfo = serde_json::from_str(json).map_err(invalid)?;
    if raw.kind.as_deref() != Some("playlist") {
        // A single video: present it as a one-entry collection.
        let id = raw.id.ok_or_else(|| invalid("missing id"))?;
        return Ok(Collection {
            title: raw.title.clone().unwrap_or_default(),
            entries: vec![Entry {
                url: raw.webpage_url.unwrap_or_else(|| watch_url(&id)),
                id: id.clone(),
                title: raw.title,
                duration: raw.duration.map(|d| d.round() as u64),
            }],
            id,
        });
    }
    let mut entries = Vec::new();
    collect_entries(&raw.entries, &mut entries);
    Ok(Collection {
        id: raw.id.unwrap_or_default(),
        title: raw.title.unwrap_or_else(|| "playlist".into()),
        entries,
    })
}

fn collect_entries(values: &[Value], out: &mut Vec<Entry>) {
    for value in values.iter().filter(|v| !v.is_null()) {
        let Ok(entry) = serde_json::from_value::<RawInfo>(value.clone()) else {
            continue;
        };
        if entry.kind.as_deref() == Some("playlist") {
            collect_entries(&entry.entries, out);
            continue;
        }
        let Some(id) = entry.id else { continue };
        let url = entry
            .url
            .filter(|u| u.starts_with("http"))
            .unwrap_or_else(|| watch_url(&id));
        out.push(Entry {
            id,
            url,
            title: entry.title,
            duration: entry.duration.map(|d| d.round() as u64),
        });
    }
}

struct RunOutput {
    success: bool,
    stdout: String,
    stderr: String,
}

/// Runs a child, streaming stdout lines to `on_line` and collecting stderr.
fn run(
    mut cmd: Command,
    cancel: &Cancel,
    mut on_line: impl FnMut(&str),
) -> Result<RunOutput, ExtractError> {
    if cancel.is_cancelled() {
        return Err(ExtractError::Cancelled);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUTF8", "1");
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            ExtractError::EngineMissing(format!(
                "cannot run {}: {e}",
                cmd.get_program().to_string_lossy()
            ))
        } else {
            ExtractError::Io(e)
        }
    })?;
    let stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let key = cancel.track(child);

    let stderr_reader = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf);
        String::from_utf8_lossy(&buf).into_owned()
    });

    let mut collected = String::new();
    let mut reader = BufReader::new(stdout);
    let mut buf = Vec::new();
    let mut read_error = None;
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {
                let line = String::from_utf8_lossy(&buf);
                on_line(line.trim_end_matches(['\r', '\n']));
                collected.push_str(&line);
            }
            Err(e) => {
                read_error = Some(e);
                break;
            }
        }
    }
    let status = match cancel.untrack(key) {
        Some(mut child) => {
            if read_error.is_some() {
                let _ = child.kill();
            }
            child.wait()?
        }
        None => return Err(ExtractError::Cancelled),
    };
    let stderr = stderr_reader.join().unwrap_or_default();
    if let Some(e) = read_error {
        return Err(ExtractError::Io(e));
    }
    if cancel.is_cancelled() {
        return Err(ExtractError::Cancelled);
    }
    Ok(RunOutput {
        success: status.success(),
        stdout: collected,
        stderr,
    })
}

/// Minimal self-deleting temp file (avoids a runtime dependency on `tempfile`).
mod tempfile_lite {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    pub struct TempFile(PathBuf);

    impl TempFile {
        pub fn new(prefix: &str, suffix: &str) -> std::io::Result<Self> {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let name = format!("{prefix}-{}-{n}{suffix}", std::process::id());
            Ok(Self(std::env::temp_dir().join(name)))
        }

        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIDEO: &str = include_str!("../../tests/fixtures/ytdlp_video.json");
    const CHANNEL: &str = include_str!("../../tests/fixtures/ytdlp_channel_flat.json");

    fn request(mode: Mode) -> DownloadRequest {
        DownloadRequest {
            info: parse_media_info(VIDEO).unwrap(),
            output_stem: PathBuf::from("/music/50% Off - Song"),
            mode,
            artist: "Blender".into(),
            title: "Big Buck Bunny".into(),
            album: Some("Open Movies".into()),
        }
    }

    fn value_after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .map(String::as_str)
    }

    /// A `yt-dlp` stand-in that logs its arguments and prints the video fixture,
    /// or fails like yt-dlp when `fail_without_js` is set and JS is disabled.
    #[cfg(unix)]
    fn fake_program(dir: &Path, fail_without_js: bool) -> YtDlp {
        use std::os::unix::fs::PermissionsExt;
        let fixture = dir.join("video.json");
        std::fs::write(&fixture, VIDEO).unwrap();
        let log = dir.join("args.log");
        let script = dir.join("yt-dlp");
        let fail = if fail_without_js {
            "case \"$*\" in *--no-js-runtimes*) echo 'ERROR: [youtube] x: Sign in to confirm' >&2; exit 1;; esac\n"
        } else {
            ""
        };
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\necho \"$*\" >> '{}'\n{fail}cat '{}'\n",
                log.display(),
                fixture.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        YtDlp {
            program: script,
            base_args: vec![
                "--ignore-config".into(),
                "--js-runtimes".into(),
                "node".into(),
            ],
            embed_metadata: true,
            embed_thumbnail: true,
        }
    }

    #[cfg(unix)]
    fn logged_calls(dir: &Path) -> Vec<String> {
        std::fs::read_to_string(dir.join("args.log"))
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect()
    }

    #[cfg(unix)]
    #[test]
    fn metadata_skips_the_js_runtime_but_info_keeps_it() {
        let dir = tempfile::tempdir().unwrap();
        let ytdlp = fake_program(dir.path(), false);
        let url = "https://www.youtube.com/watch?v=aqz-KE-bpKQ";

        let info = ytdlp.metadata(url, &Cancel::default()).unwrap();
        assert_eq!(info.id, "aqz-KE-bpKQ");
        ytdlp.info(url, &Cancel::default()).unwrap();

        let calls = logged_calls(dir.path());
        assert_eq!(calls.len(), 2, "{calls:?}");
        // `--no-js-runtimes` must come after the configured `--js-runtimes` to clear it.
        let metadata = &calls[0];
        let cleared = metadata
            .find("--no-js-runtimes")
            .expect("metadata clears runtimes");
        assert!(metadata.find("--js-runtimes node").unwrap() < cleared);
        assert!(metadata.ends_with(&format!("-- {url}")));
        assert!(!calls[1].contains("--no-js-runtimes"), "{calls:?}");
    }

    #[cfg(unix)]
    #[test]
    fn metadata_falls_back_to_a_full_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let ytdlp = fake_program(dir.path(), true);
        let info = ytdlp
            .metadata("https://youtu.be/aqz-KE-bpKQ", &Cancel::default())
            .unwrap();
        assert_eq!(info.id, "aqz-KE-bpKQ");
        let calls = logged_calls(dir.path());
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert!(!calls[1].contains("--no-js-runtimes"));
    }

    #[test]
    fn parses_video_metadata_fixture() {
        let info = parse_media_info(VIDEO).unwrap();
        assert_eq!(info.id, "aqz-KE-bpKQ");
        assert_eq!(
            info.title,
            "Big Buck Bunny 60fps 4K - Official Blender Foundation Short Film"
        );
        assert_eq!(info.uploader.as_deref(), Some("Blender"));
        assert_eq!(info.duration, Some(635));
        assert_eq!(info.upload_date.as_deref(), Some("20141110"));
        assert_eq!(info.formats.len(), 5);
        let audio = info.formats.iter().find(|f| f.id == "140").unwrap();
        assert!(audio.has_audio() && !audio.has_video());
        let hd = info.formats.iter().find(|f| f.id == "299").unwrap();
        assert_eq!(hd.height, Some(1080));
        assert!(hd.has_video() && !hd.has_audio());
        assert!(info.raw.is_some());
    }

    #[test]
    fn search_results_resolve_to_first_entry() {
        let video: Value = serde_json::from_str(VIDEO).unwrap();
        let search = serde_json::json!({"_type": "playlist", "id": "q", "entries": [video]});
        let info = parse_media_info(&search.to_string()).unwrap();
        assert_eq!(info.id, "aqz-KE-bpKQ");

        let empty = r#"{"_type":"playlist","id":"q","entries":[]}"#;
        let err = parse_media_info(empty).unwrap_err();
        assert!(!err.is_retryable());
    }

    #[test]
    fn parses_flat_channel_listing() {
        let c = parse_collection(CHANNEL).unwrap();
        assert_eq!(c.title, "Blender - Videos");
        assert_eq!(c.entries.len(), 3);
        assert_eq!(c.entries[0].id, "pvUy69I_Xuk");
        assert_eq!(
            c.entries[0].url,
            "https://www.youtube.com/watch?v=pvUy69I_Xuk"
        );
        assert_eq!(c.entries[1].duration, Some(280));
    }

    #[test]
    fn flattens_nested_tabs_and_skips_unavailable() {
        let json = r#"{"_type":"playlist","id":"UC1","title":"Chan","entries":[
            {"_type":"playlist","id":"t1","entries":[{"_type":"url","id":"aaaaaaaaaaa","title":"A"}]},
            null,
            {"_type":"url","id":"bbbbbbbbbbb","url":"https://www.youtube.com/shorts/bbbbbbbbbbb"}
        ]}"#;
        let c = parse_collection(json).unwrap();
        let ids: Vec<_> = c.entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["aaaaaaaaaaa", "bbbbbbbbbbb"]);
        assert_eq!(
            c.entries[0].url,
            "https://www.youtube.com/watch?v=aaaaaaaaaaa"
        );
    }

    #[test]
    fn single_video_expands_to_itself() {
        let c = parse_collection(VIDEO).unwrap();
        assert_eq!(c.entries.len(), 1);
        assert_eq!(c.entries[0].id, "aqz-KE-bpKQ");
    }

    #[test]
    fn rejects_garbage_output() {
        assert!(parse_media_info("not json").is_err());
        assert!(parse_collection("{}").is_err());
    }

    #[test]
    fn video_args_cap_height_and_set_container() {
        let req = request(Mode::Video {
            max_height: Some(720),
            container: Container::Mp4,
        });
        let args = download_args(&req, true, true);
        assert_eq!(
            value_after(&args, "-f"),
            Some("bv*[height<=720]+ba/b[height<=720]/wv*+ba/w")
        );
        assert_eq!(value_after(&args, "--merge-output-format"), Some("mp4"));
        assert_eq!(value_after(&args, "--remux-video"), Some("mp4"));
        assert_eq!(
            value_after(&args, "-S"),
            Some("res,fps,vcodec:h264,acodec:aac")
        );
        assert!(args.contains(&"--embed-metadata".to_string()));
        assert!(args.contains(&"--embed-thumbnail".to_string()));
        assert!(!args.contains(&"-x".to_string()));
        // '%' in our literal path must not be read as a yt-dlp template.
        assert_eq!(
            value_after(&args, "-o"),
            Some("/music/50%% Off - Song.%(ext)s")
        );
        assert_eq!(req.final_path(), PathBuf::from("/music/50% Off - Song.mp4"));
    }

    #[test]
    fn audio_args_extract_with_ffmpeg() {
        let req = request(Mode::Audio(AudioFormat::Mp3));
        let args = download_args(&req, true, true);
        assert_eq!(value_after(&args, "-f"), Some("ba/b"));
        assert!(args.contains(&"-x".to_string()));
        assert_eq!(value_after(&args, "--audio-format"), Some("mp3"));
        assert!(args.contains(&"--embed-thumbnail".to_string()));
        assert_eq!(req.final_path(), PathBuf::from("/music/50% Off - Song.mp3"));

        let opus = download_args(&request(Mode::Audio(AudioFormat::Opus)), true, true);
        assert!(!opus.contains(&"--embed-thumbnail".to_string()));
        let m4a = download_args(&request(Mode::Audio(AudioFormat::M4a)), false, false);
        assert_eq!(value_after(&m4a, "-f"), Some("ba[ext=m4a]/ba/b"));
        assert!(!m4a.contains(&"--embed-metadata".to_string()));
    }

    #[test]
    fn best_video_and_webm_skip_thumbnail() {
        let args = download_args(
            &request(Mode::Video {
                max_height: None,
                container: Container::Webm,
            }),
            true,
            true,
        );
        assert_eq!(value_after(&args, "-f"), Some("bv*+ba/b"));
        assert!(!args.contains(&"--embed-thumbnail".to_string()));
        assert_eq!(value_after(&args, "-S"), None);
    }

    #[test]
    fn parses_progress_lines() {
        let p = parse_progress_line("nagare-progress downloading 1048576 4194304 NA 524288.5 6")
            .unwrap();
        assert_eq!(p.stage, Stage::Downloading);
        assert_eq!(p.downloaded, Some(1_048_576));
        assert_eq!(p.total, Some(4_194_304));
        assert_eq!(p.speed, Some(524_288.5));
        assert_eq!(p.eta, Some(6));
        assert_eq!(p.fraction(), Some(0.25));

        let estimated =
            parse_progress_line("nagare-progress downloading 10 NA 40.0 NA NA").unwrap();
        assert_eq!(estimated.total, Some(40));
        assert_eq!(estimated.speed, None);

        let post = parse_progress_line("nagare-post ExtractAudio started").unwrap();
        assert_eq!(post.stage, Stage::Processing("converting audio".into()));
        assert!(parse_progress_line("[youtube] Extracting URL").is_none());
    }

    #[test]
    fn classifies_errors() {
        let e = failure("WARNING: x\nERROR: [youtube] abc: Private video. Sign in if you've been granted access\n");
        assert!(matches!(
            &e,
            ExtractError::Failed {
                permanent: true,
                ..
            }
        ));
        assert!(e.to_string().starts_with("[youtube] abc: Private video"));

        let e = failure("ERROR: unable to download video data: HTTP Error 403: Forbidden\n");
        assert!(e.is_retryable());

        let e = failure("");
        assert!(e.is_retryable());
    }

    #[test]
    fn js_runtime_selection() {
        let none_installed = |_: &str| false;
        let only_node = |rt: &str| rt == "node";
        let deno_and_node = |rt: &str| rt == "deno" || rt == "node";
        assert!(js_runtime_args("auto", none_installed).is_empty());
        assert_eq!(
            js_runtime_args("auto", only_node),
            ["--js-runtimes", "node"]
        );
        assert!(js_runtime_args("auto", deno_and_node).is_empty());
        assert_eq!(
            js_runtime_args("bun", none_installed),
            ["--js-runtimes", "bun"]
        );
        assert!(js_runtime_args("none", only_node).is_empty());
    }

    #[test]
    fn info_json_carries_our_tags() {
        let req = request(Mode::Audio(AudioFormat::Mp3));
        let file = write_info_json(req.info.raw.as_deref().unwrap(), &req).unwrap();
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(file.path()).unwrap()).unwrap();
        assert_eq!(written["artist"], "Blender");
        assert_eq!(written["track"], "Big Buck Bunny");
        assert_eq!(written["album"], "Open Movies");
        assert_eq!(written["id"], "aqz-KE-bpKQ");
        let path = file.path().to_path_buf();
        drop(file);
        assert!(!path.exists());
    }
}
