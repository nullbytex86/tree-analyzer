//! Rendering for the TUI. Every screen has its own layout; shared widgets
//! (cards, panels, gradient bars, treemap) live at the bottom.

use std::sync::atomic::Ordering;

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Clear, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState,
    Sparkline, Wrap,
};

use super::{App, Screen};
use crate::cli::format_bytes;
use crate::model::{CleanupAdvice, EntryKind, Risk};
use crate::platform::display_path;
use crate::scanner::available_parallelism;
use crate::store::IndexedChild;

const ACCENT: Color = Color::Rgb(94, 234, 212);
const ACCENT2: Color = Color::Rgb(129, 140, 248);
const TEXT: Color = Color::Rgb(220, 224, 240);
const MUTED: Color = Color::Rgb(125, 132, 158);
const DIM: Color = Color::Rgb(62, 68, 92);
const SEL_BG: Color = Color::Rgb(34, 40, 68);
const OK: Color = Color::Rgb(74, 222, 128);
const WARN: Color = Color::Rgb(250, 204, 21);
const BAD: Color = Color::Rgb(248, 113, 113);
const INK: Color = Color::Rgb(14, 17, 30);

const TABS: [&str; 6] = [
    "Home",
    "Explorer",
    "Cleanup",
    "Duplicates",
    "History",
    "Settings",
];
const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const TILES: [(u8, u8, u8); 8] = [
    (37, 99, 125),
    (88, 80, 160),
    (30, 120, 100),
    (150, 90, 50),
    (135, 60, 100),
    (60, 110, 60),
    (60, 90, 150),
    (140, 70, 70),
];

pub(super) fn draw(frame: &mut Frame<'_>, app: &App) {
    app.hit.set((0, 0, 0));
    app.tab_hits.set([(0, 0); 6]);
    let area = frame.area();
    if app.screen == Screen::Welcome {
        draw_welcome(frame, area, app);
        return;
    }
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(2),
        ])
        .split(area);
    draw_tabs(frame, rows[0], app);
    let body = rows[1];
    match app.screen {
        Screen::Welcome => {}
        Screen::Menu => draw_home(frame, body, app),
        Screen::Drives => draw_drives(frame, body, app),
        Screen::DirectoryPicker => draw_picker(frame, body, app),
        Screen::PathInput => draw_path_input(frame, body, app),
        Screen::Scanning => draw_scanning(frame, body, app),
        Screen::Results => draw_results(frame, body, app),
        Screen::Cleanup => draw_cleanup(frame, body, app),
        Screen::ConfirmCleanup => {
            draw_cleanup(frame, body, app);
            let count = app.cleanup_selected.iter().filter(|s| **s).count();
            draw_dialog(
                frame,
                body,
                if app.settings.delete_permanently {
                    " DELETE PERMANENTLY? "
                } else {
                    " Move to system trash? "
                },
                &if app.settings.delete_permanently {
                    format!(
                        "PERMANENTLY DELETE {count} selected SAFE / LOW RISK item(s).\nThey do NOT go to the trash and cannot be recovered.\nEvery path is re-verified (identity, size, date, links) right before it is removed."
                    )
                } else {
                    format!(
                        "Move {count} selected SAFE / LOW RISK item(s) to the trash.\nEvery path is re-verified (identity, size, date, links) right before it moves.\nNothing is permanently deleted."
                    )
                },
                WARN,
                app.settings.ascii,
            );
        }
        Screen::Duplicates => draw_duplicates(frame, body, app),
        Screen::CleanupDone => {
            draw_cleanup(frame, body, app);
            draw_dialog(
                frame,
                body,
                " Cleanup finished ",
                app.notice.as_deref().unwrap_or("Done."),
                OK,
                app.settings.ascii,
            );
        }
        Screen::ConfirmDuplicate => {
            draw_duplicates(frame, body, app);
            let message = app
                .duplicate_report
                .as_ref()
                .and_then(|r| r.groups.get(app.duplicate_group))
                .and_then(|g| g.paths.get(app.duplicate_path))
                .map(|p| {
                    format!(
                        "{}\n{}\nIts BLAKE3 content is verified again first.",
                        if app.settings.delete_permanently {
                            "PERMANENTLY DELETE this copy (no trash)?"
                        } else {
                            "Move this copy to the system trash?"
                        },
                        display_path(p)
                    )
                })
                .unwrap_or_else(|| "No copy selected.".to_owned());
            draw_dialog(
                frame,
                body,
                if app.settings.delete_permanently {
                    " Delete this copy? "
                } else {
                    " Trash this copy? "
                },
                &message,
                WARN,
                app.settings.ascii,
            );
        }
        Screen::History => draw_history(frame, body, app),
        Screen::Settings => draw_settings(frame, body, app),
    }
    draw_footer(frame, rows[2], app);
}

// ---------------------------------------------------------------- chrome

fn tab_index(screen: Screen) -> usize {
    match screen {
        Screen::Welcome | Screen::Menu => 0,
        Screen::Drives
        | Screen::DirectoryPicker
        | Screen::PathInput
        | Screen::Scanning
        | Screen::Results => 1,
        Screen::Cleanup | Screen::ConfirmCleanup | Screen::CleanupDone => 2,
        Screen::Duplicates | Screen::ConfirmDuplicate => 3,
        Screen::History => 4,
        Screen::Settings => 5,
    }
}

fn draw_tabs(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let active = tab_index(app.screen);
    let mut spans = vec![
        Span::styled(
            " TREE ANALYZER ",
            Style::default()
                .fg(INK)
                .bg(ACCENT)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
    ];
    // Remember where each tab sits so a click on the top row can switch to it.
    let mut hits = [(0u16, 0u16); 6];
    let mut x = area.x + 15 + 2;
    for (index, name) in TABS.iter().enumerate() {
        let width = name.len() as u16 + 2;
        hits[index] = (x, x + width);
        x += width;
    }
    app.tab_hits.set(hits);
    for (index, name) in TABS.iter().enumerate() {
        if index == active {
            spans.push(Span::styled(
                format!(" {name} "),
                Style::default()
                    .fg(INK)
                    .bg(ACCENT2)
                    .add_modifier(Modifier::BOLD),
            ));
        } else {
            spans.push(Span::styled(
                format!(" {name} "),
                Style::default().fg(MUTED),
            ));
        }
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
    frame.render_widget(
        Paragraph::new(Span::styled(
            format!("v{} ", env!("CARGO_PKG_VERSION")),
            Style::default().fg(DIM),
        ))
        .alignment(Alignment::Right),
        area,
    );
}

fn hints(screen: Screen) -> &'static [(&'static str, &'static str)] {
    match screen {
        Screen::Welcome => &[("any key", "continue")],
        Screen::Menu => &[("↑/↓", "move"), ("Enter", "open"), ("Esc", "quit")],
        Screen::Drives => &[("↑/↓", "select"), ("Enter", "scan"), ("Esc", "back")],
        Screen::DirectoryPicker => &[
            ("↑/↓", "select"),
            ("Enter", "open"),
            ("Bksp", "parent"),
            ("S", "scan here"),
            ("P", "type path"),
            ("Esc", "back"),
        ],
        Screen::PathInput => &[("Enter", "scan"), ("Esc", "cancel")],
        Screen::Scanning => &[("Esc", "cancel scan")],
        Screen::Results => &[
            ("↑/↓", "select"),
            ("Enter", "open"),
            ("Bksp", "parent"),
            ("/", "search"),
            ("S", "sort"),
            ("O", "reveal"),
            ("Esc", "back"),
        ],
        Screen::Cleanup => &[
            ("↑/↓", "select"),
            ("Space", "toggle"),
            ("A", "all eligible"),
            ("R", "rescan"),
            ("S", "sort"),
            ("PgUp/Dn", "page"),
            ("Enter", "apply…"),
            ("O", "reveal"),
            ("Esc", "back"),
        ],
        Screen::ConfirmCleanup | Screen::ConfirmDuplicate => {
            &[("Y", "confirm"), ("any other key", "cancel")]
        }
        Screen::CleanupDone => &[("any key", "close")],
        Screen::Duplicates => &[
            ("↑/↓", "copy"),
            ("←/→", "group"),
            ("Enter", "trash copy…"),
            ("O", "reveal"),
            ("Esc", "back"),
        ],
        Screen::History => &[("Esc", "back")],
        Screen::Settings => &[
            ("+/-", "threads"),
            ("A", "ASCII"),
            ("R", "saver"),
            ("Enter", "back"),
        ],
    }
}

fn draw_footer(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1)])
        .split(area);
    let dot = if app.settings.ascii { "*" } else { "●" };
    let status = trunc(&app.status, usize::from(rows[0].width).saturating_sub(3));
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(format!(" {dot} "), Style::default().fg(ACCENT)),
            Span::styled(status, Style::default().fg(MUTED)),
        ])),
        rows[0],
    );
    let mut spans = vec![Span::raw(" ")];
    for (key, label) in hints(app.screen) {
        spans.push(Span::styled(
            (*key).to_owned(),
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            format!(" {label}   "),
            Style::default().fg(MUTED),
        ));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), rows[1]);
}

