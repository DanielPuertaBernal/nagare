//! Terminal progress for `get` and `import`: one bar per active download.

use std::collections::HashMap;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use indicatif::{MultiProgress, ProgressBar, ProgressStyle};

use crate::engine::{Event, JobId, Tally};
use crate::extractor::Stage;
use crate::humanize;

/// Consumes engine events until every queued job finished.
pub fn render(events: &Receiver<Event>) -> Tally {
    let multi = MultiProgress::new();
    let style = ProgressStyle::with_template(
        "{spinner:.blue} {msg:48!} [{bar:24.cyan/blue}] {percent:>3}% {prefix}",
    )
    .expect("valid template")
    .progress_chars("━╸ ");
    let mut labels: HashMap<JobId, String> = HashMap::new();
    let mut bars: HashMap<JobId, ProgressBar> = HashMap::new();
    let mut tally = Tally::default();
    let say = |line: String| multi.suspend(|| eprintln!("{line}"));

    while let Ok(event) = events.recv() {
        tally.observe(&event);
        let id = event.id();
        match &event {
            Event::Queued { label, .. } => {
                labels.insert(id, label.clone());
            }
            Event::Started { .. } => {
                let bar = multi.add(ProgressBar::new(100));
                bar.set_style(style.clone());
                bar.set_message(labels.get(&id).cloned().unwrap_or_default());
                bar.set_prefix("resolving");
                bar.enable_steady_tick(Duration::from_millis(120));
                bars.insert(id, bar);
            }
            Event::Resolved { title, .. } => {
                labels.insert(id, title.clone());
                if let Some(bar) = bars.get(&id) {
                    bar.set_message(title.clone());
                    bar.set_prefix("starting");
                }
            }
            Event::Progress { progress, .. } => {
                if let Some(bar) = bars.get(&id) {
                    match &progress.stage {
                        Stage::Downloading => {
                            if let Some(f) = progress.fraction() {
                                bar.set_position((f * 100.0) as u64);
                            }
                            bar.set_prefix(format!(
                                "{} eta {}",
                                humanize::speed(progress.speed),
                                humanize::duration(progress.eta)
                            ));
                        }
                        Stage::Processing(step) => {
                            bar.set_position(100);
                            bar.set_prefix(step.clone());
                        }
                    }
                }
            }
            Event::Retrying { attempt, error, .. } => {
                say(format!(
                    "↻ {} — retry {attempt}: {error}",
                    label(&labels, id)
                ));
            }
            Event::Expanded { title, count, .. } => {
                say(format!("≡ {title}: {count} items queued"));
            }
            Event::Skipped { reason, .. } => {
                say(format!("↷ {} — {reason}", label(&labels, id)));
            }
            Event::Planned { path, .. } => say(format!("→ {}", path.display())),
            Event::Done { path, .. } => say(format!("✓ {}", path.display())),
            Event::Failed { error, .. } => {
                say(format!("✗ {} — {error}", label(&labels, id)));
            }
        }
        if event.is_terminal() {
            if let Some(bar) = bars.remove(&id) {
                bar.finish_and_clear();
            }
        }
        if tally.all_finished() {
            break;
        }
    }
    tally
}

fn label(labels: &HashMap<JobId, String>, id: JobId) -> String {
    labels.get(&id).cloned().unwrap_or_else(|| format!("#{id}"))
}
