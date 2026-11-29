use std::io::{self, Stdout};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use crossbeam_channel::{Receiver, bounded};
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyModifiers,
    MouseButton, MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{
    Block, BorderType, Borders, Gauge, List, ListItem, ListState, Paragraph, Wrap,
};
use ratatui::{Frame, Terminal};

use crate::cleanup::{self, CleanupScanReport};
use crate::cli::{format_bytes, risk_name};
use crate::duplicates;
use crate::model::{CleanupAdvice, DuplicateReport, EntryKind, Risk, ScanProgress, ScanSummary};
use crate::platform::{display_path, mounted_filesystems};
use crate::scanner::{Analyzer, available_parallelism};
use crate::settings::Settings;
use crate::store::{IndexedChild, SortOrder, Store};

type AppTerminal = Terminal<CrosstermBackend<Stdout>>;

struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> Result<Self> {
        enable_raw_mode().context("cannot enable terminal raw mode")?;
        if let Err(error) = execute!(io::stdout(), EnterAlternateScreen, EnableMouseCapture) {
            let _ = disable_raw_mode();
            return Err(error.into());
        }
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen, DisableMouseCapture);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Welcome,
    Menu,
    Drives,
    DirectoryPicker,
    PathInput,
    Scanning,
    Results,
    Cleanup,
    ConfirmCleanup,
    Duplicates,
    ConfirmDuplicate,
    History,
    Settings,
}

enum TaskResult {
    Scan(std::result::Result<(i64, ScanSummary), String>),
    Cleanup(std::result::Result<CleanupScanReport, String>),
    Duplicates(std::result::Result<DuplicateReport, String>),
    CleanupApplied { moved: usize, failed: Vec<String> },
    DuplicateApplied(std::result::Result<(), String>),
}

struct App {
    analyzer: Analyzer,
    settings: Settings,
    screen: Screen,
    welcome_started: Instant,
    menu_selection: usize,
    drive_selection: usize,
    drives: Vec<(String, PathBuf, u64, u64, String)>,
    path_input: String,
    directory_picker_path: PathBuf,
    directory_picker_entries: Vec<PathBuf>,
    directory_picker_selection: usize,
    directory_picker_truncated: bool,
    path_stack: Vec<PathBuf>,
    entries: Vec<IndexedChild>,
    largest_entries: Vec<IndexedChild>,
    entry_page: u64,
    entry_selection: usize,
    sort_order: SortOrder,
    search: String,
    search_active: bool,
    scan_id: Option<i64>,
    summary: Option<ScanSummary>,
    progress: ScanProgress,
    progress_rx: Option<Receiver<ScanProgress>>,
    task_rx: Option<Receiver<TaskResult>>,
    cancel: Arc<AtomicBool>,
    task_started: Instant,
    cleanup_items: Vec<CleanupAdvice>,
    cleanup_selected: Vec<bool>,
    cleanup_selection: usize,
    duplicate_report: Option<DuplicateReport>,
    duplicate_group: usize,
    duplicate_path: usize,
    history: Vec<String>,
    status: String,
    should_exit: bool,
}

impl App {
    fn new() -> Result<Self> {
        let settings = Settings::load()?;
        let analyzer = Analyzer::default_location(if settings.resource_saver {
            1
        } else {
            settings.workers.min(available_parallelism())
        })?;
        Ok(Self {
            analyzer,
            settings,
            screen: Screen::Welcome,
            welcome_started: Instant::now(),
            menu_selection: 0,
            drive_selection: 0,
            drives: Vec::new(),
            path_input: String::new(),
            directory_picker_path: PathBuf::new(),
            directory_picker_entries: Vec::new(),
            directory_picker_selection: 0,
            directory_picker_truncated: false,
            path_stack: Vec::new(),
            entries: Vec::new(),
            largest_entries: Vec::new(),
            entry_page: 0,
            entry_selection: 0,
            sort_order: SortOrder::Largest,
            search: String::new(),
            search_active: false,
            scan_id: None,
            summary: None,
            progress: ScanProgress::default(),
            progress_rx: None,
            task_rx: None,
            cancel: Arc::new(AtomicBool::new(false)),
            task_started: Instant::now(),
            cleanup_items: Vec::new(),
            cleanup_selected: Vec::new(),
            cleanup_selection: 0,
            duplicate_report: None,
            duplicate_group: 0,
            duplicate_path: 0,
            history: Vec::new(),
            status: String::from("Ready"),
            should_exit: false,
        })
    }

    fn start_scan(&mut self, root: PathBuf) {
        let (progress_tx, progress_rx) = bounded(8);
        let (result_tx, result_rx) = bounded(1);
        let analyzer = self.analyzer.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        self.progress = ScanProgress::default();
        self.task_started = Instant::now();
        self.progress_rx = Some(progress_rx);
        self.task_rx = Some(result_rx);
        self.screen = Screen::Scanning;
        self.status = format!("Scanning {}", display_path(&root));
        thread::spawn(move || {
            let result = analyzer
                .scan(&root, cancel, Some(progress_tx))
                .map_err(|error| format!("{error:#}"));
            let _ = result_tx.send(TaskResult::Scan(result));
        });
    }

    fn start_cleanup(&mut self) {
        let (progress_tx, progress_rx) = bounded(8);
        let (result_tx, result_rx) = bounded(1);
        let analyzer = self.analyzer.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        self.progress = ScanProgress::default();
        self.task_started = Instant::now();
        self.progress_rx = Some(progress_rx);
        self.task_rx = Some(result_rx);
        self.screen = Screen::Scanning;
        self.status = "Scanning recognized temporary and cache locations".to_owned();
        thread::spawn(move || {
            let result = cleanup::scan_known_locations(&analyzer, cancel, Some(progress_tx))
                .map_err(|error| format!("{error:#}"));
            let _ = result_tx.send(TaskResult::Cleanup(result));
        });
    }

    fn start_duplicates(&mut self) -> Result<()> {
        let Some(scan_id) = Store::open(self.analyzer.database_path())?.active_scan()? else {
            self.status = "Run a scan before finding duplicates.".to_owned();
            return Ok(());
        };
        let (result_tx, result_rx) = bounded(1);
        let analyzer = self.analyzer.clone();
        self.task_rx = Some(result_rx);
        self.screen = Screen::Scanning;
        self.status = "Grouping by size, sampling, then hashing candidates with BLAKE3".to_owned();
        thread::spawn(move || {
            let result = duplicates::find_duplicates(&analyzer, scan_id)
                .map_err(|error| format!("{error:#}"));
            let _ = result_tx.send(TaskResult::Duplicates(result));
        });
        Ok(())
    }

