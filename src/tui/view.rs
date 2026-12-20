//! Drawing the TUI.

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Cell, Clear, Paragraph, Row as TableRow, Table, TableState,
};
use ratatui::Frame;

use super::app::{App, Row, Status};
use super::theme::*;
use crate::humanize;

const BAR_WIDTH: usize = 20;

pub fn draw(frame: &mut Frame, app: &App) {
    let area = frame.area();
    frame.render_widget(Block::default().style(Style::default().bg(BG).fg(FG)), area);
    let [header, body, detail, footer] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(3),
        Constraint::Length(3),
        Constraint::Length(1),
    ])
    .areas(area);
    draw_header(frame, app, header);
    draw_queue(frame, app, body);
    draw_detail(frame, app, detail);
    draw_footer(frame, app, footer);
    if app.input.is_some() {
        draw_input(frame, app, area);
    }
}

fn block(title: &str) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(MUTED))
        .title(Span::styled(
            format!(" {title} "),
            Style::default().fg(PURPLE).add_modifier(Modifier::BOLD),
        ))
        .style(Style::default().bg(BG).fg(FG))
}

fn draw_header(frame: &mut Frame, app: &App, area: Rect) {
    let t = &app.tally;
    let stat = |n: usize, label: &str, color| {
        vec![
            Span::styled(
                n.to_string(),
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!(" {label}  "), Style::default().fg(MUTED)),
        ]
    };
    let mut spans = Vec::new();
    spans.extend(stat(app.active(), "active", BLUE));
    spans.extend(stat(app.waiting(), "queued", PURPLE));
    spans.extend(stat(t.done, "done", GREEN));
    spans.extend(stat(t.skipped, "skipped", YELLOW));
    spans.extend(stat(t.failed, "failed", RED));
    spans.push(Span::styled("→ ", Style::default().fg(MUTED)));
    spans.push(Span::styled(
        app.output_dir.clone(),
        Style::default().fg(FG),
    ));
    frame.render_widget(
        Paragraph::new(Line::from(spans)).block(block("流れ Nagare")),
        area,
    );
}

fn status_cell(status: &Status) -> (String, ratatui::style::Color) {
    match status {
        Status::Queued => ("· queued".into(), MUTED),
        Status::Resolving => ("◌ resolving".into(), BLUE),
        Status::Downloading => ("↓ downloading".into(), BLUE),
        Status::Processing(step) => (format!("⚙ {step}"), PURPLE),
        Status::Retrying(n) => (format!("↻ retry {n}"), YELLOW),
        Status::Expanded => ("≡ playlist".into(), PURPLE),
        Status::Planned => ("→ planned".into(), PURPLE),
        Status::Done => ("✓ done".into(), GREEN),
        Status::Skipped => ("↷ skipped".into(), YELLOW),
        Status::Failed => ("✗ failed".into(), RED),
    }
}

/// Text progress bar, e.g. `━━━━━━╸─────────`.
pub fn bar(fraction: Option<f64>, width: usize) -> String {
    let Some(f) = fraction else {
        return "─".repeat(width);
    };
    let filled = ((f.clamp(0.0, 1.0)) * width as f64).round() as usize;
    let mut s = "━".repeat(filled);
    if filled < width {
        s.push('╸');
        s.push_str(&"─".repeat(width - filled - 1));
    }
    s
}

fn table_row(row: &Row) -> TableRow<'static> {
    let (status, color) = status_cell(&row.status);
    let bar_color = match row.status {
        Status::Done => GREEN,
        Status::Failed => RED,
        _ => BLUE,
    };
    let percent = row
        .fraction
        .map(|f| format!("{:>3.0}%", f * 100.0))
        .unwrap_or_default();
    let (speed, eta) = if row.status == Status::Downloading {
        (humanize::speed(row.speed), humanize::duration(row.eta))
    } else {
        (String::new(), String::new())
    };
    TableRow::new(vec![
        Cell::from(Span::styled(status, Style::default().fg(color))),
        Cell::from(row.label.clone()),
        Cell::from(Span::styled(
            bar(row.fraction, BAR_WIDTH),
            Style::default().fg(bar_color),
        )),
        Cell::from(percent),
        Cell::from(Span::styled(speed, Style::default().fg(MUTED))),
        Cell::from(Span::styled(eta, Style::default().fg(MUTED))),
    ])
}