// --------------------------------------------------------------- welcome

fn draw_welcome(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let ascii = app.settings.ascii;
    let elapsed = app.welcome_started.elapsed().as_millis() as f64;
    let logo = [
        "  _______ _____  ______ ______",
        " |__   __|  __ \\|  ____|  ____|",
        "    | |  | |__) | |__  | |__   ",
        "    | |  |  _  /|  __| |  __|  ",
        "    | |  | | \\ \\| |____| |____ ",
        "    |_|  |_|  \\_\\______|______|",
    ];
    let mut lines: Vec<Line<'static>> = logo
        .iter()
        .enumerate()
        .map(|(row, text)| {
            let t = row as f64 / (logo.len() - 1) as f64;
            Line::from(Span::styled(
                (*text).to_owned(),
                Style::default()
                    .fg(mix(ACCENT, ACCENT2, t))
                    .add_modifier(Modifier::BOLD),
            ))
        })
        .collect();
    lines.push(Line::from(Span::styled(
        "A N A L Y Z E R",
        Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
    )));
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "TREE ANALYZER · Know your storage. Reclaim your space.",
        Style::default().fg(MUTED),
    )));
    lines.push(Line::from(""));
    let width = 34usize;
    let head = ((elapsed / 45.0) as usize) % (width + 10);
    let (on, off) = if ascii { ('=', '-') } else { ('━', '─') };
    lines.push(Line::from(
        (0..width)
            .map(|i| {
                let d = head as i64 - i as i64;
                if (0..10).contains(&d) {
                    Span::styled(
                        on.to_string(),
                        Style::default().fg(mix(ACCENT2, ACCENT, 1.0 - d as f64 / 10.0)),
                    )
                } else {
                    Span::styled(off.to_string(), Style::default().fg(DIM))
                }
            })
            .collect::<Vec<_>>(),
    ));
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "Press any key to continue",
        Style::default().fg(MUTED),
    )));
    let height = lines.len() as u16;
    let rect = centered(area.width, height, area);
    frame.render_widget(Paragraph::new(lines).alignment(Alignment::Center), rect);
}

// ------------------------------------------------------------------ home

fn draw_home(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let ascii = app.settings.ascii;
    let wide = area.width >= 90;
    let (menu_area, side) = if wide {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(42), Constraint::Min(30)])
            .split(area);
        (cols[0], Some(cols[1]))
    } else {
        (area, None)
    };
    let items = [
        ("Scan drive", "pick a mounted drive"),
        ("Scan directory", "choose any folder"),
        ("Smart cleanup", "explained, safe suggestions"),
        ("Find duplicate files", "verified by BLAKE3"),
        ("Scan history", "past scans and actions"),
        ("Settings", "threads, ASCII, saver"),
        ("Exit", ""),
    ];
    let block = panel("Menu", ACCENT, ascii);
    let inner = block.inner(menu_area);
    frame.render_widget(block, menu_area);
    app.hit.set((inner.y, 2, 0));
    let mut lines = Vec::new();
    for (index, (label, hint)) in items.iter().enumerate() {
        let selected = index == app.menu_selection;
        let marker = if selected { "› " } else { "  " };
        let style = if selected {
            Style::default()
                .fg(ACCENT)
                .bg(SEL_BG)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(TEXT)
        };
        lines.push(Line::from(vec![
            Span::styled(format!(" {marker}{label:<22}"), style),
            Span::styled(
                format!(
                    "{:<width$}",
                    "",
                    width = usize::from(inner.width).saturating_sub(25)
                ),
                style,
            ),
        ]));
        lines.push(Line::from(Span::styled(
            format!("     {hint}"),
            Style::default().fg(MUTED),
        )));
    }
    let banner = match &app.update {
        crate::tui::UpdateState::Idle => None,
        crate::tui::UpdateState::Available(release) => Some((
            format!(" Update {} available - press Y to download", release.tag),
            WARN,
        )),
        crate::tui::UpdateState::Downloading(tag) => {
            Some((format!(" Downloading {tag} and verifying SHA-256..."), WARN))
        }
        crate::tui::UpdateState::Ready(path) => Some((
            format!(" Verified update saved: {}", path.display()),
            ACCENT2,
        )),
        crate::tui::UpdateState::Failed(error) => {
            Some((format!(" Update failed: {error}"), Color::Red))
        }
    };
    if let Some((text, color)) = banner {
        lines.push(Line::from(""));
        lines.push(Line::styled(text, Style::default().fg(color)));
    }
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);

    let Some(side) = side else { return };
    let parts = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length((app.drives.len().clamp(1, 4) as u16) * 2 + 2),
            Constraint::Length(6),
            Constraint::Length(6),
            Constraint::Length(6),
            Constraint::Min(0),
        ])
        .split(side);
    let block = panel("Storage · live", ACCENT2, ascii);
    let inner = block.inner(parts[0]);
    frame.render_widget(block, parts[0]);
    let mut lines = Vec::new();
    if app.drives.is_empty() {
        lines.push(Line::styled(
            "No drives detected.",
            Style::default().fg(MUTED),
        ));
    }
    for (name, mount, total, available, _) in app.drives.iter().take(usize::from(inner.height) / 2)
    {
        let used = total.saturating_sub(*available);
        let ratio = if *total == 0 {
            0.0
        } else {
            used as f64 / *total as f64
        };
        let mut spans = bar(
            ratio,
            usize::from(inner.width).saturating_sub(10),
            ascii,
            None,
        );
        spans.push(Span::styled(
            format!(" {:>3.0}%", ratio * 100.0),
            Style::default()
                .fg(gradient(ratio))
                .add_modifier(Modifier::BOLD),
        ));
        lines.push(Line::from(vec![
            Span::styled(
                name.clone(),
                Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(
                    "  {}  ·  {} used  ·  {} free",
                    display_path(mount),
                    format_bytes(u128::from(used)),
                    format_bytes(u128::from(*available))
                ),
                Style::default().fg(MUTED),
            ),
        ]));
        lines.push(Line::from(spans));
    }
    frame.render_widget(Paragraph::new(lines), inner);

    let block = panel("Last scan", ACCENT, ascii);
    let inner = block.inner(parts[1]);
    frame.render_widget(block, parts[1]);
    let lines = match &app.summary {
        Some(s) => vec![
            kv("Size", format_bytes(s.logical_bytes), ACCENT),
            kv("Files", group_digits(s.files), TEXT),
            kv("Folders", group_digits(s.directories), TEXT),
            kv(
                "Unreadable",
                group_digits(s.errors),
                if s.errors > 0 { WARN } else { MUTED },
            ),
        ],
        None => vec![
            Line::styled("No scan in this session yet.", Style::default().fg(MUTED)),
            Line::styled("Choose “Scan drive” to begin.", Style::default().fg(MUTED)),
        ],
    };
    frame.render_widget(Paragraph::new(lines), inner);

    draw_benchmark(frame, parts[2], app);

    let block = panel("Safety", OK, ascii);
    let inner = block.inner(parts[3]);
    frame.render_widget(block, parts[3]);
    let tick = if ascii { "+" } else { "✓" };
    let lines = [
        "Nothing is deleted automatically",
        "Items start unchecked; trash by default",
        "Everything is re-verified before acting",
        "Fully local: no network, no telemetry",
    ]
    .iter()
    .map(|t| {
        Line::from(vec![
            Span::styled(format!("{tick} "), Style::default().fg(OK)),
            Span::styled((*t).to_owned(), Style::default().fg(TEXT)),
        ])
    })
    .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(lines), inner);

    if parts[4].height >= 5 {
        let block = panel("Get started", ACCENT2, ascii);
        let inner = block.inner(parts[4]);
        frame.render_widget(block, parts[4]);
        let tips = [
            (
                "Scan directory",
                "index a folder, then browse it as a treemap",
            ),
            (
                "Smart cleanup",
                "explained, risk-rated suggestions, never automatic",
            ),
            ("Duplicates", "size, sample, then full BLAKE3 verification"),
        ];
        let lines = tips
            .iter()
            .map(|(k, v)| {
                Line::from(vec![
                    Span::styled(format!("{k:<16}"), Style::default().fg(ACCENT)),
                    Span::styled((*v).to_owned(), Style::default().fg(MUTED)),
                ])
            })
            .collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(lines), inner);
    }
}

