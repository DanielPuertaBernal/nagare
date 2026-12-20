//! Download queue: a pool of worker threads that resolve, name, skip, download
//! and retry items, reporting everything as [`Event`]s.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use crate::archive::Archive;
use crate::domain::media::MediaInfo;
use crate::domain::quality::Mode;
use crate::domain::source::Source;
use crate::domain::template::{sanitize_component, OutputTemplate};
use crate::extractor::{Cancel, DownloadRequest, ExtractError, Extractor, Progress};

pub type JobId = usize;

/// How every job in this engine is processed.
#[derive(Debug, Clone)]
pub struct Settings {
    pub output_dir: PathBuf,
    pub template: OutputTemplate,
    /// Put items of a playlist/import in a folder named after it.
    pub organize: bool,
    pub mode: Mode,
    pub retries: u32,
    /// Resolve and name items without downloading.
    pub dry_run: bool,
    /// Only the first N entries of each playlist/channel.
    pub playlist_limit: Option<usize>,
    /// Base delay between retries (doubled each attempt).
    pub retry_delay: Duration,
}

/// One unit of work.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JobSpec {
    /// URL, id-based URL or `ytsearch1:` query.
    pub target: String,
    pub artist: Option<String>,
    pub title: Option<String>,
    /// Folder (playlist title or import category).
    pub folder: Option<String>,
    pub playlist: Option<String>,
    pub playlist_index: Option<usize>,
}

impl JobSpec {
    pub fn new(target: impl Into<String>) -> Self {
        Self {
            target: target.into(),
            ..Default::default()
        }
    }

    /// Human label before metadata is known.
    pub fn label(&self) -> String {
        match (&self.artist, &self.title) {
            (Some(a), Some(t)) => format!("{a} - {t}"),
            (None, Some(t)) => t.clone(),
            _ => self
                .target
                .strip_prefix("ytsearch1:")
                .map(|q| format!("search: {q}"))
                .unwrap_or_else(|| self.target.clone()),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Queued {
        id: JobId,
        label: String,
        /// What was queued, so a UI can re-queue it.
        spec: JobSpec,
    },
    Started {
        id: JobId,
    },
    Resolved {
        id: JobId,
        title: String,
        path: PathBuf,
    },
    Progress {
        id: JobId,
        progress: Progress,
    },
    Retrying {
        id: JobId,
        attempt: u32,
        error: String,
    },
    /// A playlist/channel was expanded into `count` new jobs.
    Expanded {
        id: JobId,
        title: String,
        count: usize,
    },
    Skipped {
        id: JobId,
        reason: String,
    },
    /// Dry run: the item would be saved at `path`.
    Planned {
        id: JobId,
        path: PathBuf,
    },
    Done {
        id: JobId,
        path: PathBuf,
    },
    Failed {
        id: JobId,
        error: String,
    },
}

impl Event {
    pub fn id(&self) -> JobId {
        match self {
            Event::Queued { id, .. }
            | Event::Started { id }
            | Event::Resolved { id, .. }
            | Event::Progress { id, .. }
            | Event::Retrying { id, .. }
            | Event::Expanded { id, .. }
            | Event::Skipped { id, .. }
            | Event::Planned { id, .. }
            | Event::Done { id, .. }
            | Event::Failed { id, .. } => *id,
        }
    }

    /// True for the last event a job emits.
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            Event::Expanded { .. }
                | Event::Skipped { .. }
                | Event::Planned { .. }
                | Event::Done { .. }
                | Event::Failed { .. }
        )
    }
}

/// Counts events so a consumer knows when every queued job has finished.
/// Children of a playlist are queued before the playlist's terminal event,
/// so `all_finished` never fires early.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Tally {
    pub queued: usize,
    pub done: usize,
    pub skipped: usize,
    pub failed: usize,
    pub planned: usize,
    pub expanded: usize,
}

impl Tally {
    pub fn observe(&mut self, event: &Event) {
        match event {
            Event::Queued { .. } => self.queued += 1,
            Event::Done { .. } => self.done += 1,
            Event::Skipped { .. } => self.skipped += 1,
            Event::Failed { .. } => self.failed += 1,
            Event::Planned { .. } => self.planned += 1,
            Event::Expanded { .. } => self.expanded += 1,
            _ => {}
        }
    }

    pub fn finished(&self) -> usize {
        self.done + self.skipped + self.failed + self.planned + self.expanded
    }