    fn load_results(&mut self) -> Result<()> {
        let Some(scan_id) = self.scan_id else {
            self.status = "No scan result is available.".to_owned();
            return Ok(());
        };
        let Some(directory) = self.path_stack.last() else {
            self.status = "No directory is selected.".to_owned();
            return Ok(());
        };
        self.entries = Store::open(self.analyzer.database_path())?.children_matching(
            scan_id,
            directory,
            self.entry_page * 1000,
            1000,
            self.sort_order,
            &self.search,
        )?;
        self.entry_selection = self
            .entry_selection
            .min(self.visible_entries().len().saturating_sub(1));
        Ok(())
    }

    fn open_directory_picker(&mut self) -> Result<()> {
        let home =
            crate::platform::home_dir().context("cannot determine the user's home directory")?;
        self.directory_picker_path = home
            .canonicalize()
            .context("cannot resolve the user's home directory")?;
        self.load_directory_picker()?;
        self.screen = Screen::DirectoryPicker;
        Ok(())
    }

    fn load_directory_picker(&mut self) -> Result<()> {
        if crate::platform::is_reparse_or_symlink(&self.directory_picker_path)? {
            anyhow::bail!("directory picker refuses symbolic links and reparse points");
        }
        let mut entries = Vec::new();
        self.directory_picker_truncated = false;
        for item in std::fs::read_dir(&self.directory_picker_path).with_context(|| {
            format!(
                "cannot list {}",
                crate::platform::display_path(&self.directory_picker_path)
            )
        })? {
            let path = item?.path();
            if crate::platform::is_reparse_or_symlink(&path)? {
                continue;
            }
            if std::fs::symlink_metadata(&path)?.is_dir() {
                if entries.len() == 1000 {
                    self.directory_picker_truncated = true;
                    break;
                }
                entries.push(path);
            }
        }
        entries.sort_by_key(|path| {
            path.file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .to_lowercase()
        });
        self.directory_picker_entries = entries;
        self.directory_picker_selection = 0;
        Ok(())
    }

    fn visible_entries(&self) -> Vec<&IndexedChild> {
        self.entries.iter().collect()
    }

    fn poll_background(&mut self) {
        if let Some(receiver) = &self.progress_rx {
            while let Ok(progress) = receiver.try_recv() {
                self.progress = progress;
            }
        }
        let Some(receiver) = &self.task_rx else {
            return;
        };
        let Ok(result) = receiver.try_recv() else {
            return;
        };
        self.task_rx = None;
        self.progress_rx = None;
        match result {
            TaskResult::Scan(Ok((scan_id, summary))) => {
                self.scan_id = Some(scan_id);
                self.summary = Some(summary.clone());
                match Store::open(self.analyzer.database_path()).and_then(|store| {
                    self.largest_entries = store.largest_entries(scan_id, 20)?;
                    store.root(scan_id)
                }) {
                    Ok(Some(root)) => {
                        self.path_stack = vec![root];
                        self.entry_page = 0;
                        self.screen = Screen::Results;
                        if let Err(error) = self.load_results() {
                            self.status = format!(
                                "Scan finished, but results could not be loaded: {error:#}"
                            );
                        } else {
                            self.status = if summary.complete {
                                format!(
                                    "Scan complete: {} files, {} directories",
                                    summary.files, summary.directories
                                )
                            } else {
                                format!(
                                    "Partial scan: {} unreadable entries; cleanup is disabled",
                                    summary.errors
                                )
                            };
                        }
                    }
                    Ok(None) => {
                        self.status = "Scan finished but its root is unavailable.".to_owned()
                    }
                    Err(error) => self.status = format!("Cannot open scan result: {error:#}"),
                }
            }
            TaskResult::Scan(Err(error)) => {
                self.screen = Screen::Menu;
                self.status = error;
            }
            TaskResult::Cleanup(Ok(report)) => {
                self.cleanup_items = report.recommendations;
                self.cleanup_selected = vec![false; self.cleanup_items.len()];
                self.cleanup_selection = 0;
                self.screen = Screen::Cleanup;
                self.status = if report.issues.is_empty() {
                    format!(
                        "{} recommendations; nothing is selected by default",
                        self.cleanup_items.len()
                    )
                } else {
                    format!(
                        "{} recommendations; {} location(s) were incomplete or unavailable",
                        self.cleanup_items.len(),
                        report.issues.len()
                    )
                };
                if !report.issues.is_empty() {
                    self.history = report.issues;
                }
            }
            TaskResult::Cleanup(Err(error)) => {
                self.screen = Screen::Menu;
                self.status = error;
            }
            TaskResult::Duplicates(Ok(report)) => {
                self.duplicate_group = 0;
                self.duplicate_path = 0;
                self.duplicate_report = Some(report);
                self.screen = Screen::Duplicates;
                self.status = "Duplicate groups are content-verified; select a path before moving it to trash".to_owned();
            }
            TaskResult::Duplicates(Err(error)) => {
                self.screen = Screen::Menu;
                self.status = error;
            }
            TaskResult::CleanupApplied { moved, failed } => {
                self.screen = Screen::Cleanup;
                self.status = format!("Moved {moved} item(s) to trash; {} failed", failed.len());
                self.history = failed;
                self.cleanup_selected.fill(false);
            }
            TaskResult::DuplicateApplied(Ok(())) => {
                self.screen = Screen::Duplicates;
                self.status = "Selected duplicate moved to system trash.".to_owned();
            }
            TaskResult::DuplicateApplied(Err(error)) => {
                self.screen = Screen::Duplicates;
                self.status = format!("Duplicate was not moved: {error}");
            }
        }
    }

    fn start_cleanup_apply(&mut self) {
        let selected: Vec<_> = self
            .cleanup_items
            .iter()
            .zip(self.cleanup_selected.iter())
            .filter_map(|(item, selected)| (*selected).then_some(item.clone()))
            .collect();
        let (result_tx, result_rx) = bounded(1);
        let analyzer = self.analyzer.clone();
        self.task_rx = Some(result_rx);
        self.screen = Screen::Scanning;
        self.status = "Revalidating selected paths and moving them to system trash".to_owned();
        thread::spawn(move || {
            let mut moved = 0usize;
            let mut failed = Vec::new();
            for item in selected {
                match cleanup::apply_to_trash(&analyzer, &item) {
                    Ok(()) => moved += 1,
                    Err(error) => failed.push(format!(
                        "{}: {error:#}",
                        crate::platform::display_path(&item.path)
                    )),
                }
            }
            let _ = result_tx.send(TaskResult::CleanupApplied { moved, failed });
        });
    }

