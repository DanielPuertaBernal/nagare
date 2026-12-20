//! Terminal progress for `get` and `import`: one bar per active download.

use std::collections::{BTreeMap, HashMap};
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
    let mut in_order = InOrder::default();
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
            _ => {}
        }
        if let Some(line) = finished_line(&event, &labels) {
            for line in in_order.finish(id, line) {
                say(line);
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
    for line in in_order.drain() {
        say(line);
    }
    tally
}

/// The line printed when a job finishes; `None` for non-terminal events.
fn finished_line(event: &Event, labels: &HashMap<JobId, String>) -> Option<String> {
    let id = event.id();
    Some(match event {
        Event::Expanded { title, count, .. } => format!("≡ {title}: {count} items queued"),
        Event::Skipped { reason, .. } => format!("↷ {} — {reason}", label(labels, id)),
        Event::Planned { path, .. } => format!("→ {}", path.display()),
        Event::Done { path, .. } => format!("✓ {}", path.display()),
        Event::Failed { error, .. } => format!("✗ {} — {error}", label(labels, id)),
        _ => return None,
    })
}

/// Holds finished-job lines so they print in queue order even though jobs
/// finish in any order. The engine numbers jobs 1, 2, 3... as they are queued.
#[derive(Debug)]
struct InOrder {
    next: JobId,
    waiting: BTreeMap<JobId, String>,
}

impl Default for InOrder {
    fn default() -> Self {
        Self {
            next: 1,
            waiting: BTreeMap::new(),
        }
    }
}

impl InOrder {
    /// Records job `id`'s line and returns every line now ready, in order.
    fn finish(&mut self, id: JobId, line: String) -> Vec<String> {
        self.waiting.insert(id, line);
        let mut ready = Vec::new();
        while let Some(line) = self.waiting.remove(&self.next) {
            ready.push(line);
            self.next += 1;
        }
        ready
    }

    /// Whatever is still held, in order.
    fn drain(&mut self) -> Vec<String> {
        std::mem::take(&mut self.waiting).into_values().collect()
    }
}

fn label(labels: &HashMap<JobId, String>, id: JobId) -> String {
    labels.get(&id).cloned().unwrap_or_else(|| format!("#{id}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn finished_lines_print_in_queue_order() {
        let mut order = InOrder::default();
        assert!(order.finish(3, "three".into()).is_empty());
        assert!(order.finish(2, "two".into()).is_empty());
        assert_eq!(
            order.finish(1, "one".into()),
            lines(&["one", "two", "three"])
        );
        assert_eq!(order.finish(4, "four".into()), lines(&["four"]));
        assert!(order.finish(6, "six".into()).is_empty());
        assert_eq!(order.drain(), lines(&["six"]));
    }
}
