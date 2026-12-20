//! TUI state: rows built from engine events, plus key handling. No terminal I/O.

use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::engine::{Event, JobId, JobSpec, Tally};
use crate::extractor::Stage;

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
}

impl Status {
    pub fn is_finished(&self) -> bool {
        matches!(
            self,
            Status::Expanded | Status::Planned | Status::Done | Status::Skipped | Status::Failed
        )
    }

    pub fn is_active(&self) -> bool {
        matches!(
            self,
            Status::Resolving | Status::Downloading | Status::Processing(_) | Status::Retrying(_)
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub id: JobId,
    pub spec: JobSpec,
    pub label: String,
    pub status: Status,
    pub fraction: Option<f64>,
    pub speed: Option<f64>,
    pub eta: Option<u64>,
    /// Destination path, skip reason or error.
    pub detail: String,
}

/// What the run loop should do after a key press.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    None,
    Quit,
    Submit(JobSpec),
}

#[derive(Debug, Default)]
pub struct App {
    pub rows: Vec<Row>,
    index: HashMap<JobId, usize>,
    pub selected: usize,
    /// Text being typed in the "add" box, when open.
    pub input: Option<String>,
    pub tally: Tally,
    pub folder: Option<String>,
    pub output_dir: String,
    pub quit_pending: bool,
}

impl App {
    pub fn new(output_dir: String, folder: Option<String>) -> Self {
        Self {
            output_dir,
            folder,
            ..Default::default()
        }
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

    pub fn selected_row(&self) -> Option<&Row> {
        self.rows.get(self.selected)
    }

    pub fn apply(&mut self, event: Event) {
        self.tally.observe(&event);
        let id = event.id();
        if let Event::Queued { label, spec, .. } = &event {
            self.index.insert(id, self.rows.len());
            self.rows.push(Row {
                id,
                spec: spec.clone(),
                label: label.clone(),
                status: Status::Queued,
                fraction: None,
                speed: None,
                eta: None,
                detail: String::new(),
            });
            return;
        }
        let Some(row) = self.index.get(&id).and_then(|&i| self.rows.get_mut(i)) else {
            return;
        };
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

    pub fn handle_key(&mut self, key: KeyEvent) -> Action {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            return Action::Quit;
        }
        if let Some(input) = self.input.as_mut() {
            match key.code {
                KeyCode::Esc => self.input = None,
                KeyCode::Enter => {
                    let text = input.trim().to_string();
                    self.input = None;
                    if !text.is_empty() {
                        return Action::Submit(crate::cli::job_for_input(
                            &text,
                            &crate::cli::DownloadOpts::default(),
                        ))
                        .with_folder(self.folder.clone());
                    }
                }
                KeyCode::Backspace => {
                    input.pop();
                }
                KeyCode::Char(c) => input.push(c),
                _ => {}
            }
            return Action::None;
        }
        let was_pending = std::mem::take(&mut self.quit_pending);
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => {
                if self.active() + self.waiting() == 0 || was_pending {
                    return Action::Quit;
                }
                self.quit_pending = true;
            }
            KeyCode::Char('a') | KeyCode::Char('i') | KeyCode::Char('/') => {
                self.input = Some(String::new());
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.selected + 1 < self.rows.len() {
                    self.selected += 1;
                }
            }
            KeyCode::Up | KeyCode::Char('k') => self.selected = self.selected.saturating_sub(1),
            KeyCode::Home | KeyCode::Char('g') => self.selected = 0,
            KeyCode::End | KeyCode::Char('G') => self.selected = self.rows.len().saturating_sub(1),
            KeyCode::Char('r') => {
                if let Some(row) = self.selected_row().filter(|r| r.status == Status::Failed) {
                    return Action::Submit(row.spec.clone());
                }
            }
            KeyCode::Char('c') => self.clear_finished(),
            _ => {}
        }
        Action::None
    }