    fn start_duplicate_apply(&mut self) {
        let Some(report) = &self.duplicate_report else {
            return;
        };
        let Some(group) = report.groups.get(self.duplicate_group) else {
            return;
        };
        let Some(path) = group.paths.get(self.duplicate_path) else {
            return;
        };
        let expected_size = group.logical_bytes;
        let digest = group.digest.clone();
        let path = path.clone();
        let analyzer = self.analyzer.clone();
        let (result_tx, result_rx) = bounded(1);
        self.task_rx = Some(result_rx);
        self.screen = Screen::Scanning;
        self.status = "Verifying selected duplicate content before moving it to trash".to_owned();
        thread::spawn(move || {
            let result = duplicates::trash_duplicate(&analyzer, &path, expected_size, &digest)
                .map_err(|error| format!("{error:#}"));
            let _ = result_tx.send(TaskResult::DuplicateApplied(result));
        });
    }

    fn handle_key(&mut self, key: KeyEvent) -> Result<()> {
        if self.screen == Screen::Welcome {
            self.screen = Screen::Menu;
            return Ok(());
        }
        if self.screen == Screen::Scanning {
            if matches!(key.code, KeyCode::Esc) {
                self.cancel.store(true, Ordering::Relaxed);
                self.status = "Cancellation requested; waiting for workers to stop".to_owned();
            }
            return Ok(());
        }
        if self.search_active {
            let mut changed = false;
            match key.code {
                KeyCode::Esc => {
                    self.search_active = false;
                    self.search.clear();
                    changed = true;
                }
                KeyCode::Enter => self.search_active = false,
                KeyCode::Backspace => {
                    self.search.pop();
                    changed = true;
                }
                KeyCode::Char(character) => {
                    self.search.push(character);
                    changed = true;
                }
                _ => {}
            }
            if changed {
                self.entry_page = 0;
                self.entry_selection = 0;
                self.load_results()?;
            }
            return Ok(());
        }
        match self.screen {
            Screen::Welcome => {}
            Screen::Menu => self.handle_menu_key(key)?,
            Screen::Drives => self.handle_drive_key(key),
            Screen::DirectoryPicker => self.handle_directory_picker_key(key)?,
            Screen::PathInput => self.handle_path_key(key),
            Screen::Results => self.handle_result_key(key)?,
            Screen::Cleanup => self.handle_cleanup_key(key),
            Screen::ConfirmCleanup => match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => self.start_cleanup_apply(),
                _ => {
                    self.screen = Screen::Cleanup;
                    self.status = "Cleanup cancelled; no files were changed.".to_owned();
                }
            },
            Screen::Duplicates => self.handle_duplicate_key(key),
            Screen::ConfirmDuplicate => match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => self.start_duplicate_apply(),
                _ => {
                    self.screen = Screen::Duplicates;
                    self.status = "Duplicate action cancelled.".to_owned();
                }
            },
            Screen::History => {
                if matches!(key.code, KeyCode::Esc | KeyCode::Char('q')) {
                    self.screen = Screen::Menu;
                }
            }
            Screen::Settings => self.handle_settings_key(key)?,
            Screen::Scanning => {}
        }
        Ok(())
    }

    fn handle_menu_key(&mut self, key: KeyEvent) -> Result<()> {
        match key.code {
            KeyCode::Up => self.menu_selection = self.menu_selection.saturating_sub(1),
            KeyCode::Down => self.menu_selection = (self.menu_selection + 1).min(6),
            KeyCode::Enter => match self.menu_selection {
                0 => {
                    self.drives = mounted_filesystems();
                    self.drive_selection = 0;
                    self.screen = Screen::Drives;
                }
                1 => self.open_directory_picker()?,
                2 => self.start_cleanup(),
                3 => self.start_duplicates()?,
                4 => {
                    let store = Store::open(self.analyzer.database_path())?;
                    self.history = store
                        .scans()?
                        .into_iter()
                        .map(|(id, root, started, status)| {
                            format!(
                                "#{id} {status} {} {}",
                                chrono::DateTime::from_timestamp(started, 0)
                                    .map(|date| date.to_rfc3339())
                                    .unwrap_or_default(),
                                display_path(&root)
                            )
                        })
                        .collect();
                    self.history.extend(store.history()?.into_iter().map(
                        |(path, action, bytes, result)| {
                            format!(
                                "{action} {} {} ({result})",
                                format_bytes(bytes as u128),
                                display_path(&path)
                            )
                        },
                    ));
                    self.screen = Screen::History;
                }
                5 => self.screen = Screen::Settings,
                _ => self.should_exit = true,
            },
            KeyCode::Char('q') | KeyCode::Esc => self.should_exit = true,
            _ => {}
        }
        Ok(())
    }

    fn handle_drive_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Up => self.drive_selection = self.drive_selection.saturating_sub(1),
            KeyCode::Down => {
                self.drive_selection =
                    (self.drive_selection + 1).min(self.drives.len().saturating_sub(1))
            }
            KeyCode::Enter => {
                if let Some((_, path, _, _, _)) = self.drives.get(self.drive_selection) {
                    self.start_scan(path.clone());
                }
            }
            KeyCode::Esc => self.screen = Screen::Menu,
            _ => {}
        }
    }

    fn handle_directory_picker_key(&mut self, key: KeyEvent) -> Result<()> {
        match key.code {
            KeyCode::Up => {
                self.directory_picker_selection = self.directory_picker_selection.saturating_sub(1)
            }
            KeyCode::Down => {
                self.directory_picker_selection = (self.directory_picker_selection + 1)
                    .min(self.directory_picker_entries.len().saturating_sub(1))
            }
            KeyCode::Enter => {
                if let Some(path) = self
                    .directory_picker_entries
                    .get(self.directory_picker_selection)
                {
                    self.directory_picker_path = path.clone();
                    self.load_directory_picker()?;
                }
            }
            KeyCode::Backspace => {
                if self.directory_picker_path.pop() {
                    self.load_directory_picker()?;
                }
            }
            KeyCode::Char('s') => self.start_scan(self.directory_picker_path.clone()),
            KeyCode::Char('p') => {
                self.path_input = self.directory_picker_path.to_string_lossy().into_owned();
                self.screen = Screen::PathInput;
            }
            KeyCode::Esc => self.screen = Screen::Menu,
            _ => {}
        }
        Ok(())
    }

    fn handle_path_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.screen = Screen::Menu,
            KeyCode::Enter => {
                let path = PathBuf::from(self.path_input.trim());
                if path.is_dir() {
                    self.start_scan(path);
                } else {
                    self.status = "Enter an existing directory path.".to_owned();
                }
            }
            KeyCode::Backspace => {
                self.path_input.pop();
            }
            KeyCode::Char(character) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.path_input.push(character);
            }
            _ => {}
        }
    }

    fn handle_result_key(&mut self, key: KeyEvent) -> Result<()> {
        let visible = self.visible_entries();
        match key.code {
            KeyCode::Up => self.entry_selection = self.entry_selection.saturating_sub(1),
            KeyCode::Down => {
                self.entry_selection =
                    (self.entry_selection + 1).min(visible.len().saturating_sub(1))
            }
            KeyCode::Enter => {
                if let Some(entry) = visible.get(self.entry_selection) {
                    if entry.kind == EntryKind::Directory {
                        self.path_stack.push(entry.path.clone());
                        self.search.clear();
                        self.entry_page = 0;
                        self.load_results()?;
                    } else {
                        open::that(&entry.path).with_context(|| {
                            format!("cannot open {}", crate::platform::display_path(&entry.path))
                        })?;
                    }
                }
            }
            KeyCode::Backspace => self.go_parent()?,
            KeyCode::PageDown => {
                if self.entries.len() == 1000 {
                    self.entry_page = self.entry_page.saturating_add(1);
                    self.entry_selection = 0;
                    self.load_results()?;
                    if self.entries.is_empty() {
                        self.entry_page = self.entry_page.saturating_sub(1);
                        self.load_results()?;
                        self.status = "End of directory listing.".to_owned();
                    }
                }
            }
            KeyCode::PageUp => {
                if self.entry_page > 0 {
                    self.entry_page -= 1;
                    self.entry_selection = 0;
                    self.load_results()?;
                }
            }
            KeyCode::Esc => {
                if self.path_stack.len() > 1 {
                    self.go_parent()?;
                } else {
                    self.screen = Screen::Menu;
                }
            }
            KeyCode::Char('/') => self.search_active = true,
            KeyCode::Char('s') => {
                self.entry_page = 0;
                self.sort_order = match self.sort_order {
                    SortOrder::Largest => SortOrder::Name,
                    SortOrder::Name => SortOrder::Largest,
                };
                self.load_results()?;
            }
            KeyCode::Char('o') => {
                if let Some(entry) = visible.get(self.entry_selection) {
                    let target = if entry.kind == EntryKind::Directory {
                        entry.path.clone()
                    } else {
                        entry.path.parent().unwrap_or(&entry.path).to_path_buf()
                    };
                    open::that(&target)
                        .with_context(|| format!("cannot open {}", target.display()))?;
                }
            }
            KeyCode::Char('q') => self.screen = Screen::Menu,
            _ => {}
        }
        Ok(())
    }

    fn go_parent(&mut self) -> Result<()> {
        if self.path_stack.len() > 1 {
            self.path_stack.pop();
            self.search.clear();
            self.entry_page = 0;
            self.load_results()?;
        }
        Ok(())
    }

    fn handle_cleanup_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Up => self.cleanup_selection = self.cleanup_selection.saturating_sub(1),
            KeyCode::Down => {
                self.cleanup_selection =
                    (self.cleanup_selection + 1).min(self.cleanup_items.len().saturating_sub(1))
            }
            KeyCode::Char(' ') => {
                if let Some(item) = self.cleanup_items.get(self.cleanup_selection) {
                    if matches!(item.risk, Risk::Safe | Risk::Low) {
                        if let Some(selected) =
                            self.cleanup_selected.get_mut(self.cleanup_selection)
                        {
                            *selected = !*selected;
                        }
                    } else {
                        self.status =
                            "REVIEW items are informational and cannot be applied by cleanup."
                                .to_owned();
                    }
                }
            }
            KeyCode::Char('a') => {
                let select = !self.cleanup_items.iter().zip(&self.cleanup_selected).any(
                    |(item, selected)| matches!(item.risk, Risk::Safe | Risk::Low) && !selected,
                );
                for (item, selected) in self
                    .cleanup_items
                    .iter()
                    .zip(self.cleanup_selected.iter_mut())
                {
                    if matches!(item.risk, Risk::Safe | Risk::Low) {
                        *selected = select;
                    }
                }
            }
            KeyCode::Char('o') => {
                if let Some(item) = self.cleanup_items.get(self.cleanup_selection) {
                    let target = item.path.parent().unwrap_or(&item.path);
                    if let Err(error) = open::that(target) {
                        self.status = format!("Cannot open location: {error}");
                    }
                }
            }
            KeyCode::Enter => {
                let selected = self
                    .cleanup_selected
                    .iter()
                    .filter(|selected| **selected)
                    .count();
                if selected == 0 {
                    self.status =
                        "Select SAFE or LOW RISK items with Space; nothing is selected by default."
                            .to_owned();
                } else {
                    self.screen = Screen::ConfirmCleanup;
                }
            }
            KeyCode::Esc | KeyCode::Char('q') => self.screen = Screen::Menu,
            _ => {}
        }
    }

    fn handle_duplicate_key(&mut self, key: KeyEvent) {
        let Some(report) = &self.duplicate_report else {
            return;
        };
        match key.code {
            KeyCode::Up => self.duplicate_path = self.duplicate_path.saturating_sub(1),
            KeyCode::Down => {
                let count = report
                    .groups
                    .get(self.duplicate_group)
                    .map(|group| group.paths.len())
                    .unwrap_or(0);
                self.duplicate_path = (self.duplicate_path + 1).min(count.saturating_sub(1));
            }
            KeyCode::Left => {
                self.duplicate_group = self.duplicate_group.saturating_sub(1);
                self.duplicate_path = 0;
            }
            KeyCode::Right => {
                self.duplicate_group =
                    (self.duplicate_group + 1).min(report.groups.len().saturating_sub(1));
                self.duplicate_path = 0;
            }
            KeyCode::Char('o') => {
                if let Some(path) = report
                    .groups
                    .get(self.duplicate_group)
                    .and_then(|group| group.paths.get(self.duplicate_path))
                {
                    let target = path.parent().unwrap_or(path);
                    if let Err(error) = open::that(target) {
                        self.status = format!("Cannot open location: {error}");
                    }
                }
            }
            KeyCode::Enter => {
                if report
                    .groups
                    .get(self.duplicate_group)
                    .and_then(|group| group.paths.get(self.duplicate_path))
                    .is_some()
                {
                    self.screen = Screen::ConfirmDuplicate;
                }
            }
            KeyCode::Esc | KeyCode::Char('q') => self.screen = Screen::Menu,
            _ => {}
        }
    }

    fn handle_settings_key(&mut self, key: KeyEvent) -> Result<()> {
        match key.code {
            KeyCode::Char('+') | KeyCode::Right => {
                self.settings.workers = (self.settings.workers + 1).min(64)
            }
            KeyCode::Char('-') | KeyCode::Left => {
                self.settings.workers = self.settings.workers.saturating_sub(1).max(1)
            }
            KeyCode::Char('a') => self.settings.ascii = !self.settings.ascii,
            KeyCode::Char('r') => self.settings.resource_saver = !self.settings.resource_saver,
            KeyCode::Esc | KeyCode::Enter => self.screen = Screen::Menu,
            _ => {}
        }
        self.settings.save()?;
        self.analyzer = Analyzer::default_location(if self.settings.resource_saver {
            1
        } else {
            self.settings.workers.min(available_parallelism())
        })?;
        Ok(())
    }

    fn handle_mouse(&mut self, row: u16, button: MouseButton) -> Result<()> {
        if button != MouseButton::Left {
            return Ok(());
        }
        match self.screen {
            Screen::Menu if row >= 6 => {
                let index = usize::from(row.saturating_sub(6));
                if index < 7 {
                    self.menu_selection = index;
                    self.handle_menu_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))?;
                }
            }
            Screen::Drives if row >= 6 => {
                self.drive_selection =
                    usize::from(row.saturating_sub(6)).min(self.drives.len().saturating_sub(1));
                self.handle_drive_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            }
            Screen::DirectoryPicker if row >= 8 => {
                self.directory_picker_selection = usize::from(row.saturating_sub(8))
                    .min(self.directory_picker_entries.len().saturating_sub(1));
                if let Some(path) = self
                    .directory_picker_entries
                    .get(self.directory_picker_selection)
                {
                    self.directory_picker_path = path.clone();
                    if let Err(error) = self.load_directory_picker() {
                        self.status = format!("Cannot browse folder: {error:#}");
                    }
                }
            }
            Screen::Results if row >= 6 => {
                self.entry_selection = usize::from(row.saturating_sub(6))
                    .min(self.visible_entries().len().saturating_sub(1));
                self.handle_result_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))?;
            }
            Screen::Cleanup if row >= 6 => {
                self.cleanup_selection = usize::from(row.saturating_sub(6))
                    .min(self.cleanup_items.len().saturating_sub(1));
                self.handle_cleanup_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
            }
            _ => {}
        }
        Ok(())
    }
}

