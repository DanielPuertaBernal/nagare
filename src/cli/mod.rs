//! Command-line interface.

mod progress;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand};

use crate::archive::Archive;
use crate::config::{self, Config};
use crate::domain::quality::{AudioFormat, Container, Mode, Quality};
use crate::domain::source::Source;
use crate::domain::template::OutputTemplate;
use crate::engine::{Engine, JobSpec, Settings};
use crate::extractor::ytdlp::YtDlp;
use crate::extractor::{Cancel, Extractor};
use crate::{humanize, import, tui, update};

#[derive(Debug, Parser)]
#[command(
    name = "nagare",
    version,
    about = "流れ Nagare — YouTube video/audio downloader (CLI + TUI, playlists, M3U)",
    after_help = "Only download content you own or have permission to download; \
                  respect YouTube's Terms of Service and copyright."
)]
pub struct Cli {
    /// Config file (default: ~/.config/nagare/config.toml or %APPDATA%\nagare\config.toml)
    #[arg(long, global = true, value_name = "FILE")]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Download videos, playlists, channels or the first search result
    Get {
        /// URLs (video, playlist, channel) or search text
        #[arg(required = true, value_name = "URL|QUERY")]
        inputs: Vec<String>,
        #[command(flatten)]
        opts: DownloadOpts,
    },
    /// Queue every entry of .m3u/.m3u8/.txt files (one URL, id or search per line)
    Import {
        #[arg(required = true, value_name = "FILE")]
        files: Vec<PathBuf>,
        #[command(flatten)]
        opts: DownloadOpts,
    },
    /// Interactive queue with live progress
    Tui {
        /// URLs or search text to queue on start
        #[arg(value_name = "URL|QUERY")]
        inputs: Vec<String>,
        /// Import files to queue on start
        #[arg(long = "import", value_name = "FILE")]
        imports: Vec<PathBuf>,
        #[command(flatten)]
        opts: DownloadOpts,
    },
    /// Show metadata and available formats without downloading
    Info {
        #[arg(value_name = "URL|QUERY")]
        input: String,
        /// Backend: yt-dlp (default) or native (experimental, needs --features native)
        #[arg(long)]
        backend: Option<String>,
    },
    /// Update the yt-dlp engine (or install Nagare's own copy)
    UpdateEngine {
        /// Download the official yt-dlp release into Nagare's data folder
        #[arg(long)]
        install: bool,
    },
    /// Check yt-dlp, ffmpeg, JavaScript runtime and configuration
    Doctor,
    /// Show or create the configuration file
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
}

#[derive(Debug, Subcommand)]
enum ConfigAction {
    /// Print the config file location
    Path,
    /// Print the effective configuration
    Show,
    /// Write a config file with the defaults
    Init {
        /// Overwrite an existing file
        #[arg(long)]
        force: bool,
    },
}

/// Options shared by `get`, `import` and `tui`.
#[derive(Debug, Clone, Default, Args)]
pub struct DownloadOpts {
    /// best, 2160p, 1440p, 1080p, 720p, 480p, 360p or audio
    #[arg(short, long, value_name = "QUALITY")]
    quality: Option<Quality>,
    /// Download audio only, converted with ffmpeg
    #[arg(short, long, value_name = "FORMAT")]
    audio: Option<AudioFormat>,
    /// Video container
    #[arg(long, value_name = "FORMAT")]
    container: Option<Container>,
    /// Output folder
    #[arg(short, long, value_name = "DIR")]
    output: Option<PathBuf>,
    /// File name template, e.g. "{artist} - {title}.{ext}" ("/" makes folders)
    #[arg(short, long, value_name = "TEMPLATE")]
    template: Option<String>,
    /// Entries looked up and downloaded at once
    #[arg(short, long, value_name = "N")]
    jobs: Option<usize>,
    /// Retries per item
    #[arg(long, value_name = "N")]
    retries: Option<u32>,
    /// Put every item in this folder (overrides playlist/category folders)
    #[arg(long, value_name = "NAME")]
    folder: Option<String>,
    /// Do not create folders per playlist/category
    #[arg(long)]
    no_organize: bool,
    /// Ignore and do not update the download archive
    #[arg(long)]
    no_archive: bool,
    /// Resolve names and show where files would go, without downloading
    #[arg(long)]
    dry_run: bool,
    /// Only the first N items of each playlist or channel
    #[arg(long, value_name = "N")]
    limit: Option<usize>,
}