fn rate_text(record: &crate::store::BenchRecord) -> String {
    format!(
        "{} entries/s",
        group_digits(record.entries_per_second() as u64)
    )
}

/// Local scan-speed measurements, compared across versions on the same folder.
fn draw_benchmark(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let version = env!("CARGO_PKG_VERSION");
    let block = panel("Benchmark", WARN, app.settings.ascii);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let bench = &app.bench;
    let muted = Style::default().fg(MUTED);
    let mut lines = Vec::new();
    match (&bench.current, &bench.baseline, &bench.other) {
        (Some(now), Some(before), _) => {
            lines.push(kv(
                &format!("v{version}"),
                format!(
                    "{}  ({} entries, {:.1}s)",
                    rate_text(now),
                    group_digits(now.entries),
                    now.millis as f64 / 1000.0
                ),
                ACCENT,
            ));
            lines.push(kv(
                &format!("v{}", before.version),
                format!("{}  (same folder)", rate_text(before)),
                MUTED,
            ));
            if let Some(change) = bench.improvement_percent() {
                let (word, color) = if change >= 1.0 {
                    ("faster", OK)
                } else if change <= -1.0 {
                    ("slower", BAD)
                } else {
                    ("about the same", MUTED)
                };
                lines.push(Line::from(vec![
                    Span::styled(
                        format!("{change:+.0}% "),
                        Style::default().fg(color).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(format!("{word} than v{}", before.version), muted),
                ]));
            }
        }
        (Some(now), None, other) => {
            lines.push(kv(
                &format!("v{version}"),
                format!(
                    "{}  ({} entries, {:.1}s)",
                    rate_text(now),
                    group_digits(now.entries),
                    now.millis as f64 / 1000.0
                ),
                ACCENT,
            ));
            if let Some(other) = other {
                lines.push(kv(&format!("v{}", other.version), rate_text(other), MUTED));
            }
            lines.push(Line::styled(
                "Rescan the same folder after an update to compare.",
                muted,
            ));
        }
        (None, _, Some(other)) => {
            lines.push(kv(
                &format!("v{}", other.version),
                format!("{} (last measured)", rate_text(other)),
                MUTED,
            ));
            lines.push(Line::styled(
                format!("Scan the same folder with v{version} to see the change."),
                muted,
            ));
        }
        _ => {
            lines.push(Line::styled(
                "Finish a scan (2,000+ entries) to measure speed.",
                muted,
            ));
            lines.push(Line::styled(
                "Results stay on this computer; nothing is uploaded.",
                muted,
            ));
        }
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

// ---------------------------------------------------------------- drives

fn draw_drives(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let ascii = app.settings.ascii;
    let wide = area.width >= 100;
    let cols = if wide {
        Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(50), Constraint::Length(34)])
            .split(area)
    } else {
        Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(10)])
            .split(area)
    };
    let block = panel("Choose a drive to scan", ACCENT, ascii);
    let inner = block.inner(cols[0]);
    frame.render_widget(block, cols[0]);
    let per = 3usize;
    let visible = (usize::from(inner.height) / per).max(1);
    let start = list_start(app, app.drives.len(), app.drive_selection, visible);
    app.hit.set((inner.y, per as u16, start));
    let mut lines = Vec::new();
    for (index, (name, mount, total, available, fs)) in
        app.drives.iter().enumerate().skip(start).take(visible)
    {
        let used = total.saturating_sub(*available);
        let ratio = if *total == 0 {
            0.0
        } else {
            used as f64 / *total as f64
        };
        let selected = index == app.drive_selection;
        let bg = if selected { SEL_BG } else { Color::Reset };
        let marker = if selected { "› " } else { "  " };
        lines.push(
            Line::from(vec![
                Span::styled(
                    format!("{marker}{name:<10}"),
                    Style::default()
                        .fg(if selected { ACCENT } else { TEXT })
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("{}  ·  {fs}", display_path(mount)),
                    Style::default().fg(MUTED),
                ),
            ])
            .style(Style::default().bg(bg)),
        );
        let mut spans = vec![Span::raw("  ")];
        spans.extend(bar(
            ratio,
            usize::from(inner.width).saturating_sub(44),
            ascii,
            None,
        ));
        spans.push(Span::styled(
            format!(" {:>3.0}%  ", ratio * 100.0),
            Style::default()
                .fg(gradient(ratio))
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            format!(
                "{} used · {} free",
                format_bytes(u128::from(used)),
                format_bytes(u128::from(*available))
            ),
            Style::default().fg(MUTED),
        ));
        lines.push(Line::from(spans).style(Style::default().bg(bg)));
        lines.push(Line::from(""));
    }
    if app.drives.is_empty() {
        lines.push(Line::styled(
            "No mounted filesystems found.",
            Style::default().fg(MUTED),
        ));
    }
    frame.render_widget(Paragraph::new(lines), inner);
    if !wide {
        return;
    }
    let block = panel("Selected drive", ACCENT2, ascii);
    let inner = block.inner(cols[1]);
    frame.render_widget(block, cols[1]);
    if let Some((name, mount, total, available, fs)) = app.drives.get(app.drive_selection) {
        let used = total.saturating_sub(*available);
        let ratio = if *total == 0 {
            0.0
        } else {
            used as f64 / *total as f64
        };
        let lines = vec![
            kv("Drive", name.clone(), ACCENT),
            kv("Mount", display_path(mount), TEXT),
            kv("Filesystem", fs.clone(), TEXT),
            Line::from(""),
            kv("Total", format_bytes(u128::from(*total)), TEXT),
            kv("Used", format_bytes(u128::from(used)), gradient(ratio)),
            kv("Free", format_bytes(u128::from(*available)), OK),
            Line::from(""),
            Line::styled("Enter starts a read-only scan.", Style::default().fg(MUTED)),
        ];
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
    }
}

// ---------------------------------------------------------------- picker

