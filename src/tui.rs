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
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

use crate::cleanup::{self, CleanupScanReport};
use crate::cli::format_bytes;
use crate::duplicates;
use crate::model::{CleanupAdvice, DuplicateReport, EntryKind, Risk, ScanProgress, ScanSummary};
use crate::platform::{display_path, mounted_filesystems};
use crate::scanner::{Analyzer, available_parallelism};
use crate::settings::Settings;
use crate::store::{BenchView, IndexedChild, SortOrder, Store};

mod draw;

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
    CleanupDone,
    Duplicates,
    ConfirmDuplicate,
    History,
    Settings,
}

enum TaskResult {
    Scan(std::result::Result<(i64, ScanSummary), String>),
    Cleanup(std::result::Result<CleanupScanReport, String>),
    Duplicates(std::result::Result<DuplicateReport, String>),
    CleanupApplied {
        moved: usize,
        moved_paths: Vec<PathBuf>,
        failed: Vec<String>,
    },
    DuplicateApplied(std::result::Result<PathBuf, String>),
}

/// Progress of the opt-out update check shown as a banner on the home screen.
#[derive(Clone, Debug, PartialEq, Eq)]
enum UpdateState {
    Idle,
    Available(crate::update::Release),
    Downloading(String),
    Ready(PathBuf),
    Failed(String),
}

enum UpdateMsg {
    Checked(Option<crate::update::Release>),
    Downloaded(std::result::Result<PathBuf, String>),
}

struct App {
    update: UpdateState,
    update_rx: Option<Receiver<UpdateMsg>>,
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
    cleanup_sort: CleanupSort,
    duplicate_report: Option<DuplicateReport>,
    duplicate_group: usize,
    duplicate_path: usize,
    history: Vec<String>,
    status: String,
    should_exit: bool,
    /// Draw-time hit box of the main list: (first row, rows per item, first index).
    hit: std::cell::Cell<(u16, u16, usize)>,
    /// Draw-time x ranges of the six top tabs, for mouse clicks.
    tab_hits: std::cell::Cell<[(u16, u16); 6]>,
    /// Mouse-wheel scroll offset; `None` keeps the selected row in view.
    scroll_off: std::cell::Cell<Option<usize>>,
    /// Smart Cleanup was already scanned this session, so reopening it does not rescan.
    cleanup_loaded: bool,
    /// Text of the "cleanup finished" dialog.
    notice: Option<String>,
    drives_at: Instant,
    bench: BenchView,
    speed_history: Vec<u64>,
    last_sample: Instant,
    last_files: u64,
}

impl App {
    fn new() -> Result<Self> {
        let settings = Settings::load()?;
        let analyzer = Analyzer::default_location(if settings.resource_saver {
            1
        } else {
            settings.workers.min(available_parallelism())
        })?;
        let update_rx = settings.check_updates.then(|| {
            let (tx, rx) = bounded(2);
            std::thread::spawn(move || {
                // A failed check (offline, rate limit) is silent: it is only a convenience.
                if let Ok(found) = crate::update::check_latest() {
                    let _ = tx.send(UpdateMsg::Checked(found));
                }
            });
            rx
        });
        Ok(Self {
            update: UpdateState::Idle,
            update_rx,
            analyzer,
            settings,
            screen: Screen::Welcome,
            welcome_started: Instant::now(),
            menu_selection: 0,
            drive_selection: 0,
            drives: mounted_filesystems(),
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
            cleanup_sort: CleanupSort::Largest,
            duplicate_report: None,
            duplicate_group: 0,
            duplicate_path: 0,
            history: Vec::new(),
            status: String::from("Ready"),
            should_exit: false,
            hit: std::cell::Cell::new((0, 0, 0)),
            tab_hits: std::cell::Cell::new([(0, 0); 6]),
            scroll_off: std::cell::Cell::new(None),
            cleanup_loaded: false,
            notice: None,
            drives_at: Instant::now(),
            bench: BenchView::default(),
            speed_history: Vec::new(),
            last_sample: Instant::now(),
            last_files: 0,
        })
    }