    pub fn all_finished(&self) -> bool {
        self.queued > 0 && self.finished() == self.queued
    }
}

struct Inner {
    extractor: Arc<dyn Extractor>,
    archive: Arc<Archive>,
    settings: Settings,
    queue: Mutex<VecDeque<(JobId, JobSpec)>>,
    wake: Condvar,
    pending: AtomicUsize,
    next_id: AtomicUsize,
    shutdown: AtomicBool,
    events: Mutex<Sender<Event>>,
    cancel: Cancel,
}

/// Handle to a running download queue. Cloning shares the same queue.
#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
}

impl Engine {
    /// Starts `workers` threads; events arrive on the returned receiver.
    pub fn start(
        extractor: Arc<dyn Extractor>,
        archive: Arc<Archive>,
        settings: Settings,
        workers: usize,
    ) -> (Engine, Receiver<Event>) {
        let (tx, rx) = mpsc::channel();
        let inner = Arc::new(Inner {
            extractor,
            archive,
            settings,
            queue: Mutex::new(VecDeque::new()),
            wake: Condvar::new(),
            pending: AtomicUsize::new(0),
            next_id: AtomicUsize::new(1),
            shutdown: AtomicBool::new(false),
            events: Mutex::new(tx),
            cancel: Cancel::default(),
        });
        for _ in 0..workers.max(1) {
            let inner = Arc::clone(&inner);
            thread::spawn(move || worker(inner));
        }
        (Engine { inner }, rx)
    }

    /// Queues a job and returns its id.
    pub fn submit(&self, spec: JobSpec) -> JobId {
        submit(&self.inner, spec)
    }

    /// Jobs queued or running (playlist expansion keeps this above zero).
    pub fn pending(&self) -> usize {
        self.inner.pending.load(Ordering::SeqCst)
    }

    /// Stops workers after their current job.
    pub fn shutdown(&self) {
        self.inner.shutdown.store(true, Ordering::SeqCst);
        self.inner.wake.notify_all();
    }

    /// Kills running downloads and drops queued work.
    pub fn cancel(&self) {
        self.inner.queue.lock().expect("queue lock").clear();
        self.inner.cancel.cancel();
        self.shutdown();
    }
}

fn submit(inner: &Inner, spec: JobSpec) -> JobId {
    let id = inner.next_id.fetch_add(1, Ordering::SeqCst);
    inner.pending.fetch_add(1, Ordering::SeqCst);
    emit(
        inner,
        Event::Queued {
            id,
            label: spec.label(),
            spec: spec.clone(),
        },
    );
    inner
        .queue
        .lock()
        .expect("queue lock")
        .push_back((id, spec));
    inner.wake.notify_one();
    id
}

fn emit(inner: &Inner, event: Event) {
    let _ = inner.events.lock().expect("events lock").send(event);
}