fn draw_picker(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let ascii = app.settings.ascii;
    let wide = area.width >= 90;
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(if wide {
            vec![Constraint::Min(40), Constraint::Length(32)]
        } else {
            vec![Constraint::Min(10)]
        })
        .split(area);
    let title = trunc_left(
        &display_path(&app.directory_picker_path),
        usize::from(cols[0].width).saturating_sub(8),
    );
    let block = panel(&title, ACCENT, ascii);
    let inner = block.inner(cols[0]);
    frame.render_widget(block, cols[0]);
    let visible = usize::from(inner.height).max(1);
    let start = list_start(
        app,
        app.directory_picker_entries.len(),
        app.directory_picker_selection,
        visible,
    );
    app.hit.set((inner.y, 1, start));
    let icon = if ascii { ">" } else { "▸" };
    let lines = app
        .directory_picker_entries
        .iter()
        .enumerate()
        .skip(start)
        .take(visible)
        .map(|(index, path)| {
            let name = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned();
            let selected = index == app.directory_picker_selection;
            let style = if selected {
                Style::default()
                    .fg(ACCENT)
                    .bg(SEL_BG)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(TEXT)
            };
            Line::from(vec![
                Span::styled(format!(" {} ", if selected { "›" } else { " " }), style),
                Span::styled(
                    format!("{icon} "),
                    Style::default()
                        .fg(ACCENT2)
                        .bg(if selected { SEL_BG } else { Color::Reset }),
                ),
                Span::styled(
                    format!("{name:<w$}", w = usize::from(inner.width).saturating_sub(6)),
                    style,
                ),
            ])
        })
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(lines), inner);
    if !wide {
        return;
    }
    let block = panel("This folder", ACCENT2, ascii);
    let inner = block.inner(cols[1]);
    frame.render_widget(block, cols[1]);
    let lines = vec![
        kv(
            "Folders",
            group_digits(app.directory_picker_entries.len() as u64),
            ACCENT,
        ),
        Line::styled(
            if app.directory_picker_truncated {
                "listing capped at 1,000"
            } else {
                "full listing"
            },
            Style::default().fg(MUTED),
        ),
        Line::from(""),
        Line::from(vec![
            Span::styled(
                "S ",
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            ),
            Span::styled("scan this folder", Style::default().fg(TEXT)),
        ]),
        Line::from(vec![
            Span::styled(
                "P ",
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            ),
            Span::styled("type a path", Style::default().fg(TEXT)),
        ]),
        Line::from(vec![
            Span::styled(
                "⏎ ",
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            ),
            Span::styled("open selected", Style::default().fg(TEXT)),
        ]),
    ];
    frame.render_widget(Paragraph::new(lines), inner);
}

fn draw_path_input(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let ascii = app.settings.ascii;
    let rect = centered(area.width.min(78), 9, area);
    let block = panel("Scan a folder by path", ACCENT, ascii);
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let blink = (app.welcome_started.elapsed().as_millis() / 500).is_multiple_of(2);
    let cursor = if blink { "█" } else { " " };
    let lines = vec![
        Line::styled("Directory path", Style::default().fg(MUTED)),
        Line::from(vec![
            Span::styled(" ", Style::default().bg(SEL_BG)),
            Span::styled(
                trunc_left(&app.path_input, usize::from(inner.width).saturating_sub(4)),
                Style::default().fg(TEXT).bg(SEL_BG),
            ),
            Span::styled(cursor, Style::default().fg(ACCENT).bg(SEL_BG)),
        ]),
        Line::from(""),
        Line::styled(
            "Use a native path. Links at the selected root are rejected.",
            Style::default().fg(MUTED),
        ),
    ];
    frame.render_widget(Paragraph::new(lines), inner);
}

// -------------------------------------------------------------- scanning

fn draw_scanning(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let ascii = app.settings.ascii;
    let elapsed = app.task_started.elapsed();
    let secs = elapsed.as_secs_f64().max(0.001);
    let rate = app.progress.files as f64 / secs;
    let parts = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(4),
            Constraint::Length(3),
            Constraint::Min(5),
            Constraint::Length(3),
        ])
        .split(area);
    cards(
        frame,
        parts[0],
        &[
            (
                "Files",
                group_digits(app.progress.files),
                "found".into(),
                ACCENT,
            ),
            (
                "Folders",
                group_digits(app.progress.directories),
                "visited".into(),
                ACCENT2,
            ),
            (
                "Size",
                format_bytes(app.progress.logical_bytes),
                "logical".into(),
                OK,
            ),
            (
                "Unreadable",
                group_digits(app.progress.errors),
                "skipped".into(),
                if app.progress.errors > 0 { WARN } else { MUTED },
            ),
            (
                "Speed",
                format!("{rate:.0}/s"),
                format!("{secs:.1}s elapsed"),
                ACCENT,
            ),
        ],
        ascii,
    );
    let cancelling = app.cancel.load(Ordering::Relaxed);
    let block = panel(
        if cancelling {
            "Cancelling…"
        } else {
            "Scanning"
        },
        ACCENT,
        ascii,
    );
    let inner = block.inner(parts[1]);
    frame.render_widget(block, parts[1]);
    let spin = if ascii {
        ["|", "/", "-", "\\"][(elapsed.as_millis() / 120) as usize % 4]
    } else {
        SPINNER[(elapsed.as_millis() / 80) as usize % SPINNER.len()]
    };
    let width = usize::from(inner.width).saturating_sub(4);
    let span = 12usize.min(width.max(1));
    let cycle = width.saturating_sub(span).max(1) * 2;
    let step = ((elapsed.as_millis() / 30) as usize) % cycle;
    let head = if step > cycle / 2 { cycle - step } else { step };
    let (on, off) = if ascii { ('=', '-') } else { ('━', '─') };
    let mut spans = vec![Span::styled(
        format!("{spin} "),
        Style::default().fg(ACCENT),
    )];
    for i in 0..width {
        if i >= head && i < head + span {
            let t = (i - head) as f64 / span as f64;
            spans.push(Span::styled(
                on.to_string(),
                Style::default().fg(mix(ACCENT, ACCENT2, t)),
            ));
        } else {
            spans.push(Span::styled(off.to_string(), Style::default().fg(DIM)));
        }
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), inner);

    let block = panel("Throughput · files per second", ACCENT2, ascii);
    let inner = block.inner(parts[2]);
    frame.render_widget(block, parts[2]);
    let keep = usize::from(inner.width);
    let skip = app.speed_history.len().saturating_sub(keep);
    frame.render_widget(
        Sparkline::default()
            .data(&app.speed_history[skip..])
            .style(Style::default().fg(ACCENT)),
        inner,
    );

    let block = panel("Now reading", MUTED, ascii);
    let inner = block.inner(parts[3]);
    frame.render_widget(block, parts[3]);
    let current = app
        .progress
        .current_path
        .as_deref()
        .map(display_path)
        .unwrap_or_default();
    frame.render_widget(
        Paragraph::new(trunc_left(&current, usize::from(inner.width)))
            .style(Style::default().fg(TEXT)),
        inner,
    );
}

// --------------------------------------------------------------- results