pub fn run() -> Result<()> {
    let _guard = TerminalGuard::enter()?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;
    let mut app = App::new()?;
    run_loop(&mut terminal, &mut app)
}

fn run_loop(terminal: &mut AppTerminal, app: &mut App) -> Result<()> {
    while !app.should_exit {
        if app.screen == Screen::Welcome
            && app.welcome_started.elapsed() >= Duration::from_millis(1800)
        {
            app.screen = Screen::Menu;
        }
        app.poll_background();
        terminal.draw(|frame| draw(frame, app))?;
        if event::poll(Duration::from_millis(100))? {
            match event::read()? {
                Event::Key(key) if key.kind == crossterm::event::KeyEventKind::Press => {
                    app.handle_key(key)?
                }
                Event::Mouse(mouse) if let MouseEventKind::Down(MouseButton::Left) = mouse.kind => {
                    app.handle_mouse(mouse.row, MouseButton::Left)?
                }
                Event::Mouse(mouse)
                    if matches!(
                        mouse.kind,
                        MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
                    ) =>
                {
                    let code = if matches!(mouse.kind, MouseEventKind::ScrollUp) {
                        KeyCode::Up
                    } else {
                        KeyCode::Down
                    };
                    if matches!(
                        app.screen,
                        Screen::Results
                            | Screen::Cleanup
                            | Screen::Duplicates
                            | Screen::Menu
                            | Screen::Drives
                            | Screen::DirectoryPicker
                    ) {
                        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE))?;
                    }
                }
                Event::Resize(_, _) => {}
                _ => {}
            }
        }
    }
    Ok(())
}