    /// Reloads the stored scan-speed measurements shown on the Home screen.
    fn refresh_bench(&mut self) {
        self.bench = Store::open(self.analyzer.database_path())
            .and_then(|store| store.benchmarks(50))
            .map(|records| BenchView::from_records(&records, env!("CARGO_PKG_VERSION")))
            .unwrap_or_default();
    }

    /// Keeps the drive usage bars live while a drive-related screen is open.
    fn poll_update(&mut self) {
        let Some(rx) = &self.update_rx else { return };
        while let Ok(message) = rx.try_recv() {
            match message {
                UpdateMsg::Checked(Some(release)) => self.update = UpdateState::Available(release),
                UpdateMsg::Checked(None) => {}
                UpdateMsg::Downloaded(Ok(path)) => self.update = UpdateState::Ready(path),
                UpdateMsg::Downloaded(Err(error)) => self.update = UpdateState::Failed(error),
            }
        }
    }

    /// Downloads and verifies the new release after the user confirmed with Y.
    fn start_update_download(&mut self) {
        let UpdateState::Available(release) = self.update.clone() else {
            return;
        };
        let (tx, rx) = bounded(2);
        self.update_rx = Some(rx);
        self.update = UpdateState::Downloading(release.tag.clone());
        std::thread::spawn(move || {
            let result = crate::store::Store::data_dir()
                .map(|dir| dir.join("updates"))
                .and_then(|dir| crate::update::download_and_unpack(&release, &dir))
                .map_err(|error| format!("{error:#}"));
            let _ = tx.send(UpdateMsg::Downloaded(result));
        });
    }

    fn tick(&mut self) {
        self.poll_update();
        let watching = matches!(
            self.screen,
            Screen::Menu | Screen::Drives | Screen::Results | Screen::Cleanup | Screen::CleanupDone
        );
        if watching && self.drives_at.elapsed() >= Duration::from_secs(2) {
            self.refresh_drives();
        }
    }

    fn refresh_drives(&mut self) {
        self.drives = mounted_filesystems();
        self.drive_selection = self
            .drive_selection
            .min(self.drives.len().saturating_sub(1));
        self.drives_at = Instant::now();
    }