fn draw_results(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let ascii = app.settings.ascii;
    let mut rest = area;
    if area.height >= 22 && area.width >= 60 {
        let split = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(4), Constraint::Min(6)])
            .split(area);
        rest = split[1];
        let (size, disk, files, dirs, errors) = app
            .summary
            .as_ref()
            .map(|s| {
                (
                    format_bytes(s.logical_bytes),
                    s.allocated_bytes
                        .map(format_bytes)
                        .unwrap_or_else(|| "n/a".into()),
                    group_digits(s.files),
                    group_digits(s.directories),
                    s.errors,
                )
            })
            .unwrap_or_default();
        cards(
            frame,
            split[0],
            &[
                ("Total size", size, "logical".into(), ACCENT),
                ("On disk", disk, "allocated".into(), ACCENT2),
                ("Files", files, "in snapshot".into(), OK),
                (
                    "Folders",
                    dirs,
                    if errors > 0 {
                        format!("{errors} unreadable")
                    } else {
                        "all readable".into()
                    },
                    if errors > 0 { WARN } else { MUTED },
                ),
            ],
            ascii,
        );
    }
    let selected = app.entries.get(app.entry_selection);
    if rest.width >= 90 {
        let wide = rest.width >= 120;
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(if wide { 50 } else { 56 }),
                Constraint::Min(30),
            ])
            .split(rest);
        draw_table(frame, cols[0], app);
        let side = Layout::default()
            .direction(Direction::Vertical)
            .constraints(if wide {
                vec![
                    Constraint::Percentage(46),
                    Constraint::Min(5),
                    Constraint::Length(7),
                ]
            } else {
                vec![Constraint::Min(6), Constraint::Length(7)]
            })
            .split(cols[1]);
        draw_treemap(frame, side[0], app);
        if wide {
            draw_top(frame, side[1], app);
            draw_details(frame, side[2], selected, ascii);
        } else {
            draw_details(frame, side[1], selected, ascii);
        }
    } else {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(5), Constraint::Length(6)])
            .split(rest);
        draw_table(frame, rows[0], app);
        draw_details(frame, rows[1], selected, ascii);
    }
}

fn draw_table(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let ascii = app.settings.ascii;
    let path = app
        .path_stack
        .last()
        .map(|p| display_path(p))
        .unwrap_or_default();
    let search = if app.search.is_empty() {
        String::new()
    } else {
        format!(" · search “{}”", app.search)
    };
    let block = panel(
        &trunc_left(&path, usize::from(area.width).saturating_sub(8)),
        ACCENT,
        ascii,
    )
    .title_bottom(Line::from(Span::styled(
        format!(
            " sort {:?} · page {} · {} entries{search} ",
            app.sort_order,
            app.entry_page + 1,
            app.entries.len()
        ),
        Style::default().fg(MUTED),
    )));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height < 2 {
        return;
    }
    let total = app
        .summary
        .as_ref()
        .map(|s| s.logical_bytes)
        .unwrap_or(0)
        .max(1);
    let width = usize::from(inner.width);
    let bar_w = if width >= 70 { 12 } else { 0 };
    let fixed = 2 + 11 + 7 + if bar_w > 0 { bar_w + 1 } else { 0 } + 9;
    let name_w = width.saturating_sub(fixed).max(8);
    let mut header = format!("  {:<name_w$} {:>10} {:>6}", "Name", "Size", "Share");
    if bar_w > 0 {
        header.push_str(&format!(" {:<bar_w$}", ""));
    }
    header.push_str(&format!(" {:>8}", "Files"));
    frame.render_widget(
        Paragraph::new(Line::styled(
            header,
            Style::default().fg(MUTED).add_modifier(Modifier::BOLD),
        )),
        Rect { height: 1, ..inner },
    );
    let list = Rect {
        y: inner.y + 1,
        height: inner.height - 1,
        ..inner
    };
    let visible = usize::from(list.height).max(1);
    let start = list_start(app, app.entries.len(), app.entry_selection, visible);
    app.hit.set((list.y, 1, start));
    scrollbar(
        frame,
        inner,
        list.y,
        list.height,
        app.entries.len(),
        view_pos(app, app.entries.len(), list.height, app.entry_selection),
    );
    let mut lines = Vec::new();
    for (index, entry) in app.entries.iter().enumerate().skip(start).take(visible) {
        let selected = index == app.entry_selection;
        let bg = if selected { SEL_BG } else { Color::Reset };
        let ratio = (entry.logical_bytes as f64 / total as f64).clamp(0.0, 1.0);
        let is_dir = entry.kind == EntryKind::Directory;
        let icon = match (entry.kind, ascii) {
            (EntryKind::Directory, true) => ">",
            (EntryKind::Directory, false) => "▸",
            (EntryKind::Symlink, _) => "↪",
            _ => "·",
        };
        let name_color = if is_dir { ACCENT } else { TEXT };
        let mut spans = vec![
            Span::styled(
                format!("{} ", if selected { "›" } else { " " }),
                Style::default().fg(ACCENT).bg(bg),
            ),
            Span::styled(format!("{icon} "), Style::default().fg(ACCENT2).bg(bg)),
        ];
        let shown = pad(
            &trunc(&entry.name, name_w.saturating_sub(2)),
            name_w.saturating_sub(2),
        );
        spans.push(Span::styled(
            shown,
            Style::default()
                .fg(name_color)
                .bg(bg)
                .add_modifier(if selected {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                }),
        ));
        spans.push(Span::styled(
            format!(" {:>10}", format_bytes(u128::from(entry.logical_bytes))),
            Style::default().fg(TEXT).bg(bg),
        ));
        spans.push(Span::styled(
            format!(" {:>5.1}%", ratio * 100.0),
            Style::default().fg(MUTED).bg(bg),
        ));
        if bar_w > 0 {
            spans.push(Span::styled(" ", Style::default().bg(bg)));
            let color = gradient(ratio.sqrt());
            spans.extend(bar(ratio, bar_w, ascii, Some(color)));
        }
        spans.push(Span::styled(
            format!(" {:>8}", group_digits(entry.files)),
            Style::default().fg(MUTED).bg(bg),
        ));
        lines.push(Line::from(spans).style(Style::default().bg(bg)));
    }
    if app.entries.is_empty() {
        lines.push(Line::styled(
            "  This folder is empty.",
            Style::default().fg(MUTED),
        ));
    }
    frame.render_widget(Paragraph::new(lines), list);
}

fn draw_treemap(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let ascii = app.settings.ascii;
    let block = panel("Treemap", ACCENT2, ascii);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width < 6 || inner.height < 2 {
        return;
    }
    let max_items = (usize::from(inner.width) * usize::from(inner.height) / 40).clamp(1, 14);
    let mut items: Vec<(usize, u64)> = app
        .entries
        .iter()
        .enumerate()
        .filter(|(_, e)| e.logical_bytes > 0)
        .map(|(i, e)| (i, e.logical_bytes))
        .collect();
    items.sort_by_key(|a| std::cmp::Reverse(a.1));
    items.truncate(max_items);
    if items.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::styled(
                "Nothing to chart.",
                Style::default().fg(MUTED),
            )),
            inner,
        );
        return;
    }
    let mut tiles = Vec::new();
    treemap(&items, inner, &mut tiles);
    for (index, rect) in tiles {
        let entry = &app.entries[index];
        let selected = index == app.entry_selection;
        let (r, g, b) = TILES[index % TILES.len()];
        let (bg, fg) = if selected {
            (
                Color::Rgb(
                    r.saturating_add(110),
                    g.saturating_add(110),
                    b.saturating_add(110),
                ),
                INK,
            )
        } else {
            (Color::Rgb(r, g, b), Color::White)
        };
        let drawn = if rect.width > 3 {
            Rect {
                width: rect.width - 1,
                ..rect
            }
        } else {
            rect
        };
        let w = usize::from(drawn.width);
        let mut lines = vec![Line::styled(
            trunc(&entry.name, w),
            Style::default().add_modifier(Modifier::BOLD),
        )];
        if drawn.height >= 2 {
            lines.push(Line::styled(
                trunc(&format_bytes(u128::from(entry.logical_bytes)), w),
                Style::default(),
            ));
        }
        frame.render_widget(
            Paragraph::new(lines).style(Style::default().bg(bg).fg(fg)),
            drawn,
        );
    }
}