fn draw(frame: &mut Frame<'_>, app: &App) {
    let areas = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(5),
            Constraint::Min(8),
            Constraint::Length(3),
        ])
        .split(frame.area());
    let border_type = if app.settings.ascii {
        BorderType::Plain
    } else {
        BorderType::Rounded
    };
    let header = Block::default()
        .borders(Borders::ALL)
        .border_type(border_type)
        .border_style(Style::default().fg(Color::Cyan));
    let title = Paragraph::new(Line::from(vec![
        Span::styled(
            " TREE ANALYZER ",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("cross-platform disk analysis"),
    ]))
    .block(header);
    frame.render_widget(title, areas[0]);

    let body = Block::default()
        .borders(Borders::ALL)
        .border_type(border_type)
        .border_style(Style::default().fg(Color::DarkGray));
    frame.render_widget(body.clone(), areas[1]);
    let inner = body.inner(areas[1]);
    match app.screen {
        Screen::Welcome => draw_welcome(frame, inner, app),
        Screen::Menu => draw_menu(frame, inner, app),
        Screen::Drives => draw_drives(frame, inner, app),
        Screen::DirectoryPicker => draw_directory_picker(frame, inner, app),
        Screen::PathInput => draw_path_input(frame, inner, app),
        Screen::Scanning => draw_scanning(frame, inner, app),
        Screen::Results => draw_results(frame, inner, app),
        Screen::Cleanup => draw_cleanup(frame, inner, app),
        Screen::ConfirmCleanup => draw_confirm_cleanup(frame, inner, app),
        Screen::Duplicates => draw_duplicates(frame, inner, app),
        Screen::ConfirmDuplicate => draw_confirm_duplicate(frame, inner, app),
        Screen::History => draw_history(frame, inner, app),
        Screen::Settings => draw_settings(frame, inner, app),
    }
    let footer = Paragraph::new(Text::from(vec![
        Line::from(app.status.clone()),
        Line::from(help_text(app.screen)),
    ]))
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(border_type)
            .border_style(Style::default().fg(Color::DarkGray)),
    )
    .wrap(Wrap { trim: true });
    frame.render_widget(footer, areas[2]);
}