    fn start_scan(&mut self, root: PathBuf) {
        let (progress_tx, progress_rx) = bounded(8);
        let (result_tx, result_rx) = bounded(1);
        let analyzer = self.analyzer.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        self.progress = ScanProgress::default();
        self.task_started = Instant::now();
        self.speed_history.clear();
        self.last_files = 0;
        self.last_sample = Instant::now();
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
                self.refresh_bench();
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
                self.cleanup_loaded = true;
                self.sort_cleanup();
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
            TaskResult::CleanupApplied {
                moved,
                moved_paths,
                failed,
            } => {
                let (verb, target) = if self.settings.delete_permanently {
                    ("Deleted", "permanently")
                } else {
                    ("Moved", "to the system trash")
                };
                self.status = format!("{verb} {moved} item(s) {target}; {} failed", failed.len());
                // Drop what was just trashed so it is not listed (or re-applied) again.
                let mut kept = Vec::with_capacity(self.cleanup_items.len());
                let mut freed: u64 = 0;
                for item in std::mem::take(&mut self.cleanup_items) {
                    if moved_paths.contains(&item.path) {
                        freed = freed.saturating_add(item.allocated_bytes.unwrap_or(0));
                    } else {
                        kept.push(item);
                    }
                }
                self.notice = Some(format!(
                    "{verb} {moved} item(s) {target}.\nFreed about {}.\n{} item(s) failed.\n\nNothing was rescanned; press R in Cleanup to scan again.",
                    format_bytes(u128::from(freed)),
                    failed.len()
                ));
                self.history = failed;
                self.screen = Screen::CleanupDone;
                self.refresh_drives();
                self.cleanup_items = kept;
                self.cleanup_selected = vec![false; self.cleanup_items.len()];
                self.cleanup_selection = self
                    .cleanup_selection
                    .min(self.cleanup_items.len().saturating_sub(1));
            }
            TaskResult::DuplicateApplied(Ok(trashed)) => {
                self.screen = Screen::Duplicates;
                self.status = "Selected duplicate moved to system trash.".to_owned();
                if let Some(report) = &mut self.duplicate_report {
                    for group in &mut report.groups {
                        if let Some(position) = group.paths.iter().position(|p| *p == trashed) {
                            group.paths.remove(position);
                            let freed = u128::from(group.logical_bytes);
                            group.reclaimable_bytes = group.reclaimable_bytes.saturating_sub(freed);
                            report.reclaimable_bytes =
                                report.reclaimable_bytes.saturating_sub(freed);
                        }
                    }
                    report.groups.retain(|group| group.paths.len() > 1);
                    self.duplicate_group = self
                        .duplicate_group
                        .min(report.groups.len().saturating_sub(1));
                    self.duplicate_path = 0;
                }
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
        let permanent = self.settings.delete_permanently;
        self.status = if permanent {
            "Revalidating selected paths and deleting them permanently"
        } else {
            "Revalidating selected paths and moving them to system trash"
        }
        .to_owned();
        thread::spawn(move || {
            let mut moved = 0usize;
            let mut moved_paths = Vec::new();
            let mut failed = Vec::new();
            for item in selected {
                match cleanup::apply_to_trash(&analyzer, &item, permanent) {
                    Ok(()) => {
                        moved += 1;
                        moved_paths.push(item.path.clone());
                    }
                    Err(error) => failed.push(format!(
                        "{}: {error:#}",
                        crate::platform::display_path(&item.path)
                    )),
                }
            }
            let _ = result_tx.send(TaskResult::CleanupApplied {
                moved,
                moved_paths,
                failed,
            });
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
        let permanent = self.settings.delete_permanently;
        self.status = "Verifying selected duplicate content before removing it".to_owned();
        thread::spawn(move || {
            let result =
                duplicates::trash_duplicate(&analyzer, &path, expected_size, &digest, permanent)
                    .map(|()| path.clone())
                    .map_err(|error| format!("{error:#}"));
            let _ = result_tx.send(TaskResult::DuplicateApplied(result));
        });
    }

    fn handle_key(&mut self, key: KeyEvent) -> Result<()> {
        // Keyboard input brings the view back to the selection.
        self.scroll_off.set(None);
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
        // Shortcuts are case-insensitive (Caps Lock / Shift); text entry keeps its case.
        let key = match key.code {
            KeyCode::Char(character)
                if self.screen != Screen::PathInput && character.is_alphabetic() =>
            {
                KeyEvent::new(KeyCode::Char(character.to_ascii_lowercase()), key.modifiers)
            }
            _ => key,
        };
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
            Screen::CleanupDone => {
                self.screen = Screen::Cleanup;
                self.notice = None;
            }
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
                    self.refresh_drives();
                    self.drive_selection = 0;
                    self.screen = Screen::Drives;
                }
                1 => self.open_directory_picker()?,
                2 => self.open_cleanup(),
                3 => self.start_duplicates()?,
                4 => self.open_history()?,
                5 => self.screen = Screen::Settings,
                _ => self.should_exit = true,
            },
            KeyCode::Char('y') => self.start_update_download(),
            KeyCode::Char('q') | KeyCode::Esc => self.should_exit = true,
            _ => {}
        }
        Ok(())
    }

    /// Opens Smart Cleanup, reusing the earlier result instead of rescanning.
    fn open_cleanup(&mut self) {
        if self.cleanup_loaded {
            self.screen = Screen::Cleanup;
        } else {
            self.start_cleanup();
        }
    }

    fn open_history(&mut self) -> Result<()> {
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
        self.history.extend(
            store
                .history()?
                .into_iter()
                .map(|(path, action, bytes, result)| {
                    format!(
                        "{action} {} {} ({result})",
                        format_bytes(bytes as u128),
                        display_path(&path)
                    )
                }),
        );
        self.screen = Screen::History;
        Ok(())
    }