fn draw_top(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let ascii = app.settings.ascii;
    let block = panel("Top 20", ACCENT, ascii);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let name_w = usize::from(inner.width).saturating_sub(15);
    let lines = app
        .largest_entries
        .iter()
        .take(usize::from(inner.height))
        .enumerate()
        .map(|(i, e)| {
            Line::from(vec![
                Span::styled(format!("{:>2} ", i + 1), Style::default().fg(MUTED)),
                Span::styled(
                    pad(&trunc(&e.name, name_w), name_w),
                    Style::default().fg(TEXT),
                ),
                Span::styled(
                    format!(" {:>10}", format_bytes(u128::from(e.logical_bytes))),
                    Style::default().fg(ACCENT),
                ),
            ])
        })
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(lines), inner);
}

fn draw_details(frame: &mut Frame<'_>, area: Rect, entry: Option<&IndexedChild>, ascii: bool) {
    let block = panel("Selected", ACCENT2, ascii);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let Some(entry) = entry else {
        frame.render_widget(
            Paragraph::new(Line::styled(
                "Select an entry to inspect it.",
                Style::default().fg(MUTED),
            )),
            inner,
        );
        return;
    };
    let on_disk = entry
        .allocated_bytes
        .map(|b| format_bytes(u128::from(b)))
        .unwrap_or_else(|| "unknown".to_owned());
    let lines = vec![
        Line::styled(
            trunc_left(&display_path(&entry.path), usize::from(inner.width)),
            Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
        ),
        kv(
            "Logical",
            format_bytes(u128::from(entry.logical_bytes)),
            ACCENT,
        ),
        kv("On disk", on_disk, ACCENT2),
        kv(
            "Contains",
            format!(
                "{} files · {} folders",
                group_digits(entry.files),
                group_digits(entry.directories)
            ),
            TEXT,
        ),
    ];
    frame.render_widget(Paragraph::new(lines), inner);
}

// --------------------------------------------------------------- cleanup

fn risk_style(risk: Risk) -> (&'static str, Color) {
    match risk {
        Risk::Safe => ("SAFE", OK),
        Risk::Low => ("LOW RISK", Color::Rgb(96, 165, 250)),
        Risk::Review => ("REVIEW", WARN),
        Risk::Protected => ("PROTECTED", BAD),
    }
}

fn recoverable(item: &CleanupAdvice) -> u64 {
    item.allocated_bytes.unwrap_or(0)
}

fn draw_cleanup(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let ascii = app.settings.ascii;
    let wide = area.width >= 100;
    let (list_area, side) = if wide {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(50), Constraint::Length(40)])
            .split(area);
        (cols[0], Some(cols[1]))
    } else {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(5), Constraint::Length(6)])
            .split(area);
        draw_cleanup_detail(frame, rows[1], app);
        (rows[0], None)
    };
    let position = if app.cleanup_items.is_empty() {
        String::new()
    } else {
        format!(
            " {}/{} · sort: {} ",
            app.cleanup_selection + 1,
            app.cleanup_items.len(),
            app.cleanup_sort.label()
        )
    };
    let block = panel("Smart Cleanup · suggestions only", ACCENT, ascii)
        .title_bottom(Line::from(Span::styled(
            " nothing changes until you confirm ",
            Style::default().fg(MUTED),
        )))
        .title_bottom(
            Line::from(Span::styled(position, Style::default().fg(ACCENT2))).right_aligned(),
        );
    let inner = block.inner(list_area);
    frame.render_widget(block, list_area);
    if app.cleanup_items.is_empty() {
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(""),
                Line::styled(
                    "  Nothing to suggest.",
                    Style::default().fg(OK).add_modifier(Modifier::BOLD),
                ),
                Line::styled(
                    "  Temp and cache locations look tidy.",
                    Style::default().fg(MUTED),
                ),
            ]),
            inner,
        );
    } else {
        let visible = usize::from(inner.height).saturating_sub(1).max(1);
        let start = list_start(app, app.cleanup_items.len(), app.cleanup_selection, visible);
        app.hit.set((inner.y + 1, 1, start));
        scrollbar(
            frame,
            inner,
            inner.y + 1,
            inner.height.saturating_sub(1),
            app.cleanup_items.len(),
            view_pos(
                app,
                app.cleanup_items.len(),
                inner.height.saturating_sub(1),
                app.cleanup_selection,
            ),
        );
        let path_w = usize::from(inner.width).saturating_sub(34);
        let mut lines = vec![Line::styled(
            format!("{:<5}{:<11}{:>11}  Path", "", "Risk", "Recoverable"),
            Style::default().fg(MUTED).add_modifier(Modifier::BOLD),
        )];
        for (index, item) in app
            .cleanup_items
            .iter()
            .enumerate()
            .skip(start)
            .take(visible)
        {
            let selected = index == app.cleanup_selection;
            let bg = if selected { SEL_BG } else { Color::Reset };
            let checked = app.cleanup_selected.get(index).copied().unwrap_or(false);
            let eligible = matches!(item.risk, Risk::Safe | Risk::Low);
            let check = if !eligible {
                "   "
            } else if checked {
                "[x]"
            } else {
                "[ ]"
            };
            let (label, color) = risk_style(item.risk);
            lines.push(
                Line::from(vec![
                    Span::styled(
                        format!("{} ", if selected { "›" } else { " " }),
                        Style::default().fg(ACCENT).bg(bg),
                    ),
                    Span::styled(
                        format!("{check} "),
                        Style::default()
                            .fg(if checked { ACCENT } else { MUTED })
                            .bg(bg),
                    ),
                    Span::styled(
                        format!(" {label:<8} "),
                        Style::default()
                            .fg(INK)
                            .bg(color)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!(" {:>10}  ", format_bytes(u128::from(recoverable(item)))),
                        Style::default().fg(color).bg(bg),
                    ),
                    Span::styled(
                        trunc_left(&display_path(&item.path), path_w),
                        Style::default().fg(TEXT).bg(bg),
                    ),
                ])
                .style(Style::default().bg(bg)),
            );
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }
    let Some(side) = side else { return };
    let parts = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(11), Constraint::Min(6)])
        .split(side);
    let block = panel("Reclaimable space", ACCENT2, ascii);
    let inner = block.inner(parts[0]);
    frame.render_widget(block, parts[0]);
    let sums = |risk: Risk| -> (usize, u64) {
        app.cleanup_items
            .iter()
            .filter(|i| i.risk == risk)
            .fold((0, 0), |(n, b), i| (n + 1, b + recoverable(i)))
    };
    let total: u64 = app
        .cleanup_items
        .iter()
        .map(recoverable)
        .sum::<u64>()
        .max(1);
    let mut lines = Vec::new();
    for risk in [Risk::Safe, Risk::Low, Risk::Review] {
        let (count, bytes) = sums(risk);
        let (label, color) = risk_style(risk);
        lines.push(Line::from(vec![
            Span::styled(
                format!("{label:<9}"),
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{count} item(s) · {}", format_bytes(u128::from(bytes))),
                Style::default().fg(TEXT),
            ),
        ]));
        lines.push(Line::from(bar(
            bytes as f64 / total as f64,
            usize::from(inner.width),
            ascii,
            Some(color),
        )));
    }
    let picked: u64 = app
        .cleanup_items
        .iter()
        .zip(&app.cleanup_selected)
        .filter(|(_, s)| **s)
        .map(|(i, _)| recoverable(i))
        .sum();
    let n = app.cleanup_selected.iter().filter(|s| **s).count();
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled("Selected  ", Style::default().fg(MUTED)),
        Span::styled(
            format!("{n} · {}", format_bytes(u128::from(picked))),
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ),
    ]));
    frame.render_widget(Paragraph::new(lines), inner);
    draw_cleanup_detail(frame, parts[1], app);
}

