//! GUI state model: form validation, job building, queue rows. No window, no network.

use std::path::PathBuf;

use nagare::config::Config;
use nagare::domain::quality::{AudioFormat, Container, Mode, Quality};
use nagare::engine::{Event, JobSpec};
use nagare::extractor::{Progress, Stage};
use nagare::gui::state::{
    import_jobs, Form, FormError, Kind, Queue, Status, ToolCheck, VIDEO_QUALITIES,
};

fn form(urls: &str) -> Form {
    let mut form = Form::from_config(&Config::default());
    form.urls = urls.into();
    form.output_dir = "/tmp/nagare-out".into();
    form
}

fn queued(queue: &mut Queue, generation: u32, id: usize, target: &str) {
    let spec = JobSpec::new(target);
    queue.apply(
        generation,
        Event::Queued {
            id,
            label: spec.label(),
            spec,
        },
    );
}

fn downloading(id: usize, done: u64, total: u64) -> Event {
    Event::Progress {
        id,
        progress: Progress {
            stage: Stage::Downloading,
            downloaded: Some(done),
            total: Some(total),
            speed: Some(2_000_000.0),
            eta: Some(12),
        },
    }
}

#[test]
fn form_defaults_come_from_the_config() {
    let mut config = Config {
        quality: "720p".into(),
        audio_format: AudioFormat::Opus,
        container: Container::Mkv,
        ..Config::default()
    };
    let form = Form::from_config(&config);
    assert_eq!(form.kind, Kind::Video);
    assert_eq!(form.quality, Quality::MaxHeight(720));
    assert_eq!(form.audio_format, AudioFormat::Opus);
    assert_eq!(form.output_dir, config.output_dir.display().to_string());

    config.quality = "audio".into();
    assert_eq!(Form::from_config(&config).kind, Kind::Audio);
}

#[test]
fn quality_choices_are_the_documented_ones() {
    let labels: Vec<String> = VIDEO_QUALITIES.iter().map(|q| q.to_string()).collect();
    assert_eq!(
        labels,
        ["best", "2160p", "1440p", "1080p", "720p", "480p", "360p"]
    );
}

#[test]
fn urls_are_split_per_line_and_deduplicated() {
    let form =
        form("  https://youtu.be/aqz-KE-bpKQ \n\n lofi beats\nhttps://youtu.be/aqz-KE-bpKQ\r\n");
    let jobs = form.jobs().unwrap();
    let targets: Vec<&str> = jobs.iter().map(|j| j.target.as_str()).collect();
    assert_eq!(targets.len(), 2, "{targets:?}");
    assert!(targets[0].contains("aqz-KE-bpKQ"));
    assert_eq!(targets[1], "ytsearch1:lofi beats");
}

#[test]
fn empty_input_and_missing_folder_are_rejected() {
    assert_eq!(form("  \n \n").jobs().unwrap_err(), FormError::NoUrls);
    let mut no_dir = form("https://youtu.be/aqz-KE-bpKQ");
    no_dir.output_dir = "  ".into();
    assert_eq!(no_dir.jobs().unwrap_err(), FormError::NoOutputDir);
    assert!(FormError::NoUrls.to_string().contains("URL"));
}

#[test]
fn mode_follows_the_video_audio_toggle() {
    let mut form = form("x");
    form.quality = Quality::MaxHeight(1080);
    form.container = Container::Webm;
    assert_eq!(
        form.mode(),
        Mode::Video {
            max_height: Some(1080),
            container: Container::Webm
        }
    );
    form.kind = Kind::Audio;
    form.audio_format = AudioFormat::M4a;
    assert_eq!(form.mode(), Mode::Audio(AudioFormat::M4a));
}

#[test]
fn settings_use_the_form_and_the_config() {
    let mut config = Config {
        retries: 5,
        organize: false,
        ..Config::default()
    };
    let mut form = Form::from_config(&config);
    form.output_dir = "/music".into();
    form.kind = Kind::Audio;
    let settings = form.settings(&config).unwrap();
    assert_eq!(settings.output_dir, PathBuf::from("/music"));
    assert_eq!(settings.retries, 5);
    assert!(!settings.organize);
    assert!(!settings.dry_run);
    assert_eq!(settings.mode, Mode::Audio(config.audio_format));

    config.template = "{nope}".into();
    assert!(matches!(
        form.settings(&config),
        Err(FormError::Template(_))
    ));
}

