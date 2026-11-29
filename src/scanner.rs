use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use anyhow::{Context, Result, bail};
use crossbeam_channel::{Receiver, Sender, bounded};
use ignore::{WalkBuilder, WalkState};

use crate::model::{EntryKind, ScanProgress, ScanSummary};
#[cfg(windows)]
use crate::platform::is_reparse_or_symlink;
use crate::platform::{
    display_path, file_identity_from, file_link_count, is_reparse_metadata, path_to_bytes,
};
use crate::store::{IndexedEntry, Store, checked_epoch_seconds};

const BATCH_SIZE: usize = 2048;

enum ScanMessage {
    Entry(IndexedEntry),
    Error,
}

#[derive(Debug, Clone)]
pub struct Analyzer {
    database_path: PathBuf,
    workers: usize,
}

impl Analyzer {
    pub fn open(database_path: PathBuf, workers: usize) -> Result<Self> {
        if workers == 0 {
            bail!("worker count must be greater than zero");
        }
        Store::open(&database_path)?;
        Ok(Self {
            database_path,
            workers,
        })
    }

    pub fn default_location(workers: usize) -> Result<Self> {
        Self::open(Store::database_path()?, workers)
    }

    pub fn database_path(&self) -> &Path {
        &self.database_path
    }

    pub fn scan(
        &self,
        root: &Path,
        cancel: Arc<AtomicBool>,
        progress_sender: Option<Sender<ScanProgress>>,
    ) -> Result<(i64, ScanSummary)> {
        let started = std::time::Instant::now();
        let metadata = std::fs::symlink_metadata(root)
            .with_context(|| format!("cannot inspect scan root {}", root.display()))?;
        if is_reparse_or_symlink(root)? || !metadata.is_dir() {
            bail!("scan root must be a real directory, not a symlink or file");
        }
        let root = root
            .canonicalize()
            .with_context(|| format!("cannot resolve scan root {}", root.display()))?;
        let mut store = Store::open(&self.database_path)?;
        let scan_id = store.start_scan(&root, checked_epoch_seconds())?;
        let (sender, receiver) = bounded::<ScanMessage>(8192);
        let progress = Arc::new(ProgressState::default());
        let walker = start_walker(
            root.clone(),
            self.workers,
            sender,
            cancel.clone(),
            progress.clone(),
        );
        let result = write_scan(
            &mut store,
            scan_id,
            &root,
            receiver,
            &cancel,
            &progress,
            progress_sender.as_ref(),
        );
        let walker_result = walker
            .join()
            .map_err(|_| anyhow::anyhow!("filesystem walker thread panicked"))?;
        if let Err(error) = result {
            store.fail_scan(scan_id, checked_epoch_seconds(), "partial")?;
            return Err(error);
        }
        if let Err(error) = walker_result {
            store.fail_scan(scan_id, checked_epoch_seconds(), "partial")?;
            return Err(error);
        }

        let was_cancelled = cancel.load(Ordering::Relaxed);
        let mut summary = ScanSummary {
            entries: progress.entries.load(Ordering::Relaxed),
            files: progress.files.load(Ordering::Relaxed),
            directories: progress.directories.load(Ordering::Relaxed),
            symlinks: progress.symlinks.load(Ordering::Relaxed),
            logical_bytes: progress.logical_bytes.load(Ordering::Relaxed) as u128,
            allocated_bytes: None,
            errors: progress.errors.load(Ordering::Relaxed),
            complete: !was_cancelled && progress.errors.load(Ordering::Relaxed) == 0,
        };
        if was_cancelled {
            store.fail_scan(scan_id, checked_epoch_seconds(), "cancelled")?;
            return Ok((scan_id, summary));
        }
        summary = store.finalize_scan(scan_id, &root, summary, checked_epoch_seconds())?;
        // Best effort: a failed benchmark note must never fail a finished scan.
        let _ = store.record_benchmark(&crate::store::BenchRecord {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            os: std::env::consts::OS.to_owned(),
            root: root.clone(),
            entries: progress.entries.load(Ordering::Relaxed),
            files: summary.files,
            millis: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            workers: self.workers as u64,
            recorded_at: checked_epoch_seconds(),
        });
        Ok((scan_id, summary))
    }
}