fn draw_welcome(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let phase = (app.welcome_started.elapsed().as_millis() / 180) as usize % 4;
    let dots = ".".repeat(phase);
    let logo = [
        "  _______ _____  ______ ______",
        " |__   __|  __ \\|  ____|  ____|",
        "    | |  | |__) | |__  | |__   ",
        "    | |  |  _  /|  __| |  __|  ",
        "    | |  | | \\ \\| |____| |____ ",
        "    |_|  |_|  \\_\\______|______|",
    ];
    let mut lines = logo
        .iter()
        .map(|line| {
            Line::from(Span::styled(
                *line,
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ))
        })
        .collect::<Vec<_>>();
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        format!("CROSS-PLATFORM DISK ANALYZER{dots}"),
        Style::default().fg(Color::Gray),
    )));
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "Press any key to continue",
        Style::default().fg(Color::DarkGray),
    )));
    let height = lines.len().min(usize::from(u16::MAX)) as u16;
    let centered = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(area.height.saturating_sub(height) / 2),
            Constraint::Length(height),
            Constraint::Min(area.height.saturating_sub(height) / 2),
        ])
        .split(area);
    frame.render_widget(
        Paragraph::new(lines).alignment(ratatui::layout::Alignment::Center),
        centered[1],
    );
}

fn draw_menu(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let labels = [
        "Scan drive",
        "Scan directory",
        "Smart cleanup",
        "Find duplicate files",
        "Scan history",
        "Settings",
        "Exit",
    ];
    let items = labels
        .iter()
        .enumerate()
        .map(|(index, label)| {
            let marker = if index == app.menu_selection {
                "› "
            } else {
                "  "
            };
            ListItem::new(format!("{marker}{label}")).style(if index == app.menu_selection {
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::Gray)
            })
        })
        .collect::<Vec<_>>();
    let list = List::new(items)
        .block(Block::default().title(" Main menu ").borders(Borders::NONE))
        .highlight_symbol(" ");
    let mut state = ListState::default().with_selected(Some(app.menu_selection));
    frame.render_stateful_widget(list, area, &mut state);
}

fn draw_drives(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let items = app
        .drives
        .iter()
        .enumerate()
        .map(|(index, (name, mount, total, available, filesystem))| {
            let used = total.saturating_sub(*available);
            let percent = if *total == 0 {
                0
            } else {
                used.saturating_mul(100) / total
            };
            let bar = usage_bar(percent as usize, 24, app.settings.ascii);
            let color = match percent {
                0..=69 => Color::Green,
                70..=89 => Color::Yellow,
                _ => Color::Red,
            };
            let line = Line::from(vec![
                Span::styled(
                    format!("{:<12}", name),
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(format!("  {}  ", display_path(mount))),
                Span::styled(format!("{bar} {:>3}%", percent), Style::default().fg(color)),
                Span::raw(format!(
                    "  {} used / {} free / {} total  ·  {}",
                    format_bytes(used as u128),
                    format_bytes(*available as u128),
                    format_bytes(*total as u128),
                    filesystem
                )),
            ]);
            ListItem::new(line).style(if index == app.drive_selection {
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::Gray)
            })
        })
        .collect::<Vec<_>>();
    frame.render_widget(
        List::new(items).block(
            Block::default()
                .title(" Mounted filesystems ")
                .borders(Borders::NONE),
        ),
        area,
    );
}

fn draw_directory_picker(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let header = format!(
        "{}\n{} folder(s){}",
        display_path(&app.directory_picker_path),
        app.directory_picker_entries.len(),
        if app.directory_picker_truncated {
            " shown; listing capped at 1,000"
        } else {
            ""
        }
    );
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(2), Constraint::Min(4)])
        .split(area);
    frame.render_widget(
        Paragraph::new(header).style(Style::default().fg(Color::Gray)),
        chunks[0],
    );
    let items = app
        .directory_picker_entries
        .iter()
        .enumerate()
        .map(|(index, path)| {
            let name = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy();
            ListItem::new(format!(
                "{}  {}",
                if index == app.directory_picker_selection {
                    "›"
                } else {
                    " "
                },
                name
            ))
            .style(if index == app.directory_picker_selection {
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::Gray)
            })
        })
        .collect::<Vec<_>>();
    frame.render_widget(List::new(items), chunks[1]);
}

fn draw_path_input(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let text = format!(
        "Directory path:\n\n{}\n\nUse a native path; links at the selected root are rejected.",
        app.path_input
    );
    frame.render_widget(Paragraph::new(text).wrap(Wrap { trim: true }), area);
}

fn draw_scanning(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let current = app
        .progress
        .current_path
        .as_deref()
        .map(display_path)
        .unwrap_or_default();
    let elapsed = app.task_started.elapsed();
    let elapsed_seconds = elapsed.as_secs_f64().max(0.001);
    let files_per_second = app.progress.files as f64 / elapsed_seconds;
    let text = format!(
        "{}\n\n{} files · {} directories · {} logical bytes · {} unreadable\n{} files/s · {:.1}s elapsed\n\nCurrent: {}",
        app.status,
        app.progress.files,
        app.progress.directories,
        format_bytes(app.progress.logical_bytes),
        app.progress.errors,
        format_bytes(files_per_second as u128),
        elapsed.as_secs_f64(),
        current
    );
    let phase = (elapsed.as_millis() % 1600) as f64 / 1600.0;
    let pulse = if phase < 0.5 {
        phase * 1.6
    } else {
        (1.0 - phase) * 1.6
    };
    let gauge = Gauge::default()
        .block(Block::default().title(" Live scan ").borders(Borders::NONE))
        .gauge_style(Style::default().fg(Color::Cyan))
        .ratio(pulse.clamp(0.08, 0.8))
        .label(if app.cancel.load(Ordering::Relaxed) {
            "Cancelling…"
        } else {
            "Scanning · progress is indeterminate · Esc cancels"
        });
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(5), Constraint::Min(3)])
        .split(area);
    frame.render_widget(Paragraph::new(text).wrap(Wrap { trim: true }), chunks[0]);
    frame.render_widget(gauge, chunks[1]);
}