fn worker(inner: Arc<Inner>) {
    loop {
        let job = {
            let mut queue = inner.queue.lock().expect("queue lock");
            loop {
                if inner.shutdown.load(Ordering::SeqCst) {
                    return;
                }
                if let Some(job) = queue.pop_front() {
                    break job;
                }
                queue = inner.wake.wait(queue).expect("queue lock");
            }
        };
        let (id, spec) = job;
        emit(&inner, Event::Started { id });
        let event = process(&inner, id, &spec);
        emit(&inner, event);
        inner.pending.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Runs one job to completion and returns its terminal event.
fn process(inner: &Inner, id: JobId, spec: &JobSpec) -> Event {
    let source = Source::parse(&spec.target);
    let target = source.target();
    if source.is_collection() {
        return expand(inner, id, spec, &target);
    }
    if let Some(video_id) = source.video_id() {
        if inner.archive.contains(video_id) {
            return skipped(id, "already in archive");
        }
    }
    let settings = &inner.settings;
    let mut attempt = 0;
    loop {
        match attempt_download(inner, id, spec, &target) {
            Ok(event) => return event,
            Err(ExtractError::Cancelled) => {
                return Event::Failed {
                    id,
                    error: "cancelled".into(),
                }
            }
            Err(e) if e.is_retryable() && attempt < settings.retries => {
                attempt += 1;
                emit(
                    inner,
                    Event::Retrying {
                        id,
                        attempt,
                        error: e.to_string(),
                    },
                );
                let delay = settings.retry_delay * 2u32.pow(attempt - 1);
                if !sleep_unless_cancelled(&inner.cancel, delay) {
                    return Event::Failed {
                        id,
                        error: "cancelled".into(),
                    };
                }
            }
            Err(e) => {
                return Event::Failed {
                    id,
                    error: e.to_string(),
                }
            }
        }
    }
}

fn skipped(id: JobId, reason: &str) -> Event {
    Event::Skipped {
        id,
        reason: reason.into(),
    }
}

fn expand(inner: &Inner, id: JobId, spec: &JobSpec, target: &str) -> Event {
    let collection =
        match inner
            .extractor
            .expand(target, inner.settings.playlist_limit, &inner.cancel)
        {
            Ok(c) => c,
            Err(e) => {
                return Event::Failed {
                    id,
                    error: e.to_string(),
                }
            }
        };
    let folder = spec
        .folder
        .clone()
        .or_else(|| Some(collection.title.clone()));
    for (index, entry) in collection.entries.iter().enumerate() {
        submit(
            inner,
            JobSpec {
                target: entry.url.clone(),
                artist: None,
                title: None,
                folder: folder.clone(),
                playlist: Some(collection.title.clone()),
                playlist_index: Some(index + 1),
            },
        );
    }
    Event::Expanded {
        id,
        title: collection.title,
        count: collection.entries.len(),
    }
}

fn attempt_download(
    inner: &Inner,
    id: JobId,
    spec: &JobSpec,
    target: &str,
) -> Result<Event, ExtractError> {
    let settings = &inner.settings;
    let info = if settings.dry_run {
        inner.extractor.metadata(target, &inner.cancel)?
    } else {
        inner.extractor.info(target, &inner.cancel)?
    };
    if inner.archive.contains(&info.id) {
        return Ok(skipped(id, "already in archive"));
    }
    let credits = info.credits(spec.artist.as_deref(), spec.title.as_deref());
    let path = output_path(settings, spec, &info, &credits.artist, &credits.title);
    emit(
        inner,
        Event::Resolved {
            id,
            title: format!("{} - {}", credits.artist, credits.title),
            path: path.clone(),
        },
    );
    if settings.dry_run {
        return Ok(Event::Planned { id, path });
    }
    if path.is_file() {
        inner.archive.record(&info.id).ok();
        return Ok(skipped(id, "file already exists"));
    }
    let request = DownloadRequest {
        output_stem: stem_of(&path, settings.mode.ext()),
        mode: settings.mode,
        artist: credits.artist,
        title: credits.title,
        album: spec.playlist.clone().or_else(|| spec.folder.clone()),
        info,
    };
    let mut report = |progress: Progress| emit(inner, Event::Progress { id, progress });
    let file = inner
        .extractor
        .download(&request, &mut report, &inner.cancel)?;
    if let Err(e) = inner.archive.record(&request.info.id) {
        emit(
            inner,
            Event::Retrying {
                id,
                attempt: 0,
                error: format!("archive not updated: {e}"),
            },
        );
    }
    Ok(Event::Done { id, path: file })
}

/// Destination for an item: output dir, optional folder, rendered template.
pub fn output_path(
    settings: &Settings,
    spec: &JobSpec,
    info: &MediaInfo,
    artist: &str,
    title: &str,
) -> PathBuf {
    let mut fields: BTreeMap<&str, String> = BTreeMap::new();
    fields.insert("title", title.to_string());
    fields.insert("artist", artist.to_string());
    let uploader = info
        .uploader
        .clone()
        .or_else(|| info.channel.clone())
        .unwrap_or_default();
    fields.insert("uploader", uploader);
    fields.insert("channel", info.channel.clone().unwrap_or_default());
    fields.insert("id", info.id.clone());
    fields.insert("ext", settings.mode.ext().to_string());
    fields.insert("playlist", spec.playlist.clone().unwrap_or_default());
    fields.insert(
        "playlist_index",
        spec.playlist_index
            .map(|i| format!("{i:02}"))
            .unwrap_or_default(),
    );
    fields.insert("category", spec.folder.clone().unwrap_or_default());
    let date = info.upload_date.clone().unwrap_or_default();
    fields.insert("year", date.chars().take(4).collect());
    fields.insert("upload_date", date);
    fields.insert("quality", settings.mode.label());

    let mut path = settings.output_dir.clone();
    if settings.organize {
        if let Some(folder) = spec.folder.as_deref().map(sanitize_component) {
            if !folder.is_empty() {
                path.push(folder);
            }
        }
    }
    path.push(settings.template.render(&fields));
    path
}

/// Path without the final extension (the backend appends it).
fn stem_of(path: &Path, ext: &str) -> PathBuf {
    match path.extension() {
        Some(e) if e.eq_ignore_ascii_case(ext) => path.with_extension(""),
        _ => path.to_path_buf(),
    }
}

fn sleep_unless_cancelled(cancel: &Cancel, total: Duration) -> bool {
    let step = Duration::from_millis(50);
    let mut waited = Duration::ZERO;
    while waited < total {
        if cancel.is_cancelled() {
            return false;
        }
        thread::sleep(step.min(total - waited));
        waited += step;
    }
    !cancel.is_cancelled()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::media::{Collection, Entry};
    use crate::domain::quality::{AudioFormat, Container};
    use crate::extractor::Stage;
    use std::collections::HashMap;
    use std::sync::atomic::AtomicU32;

    /// In-memory extractor: no network, no processes.
    #[derive(Default)]
    struct Fake {
        videos: HashMap<String, MediaInfo>,
        playlists: HashMap<String, Collection>,
        /// Fail this many download attempts with a retryable error.
        flaky: AtomicU32,
        permanent_failure: bool,
        downloads: AtomicU32,
        info_calls: AtomicU32,
        metadata_calls: AtomicU32,
        /// Lookups running right now, and the most ever seen at once.
        in_flight: AtomicUsize,
        max_in_flight: AtomicUsize,
        /// Lookups wait (up to a second) until this many have run at once.
        rendezvous: usize,
    }

    impl Fake {
        fn video(mut self, id: &str, title: &str) -> Self {
            self.videos.insert(
                format!("https://www.youtube.com/watch?v={id}"),
                MediaInfo {
                    id: id.into(),
                    title: title.into(),
                    uploader: Some("Uploader".into()),
                    upload_date: Some("20141110".into()),
                    ..Default::default()
                },
            );
            self
        }

        fn lookup(&self, target: &str) -> Result<MediaInfo, ExtractError> {
            let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_in_flight.fetch_max(now, Ordering::SeqCst);
            let deadline = std::time::Instant::now() + Duration::from_secs(1);
            while self.max_in_flight.load(Ordering::SeqCst) < self.rendezvous
                && std::time::Instant::now() < deadline
            {
                thread::sleep(Duration::from_millis(2));
            }
            let result = self.find(target);
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            result
        }

        fn find(&self, target: &str) -> Result<MediaInfo, ExtractError> {
            if let Some(q) = target.strip_prefix("ytsearch1:") {
                return self
                    .videos
                    .values()
                    .find(|v| v.title.contains(q))
                    .cloned()
                    .ok_or(ExtractError::Failed {
                        message: "no results found".into(),
                        permanent: true,
                    });
            }
            self.videos
                .get(target)
                .cloned()
                .ok_or(ExtractError::Failed {
                    message: "Video unavailable".into(),
                    permanent: true,
                })
        }
    }

    impl Extractor for Fake {
        fn name(&self) -> &'static str {
            "fake"
        }

        fn info(&self, target: &str, _: &Cancel) -> Result<MediaInfo, ExtractError> {
            self.info_calls.fetch_add(1, Ordering::SeqCst);
            self.lookup(target)
        }

        fn metadata(&self, target: &str, _: &Cancel) -> Result<MediaInfo, ExtractError> {
            self.metadata_calls.fetch_add(1, Ordering::SeqCst);
            self.lookup(target)
        }

        fn expand(
            &self,
            target: &str,
            limit: Option<usize>,
            _: &Cancel,
        ) -> Result<Collection, ExtractError> {
            self.playlists
                .get(target)
                .cloned()
                .map(|mut c| {
                    c.entries.truncate(limit.unwrap_or(usize::MAX));
                    c
                })
                .ok_or(ExtractError::Unsupported("no such playlist".into()))
        }

        fn download(
            &self,
            req: &DownloadRequest,
            progress: &mut dyn FnMut(Progress),
            _: &Cancel,
        ) -> Result<PathBuf, ExtractError> {
            self.downloads.fetch_add(1, Ordering::SeqCst);
            if self.permanent_failure {
                return Err(ExtractError::Failed {
                    message: "Private video".into(),
                    permanent: true,
                });
            }
            if self.flaky.load(Ordering::SeqCst) > 0 {
                self.flaky.fetch_sub(1, Ordering::SeqCst);
                return Err(ExtractError::Failed {
                    message: "HTTP Error 403".into(),
                    permanent: false,
                });
            }
            progress(Progress {
                stage: Stage::Downloading,
                downloaded: Some(5),
                total: Some(10),
                speed: Some(1.0),
                eta: Some(5),
            });
            let path = req.final_path();
            std::fs::create_dir_all(path.parent().unwrap())?;
            std::fs::write(&path, b"media")?;
            Ok(path)
        }
    }

    fn settings(dir: &Path) -> Settings {
        Settings {
            output_dir: dir.to_path_buf(),
            template: OutputTemplate::parse("{artist} - {title}.{ext}").unwrap(),
            organize: true,
            mode: Mode::Audio(AudioFormat::Mp3),
            retries: 2,
            dry_run: false,
            playlist_limit: None,
            retry_delay: Duration::from_millis(1),
        }
    }

    /// Runs `specs` to completion and returns every event.
    fn run(
        fake: Fake,
        settings: Settings,
        archive: Archive,
        specs: Vec<JobSpec>,
    ) -> (Vec<Event>, Arc<Fake>) {
        run_with(fake, settings, archive, specs, 3)
    }

    fn run_with(
        fake: Fake,
        settings: Settings,
        archive: Archive,
        specs: Vec<JobSpec>,
        workers: usize,
    ) -> (Vec<Event>, Arc<Fake>) {
        let fake = Arc::new(fake);
        let (engine, rx) = Engine::start(fake.clone(), Arc::new(archive), settings, workers);
        for spec in specs {
            engine.submit(spec);
        }
        let mut events = Vec::new();
        let mut tally = Tally::default();
        while let Ok(event) = rx.recv_timeout(Duration::from_secs(10)) {
            tally.observe(&event);
            events.push(event);
            if tally.all_finished() {
                break;
            }
        }
        assert!(tally.all_finished(), "engine did not finish: {events:?}");
        engine.shutdown();
        (events, fake)
    }

    fn terminal(events: &[Event]) -> Vec<&Event> {
        events.iter().filter(|e| e.is_terminal()).collect()
    }

    #[test]
    fn downloads_and_records_in_archive() {
        let dir = tempfile::tempdir().unwrap();
        let archive = Archive::open(dir.path().join("archive.txt")).unwrap();
        let fake =
            Fake::default().video("aqz-KE-bpKQ", "Blender - Big Buck Bunny (Official Video)");
        let (events, _) = run(
            fake,
            settings(dir.path()),
            archive,
            vec![JobSpec::new("https://youtu.be/aqz-KE-bpKQ")],
        );
        let expected = dir.path().join("Blender - Big Buck Bunny.mp3");
        assert!(events.iter().any(|e| matches!(e, Event::Progress { .. })));
        assert_eq!(
            terminal(&events),
            [&Event::Done {
                id: 1,
                path: expected.clone()
            }]
        );
        assert!(expected.is_file());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("archive.txt")).unwrap(),
            "youtube aqz-KE-bpKQ\n"
        );
    }

    #[test]
    fn archive_hits_skip_without_network() {
        let dir = tempfile::tempdir().unwrap();
        let archive = Archive::open(dir.path().join("archive.txt")).unwrap();
        archive.record("aqz-KE-bpKQ").unwrap();
        let (events, fake) = run(
            Fake::default(),
            settings(dir.path()),
            archive,
            vec![JobSpec::new("https://www.youtube.com/watch?v=aqz-KE-bpKQ")],
        );
        assert_eq!(
            terminal(&events),
            [&Event::Skipped {
                id: 1,
                reason: "already in archive".into()
            }]
        );
        assert_eq!(fake.downloads.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn existing_files_are_skipped_and_archived() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Uploader - Song.mp3"), b"x").unwrap();
        let archive = Archive::open(dir.path().join("archive.txt")).unwrap();
        let fake = Fake::default().video("aaaaaaaaaaa", "Song");
        let (events, fake) = run(
            fake,
            settings(dir.path()),
            archive,
            vec![JobSpec::new("https://www.youtube.com/watch?v=aaaaaaaaaaa")],
        );
        assert!(
            matches!(terminal(&events)[0], Event::Skipped { reason, .. } if reason == "file already exists")
        );
        assert_eq!(fake.downloads.load(Ordering::SeqCst), 0);
        assert!(std::fs::read_to_string(dir.path().join("archive.txt"))
            .unwrap()
            .contains("aaaaaaaaaaa"));
    }

    #[test]
    fn retries_transient_failures_then_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Fake::default().video("aaaaaaaaaaa", "Song");
        fake.flaky.store(2, Ordering::SeqCst);
        let (events, fake) = run(
            fake,
            settings(dir.path()),
            Archive::disabled(),
            vec![JobSpec::new("https://www.youtube.com/watch?v=aaaaaaaaaaa")],
        );
        let retries = events
            .iter()
            .filter(|e| matches!(e, Event::Retrying { .. }))
            .count();
        assert_eq!(retries, 2);
        assert!(matches!(terminal(&events)[0], Event::Done { .. }));
        assert_eq!(fake.downloads.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn gives_up_after_retries_and_never_retries_permanent_errors() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Fake::default().video("aaaaaaaaaaa", "Song");
        fake.flaky.store(10, Ordering::SeqCst);
        let (events, fake) = run(
            fake,
            settings(dir.path()),
            Archive::disabled(),
            vec![JobSpec::new("https://www.youtube.com/watch?v=aaaaaaaaaaa")],
        );
        assert!(
            matches!(terminal(&events)[0], Event::Failed { error, .. } if error == "HTTP Error 403")
        );
        assert_eq!(fake.downloads.load(Ordering::SeqCst), 3);

        let mut fake = Fake::default().video("aaaaaaaaaaa", "Song");
        fake.permanent_failure = true;
        let (events, fake) = run(
            fake,
            settings(dir.path()),
            Archive::disabled(),
            vec![JobSpec::new("https://www.youtube.com/watch?v=aaaaaaaaaaa")],
        );
        assert!(matches!(terminal(&events)[0], Event::Failed { .. }));
        assert_eq!(fake.downloads.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn playlists_expand_into_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        let mut fake = Fake::default()
            .video("aaaaaaaaaaa", "One")
            .video("bbbbbbbbbbb", "Two");
        fake.playlists.insert(
            "https://www.youtube.com/playlist?list=PL1".into(),
            Collection {
                id: "PL1".into(),
                title: "My: Mix".into(),
                entries: ["aaaaaaaaaaa", "bbbbbbbbbbb"]
                    .iter()
                    .map(|id| Entry {
                        id: (*id).into(),
                        url: format!("https://www.youtube.com/watch?v={id}"),
                        ..Default::default()
                    })
                    .collect(),
            },
        );
        let mut s = settings(dir.path());
        s.template = OutputTemplate::parse("{playlist_index}. {title}").unwrap();
        let (events, _) = run(
            fake,
            s,
            Archive::disabled(),
            vec![JobSpec::new("https://www.youtube.com/playlist?list=PL1")],
        );
        assert!(events
            .iter()
            .any(|e| matches!(e, Event::Expanded { count: 2, .. })));
        let done = events
            .iter()
            .filter(|e| matches!(e, Event::Done { .. }))
            .count();
        assert_eq!(done, 2);
        assert!(dir.path().join("My Mix").join("01. One.mp3").is_file());
        assert!(dir.path().join("My Mix").join("02. Two.mp3").is_file());

        // --limit keeps only the first entries.
        let dir = tempfile::tempdir().unwrap();
        let mut fake = Fake::default()
            .video("aaaaaaaaaaa", "One")
            .video("bbbbbbbbbbb", "Two");
        fake.playlists.insert(
            "https://www.youtube.com/playlist?list=PL1".into(),
            Collection {
                id: "PL1".into(),
                title: "Mix".into(),
                entries: ["aaaaaaaaaaa", "bbbbbbbbbbb"]
                    .iter()
                    .map(|id| Entry {
                        id: (*id).into(),
                        url: format!("https://www.youtube.com/watch?v={id}"),
                        ..Default::default()
                    })
                    .collect(),
            },
        );
        let mut s = settings(dir.path());
        s.playlist_limit = Some(1);
        let (events, _) = run(
            fake,
            s,
            Archive::disabled(),
            vec![JobSpec::new("https://www.youtube.com/playlist?list=PL1")],
        );
        assert!(events
            .iter()
            .any(|e| matches!(e, Event::Expanded { count: 1, .. })));
    }

    #[test]
    fn import_hints_name_files_and_dry_run_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Fake::default().video("aaaaaaaaaaa", "Some Channel Upload (Video Oficial)");
        let mut s = settings(dir.path());
        s.dry_run = true;
        let spec = JobSpec {
            target: "https://www.youtube.com/watch?v=aaaaaaaaaaa".into(),
            artist: Some("Tony Camargo".into()),
            title: Some("El Año Viejo".into()),
            folder: Some("Diciembre".into()),
            ..Default::default()
        };
        let (events, fake) = run(fake, s, Archive::disabled(), vec![spec]);
        assert_eq!(
            terminal(&events),
            [&Event::Planned {
                id: 1,
                path: dir
                    .path()
                    .join("Diciembre")
                    .join("Tony Camargo - El Año Viejo.mp3"),
            }]
        );
        assert_eq!(fake.downloads.load(Ordering::SeqCst), 0);
        assert!(!dir.path().join("Diciembre").exists());
        // Naming only needs metadata, not the playable formats.
        assert_eq!(fake.metadata_calls.load(Ordering::SeqCst), 1);
        assert_eq!(fake.info_calls.load(Ordering::SeqCst), 0);
    }

    /// Twelve imported entries, each lookup waiting for others to join it.
    fn import_batch(workers: usize, dry_run: bool) -> (Vec<Event>, Arc<Fake>) {
        let dir = tempfile::tempdir().unwrap();
        let mut fake = Fake {
            rendezvous: workers,
            ..Fake::default()
        };
        let mut specs = Vec::new();
        for n in 0..12 {
            let id = format!("video{n:06}");
            fake = fake.video(&id, &format!("Song {n}"));
            specs.push(JobSpec {
                target: format!("https://www.youtube.com/watch?v={id}"),
                artist: Some("Artist".into()),
                title: Some(format!("Song {n}")),
                folder: Some("Mix".into()),
                ..Default::default()
            });
        }
        let mut s = settings(dir.path());
        s.dry_run = dry_run;
        run_with(fake, s, Archive::disabled(), specs, workers)
    }

    #[test]
    fn imported_entries_resolve_concurrently_up_to_jobs() {
        for dry_run in [true, false] {
            let (events, fake) = import_batch(4, dry_run);
            let finished = if dry_run {
                events
                    .iter()
                    .filter(|e| matches!(e, Event::Planned { .. }))
                    .count()
            } else {
                events
                    .iter()
                    .filter(|e| matches!(e, Event::Done { .. }))
                    .count()
            };
            assert_eq!(finished, 12, "dry_run={dry_run}: {events:?}");
            assert_eq!(
                fake.max_in_flight.load(Ordering::SeqCst),
                4,
                "dry_run={dry_run}: lookups must run in parallel, never more than jobs"
            );
        }
    }

    #[test]
    fn one_job_resolves_one_entry_at_a_time() {
        let (events, fake) = import_batch(1, true);
        assert_eq!(terminal(&events).len(), 12);
        assert_eq!(fake.max_in_flight.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn searches_resolve_and_failures_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Fake::default().video("aaaaaaaaaaa", "Ron de vinola");
        let mut s = settings(dir.path());
        s.mode = Mode::Video {
            max_height: Some(720),
            container: Container::Mkv,
        };
        s.organize = false;
        let specs = vec![
            JobSpec::new("Ron de vinola"),
            JobSpec::new("https://www.youtube.com/watch?v=zzzzzzzzzzz"),
        ];
        let (events, _) = run(fake, s, Archive::disabled(), specs);
        assert!(events.iter().any(|e| matches!(e, Event::Done { path, .. } if path.ends_with("Uploader - Ron de vinola.mkv"))));
        assert!(events
            .iter()
            .any(|e| matches!(e, Event::Failed { error, .. } if error == "Video unavailable")));
    }

    #[test]
    fn labels_before_resolution() {
        assert_eq!(JobSpec::new("ytsearch1:lofi").label(), "search: lofi");
        let spec = JobSpec {
            artist: Some("A".into()),
            title: Some("T".into()),
            ..JobSpec::new("x")
        };
        assert_eq!(spec.label(), "A - T");
    }
}