#[test]
fn rows_follow_the_job_lifecycle() {
    let mut queue = Queue::default();
    queued(&mut queue, 1, 1, "https://youtu.be/aqz-KE-bpKQ");
    assert_eq!(queue.waiting(), 1);
    queue.apply(1, Event::Started { id: 1 });
    queue.apply(
        1,
        Event::Resolved {
            id: 1,
            title: "Big Buck Bunny".into(),
            path: PathBuf::from("/out/b.mp4"),
        },
    );
    queue.apply(1, downloading(1, 50, 100));
    let row = &queue.rows()[0];
    assert_eq!(row.status, Status::Downloading);
    assert_eq!(row.fraction, Some(0.5));
    assert_eq!(row.speed, Some(2_000_000.0));
    assert_eq!(row.eta, Some(12));
    assert_eq!(row.label, "Big Buck Bunny");
    assert_eq!(queue.active(), 1);
    assert!(queue.is_busy());

    queue.apply(
        1,
        Event::Progress {
            id: 1,
            progress: Progress {
                stage: Stage::Processing("ffmpeg".into()),
                downloaded: None,
                total: None,
                speed: None,
                eta: None,
            },
        },
    );
    assert_eq!(queue.rows()[0].status, Status::Processing("ffmpeg".into()));
    assert!(queue.rows()[0].status.text().starts_with("Converting"));

    queue.apply(
        1,
        Event::Done {
            id: 1,
            path: PathBuf::from("/out/b.mp4"),
        },
    );
    let row = &queue.rows()[0];
    assert_eq!(row.status, Status::Done);
    assert_eq!(row.fraction, Some(1.0));
    assert_eq!(row.speed, None);
    assert_eq!(row.detail, "/out/b.mp4");
    assert_eq!(queue.tally().done, 1);
    assert!(!queue.is_busy());
}

#[test]
fn every_event_kind_maps_to_a_status() {
    let mut queue = Queue::default();
    for id in 1..=5 {
        queued(&mut queue, 1, id, "x");
    }
    queue.apply(
        1,
        Event::Retrying {
            id: 1,
            attempt: 2,
            error: "HTTP 503".into(),
        },
    );
    queue.apply(
        1,
        Event::Skipped {
            id: 2,
            reason: "already in archive".into(),
        },
    );
    queue.apply(
        1,
        Event::Failed {
            id: 3,
            error: "HTTP Error 403".into(),
        },
    );
    queue.apply(
        1,
        Event::Expanded {
            id: 4,
            title: "Mix".into(),
            count: 7,
        },
    );
    queue.apply(
        1,
        Event::Planned {
            id: 5,
            path: PathBuf::from("/out/p.mp3"),
        },
    );
    let statuses: Vec<Status> = queue.rows().iter().map(|r| r.status.clone()).collect();
    assert_eq!(
        statuses,
        [
            Status::Retrying(2),
            Status::Skipped,
            Status::Failed,
            Status::Expanded,
            Status::Planned
        ]
    );
    assert_eq!(queue.rows()[3].label, "Mix (7 items)");
    assert_eq!(queue.rows()[2].detail, "HTTP Error 403");
    assert_eq!(queue.tally().failed, 1);
}

#[test]
fn ids_of_different_engines_do_not_collide() {
    let mut queue = Queue::default();
    queued(&mut queue, 1, 1, "first");
    queued(&mut queue, 2, 1, "second");
    queue.apply(
        2,
        Event::Done {
            id: 1,
            path: PathBuf::from("/out/second.mp4"),
        },
    );
    assert_eq!(queue.rows()[0].status, Status::Queued);
    assert_eq!(queue.rows()[1].status, Status::Done);
    queue.apply(3, Event::Started { id: 9 });
    assert_eq!(queue.rows().len(), 2);
}

