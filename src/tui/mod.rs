//! `nagare tui`: interactive queue with live progress (ratatui, Tokyo Night).

mod app;
mod theme;
mod view;

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use crossterm::event::{self, Event as TermEvent, KeyEventKind};

use crate::archive::Archive;
use crate::engine::{Engine, JobSpec, Settings};
use crate::extractor::Extractor;
use app::{Action, App};

pub fn run(
    extractor: Arc<dyn Extractor>,
    archive: Arc<Archive>,
    settings: Settings,
    workers: usize,
    jobs: Vec<JobSpec>,
    folder: Option<String>,
) -> Result<()> {
    let output_dir = settings.output_dir.display().to_string();
    let (engine, events) = Engine::start(extractor, archive, settings, workers);
    for job in jobs {
        engine.submit(job);
    }
    let mut app = App::new(output_dir, folder);
    let mut terminal = ratatui::init();
    let result = (|| -> Result<()> {
        loop {
            while let Ok(event) = events.try_recv() {
                app.apply(event);
            }
            terminal.draw(|frame| view::draw(frame, &app))?;
            if !event::poll(Duration::from_millis(100))? {
                continue;
            }
            if let TermEvent::Key(key) = event::read()? {
                if key.kind != KeyEventKind::Press {
                    continue;
                }
                match app.handle_key(key) {
                    Action::Quit => return Ok(()),
                    Action::Submit(spec) => {
                        engine.submit(spec);
                    }
                    Action::None => {}
                }
            }
        }
    })();
    ratatui::restore();
    engine.cancel();
    result
}