#[derive(Default)]
struct ProgressState {
    entries: AtomicU64,
    files: AtomicU64,
    directories: AtomicU64,
    symlinks: AtomicU64,
    logical_bytes: AtomicU64,
    errors: AtomicU64,
    current_path: Mutex<Option<PathBuf>>,
}

impl ProgressState {
    fn increment(counter: &AtomicU64, value: u64) {
        // A single relaxed fetch_add; u64 counters cannot realistically overflow, and this
        // avoids a compare-and-swap retry loop that contends across every worker thread.
        counter.fetch_add(value, Ordering::Relaxed);
    }

    fn snapshot(&self) -> ScanProgress {
        ScanProgress {
            entries: self.entries.load(Ordering::Relaxed),
            files: self.files.load(Ordering::Relaxed),
            directories: self.directories.load(Ordering::Relaxed),
            logical_bytes: self.logical_bytes.load(Ordering::Relaxed) as u128,
            errors: self.errors.load(Ordering::Relaxed),
            current_path: self.current_path.lock().ok().and_then(|path| path.clone()),
        }
    }
}

fn start_walker(
    root: PathBuf,
    workers: usize,
    sender: Sender<ScanMessage>,
    cancel: Arc<AtomicBool>,
    progress: Arc<ProgressState>,
) -> thread::JoinHandle<Result<()>> {
    thread::spawn(move || {
        let mut builder = WalkBuilder::new(&root);
        builder
            .threads(workers)
            .follow_links(false)
            .standard_filters(false)
            .hidden(false);
        // Windows junctions report as directories, so they need an explicit check. On Unix the
        // walker never follows symlinks and `d_type` already says "symlink", so skip the stat.
        #[cfg(windows)]
        builder.filter_entry(|entry| {
            !entry.file_type().is_some_and(|kind| kind.is_dir())
                || !is_reparse_or_symlink(entry.path()).unwrap_or(true)
        });
        let visitor_root = root.clone();
        builder.build_parallel().run(|| {
            let sender = sender.clone();
            let cancel = cancel.clone();
            let progress = progress.clone();
            let root = visitor_root.clone();
            let mut seen = 0u32;
            Box::new(move |entry| {
                if cancel.load(Ordering::Relaxed) {
                    return WalkState::Quit;
                }
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(_) => {
                        ProgressState::increment(&progress.errors, 1);
                        return WalkState::Continue;
                    }
                };
                let path = entry.into_path();
                // The "current path" is only a display hint: refresh it occasionally instead of
                // locking a shared mutex and cloning a path for every single entry.
                seen = seen.wrapping_add(1);
                if seen.is_multiple_of(256)
                    && let Ok(mut current) = progress.current_path.lock()
                {
                    *current = Some(path.clone());
                }
                match indexed_entry(&path, &root) {
                    Ok(indexed) => {
                        ProgressState::increment(&progress.entries, 1);
                        match indexed.kind {
                            EntryKind::File => {
                                ProgressState::increment(&progress.files, 1);
                                ProgressState::increment(
                                    &progress.logical_bytes,
                                    indexed.logical_bytes,
                                );
                            }
                            EntryKind::Directory => {
                                ProgressState::increment(&progress.directories, 1)
                            }
                            EntryKind::Symlink => ProgressState::increment(&progress.symlinks, 1),
                            EntryKind::Other => {}
                        }
                        if sender.send(ScanMessage::Entry(indexed)).is_err() {
                            return WalkState::Quit;
                        }
                    }
                    Err(_) => {
                        ProgressState::increment(&progress.errors, 1);
                        if sender.send(ScanMessage::Error).is_err() {
                            return WalkState::Quit;
                        }
                    }
                }
                WalkState::Continue
            })
        });
        Ok(())
    })
}