#[test]
fn cancel_all_stops_unfinished_rows_and_ignores_late_events() {
    let mut queue = Queue::default();
    for id in 1..=3 {
        queued(&mut queue, 1, id, "x");
    }
    queue.apply(1, downloading(1, 10, 100));
    queue.apply(
        1,
        Event::Done {
            id: 3,
            path: PathBuf::from("/out/c.mp4"),
        },
    );
    queue.cancel_all();
    let statuses: Vec<Status> = queue.rows().iter().map(|r| r.status.clone()).collect();
    assert_eq!(
        statuses,
        [Status::Cancelled, Status::Cancelled, Status::Done]
    );
    assert!(!queue.is_busy());
    queue.apply(
        1,
        Event::Failed {
            id: 1,
            error: "killed".into(),
        },
    );
    assert_eq!(queue.rows()[0].status, Status::Cancelled);
}

#[test]
fn clear_finished_keeps_failures_and_running_rows() {
    let mut queue = Queue::default();
    for id in 1..=4 {
        queued(&mut queue, 1, id, "x");
    }
    queue.apply(
        1,
        Event::Done {
            id: 1,
            path: PathBuf::from("/out/a"),
        },
    );
    queue.apply(
        1,
        Event::Failed {
            id: 2,
            error: "boom".into(),
        },
    );
    queue.apply(1, downloading(3, 1, 2));
    queue.clear_finished();
    let ids: Vec<usize> = queue.rows().iter().map(|r| r.key.1).collect();
    assert_eq!(ids, [2, 3, 4]);
    queue.apply(
        1,
        Event::Done {
            id: 4,
            path: PathBuf::from("/out/d"),
        },
    );
    assert_eq!(queue.rows()[2].status, Status::Done);
}

#[test]
fn summary_counts_what_happened() {
    let mut queue = Queue::default();
    assert_eq!(queue.summary(), "Nothing queued");
    queued(&mut queue, 1, 1, "x");
    queued(&mut queue, 1, 2, "y");
    queue.apply(1, Event::Started { id: 1 });
    assert_eq!(queue.summary(), "1 active, 1 waiting");
    queue.apply(
        1,
        Event::Done {
            id: 1,
            path: PathBuf::from("/out/a"),
        },
    );
    queue.apply(
        1,
        Event::Failed {
            id: 2,
            error: "x".into(),
        },
    );
    assert_eq!(queue.summary(), "Finished: 1 done, 0 skipped, 1 failed");
}

#[test]
fn import_builds_jobs_with_hints_and_categories() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Diciembre.m3u");
    std::fs::write(
        &file,
        "#EXTM3U\n#EXTINF:187,Tony Camargo - El Año Viejo\nhttps://www.youtube.com/watch?v=l2_uuh5u_68\n",
    )
    .unwrap();
    let jobs = import_jobs(&file).unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].artist.as_deref(), Some("Tony Camargo"));
    assert_eq!(jobs[0].folder.as_deref(), Some("Diciembre"));
    assert_eq!(jobs[0].playlist.as_deref(), Some("Diciembre"));

    let empty = dir.path().join("empty.m3u");
    std::fs::write(&empty, "#EXTM3U\n").unwrap();
    assert!(import_jobs(&empty)
        .unwrap_err()
        .to_string()
        .contains("no entries"));
    assert!(import_jobs(&dir.path().join("missing.m3u")).is_err());
}

#[test]
fn missing_tools_produce_actionable_messages() {
    let ok = ToolCheck {
        ytdlp: true,
        ffmpeg: true,
    };
    assert!(ok.issues().is_empty());

    let none = ToolCheck {
        ytdlp: false,
        ffmpeg: false,
    };
    let issues = none.issues();
    assert_eq!(issues.len(), 2);
    assert!(issues[0].title.contains("yt-dlp"));
    assert!(issues[0].hint.contains("Install"));
    assert!(issues[1].title.contains("ffmpeg"));
    assert!(issues[1].hint.contains("PATH"));
    assert!(none.blocks_downloads());
    assert!(!ToolCheck {
        ytdlp: true,
        ffmpeg: false
    }
    .blocks_downloads());
}