fn draw_results(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let current = app
        .path_stack
        .last()
        .map(|path| display_path(path))
        .unwrap_or_default();
    let total = app
        .summary
        .as_ref()
        .map(|summary| summary.logical_bytes)
        .unwrap_or(0);
    let entries = app.visible_entries();
    let items = entries
        .iter()
        .map(|entry| {
            let ratio = if total == 0 {
                0.0
            } else {
                (entry.logical_bytes as f64 / total as f64).clamp(0.0, 1.0)
            };
            let percent = ratio * 100.0;
            let bar = usage_bar(percent as usize, 12, app.settings.ascii);
            let kind = match entry.kind {
                EntryKind::Directory => "DIR ",
                EntryKind::File => "FILE",
                EntryKind::Symlink => "LINK",
                EntryKind::Other => "OTHER",
            };
            let line = format!(
                "{kind}  {:<32} {:>10} {:>5.1}% [{bar}]  {} files",
                entry.name,
                format_bytes(u128::from(entry.logical_bytes)),
                percent,
                entry.files
            );
            ListItem::new(line)
        })
        .collect::<Vec<_>>();
    let next_page = if entries.len() == 1000 { "+" } else { "" };
    let search = if app.search.is_empty() {
        String::new()
    } else {
        format!(" · search: {}", app.search)
    };
    let header = format!(
        " {} · sort: {:?} · page {} · {}{} entries{}",
        current,
        app.sort_order,
        app.entry_page + 1,
        entries.len(),
        next_page,
        search
    );
    let list = List::new(items)
        .block(Block::default().title(header).borders(Borders::NONE))
        .highlight_style(
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("› ");
    let mut state =
        ListState::default().with_selected((!entries.is_empty()).then_some(app.entry_selection));
    if area.width < 100 {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(6), Constraint::Length(5)])
            .split(area);
        frame.render_stateful_widget(list, chunks[0], &mut state);
        draw_entry_details(frame, chunks[1], entries.get(app.entry_selection).copied());
        return;
    }
    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(70), Constraint::Percentage(30)])
        .split(area);
    frame.render_stateful_widget(list, chunks[0], &mut state);
    let side = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(8), Constraint::Min(5)])
        .split(chunks[1]);
    draw_entry_details(frame, side[0], entries.get(app.entry_selection).copied());
    let largest = app
        .largest_entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let name = entry.name.chars().take(17).collect::<String>();
            ListItem::new(format!(
                "{:>2}. {:<17} {}",
                index + 1,
                name,
                format_bytes(u128::from(entry.logical_bytes))
            ))
        })
        .collect::<Vec<_>>();
    frame.render_widget(
        List::new(largest).block(
            Block::default()
                .title(" Top 20 · files and folders ")
                .borders(Borders::NONE),
        ),
        side[1],
    );
}

fn draw_entry_details(frame: &mut Frame<'_>, area: Rect, entry: Option<&IndexedChild>) {
    let Some(entry) = entry else {
        frame.render_widget(
            Paragraph::new("Select a file or directory to inspect its details.")
                .block(Block::default().title(" Details ").borders(Borders::NONE))
                .wrap(Wrap { trim: true }),
            area,
        );
        return;
    };
    let allocated = entry
        .allocated_bytes
        .map(|bytes| format_bytes(u128::from(bytes)))
        .unwrap_or_else(|| "unknown".to_owned());
    let text = format!(
        "{}\nLogical: {}\nOn disk: {}\nFiles: {} · Directories: {}",
        crate::platform::display_path(&entry.path),
        format_bytes(u128::from(entry.logical_bytes)),
        allocated,
        entry.files,
        entry.directories
    );
    frame.render_widget(
        Paragraph::new(text)
            .block(
                Block::default()
                    .title(" Selected entry ")
                    .borders(Borders::NONE),
            )
            .wrap(Wrap { trim: true }),
        area,
    );
}

fn draw_cleanup(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let items = app
        .cleanup_items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let selected = app.cleanup_selected.get(index).copied().unwrap_or(false);
            let check = if selected { "[x]" } else { "[ ]" };
            let line = format!(
                "{check} {:<12} logical {:>10} · recoverable {:>10}  {}",
                risk_name(item.risk),
                format_bytes(u128::from(item.logical_bytes)),
                item.allocated_bytes
                    .map(|bytes| format_bytes(u128::from(bytes)))
                    .unwrap_or_else(|| "unknown".to_owned()),
                display_path(&item.path)
            );
            let color = match item.risk {
                Risk::Safe => Color::Green,
                Risk::Low => Color::Blue,
                Risk::Review => Color::Yellow,
                Risk::Protected => Color::Red,
            };
            ListItem::new(Line::from(vec![
                Span::styled(line, Style::default().fg(color)),
                Span::raw(format!("\n    {} · {}", item.reason, item.consequence)),
            ]))
            .style(if index == app.cleanup_selection {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            })
        })
        .collect::<Vec<_>>();
    frame.render_widget(
        List::new(items).block(
            Block::default()
                .title(" Smart cleanup · recommendations only ")
                .borders(Borders::NONE),
        ),
        area,
    );
}

fn draw_confirm_cleanup(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let count = app
        .cleanup_selected
        .iter()
        .filter(|selected| **selected)
        .count();
    draw_dialog(
        frame,
        area,
        "Confirm move to system trash",
        &format!(
            "Move {count} selected SAFE/LOW items to trash?\nThe paths and metadata will be rechecked immediately before each move.\nPress Y to confirm or Escape to cancel."
        ),
        Color::Yellow,
    );
}

fn draw_duplicates(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let Some(report) = &app.duplicate_report else {
        frame.render_widget(Paragraph::new("No duplicate report is available."), area);
        return;
    };
    if report.groups.is_empty() {
        frame.render_widget(
            Paragraph::new(format!(
                "No duplicate groups found.\n{} candidates skipped.",
                report.files_skipped
            )),
            area,
        );
        return;
    }
    let group = &report.groups[app.duplicate_group.min(report.groups.len() - 1)];
    let top = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(4), Constraint::Min(4)])
        .split(area);
    let group_info = format!(
        "Group {}/{} · {} bytes each · reclaimable {} · BLAKE3 {}\n{} paths{} · skipped {} file(s)",
        app.duplicate_group + 1,
        report.groups.len(),
        group.logical_bytes,
        format_bytes(group.reclaimable_bytes),
        group.digest,
        group.paths.len(),
        if group.paths_truncated { "+" } else { "" },
        report.files_skipped
    );
    frame.render_widget(Paragraph::new(group_info).wrap(Wrap { trim: true }), top[0]);
    let items = group
        .paths
        .iter()
        .enumerate()
        .map(|(index, path)| {
            ListItem::new(format!(
                "{}  {}",
                if index == app.duplicate_path {
                    "›"
                } else {
                    " "
                },
                display_path(path)
            ))
            .style(if index == app.duplicate_path {
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            })
        })
        .collect::<Vec<_>>();
    frame.render_widget(List::new(items), top[1]);
}