fn indexed_entry(path: &Path, root: &Path) -> Result<IndexedEntry> {
    let metadata = std::fs::symlink_metadata(path)
        .with_context(|| format!("cannot inspect {}", display_path(path)))?;
    let is_reparse = is_reparse_metadata(&metadata);
    let kind = if is_reparse {
        EntryKind::Symlink
    } else if metadata.is_dir() {
        EntryKind::Directory
    } else if metadata.is_file() {
        EntryKind::File
    } else {
        EntryKind::Other
    };
    let parent_path = if path == root {
        PathBuf::new()
    } else {
        path.parent().unwrap_or(Path::new("")).to_path_buf()
    };
    let name = path
        .file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned();
    let modified_unix = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|duration| i64::try_from(duration.as_secs()).ok());
    Ok(IndexedEntry {
        path: path.to_path_buf(),
        parent_path,
        name,
        kind,
        logical_bytes: if kind == EntryKind::File {
            metadata.len()
        } else {
            0
        },
        allocated_bytes: if kind == EntryKind::File {
            crate::store::allocated_bytes_at(path, &metadata)
        } else {
            allocated_zero()
        },
        modified_unix,
        file_identity: if kind == EntryKind::File {
            file_identity_from(path, &metadata)
        } else {
            None
        },
        link_count: if kind == EntryKind::File {
            file_link_count(path, &metadata)
        } else {
            None
        },
    })
}

fn write_scan(
    store: &mut Store,
    scan_id: i64,
    root: &Path,
    receiver: Receiver<ScanMessage>,
    cancel: &AtomicBool,
    progress: &ProgressState,
    progress_sender: Option<&Sender<ScanProgress>>,
) -> Result<()> {
    let mut batch = Vec::with_capacity(BATCH_SIZE);
    let mut entries_since_progress = 0u64;
    while let Ok(message) = receiver.recv() {
        match message {
            ScanMessage::Entry(entry) => batch.push(entry),
            ScanMessage::Error => {}
        }
        if batch.len() >= BATCH_SIZE {
            store.insert_batch(scan_id, &batch)?;
            batch.clear();
        }
        entries_since_progress += 1;
        if entries_since_progress.is_multiple_of(128)
            && let Some(sender) = progress_sender
        {
            let _ = sender.try_send(progress.snapshot());
        }
        if cancel.load(Ordering::Relaxed) {
            continue;
        }
    }
    if !batch.is_empty() {
        store.insert_batch(scan_id, &batch)?;
    }
    if !cancel.load(Ordering::Relaxed) && !root.exists() {
        bail!("scan root disappeared while scanning");
    }
    Ok(())
}

pub fn available_parallelism() -> usize {
    std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(1)
        .clamp(1, 16)
}

pub fn native_root_key(root: &Path) -> Vec<u8> {
    path_to_bytes(root)
}

#[cfg(unix)]
fn allocated_zero() -> Option<u64> {
    Some(0)
}