/// Entry point used by `main`.
pub fn run() -> ExitCode {
    let cli = Cli::parse();
    match execute(cli) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn execute(cli: Cli) -> Result<ExitCode> {
    let config = Config::load(cli.config.as_deref())?;
    match cli.command {
        Command::Get { inputs, opts } => {
            let jobs = inputs.iter().map(|i| job_for_input(i, &opts)).collect();
            download(&config, &opts, jobs)
        }
        Command::Import { files, opts } => {
            let jobs = import_jobs(&files, &opts)?;
            if jobs.is_empty() {
                bail!("no entries found in the import files");
            }
            download(&config, &opts, jobs)
        }
        Command::Tui {
            inputs,
            imports,
            opts,
        } => {
            let mut jobs: Vec<JobSpec> = inputs.iter().map(|i| job_for_input(i, &opts)).collect();
            jobs.extend(import_jobs(&imports, &opts)?);
            let (extractor, archive, settings, workers) = prepare(&config, &opts)?;
            tui::run(
                extractor,
                archive,
                settings,
                workers,
                jobs,
                opts.folder.clone(),
            )?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Info { input, backend } => info(&config, &input, backend.as_deref()),
        Command::UpdateEngine { install } => {
            update::update_engine(&config, install)?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Doctor => Ok(doctor(&config)),
        Command::Config { action } => config_command(&config, cli.config, action),
    }
}

/// Builds a job from a CLI argument.
pub fn job_for_input(input: &str, opts: &DownloadOpts) -> JobSpec {
    JobSpec {
        target: Source::parse(input).target(),
        folder: opts.folder.clone(),
        ..Default::default()
    }
}

fn import_jobs(files: &[PathBuf], opts: &DownloadOpts) -> Result<Vec<JobSpec>> {
    let mut jobs = Vec::new();
    for file in files {
        // A quoted "~/..." reaches us unexpanded by the shell.
        let list = import::read(&config::expand_tilde(file))?;
        jobs.extend(list.items.into_iter().map(|item| JobSpec {
            target: item.target,
            artist: item.artist,
            title: item.title,
            folder: opts.folder.clone().or(item.category),
            playlist: Some(list.name.clone()),
            playlist_index: None,
        }));
    }
    Ok(jobs)
}

type Prepared = (Arc<dyn Extractor>, Arc<Archive>, Settings, usize);

/// Resolves config + flags into an engine setup.
fn prepare(config: &Config, opts: &DownloadOpts) -> Result<Prepared> {
    let quality = match opts.quality {
        Some(q) => q,
        None => config
            .quality
            .parse()
            .map_err(|e: String| anyhow::anyhow!("config `quality`: {e}"))?,
    };
    let mode = Mode::new(
        quality,
        opts.audio,
        config.audio_format,
        opts.container.unwrap_or(config.container),
    );
    let template_text = opts.template.as_deref().unwrap_or(&config.template);
    let template = OutputTemplate::parse(template_text)
        .with_context(|| format!("invalid template '{template_text}'"))?;
    let output_dir = opts
        .output
        .as_deref()
        .map(config::expand_tilde)
        .unwrap_or_else(|| config.output_dir.clone());
    let archive = match (opts.no_archive || opts.dry_run, config.archive_path()) {
        (false, Some(path)) => Archive::open(path)?,
        _ => Archive::disabled(),
    };
    let settings = Settings {
        output_dir,
        template,
        organize: config.organize && !opts.no_organize,
        mode,
        retries: opts.retries.unwrap_or(config.retries),
        dry_run: opts.dry_run,
        playlist_limit: opts.limit,
        retry_delay: Duration::from_secs(2),
    };
    let workers = opts.jobs.unwrap_or(config.concurrency).clamp(1, 16);
    Ok((backend(config, None)?, Arc::new(archive), settings, workers))
}

fn backend(config: &Config, name: Option<&str>) -> Result<Arc<dyn Extractor>> {
    match name.unwrap_or(&config.backend) {
        "yt-dlp" | "ytdlp" => Ok(Arc::new(YtDlp::from_config(config)?)),
        "native" => native_backend(),
        other => bail!("unknown backend '{other}' (use yt-dlp or native)"),
    }
}

#[cfg(feature = "native")]
fn native_backend() -> Result<Arc<dyn Extractor>> {
    Ok(Arc::new(crate::extractor::native::Native))
}

#[cfg(not(feature = "native"))]
fn native_backend() -> Result<Arc<dyn Extractor>> {
    bail!("this build has no native backend; rebuild with `cargo build --features native`")
}

fn download(config: &Config, opts: &DownloadOpts, jobs: Vec<JobSpec>) -> Result<ExitCode> {
    let (extractor, archive, settings, workers) = prepare(config, opts)?;
    std::fs::create_dir_all(&settings.output_dir).ok();
    let output_dir = settings.output_dir.clone();
    let (engine, events) = Engine::start(extractor, archive, settings, workers);
    for job in jobs {
        engine.submit(job);
    }
    let tally = progress::render(&events);
    engine.shutdown();
    eprintln!(
        "\n{} downloaded, {} skipped, {} failed{} → {}",
        tally.done,
        tally.skipped,
        tally.failed,
        if tally.planned > 0 {
            format!(", {} planned (dry run)", tally.planned)
        } else {
            String::new()
        },
        output_dir.display()
    );
    Ok(if tally.failed > 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

fn info(config: &Config, input: &str, backend_name: Option<&str>) -> Result<ExitCode> {
    let extractor = backend(config, backend_name)?;
    let target = Source::parse(input).target();
    let info = extractor.info(&target, &Cancel::default())?;
    let credits = info.credits(None, None);
    let mut out = String::new();
    macro_rules! outln {
        ($($arg:tt)*) => {{
            use std::fmt::Write as _;
            let _ = writeln!(out, $($arg)*);
        }};
    }
    outln!("{}", info.title);
    outln!("  id        {}", info.id);
    outln!("  url       {}", info.webpage_url);
    if let Some(u) = &info.uploader {
        outln!("  uploader  {u}");
    }
    outln!("  duration  {}", humanize::duration(info.duration));
    outln!("  file name {} - {}", credits.artist, credits.title);
    outln!("  backend   {}", extractor.name());
    if !info.formats.is_empty() {
        outln!(
            "\n  {:<8} {:<5} {:>6} {:>4} {:<14} {:<12} {:>10}  note",
            "format",
            "ext",
            "height",
            "fps",
            "video",
            "audio",
            "size"
        );
        for f in &info.formats {
            let short = |c: &Option<String>| {
                c.as_deref()
                    .map(|c| c.split('.').next().unwrap_or(c).to_string())
                    .unwrap_or_default()
            };
            outln!(
                "  {:<8} {:<5} {:>6} {:>4} {:<14} {:<12} {:>10}  {}",
                f.id,
                f.ext,
                f.height.map(|h| h.to_string()).unwrap_or_default(),
                f.fps.map(|v| format!("{v:.0}")).unwrap_or_default(),
                short(&f.vcodec),
                short(&f.acodec),
                f.filesize.map(humanize::bytes).unwrap_or_default(),
                f.note.as_deref().unwrap_or("")
            );
        }
    }
    // Ignore broken pipes (e.g. `nagare info URL | head`).
    let _ = std::io::Write::write_all(&mut std::io::stdout(), out.as_bytes());
    Ok(ExitCode::SUCCESS)
}

fn doctor(config: &Config) -> ExitCode {
    let mut ok = true;
    let mut check = |label: &str, result: Result<String, String>| match result {
        Ok(detail) => println!("  ✓ {label:<12} {detail}"),
        Err(detail) => {
            ok = false;
            println!("  ✗ {label:<12} {detail}");
        }
    };
    println!("Nagare {}", env!("CARGO_PKG_VERSION"));
    let ytdlp = crate::extractor::ytdlp::locate(config.ytdlp_path.as_deref());
    check(
        "yt-dlp",
        match &ytdlp {
            Some(path) => match crate::extractor::ytdlp::version(path) {
                Some(v) => Ok(format!("{v} ({})", path.display())),
                None => Err(format!("{} does not run", path.display())),
            },
            None => Err("not found — run `nagare update-engine --install`".into()),
        },
    );
    let ffmpeg = config
        .ffmpeg_path
        .clone()
        .or_else(|| which::which("ffmpeg").ok());
    check(
        "ffmpeg",
        match ffmpeg {
            Some(p) => Ok(p.display().to_string()),
            None => Err("not found — needed for audio conversion and merging video+audio".into()),
        },
    );
    let runtimes: Vec<&str> = ["deno", "node", "bun"]
        .into_iter()
        .filter(|rt| which::which(rt).is_ok())
        .collect();
    check(
        "js runtime",
        if runtimes.is_empty() {
            Err(
                "none found — YouTube extraction in recent yt-dlp needs deno (recommended) or node"
                    .into(),
            )
        } else {
            Ok(format!(
                "{} (setting: {})",
                runtimes.join(", "),
                config.js_runtime
            ))
        },
    );
    check(
        "config",
        Ok(config::config_file()
            .map(|p| {
                let state = if p.is_file() {
                    ""
                } else {
                    " (not created, using defaults)"
                };
                format!("{}{state}", p.display())
            })
            .unwrap_or_else(|| "no config directory".into())),
    );
    check("output", Ok(config.output_dir.display().to_string()));
    check(
        "archive",
        Ok(match config.archive_path() {
            Some(p) => {
                let count = Archive::open(&p).map(|a| a.len()).unwrap_or(0);
                format!("{} ({count} entries)", p.display())
            }
            None => "disabled".into(),
        }),
    );
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn config_command(
    config: &Config,
    explicit: Option<PathBuf>,
    action: ConfigAction,
) -> Result<ExitCode> {
    let path = explicit.or_else(config::config_file);
    match action {
        ConfigAction::Path => match path {
            Some(p) => println!("{}", p.display()),
            None => bail!("no config directory on this system"),
        },
        ConfigAction::Show => print!("{}", config.to_toml()),
        ConfigAction::Init { force } => {
            let path = path.context("no config directory on this system")?;
            if path.exists() && !force {
                bail!(
                    "{} already exists (use --force to overwrite)",
                    path.display()
                );
            }
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&path, Config::default().to_toml())?;
            println!("wrote {}", path.display());
        }
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn parses_get_with_options() {
        let cli = Cli::try_parse_from([
            "nagare",
            "get",
            "-q",
            "720p",
            "--audio",
            "opus",
            "-j",
            "5",
            "--dry-run",
            "https://youtu.be/aqz-KE-bpKQ",
            "some search",
        ])
        .unwrap();
        let Command::Get { inputs, opts } = cli.command else {
            panic!("expected get")
        };
        assert_eq!(inputs.len(), 2);
        assert_eq!(opts.quality, Some(Quality::MaxHeight(720)));
        assert_eq!(opts.audio, Some(AudioFormat::Opus));
        assert_eq!(opts.jobs, Some(5));
        assert!(opts.dry_run);
        assert_eq!(
            job_for_input(&inputs[1], &opts).target,
            "ytsearch1:some search"
        );
    }

    #[test]
    fn rejects_bad_quality() {
        assert!(Cli::try_parse_from(["nagare", "get", "-q", "ultra", "x"]).is_err());
    }

    #[test]
    fn import_jobs_carry_hints_and_categories() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Diciembre.m3u");
        std::fs::write(
            &file,
            "#EXTM3U\n#EXTINF:187,Tony Camargo - El Año Viejo\nhttps://www.youtube.com/watch?v=l2_uuh5u_68\n",
        )
        .unwrap();
        let jobs = import_jobs(&[file], &DownloadOpts::default()).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].artist.as_deref(), Some("Tony Camargo"));
        assert_eq!(jobs[0].folder.as_deref(), Some("Diciembre"));
    }

    #[test]
    fn prepare_applies_flags_over_config() {
        let config = Config {
            ytdlp_path: Some(PathBuf::from("/bin/true")),
            ..Config::default()
        };
        let opts = DownloadOpts {
            quality: Some(Quality::AudioOnly),
            output: Some(PathBuf::from("/tmp/out")),
            no_archive: true,
            no_organize: true,
            jobs: Some(99),
            ..Default::default()
        };
        let (_, archive, settings, workers) = prepare(&config, &opts).unwrap();
        assert_eq!(settings.mode, Mode::Audio(AudioFormat::Mp3));
        assert_eq!(settings.output_dir, PathBuf::from("/tmp/out"));
        assert!(!settings.organize);
        assert!(archive.path().is_none());
        assert_eq!(workers, 16);
    }
}