fn draw_cleanup_detail(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let block = panel("Why this?", MUTED, app.settings.ascii);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let Some(item) = app.cleanup_items.get(app.cleanup_selection) else {
        return;
    };
    let (_, color) = risk_style(item.risk);
    let lines = vec![
        Line::from(vec![
            Span::styled("Reason       ", Style::default().fg(MUTED)),
            Span::styled(item.reason.clone(), Style::default().fg(TEXT)),
        ]),
        Line::from(vec![
            Span::styled("If removed   ", Style::default().fg(MUTED)),
            Span::styled(item.consequence.clone(), Style::default().fg(color)),
        ]),
    ];
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
}

// ------------------------------------------------------------ duplicates

fn draw_duplicates(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let ascii = app.settings.ascii;
    let Some(report) = &app.duplicate_report else {
        let block = panel("Duplicates", ACCENT, ascii);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        frame.render_widget(Paragraph::new("No duplicate report is available."), inner);
        return;
    };
    if report.groups.is_empty() {
        let block = panel("Duplicates", OK, ascii);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        frame.render_widget(
            Paragraph::new(vec![
                Line::styled(
                    "No duplicate groups found.",
                    Style::default().fg(OK).add_modifier(Modifier::BOLD),
                ),
                Line::styled(
                    format!("{} candidate(s) skipped.", report.files_skipped),
                    Style::default().fg(MUTED),
                ),
            ]),
            inner,
        );
        return;
    }
    let index = app.duplicate_group.min(report.groups.len() - 1);
    let group = &report.groups[index];
    let split = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(4), Constraint::Min(5)])
        .split(area);
    cards(
        frame,
        split[0],
        &[
            (
                "Groups",
                group_digits(report.groups.len() as u64),
                if report.truncated {
                    "list truncated".into()
                } else {
                    "found".into()
                },
                ACCENT,
            ),
            (
                "Reclaimable",
                format_bytes(report.reclaimable_bytes),
                "all groups".into(),
                OK,
            ),
            (
                "This group",
                format_bytes(group.reclaimable_bytes),
                format!("{} each", format_bytes(u128::from(group.logical_bytes))),
                ACCENT2,
            ),
            (
                "Skipped",
                group_digits(report.files_skipped),
                "unverifiable".into(),
                MUTED,
            ),
        ],
        ascii,
    );
    let body = split[1];
    let (groups_area, copies_area) = if body.width >= 90 {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(42), Constraint::Min(30)])
            .split(body);
        (Some(cols[0]), cols[1])
    } else {
        (None, body)
    };
    if let Some(ga) = groups_area {
        let block = panel("Groups", ACCENT, ascii);
        let inner = block.inner(ga);
        frame.render_widget(block, ga);
        let visible = usize::from(inner.height).max(1);
        let start = window(report.groups.len(), index, visible);
        scrollbar(
            frame,
            inner,
            inner.y,
            inner.height,
            report.groups.len(),
            index,
        );
        let lines = report
            .groups
            .iter()
            .enumerate()
            .skip(start)
            .take(visible)
            .map(|(i, g)| {
                let sel = i == index;
                let bg = if sel { SEL_BG } else { Color::Reset };
                Line::from(vec![
                    Span::styled(
                        format!("{} ", if sel { "›" } else { " " }),
                        Style::default().fg(ACCENT).bg(bg),
                    ),
                    Span::styled(format!("#{:<3}", i + 1), Style::default().fg(MUTED).bg(bg)),
                    Span::styled(
                        format!("{:>2}× ", g.paths.len()),
                        Style::default().fg(TEXT).bg(bg),
                    ),
                    Span::styled(
                        format!("{:>10} ", format_bytes(u128::from(g.logical_bytes))),
                        Style::default().fg(TEXT).bg(bg),
                    ),
                    Span::styled(
                        format!("→ {}", format_bytes(g.reclaimable_bytes)),
                        Style::default().fg(OK).bg(bg).add_modifier(Modifier::BOLD),
                    ),
                ])
                .style(Style::default().bg(bg))
            })
            .collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(lines), inner);
    }
    let title = format!("Copies · group {}/{}", index + 1, report.groups.len());
    let block = panel(&title, ACCENT2, ascii).title_bottom(Line::from(Span::styled(
        format!(
            " BLAKE3 {} ",
            group.digest.chars().take(16).collect::<String>()
        ),
        Style::default().fg(MUTED),
    )));
    let inner = block.inner(copies_area);
    frame.render_widget(block, copies_area);
    let lines = group
        .paths
        .iter()
        .enumerate()
        .take(usize::from(inner.height))
        .map(|(i, p)| {
            let sel = i == app.duplicate_path;
            let bg = if sel { SEL_BG } else { Color::Reset };
            Line::from(vec![
                Span::styled(
                    format!("{} ", if sel { "›" } else { " " }),
                    Style::default().fg(ACCENT).bg(bg),
                ),
                Span::styled(
                    trunc_left(&display_path(p), usize::from(inner.width).saturating_sub(3)),
                    Style::default().fg(if sel { ACCENT } else { TEXT }).bg(bg),
                ),
            ])
            .style(Style::default().bg(bg))
        })
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(lines), inner);
}

// --------------------------------------------------------------- history

fn draw_history(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let ascii = app.settings.ascii;
    let block = panel("Scan & operation history", ACCENT, ascii);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if app.history.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::styled(
                "Nothing recorded yet.",
                Style::default().fg(MUTED),
            )),
            inner,
        );
        return;
    }
    let dot = if ascii { "*" } else { "●" };
    let width = usize::from(inner.width).saturating_sub(4);
    let lines = app
        .history
        .iter()
        .take(usize::from(inner.height))
        .map(|text| {
            let is_scan = text.starts_with('#');
            let color = if is_scan { ACCENT2 } else { WARN };
            let (head, tail) = text.split_once(' ').unwrap_or((text.as_str(), ""));
            Line::from(vec![
                Span::styled(format!(" {dot} "), Style::default().fg(color)),
                Span::styled(
                    format!("{head} "),
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    trunc(tail, width.saturating_sub(head.chars().count() + 1)),
                    Style::default().fg(TEXT),
                ),
            ])
        })
        .collect::<Vec<_>>();
    frame.render_widget(Paragraph::new(lines), inner);
}

// -------------------------------------------------------------- settings

fn draw_settings(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let ascii = app.settings.ascii;
    let rect = centered(area.width.min(70), 12, area);
    let block = panel("Settings", ACCENT, ascii);
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let max = available_parallelism().max(1);
    let switch = |on: bool| -> Span<'static> {
        if on {
            Span::styled(
                " ON  ",
                Style::default().fg(INK).bg(OK).add_modifier(Modifier::BOLD),
            )
        } else {
            Span::styled(" OFF ", Style::default().fg(TEXT).bg(DIM))
        }
    };
    let mut workers = vec![Span::styled(
        format!("Worker threads   {:>2}  ", app.settings.workers),
        Style::default().fg(TEXT),
    )];
    workers.extend(bar(
        app.settings.workers as f64 / max as f64,
        16,
        ascii,
        Some(ACCENT),
    ));
    workers.push(Span::styled("   + / −", Style::default().fg(MUTED)));
    let lines = vec![
        Line::from(workers),
        Line::from(""),
        Line::from(vec![
            Span::styled("ASCII borders    ", Style::default().fg(TEXT)),
            switch(app.settings.ascii),
            Span::styled("   A", Style::default().fg(MUTED)),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("Resource saver   ", Style::default().fg(TEXT)),
            switch(app.settings.resource_saver),
            Span::styled("   R", Style::default().fg(MUTED)),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("Delete for good  ", Style::default().fg(TEXT)),
            switch(app.settings.delete_permanently),
            Span::styled(
                "   D   skips the trash; cannot be undone",
                Style::default().fg(MUTED),
            ),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("Check updates   ", Style::default().fg(TEXT)),
            switch(app.settings.check_updates),
            Span::styled(
                "   U   asks GitHub for the latest release",
                Style::default().fg(MUTED),
            ),
        ]),
        Line::from(""),
        Line::styled(
            "Saved locally. Resource saver uses a single worker.",
            Style::default().fg(MUTED),
        ),
    ];
    frame.render_widget(Paragraph::new(lines), inner);
}