fn draw_confirm_duplicate(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let message = app.duplicate_report.as_ref()
        .and_then(|report| report.groups.get(app.duplicate_group))
        .and_then(|group| group.paths.get(app.duplicate_path))
        .map(|path| format!(
            "Move this selected copy to the system trash?\n{}\nIts BLAKE3 content will be verified again.\nPress Y to confirm or Escape to cancel.",
            display_path(path)
        ))
        .unwrap_or_else(|| "No copy selected.".to_owned());
    draw_dialog(
        frame,
        area,
        "Confirm duplicate action",
        &message,
        Color::Yellow,
    );
}

fn draw_history(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let items = app
        .history
        .iter()
        .map(|line| ListItem::new(line.as_str()))
        .collect::<Vec<_>>();
    frame.render_widget(
        List::new(items).block(
            Block::default()
                .title(" Scan and operation history ")
                .borders(Borders::NONE),
        ),
        area,
    );
}

fn draw_settings(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let text = format!(
        "Worker threads: {}  (+ / -)\nASCII borders: {}  (A)\nResource saver: {}  (R)\n\nSettings are saved locally.",
        app.settings.workers, app.settings.ascii, app.settings.resource_saver
    );
    frame.render_widget(Paragraph::new(text).wrap(Wrap { trim: true }), area);
}

fn draw_dialog(frame: &mut Frame<'_>, area: Rect, title: &str, message: &str, color: Color) {
    let dialog = centered_rect(75, 50, area);
    frame.render_widget(
        Paragraph::new(message)
            .block(
                Block::default()
                    .title(title)
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(color)),
            )
            .wrap(Wrap { trim: true }),
        dialog,
    );
}

fn centered_rect(width: u16, height: u16, area: Rect) -> Rect {
    let horizontal = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - width) / 2),
            Constraint::Percentage(width),
            Constraint::Percentage((100 - width) / 2),
        ])
        .split(area);
    Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - height) / 2),
            Constraint::Percentage(height),
            Constraint::Percentage((100 - height) / 2),
        ])
        .split(horizontal[1])[1]
}

fn usage_bar(percent: usize, width: usize, ascii: bool) -> String {
    let filled = percent.saturating_mul(width).min(100 * width) / 100;
    let on = if ascii { "#" } else { "█" };
    let off = if ascii { "-" } else { "░" };
    format!(
        "{}{}",
        on.repeat(filled),
        off.repeat(width.saturating_sub(filled))
    )
}

fn help_text(screen: Screen) -> &'static str {
    match screen {
        Screen::Welcome => "Press any key · the menu opens automatically",
        Screen::Menu => "↑/↓ navigate · Enter select · Esc quit · mouse supported",
        Screen::Drives => "↑/↓ select filesystem · Enter scan · Esc back",
        Screen::DirectoryPicker => {
            "↑/↓ select folder · Enter open · Backspace parent · S scan here · P type path · Esc back"
        }
        Screen::PathInput => "Type a directory path · Enter scan · Esc cancel",
        Screen::Scanning => "Esc requests cancellation",
        Screen::Results => {
            "↑/↓ select · PgUp/PgDn pages · Enter browse/open · Backspace parent · / search all · S sort · O open location · Esc back"
        }
        Screen::Cleanup => {
            "↑/↓ select · Space toggle SAFE/LOW · A toggle eligible · O open location · Enter confirm · Esc back"
        }
        Screen::ConfirmCleanup | Screen::ConfirmDuplicate => "Y confirms · any other key cancels",
        Screen::Duplicates => {
            "↑/↓ copy · ←/→ group · Enter select copy to trash · O open location · Esc back"
        }
        Screen::History => "Esc back",
        Screen::Settings => "+/- workers · A ASCII · R resource saver · Enter back",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;

    fn test_app(database_path: PathBuf) -> App {
        App {
            analyzer: Analyzer::open(database_path, 1).expect("open test database"),
            settings: Settings::default(),
            screen: Screen::Welcome,
            welcome_started: Instant::now(),
            menu_selection: 0,
            drive_selection: 0,
            drives: Vec::new(),
            path_input: String::new(),
            directory_picker_path: PathBuf::new(),
            directory_picker_entries: Vec::new(),
            directory_picker_selection: 0,
            directory_picker_truncated: false,
            path_stack: Vec::new(),
            entries: Vec::new(),
            largest_entries: Vec::new(),
            entry_page: 0,
            entry_selection: 0,
            sort_order: SortOrder::Largest,
            search: String::new(),
            search_active: false,
            scan_id: None,
            summary: None,
            progress: ScanProgress::default(),
            progress_rx: None,
            task_rx: None,
            cancel: Arc::new(AtomicBool::new(false)),
            task_started: Instant::now(),
            cleanup_items: Vec::new(),
            cleanup_selected: Vec::new(),
            cleanup_selection: 0,
            duplicate_report: None,
            duplicate_group: 0,
            duplicate_path: 0,
            history: Vec::new(),
            status: "Ready".to_owned(),
            should_exit: false,
        }
    }

    #[test]
    fn welcome_and_menu_render_at_compact_and_wide_terminal_sizes() {
        let fixture = tempfile::tempdir().expect("create isolated TUI fixture");
        let mut app = test_app(fixture.path().join("index.sqlite3"));
        for (width, height) in [(72, 20), (120, 36)] {
            let backend = TestBackend::new(width, height);
            let mut terminal = Terminal::new(backend).expect("create test terminal");
            terminal
                .draw(|frame| draw(frame, &app))
                .expect("render welcome screen");
            let welcome = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>();
            assert!(welcome.contains("TREE ANALYZER"));
            assert!(welcome.contains("Press any key"));

            app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
                .expect("continue to menu");
            terminal
                .draw(|frame| draw(frame, &app))
                .expect("render main menu");
            let menu = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>();
            assert!(menu.contains("Scan drive"));
            assert!(menu.contains("Smart cleanup"));
            app.screen = Screen::Welcome;
        }
    }
}