    /// Removes finished rows (done, skipped, expanded, planned).
    pub fn clear_finished(&mut self) {
        self.rows
            .retain(|r| !r.status.is_finished() || r.status == Status::Failed);
        self.index = self
            .rows
            .iter()
            .enumerate()
            .map(|(i, r)| (r.id, i))
            .collect();
        self.selected = self.selected.min(self.rows.len().saturating_sub(1));
    }
}

impl Action {
    fn with_folder(self, folder: Option<String>) -> Self {
        match self {
            Action::Submit(mut spec) => {
                if spec.folder.is_none() {
                    spec.folder = folder;
                }
                Action::Submit(spec)
            }
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extractor::Progress;
    use std::path::PathBuf;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn queued(app: &mut App, id: JobId, target: &str) {
        let spec = JobSpec::new(target);
        app.apply(Event::Queued {
            id,
            label: spec.label(),
            spec,
        });
    }

    #[test]
    fn rows_follow_the_job_lifecycle() {
        let mut app = App::new("/out".into(), None);
        queued(&mut app, 1, "https://youtu.be/aqz-KE-bpKQ");
        assert_eq!(app.waiting(), 1);
        app.apply(Event::Started { id: 1 });
        app.apply(Event::Resolved {
            id: 1,
            title: "Blender - Big Buck Bunny".into(),
            path: PathBuf::from("/out/b.mp4"),
        });
        app.apply(Event::Progress {
            id: 1,
            progress: Progress {
                stage: Stage::Downloading,
                downloaded: Some(50),
                total: Some(100),
                speed: Some(10.0),
                eta: Some(5),
            },
        });
        let row = &app.rows[0];
        assert_eq!(row.status, Status::Downloading);
        assert_eq!(row.fraction, Some(0.5));
        assert_eq!(row.label, "Blender - Big Buck Bunny");
        assert_eq!(app.active(), 1);

        app.apply(Event::Done {
            id: 1,
            path: PathBuf::from("/out/b.mp4"),
        });
        assert_eq!(app.rows[0].status, Status::Done);
        assert_eq!(app.tally.done, 1);
        assert!(app.tally.all_finished());
    }

    #[test]
    fn unknown_ids_are_ignored() {
        let mut app = App::default();
        app.apply(Event::Started { id: 42 });
        assert!(app.rows.is_empty());
    }

    #[test]
    fn typing_a_url_submits_a_job() {
        let mut app = App::new("/out".into(), Some("Mix".into()));
        assert_eq!(app.handle_key(key(KeyCode::Char('a'))), Action::None);
        for c in "lofi beats".chars() {
            app.handle_key(key(KeyCode::Char(c)));
        }
        app.handle_key(key(KeyCode::Backspace));
        let action = app.handle_key(key(KeyCode::Enter));
        let Action::Submit(spec) = action else {
            panic!("expected submit")
        };
        assert_eq!(spec.target, "ytsearch1:lofi beat");
        assert_eq!(spec.folder.as_deref(), Some("Mix"));
        assert!(app.input.is_none());
    }

    #[test]
    fn quitting_with_active_work_needs_confirmation() {
        let mut app = App::default();
        assert_eq!(app.handle_key(key(KeyCode::Char('q'))), Action::Quit);
        queued(&mut app, 1, "x");
        assert_eq!(app.handle_key(key(KeyCode::Char('q'))), Action::None);
        assert!(app.quit_pending);
        assert_eq!(app.handle_key(key(KeyCode::Char('q'))), Action::Quit);
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(app.handle_key(ctrl_c), Action::Quit);
    }

    #[test]
    fn retry_requeues_failed_rows_and_clear_keeps_failures() {
        let mut app = App::default();
        queued(&mut app, 1, "https://youtu.be/aqz-KE-bpKQ");
        queued(&mut app, 2, "https://youtu.be/l2_uuh5u_68");
        app.apply(Event::Failed {
            id: 1,
            error: "HTTP Error 403".into(),
        });
        app.apply(Event::Skipped {
            id: 2,
            reason: "already in archive".into(),
        });
        let Action::Submit(spec) = app.handle_key(key(KeyCode::Char('r'))) else {
            panic!("expected retry")
        };
        assert_eq!(spec.target, "https://youtu.be/aqz-KE-bpKQ");
        app.handle_key(key(KeyCode::Char('c')));
        assert_eq!(app.rows.len(), 1);
        assert_eq!(app.rows[0].status, Status::Failed);
        app.apply(Event::Failed {
            id: 1,
            error: "again".into(),
        });
        assert_eq!(app.rows[0].detail, "again");
    }

    #[test]
    fn navigation_stays_in_bounds() {
        let mut app = App::default();
        for id in 1..=3 {
            queued(&mut app, id, "x");
        }
        app.handle_key(key(KeyCode::Char('k')));
        assert_eq!(app.selected, 0);
        app.handle_key(key(KeyCode::Char('G')));
        assert_eq!(app.selected, 2);
        app.handle_key(key(KeyCode::Down));
        assert_eq!(app.selected, 2);
        app.handle_key(key(KeyCode::Char('g')));
        assert_eq!(app.selected, 0);
    }
}