    /// Switches to a top tab (0 Home .. 5 Settings), as when it is clicked.
    fn open_tab(&mut self, tab: usize) -> Result<()> {
        if matches!(
            self.screen,
            Screen::Welcome
                | Screen::Scanning
                | Screen::ConfirmCleanup
                | Screen::ConfirmDuplicate
                | Screen::PathInput
        ) {
            return Ok(());
        }
        self.notice = None;
        match tab {
            0 => self.screen = Screen::Menu,
            1 => {
                if self.scan_id.is_some() && !self.path_stack.is_empty() {
                    self.screen = Screen::Results;
                } else {
                    self.refresh_drives();
                    self.screen = Screen::Drives;
                }
            }
            2 => self.open_cleanup(),
            3 => {
                if self.duplicate_report.is_some() {
                    self.screen = Screen::Duplicates;
                } else {
                    self.start_duplicates()?;
                }
            }
            4 => self.open_history()?,
            _ => self.screen = Screen::Settings,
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
            KeyCode::Char('r') | KeyCode::Char('R') => self.start_cleanup(),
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
            KeyCode::PageUp => self.cleanup_selection = self.cleanup_selection.saturating_sub(10),
            KeyCode::PageDown => {
                self.cleanup_selection =
                    (self.cleanup_selection + 10).min(self.cleanup_items.len().saturating_sub(1))
            }
            KeyCode::Home => self.cleanup_selection = 0,
            KeyCode::End => self.cleanup_selection = self.cleanup_items.len().saturating_sub(1),
            KeyCode::Char('s') => {
                self.cleanup_sort = self.cleanup_sort.next();
                self.sort_cleanup();
                self.status = format!("Sorted by {}", self.cleanup_sort.label());
            }
            KeyCode::Char('a') => {
                let select = self.cleanup_items.iter().zip(&self.cleanup_selected).any(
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
            KeyCode::Char('d') => {
                self.settings.delete_permanently = !self.settings.delete_permanently
            }
            KeyCode::Char('u') => self.settings.check_updates = !self.settings.check_updates,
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

    /// Mouse wheel: scrolls the view without moving the selection where the
    /// list has a scrollbar; elsewhere it steps the selection.
    fn handle_wheel(&mut self, up: bool) -> Result<()> {
        let len = match self.screen {
            Screen::Results => self.entries.len(),
            Screen::Cleanup => self.cleanup_items.len(),
            Screen::Drives => self.drives.len(),
            Screen::DirectoryPicker => self.directory_picker_entries.len(),
            Screen::Duplicates | Screen::Menu => {
                let code = if up { KeyCode::Up } else { KeyCode::Down };
                return self.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
            }
            _ => return Ok(()),
        };
        let current = self.scroll_off.get().unwrap_or(self.hit.get().2);
        let next = if up {
            current.saturating_sub(3)
        } else {
            (current + 3).min(len.saturating_sub(1))
        };
        self.scroll_off.set(Some(next));
        Ok(())
    }

    fn handle_mouse(&mut self, col: u16, row: u16, button: MouseButton) -> Result<()> {
        if button != MouseButton::Left {
            return Ok(());
        }
        if row == 0 {
            let tab = self
                .tab_hits
                .get()
                .iter()
                .position(|&(start, end)| end > start && col >= start && col < end);
            if let Some(tab) = tab {
                self.scroll_off.set(None);
                return self.open_tab(tab);
            }
            return Ok(());
        }
        self.scroll_off.set(None);
        let (top, per, first) = self.hit.get();
        if per == 0 || row < top {
            return Ok(());
        }
        let index = first + usize::from((row - top) / per);
        match self.screen {
            Screen::Menu if index < 7 => {
                self.menu_selection = index;
                self.handle_menu_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))?;
            }
            Screen::Drives if !self.drives.is_empty() => {
                let index = index.min(self.drives.len() - 1);
                if index == self.drive_selection {
                    self.handle_drive_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
                } else {
                    self.drive_selection = index;
                }
            }
            Screen::DirectoryPicker if !self.directory_picker_entries.is_empty() => {
                self.directory_picker_selection =
                    index.min(self.directory_picker_entries.len() - 1);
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
            Screen::Results if !self.entries.is_empty() => {
                let index = index.min(self.entries.len() - 1);
                if index == self.entry_selection {
                    self.handle_result_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))?;
                } else {
                    self.entry_selection = index;
                }
            }
            Screen::Cleanup if !self.cleanup_items.is_empty() => {
                self.cleanup_selection = index.min(self.cleanup_items.len() - 1);
                self.handle_cleanup_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
            }
            _ => {}
        }
        Ok(())
    }

    fn sample_speed(&mut self) {
        if self.screen != Screen::Scanning {
            return;
        }
        let dt = self.last_sample.elapsed();
        if dt < Duration::from_millis(250) {
            return;
        }
        let files = self.progress.files;
        let rate = files.saturating_sub(self.last_files) as f64 / dt.as_secs_f64();
        self.speed_history.push(rate as u64);
        if self.speed_history.len() > 400 {
            self.speed_history.remove(0);
        }
        self.last_files = files;
        self.last_sample = Instant::now();
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CleanupSort {
    Largest,
    Smallest,
    Risk,
    Path,
}

impl CleanupSort {
    fn next(self) -> Self {
        match self {
            Self::Largest => Self::Smallest,
            Self::Smallest => Self::Risk,
            Self::Risk => Self::Path,
            Self::Path => Self::Largest,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Largest => "largest first",
            Self::Smallest => "smallest first",
            Self::Risk => "risk, then size",
            Self::Path => "path",
        }
    }
}

impl App {
    /// Re-sorts the cleanup list, keeping checkmarks and the highlighted item.
    fn sort_cleanup(&mut self) {
        let current = self
            .cleanup_items
            .get(self.cleanup_selection)
            .map(|item| item.path.clone());
        let size = |item: &CleanupAdvice| item.allocated_bytes.unwrap_or(0);
        let rank = |risk: Risk| match risk {
            Risk::Safe => 0,
            Risk::Low => 1,
            Risk::Review => 2,
            Risk::Protected => 3,
        };
        let mut pairs: Vec<(CleanupAdvice, bool)> = std::mem::take(&mut self.cleanup_items)
            .into_iter()
            .zip(std::mem::take(&mut self.cleanup_selected))
            .collect();
        match self.cleanup_sort {
            CleanupSort::Largest => pairs.sort_by_key(|(item, _)| std::cmp::Reverse(size(item))),
            CleanupSort::Smallest => pairs.sort_by_key(|(item, _)| size(item)),
            CleanupSort::Risk => {
                pairs.sort_by_key(|(item, _)| (rank(item.risk), std::cmp::Reverse(size(item))))
            }
            CleanupSort::Path => pairs.sort_by(|(a, _), (b, _)| a.path.cmp(&b.path)),
        }
        (self.cleanup_items, self.cleanup_selected) = pairs.into_iter().unzip();
        self.cleanup_selection = current
            .and_then(|path| self.cleanup_items.iter().position(|item| item.path == path))
            .unwrap_or(0);
    }
}

pub fn run() -> Result<()> {
    let _guard = TerminalGuard::enter()?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;
    let mut app = App::new()?;
    app.refresh_bench();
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
        app.sample_speed();
        app.tick();
        terminal.draw(|frame| draw::draw(frame, app))?;
        if event::poll(Duration::from_millis(100))? {
            match event::read()? {
                Event::Key(key) if key.kind == crossterm::event::KeyEventKind::Press => {
                    app.handle_key(key)?
                }
                Event::Mouse(mouse) if let MouseEventKind::Down(MouseButton::Left) = mouse.kind => {
                    app.handle_mouse(mouse.column, mouse.row, MouseButton::Left)?
                }
                Event::Mouse(mouse) if matches!(mouse.kind, MouseEventKind::ScrollUp) => {
                    app.handle_wheel(true)?
                }
                Event::Mouse(mouse) if matches!(mouse.kind, MouseEventKind::ScrollDown) => {
                    app.handle_wheel(false)?
                }
                Event::Resize(_, _) => {}
                _ => {}
            }
        }
    }
    Ok(())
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
            cleanup_sort: CleanupSort::Largest,
            duplicate_report: None,
            duplicate_group: 0,
            duplicate_path: 0,
            history: Vec::new(),
            status: "Ready".to_owned(),
            should_exit: false,
            hit: std::cell::Cell::new((0, 0, 0)),
            tab_hits: std::cell::Cell::new([(0, 0); 6]),
            scroll_off: std::cell::Cell::new(None),
            cleanup_loaded: false,
            notice: None,
            drives_at: Instant::now(),
            bench: BenchView::default(),
            speed_history: Vec::new(),
            last_sample: Instant::now(),
            last_files: 0,
            update: UpdateState::Idle,
            update_rx: None,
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
                .draw(|frame| draw::draw(frame, &app))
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
                .draw(|frame| draw::draw(frame, &app))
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

    #[test]
    fn a_key_selects_all_safe_and_low_then_clears_them() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut app = test_app(dir.path().join("index.sqlite"));
        let advice = |risk| crate::model::CleanupAdvice {
            path: PathBuf::from("x"),
            logical_bytes: 1,
            allocated_bytes: None,
            risk,
            reason: String::new(),
            consequence: String::new(),
            modified_unix: None,
            file_identity: None,
            link_count: None,
        };
        app.cleanup_items = vec![advice(Risk::Safe), advice(Risk::Low), advice(Risk::Review)];
        app.cleanup_selected = vec![false; 3];
        let a = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE);
        app.handle_cleanup_key(a);
        assert_eq!(app.cleanup_selected, vec![true, true, false]);
        app.handle_cleanup_key(a);
        assert_eq!(app.cleanup_selected, vec![false, false, false]);
        // Caps Lock / Shift deliver an uppercase 'A': it must work the same.
        app.screen = Screen::Cleanup;
        let upper = KeyEvent::new(KeyCode::Char('A'), KeyModifiers::SHIFT);
        app.handle_key(upper).expect("key");
        assert_eq!(app.cleanup_selected, vec![true, true, false]);
    }