// --------------------------------------------------------------- widgets

fn panel(title: &str, accent: Color, ascii: bool) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(if ascii {
            BorderType::Plain
        } else {
            BorderType::Rounded
        })
        .border_style(Style::default().fg(accent))
        .title(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                title.to_owned(),
                Style::default().fg(accent).add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
        ]))
}

fn cards(frame: &mut Frame<'_>, area: Rect, items: &[(&str, String, String, Color)], ascii: bool) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(vec![Constraint::Ratio(1, items.len() as u32); items.len()])
        .split(area);
    for (col, (label, value, sub, color)) in cols.iter().zip(items) {
        let block = panel(label, *color, ascii);
        let inner = block.inner(*col);
        frame.render_widget(block, *col);
        frame.render_widget(
            Paragraph::new(vec![
                Line::styled(
                    value.clone(),
                    Style::default().fg(*color).add_modifier(Modifier::BOLD),
                ),
                Line::styled(sub.clone(), Style::default().fg(MUTED)),
            ]),
            inner,
        );
    }
}

fn draw_dialog(
    frame: &mut Frame<'_>,
    area: Rect,
    title: &str,
    message: &str,
    color: Color,
    ascii: bool,
) {
    let rect = centered(area.width.min(76), 9, area);
    frame.render_widget(Clear, rect);
    let block = panel(title.trim(), color, ascii);
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let mut lines = vec![Line::from("")];
    lines.extend(
        message
            .lines()
            .map(|l| Line::styled(l.to_owned(), Style::default().fg(TEXT))),
    );
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled(
            " Y ",
            Style::default()
                .fg(INK)
                .bg(color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" confirm    ", Style::default().fg(MUTED)),
        Span::styled(" Esc ", Style::default().fg(TEXT).bg(DIM)),
        Span::styled(" cancel", Style::default().fg(MUTED)),
    ]));
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
}

fn kv(label: &str, value: String, color: Color) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{label:<11}"), Style::default().fg(MUTED)),
        Span::styled(
            value,
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ),
    ])
}

fn bar(ratio: f64, width: usize, ascii: bool, solid: Option<Color>) -> Vec<Span<'static>> {
    let width = width.max(1);
    let filled = ((ratio.clamp(0.0, 1.0) * width as f64).round() as usize).min(width);
    let (on, off) = if ascii { ('#', '-') } else { ('█', '░') };
    (0..width)
        .map(|i| {
            if i < filled {
                let color = solid.unwrap_or_else(|| gradient(i as f64 / width as f64));
                Span::styled(on.to_string(), Style::default().fg(color))
            } else {
                Span::styled(off.to_string(), Style::default().fg(DIM))
            }
        })
        .collect()
}

fn mix(a: Color, b: Color, t: f64) -> Color {
    let (Color::Rgb(ar, ag, ab), Color::Rgb(br, bg, bb)) = (a, b) else {
        return a;
    };
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (f64::from(x) + (f64::from(y) - f64::from(x)) * t).round() as u8;
    Color::Rgb(f(ar, br), f(ag, bg), f(ab, bb))
}

/// Green (empty) -> yellow -> red (full).
fn gradient(t: f64) -> Color {
    if t < 0.5 {
        mix(OK, WARN, t * 2.0)
    } else {
        mix(WARN, BAD, (t - 0.5) * 2.0)
    }
}

fn centered(width: u16, height: u16, area: Rect) -> Rect {
    let w = width.min(area.width);
    let h = height.min(area.height);
    Rect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 2,
        width: w,
        height: h,
    }
}

/// First visible row so that `sel` stays in view, roughly centred.
/// Draws a vertical scrollbar on the panel's right border column, beside `inner`.
/// Only shown when the list is longer than the visible rows.
fn scrollbar(frame: &mut Frame, inner: Rect, rows_y: u16, rows_h: u16, len: usize, sel: usize) {
    if rows_h == 0 || len <= usize::from(rows_h) {
        return;
    }
    let area = Rect {
        x: inner.x + inner.width,
        y: rows_y,
        width: 1,
        height: rows_h,
    };
    let mut state = ScrollbarState::new(len.saturating_sub(1)).position(sel);
    frame.render_stateful_widget(
        Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(None)
            .end_symbol(None)
            .track_symbol(Some("│"))
            .thumb_symbol("█")
            .track_style(Style::default().fg(MUTED))
            .thumb_style(Style::default().fg(ACCENT)),
        area,
        &mut state,
    );
}

/// Scrollbar thumb position: the selection, or the wheel offset when the user is scrolling.
fn view_pos(app: &App, len: usize, rows: u16, sel: usize) -> usize {
    match app.scroll_off.get() {
        Some(offset) => {
            let max = len.saturating_sub(usize::from(rows));
            (offset.min(max) * len.saturating_sub(1))
                .checked_div(max)
                .unwrap_or(0)
        }
        None => sel,
    }
}

/// First visible row. A mouse-wheel offset (which does not move the selection) wins over the
/// "keep the selection visible" window until the next key press or click.
fn list_start(app: &App, len: usize, sel: usize, rows: usize) -> usize {
    match app.scroll_off.get() {
        Some(offset) => {
            let offset = offset.min(len.saturating_sub(rows));
            app.scroll_off.set(Some(offset));
            offset
        }
        None => window(len, sel, rows),
    }
}

fn window(len: usize, sel: usize, rows: usize) -> usize {
    if rows == 0 || len <= rows {
        0
    } else {
        sel.saturating_sub(rows / 2).min(len - rows)
    }
}

fn trunc(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        text.to_owned()
    } else if width == 0 {
        String::new()
    } else {
        format!("{}…", text.chars().take(width - 1).collect::<String>())
    }
}

fn trunc_left(text: &str, width: usize) -> String {
    let count = text.chars().count();
    if count <= width {
        text.to_owned()
    } else if width == 0 {
        String::new()
    } else {
        format!(
            "…{}",
            text.chars().skip(count - (width - 1)).collect::<String>()
        )
    }
}

fn pad(text: &str, width: usize) -> String {
    format!("{text:<width$}")
}

fn group_digits(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn treemap(items: &[(usize, u64)], r: Rect, out: &mut Vec<(usize, Rect)>) {
    if items.is_empty() || r.width == 0 || r.height == 0 {
        return;
    }
    if items.len() == 1 || (r.width < 2 && r.height < 2) {
        out.push((items[0].0, r));
        return;
    }
    let total = items.iter().map(|i| i.1).sum::<u64>().max(1);
    let mut acc = 0;
    let mut k = 1;
    for (i, item) in items.iter().enumerate() {
        acc += item.1;
        if acc * 2 >= total {
            k = (i + 1).clamp(1, items.len() - 1);
            break;
        }
    }
    let left: u64 = items[..k].iter().map(|i| i.1).sum();
    let ratio = left as f64 / total as f64;
    let (a, b) = if r.width >= 2 && (r.width >= r.height * 2 || r.height < 2) {
        let w = ((f64::from(r.width) * ratio).round() as u16).clamp(1, r.width - 1);
        (
            Rect { width: w, ..r },
            Rect {
                x: r.x + w,
                width: r.width - w,
                ..r
            },
        )
    } else {
        let h = ((f64::from(r.height) * ratio).round() as u16).clamp(1, r.height - 1);
        (
            Rect { height: h, ..r },
            Rect {
                y: r.y + h,
                height: r.height - h,
                ..r
            },
        )
    };
    treemap(&items[..k], a, out);
    treemap(&items[k..], b, out);
}