#[cfg(not(unix))]
fn allocated_zero() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{SortOrder, Store};
    use std::fs;

    #[test]
    fn scan_rolls_up_directories_and_does_not_follow_symlinks() {
        let fixture = tempfile::tempdir().expect("create isolated scan fixture");
        let root = fixture.path().join("scan");
        let nested = root.join("資料");
        fs::create_dir_all(&nested).expect("create nested directory");
        fs::write(root.join("root.bin"), b"12345").expect("write root file");
        fs::write(nested.join("child.bin"), b"abc").expect("write nested file");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&nested, root.join("linked-directory"))
                .expect("create fixture symlink");
        }

        let analyzer =
            Analyzer::open(fixture.path().join("index.sqlite3"), 2).expect("open database");
        let (scan_id, summary) = analyzer
            .scan(&root, Arc::new(AtomicBool::new(false)), None)
            .expect("scan fixture");
        assert!(summary.complete);
        let store = Store::open(analyzer.database_path()).expect("open store");
        let stored_root = store
            .root(scan_id)
            .expect("read root")
            .expect("root present");
        assert_eq!(summary.files, 2, "{summary:?}");
        assert_eq!(summary.logical_bytes, 8);
        #[cfg(unix)]
        assert_eq!(summary.symlinks, 1);
        let root_entries = store
            .children(scan_id, &stored_root, 0, 20, SortOrder::Largest)
            .expect("query root");
        #[cfg(unix)]
        assert_eq!(root_entries.len(), 3);
        #[cfg(windows)]
        assert_eq!(root_entries.len(), 2);
        let nested_entry = root_entries
            .iter()
            .find(|entry| entry.name == "資料")
            .expect("find nested directory");
        assert_eq!(nested_entry.logical_bytes, 3);
        assert_eq!(nested_entry.files, 1);

        let children = store
            .children(scan_id, &nested_entry.path, 0, 20, SortOrder::Largest)
            .expect("query nested directory");
        assert_eq!(children.len(), 1);
        assert_eq!(children[0].logical_bytes, 3);
        #[cfg(unix)]
        assert!(
            root_entries
                .iter()
                .any(|entry| entry.kind == EntryKind::Symlink)
        );
    }

    #[test]
    fn scan_root_must_be_a_real_directory() {
        let fixture = tempfile::tempdir().expect("create isolated scan fixture");
        let file = fixture.path().join("file");
        fs::write(&file, b"not a directory").expect("write fixture");
        let analyzer =
            Analyzer::open(fixture.path().join("index.sqlite3"), 1).expect("open database");
        assert!(
            analyzer
                .scan(&file, Arc::new(AtomicBool::new(false)), None)
                .is_err()
        );
    }

    #[test]
    fn directory_search_is_case_insensitive_and_escapes_like_wildcards() {
        let fixture = tempfile::tempdir().expect("create isolated search fixture");
        let root = fixture.path().join("scan");
        fs::create_dir(&root).expect("create scan root");
        for name in ["Alpha.txt", "a_100%.txt", "beta.txt"] {
            fs::write(root.join(name), name.as_bytes()).expect("write fixture file");
        }
        let analyzer =
            Analyzer::open(fixture.path().join("index.sqlite3"), 1).expect("open database");
        let (scan_id, summary) = analyzer
            .scan(&root, Arc::new(AtomicBool::new(false)), None)
            .expect("scan fixture");
        assert!(summary.complete);
        let stored_root = Store::open(analyzer.database_path())
            .expect("open store")
            .root(scan_id)
            .expect("read root")
            .expect("root present");
        let store = Store::open(analyzer.database_path()).expect("open store");

        let alpha = store
            .children_matching(scan_id, &stored_root, 0, 10, SortOrder::Name, "ALPHA")
            .expect("search case-insensitively");
        assert_eq!(alpha.len(), 1);
        assert_eq!(alpha[0].name, "Alpha.txt");

        let literal_wildcards = store
            .children_matching(scan_id, &stored_root, 0, 10, SortOrder::Name, "%")
            .expect("search a literal percent character");
        assert_eq!(literal_wildcards.len(), 1);
        assert_eq!(literal_wildcards[0].name, "a_100%.txt");
    }

    #[cfg(unix)]
    #[test]
    fn directory_totals_do_not_double_count_hardlink_allocations() {
        let fixture = tempfile::tempdir().expect("create isolated hard-link fixture");
        let root = fixture.path().join("scan");
        let nested = root.join("nested");
        fs::create_dir_all(&nested).expect("create nested directory");
        let original = root.join("a.bin");
        fs::write(&original, b"hard-linked data").expect("write fixture");
        fs::hard_link(&original, nested.join("b.bin")).expect("create fixture hard link");
        let expected_allocated =
            crate::store::allocated_bytes(&fs::metadata(&original).expect("read file metadata"))
                .expect("Unix allocated size is available");
        let analyzer =
            Analyzer::open(fixture.path().join("index.sqlite3"), 2).expect("open database");
        let (_scan_id, summary) = analyzer
            .scan(&root, Arc::new(AtomicBool::new(false)), None)
            .expect("scan hard-link fixture");
        assert!(summary.complete);
        assert_eq!(
            summary.allocated_bytes,
            Some(u128::from(expected_allocated))
        );
    }
}