    #[test]
    fn s_key_sorts_cleanup_by_size_and_keeps_selection_with_item() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut app = test_app(dir.path().join("index.sqlite"));
        let advice = |name: &str, size: u64| crate::model::CleanupAdvice {
            path: PathBuf::from(name),
            logical_bytes: size,
            allocated_bytes: Some(size),
            risk: Risk::Safe,
            reason: String::new(),
            consequence: String::new(),
            modified_unix: None,
            file_identity: None,
            link_count: None,
        };
        app.cleanup_items = vec![advice("b", 10), advice("a", 30), advice("c", 20)];
        app.cleanup_selected = vec![true, false, false];
        app.cleanup_selection = 0; // "b"
        app.sort_cleanup();
        let names: Vec<_> = app.cleanup_items.iter().map(|i| i.path.clone()).collect();
        assert_eq!(
            names,
            vec![PathBuf::from("a"), PathBuf::from("c"), PathBuf::from("b")]
        );
        // The checkmark and the highlight followed "b".
        assert_eq!(app.cleanup_selected, vec![false, false, true]);
        assert_eq!(app.cleanup_selection, 2);
        let s = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE);
        app.handle_cleanup_key(s); // Smallest
        assert_eq!(app.cleanup_items[0].path, PathBuf::from("b"));
        assert_eq!(app.cleanup_selected, vec![true, false, false]);
    }

    fn screen_text(app: &App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
        terminal
            .draw(|frame| draw::draw(frame, app))
            .expect("render");
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    #[test]
    fn results_scanning_cleanup_and_settings_render_without_panics() {
        let fixture = tempfile::tempdir().expect("fixture");
        let mut app = test_app(fixture.path().join("index.sqlite3"));
        app.summary = Some(ScanSummary {
            files: 1200,
            directories: 80,
            logical_bytes: 5_000_000,
            ..ScanSummary::default()
        });
        app.entries = (0..9)
            .map(|i| IndexedChild {
                row_id: i,
                path: PathBuf::from(format!("/demo/item{i}")),
                name: format!("item{i}"),
                kind: if i % 2 == 0 {
                    EntryKind::Directory
                } else {
                    EntryKind::File
                },
                logical_bytes: 900_000 / (i as u64 + 1),
                allocated_bytes: None,
                modified_unix: None,
                files: 10,
                directories: 1,
                file_identity: None,
                link_count: None,
            })
            .collect();
        app.largest_entries = app.entries.clone();
        app.path_stack = vec![PathBuf::from("/demo")];
        for (width, height) in [(60, 18), (72, 20), (100, 30), (140, 40), (30, 8)] {
            for screen in [
                Screen::Results,
                Screen::Scanning,
                Screen::Cleanup,
                Screen::Duplicates,
                Screen::History,
                Screen::Settings,
                Screen::Drives,
                Screen::DirectoryPicker,
                Screen::PathInput,
                Screen::Menu,
            ] {
                app.screen = screen;
                let _ = screen_text(&app, width, height);
            }
        }
        app.screen = Screen::Results;
        let text = screen_text(&app, 140, 40);
        assert!(text.contains("Treemap"));
        assert!(text.contains("item0"));
        assert!(text.contains("Total size"));
    }

    fn results_app(fixture: &tempfile::TempDir) -> App {
        let mut app = test_app(fixture.path().join("index.sqlite3"));
        app.entries = (0..40)
            .map(|i| IndexedChild {
                row_id: i,
                path: PathBuf::from(format!("/demo/item{i}")),
                name: format!("item{i}"),
                kind: EntryKind::File,
                logical_bytes: 1000 - i as u64,
                allocated_bytes: None,
                modified_unix: None,
                files: 1,
                directories: 0,
                file_identity: None,
                link_count: None,
            })
            .collect();
        app.path_stack = vec![PathBuf::from("/demo")];
        app.screen = Screen::Results;
        app
    }

    #[test]
    fn wheel_scrolls_the_view_without_moving_the_selection() {
        let fixture = tempfile::tempdir().expect("fixture");
        let mut app = results_app(&fixture);
        app.entry_selection = 2;
        let _ = screen_text(&app, 100, 20);
        app.handle_wheel(false).expect("wheel");
        assert_eq!(app.entry_selection, 2);
        assert_eq!(app.scroll_off.get(), Some(3));
        let text = screen_text(&app, 100, 20);
        assert!(text.contains("item10"));
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE))
            .expect("key");
        assert_eq!(app.entry_selection, 3);
        assert_eq!(app.scroll_off.get(), None);
    }

    #[test]
    fn clicking_a_top_tab_switches_screen_and_second_click_is_needed_to_open_rows() {
        let fixture = tempfile::tempdir().expect("fixture");
        let mut app = results_app(&fixture);
        let _ = screen_text(&app, 120, 30);
        let hits = app.tab_hits.get();
        assert!(hits.iter().all(|&(start, end)| end > start));
        // Settings is the sixth tab.
        app.handle_mouse(hits[5].0, 0, MouseButton::Left)
            .expect("click");
        assert_eq!(app.screen, Screen::Settings);
        app.handle_mouse(hits[0].0, 0, MouseButton::Left)
            .expect("click");
        assert_eq!(app.screen, Screen::Menu);
        // Cleanup tab without a prior scan would start one; with a cached result it must not.
        app.cleanup_loaded = true;
        app.handle_mouse(hits[2].0, 0, MouseButton::Left)
            .expect("click");
        assert_eq!(app.screen, Screen::Cleanup);
        assert!(app.task_rx.is_none());
    }

    #[test]
    fn first_click_selects_a_result_row_without_opening_it() {
        let fixture = tempfile::tempdir().expect("fixture");
        let mut app = results_app(&fixture);
        let _ = screen_text(&app, 120, 30);
        let (top, per, first) = app.hit.get();
        assert!(per > 0);
        app.handle_mouse(5, top + per * 2, MouseButton::Left)
            .expect("click");
        assert_eq!(app.entry_selection, first + 2);
        assert_eq!(app.screen, Screen::Results);
    }
}