fn draw_queue(frame: &mut Frame, app: &App, area: Rect) {
    let header = TableRow::new(["status", "title", "progress", "", "speed", "eta"])
        .style(Style::default().fg(BLUE).add_modifier(Modifier::BOLD));
    let rows: Vec<_> = app.rows.iter().map(table_row).collect();
    let table = Table::new(
        rows,
        [
            Constraint::Length(16),
            Constraint::Min(20),
            Constraint::Length(BAR_WIDTH as u16),
            Constraint::Length(4),
            Constraint::Length(11),
            Constraint::Length(7),
        ],
    )
    .header(header)
    .block(block(&format!("Queue ({})", app.rows.len())))
    .row_highlight_style(Style::default().bg(HIGHLIGHT).add_modifier(Modifier::BOLD))
    .highlight_symbol("▌");
    let mut state = TableState::default();
    if !app.rows.is_empty() {
        state.select(Some(app.selected));
    }
    frame.render_stateful_widget(table, area, &mut state);
}

fn draw_detail(frame: &mut Frame, app: &App, area: Rect) {
    let text = match app.selected_row() {
        Some(row) => {
            let color = if row.status == Status::Failed {
                RED
            } else {
                FG
            };
            Line::from(vec![
                Span::styled(format!("#{} ", row.id), Style::default().fg(MUTED)),
                Span::styled(row.detail.clone(), Style::default().fg(color)),
            ])
        }
        None => Line::from(Span::styled(
            "Press a to add a URL, playlist, channel or search.",
            Style::default().fg(MUTED),
        )),
    };
    frame.render_widget(Paragraph::new(text).block(block("Details")), area);
}

fn draw_footer(frame: &mut Frame, app: &App, area: Rect) {
    let keys: &[(&str, &str)] = if app.quit_pending {
        &[
            ("q", "quit and cancel downloads"),
            ("any key", "keep going"),
        ]
    } else {
        &[
            ("a", "add"),
            ("j/k", "move"),
            ("r", "retry failed"),
            ("c", "clear finished"),
            ("q", "quit"),
        ]
    };
    let mut spans = Vec::new();
    for (key, label) in keys {
        spans.push(Span::styled(
            format!(" {key} "),
            Style::default()
                .fg(BG)
                .bg(if app.quit_pending { RED } else { BLUE }),
        ));
        spans.push(Span::styled(
            format!(" {label}  "),
            Style::default().fg(MUTED),
        ));
    }
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::default().bg(BG)),
        area,
    );
}

fn draw_input(frame: &mut Frame, app: &App, area: Rect) {
    let width = area.width.saturating_sub(8).min(90);
    let popup = Rect {
        x: area.x + (area.width.saturating_sub(width)) / 2,
        y: area.y + area.height / 3,
        width,
        height: 3,
    };
    let text = format!("{}▏", app.input.as_deref().unwrap_or(""));
    frame.render_widget(Clear, popup);
    frame.render_widget(
        Paragraph::new(text)
            .style(Style::default().fg(FG).bg(BG))
            .block(
                block("Add URL, playlist, channel or search — Enter to queue, Esc to cancel")
                    .border_style(Style::default().fg(BLUE)),
            ),
        popup,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Event, JobSpec};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    #[test]
    fn bars_fill_proportionally() {
        assert_eq!(bar(None, 4), "────");
        assert_eq!(bar(Some(0.0), 4), "╸───");
        assert_eq!(bar(Some(0.5), 4), "━━╸─");
        assert_eq!(bar(Some(1.0), 4), "━━━━");
        assert_eq!(bar(Some(7.0), 4), "━━━━");
    }

    fn render(app: &App) -> String {
        let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
        terminal.draw(|f| draw(f, app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        buffer
            .content()
            .chunks(100)
            .map(|line| line.iter().map(|c| c.symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn renders_queue_with_theme() {
        let mut app = App::new("/home/me/Nagare".into(), None);
        let spec = JobSpec::new("https://youtu.be/aqz-KE-bpKQ");
        app.apply(Event::Queued {
            id: 1,
            label: "Big Buck Bunny".into(),
            spec,
        });
        app.apply(Event::Failed {
            id: 1,
            error: "Private video".into(),
        });
        let screen = render(&app);
        assert!(screen.contains("Nagare"));
        assert!(screen.contains("Big Buck Bunny"));
        assert!(screen.contains("failed"));
        assert!(screen.contains("Private video"));

        let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
        terminal.draw(|f| draw(f, &app)).unwrap();
        let cell = &terminal.backend().buffer()[(0, 0)];
        assert_eq!(cell.bg, BG);
    }

    #[test]
    fn renders_input_popup_and_empty_state() {
        let mut app = App::new("/out".into(), None);
        let screen = render(&app);
        assert!(screen.contains("Press a to add"));
        app.input = Some("lofi".into());
        let screen = render(&app);
        assert!(screen.contains("lofi"));
    }

    #[test]
    fn survives_tiny_terminals() {
        let app = App::default();
        let mut terminal = Terminal::new(TestBackend::new(10, 4)).unwrap();
        terminal.draw(|f| draw(f, &app)).unwrap();
    }
}
