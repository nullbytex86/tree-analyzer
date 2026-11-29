use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};

use crate::model::{EntryKind, ScanSummary};
use crate::platform::{bytes_to_path, path_to_bytes};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS scans (
    id INTEGER PRIMARY KEY,
    root BLOB NOT NULL,
    started_at INTEGER NOT NULL,
    completed_at INTEGER,
    status TEXT NOT NULL,
    summary_json TEXT
);
CREATE TABLE IF NOT EXISTS entries (
    scan_id INTEGER NOT NULL REFERENCES scans(id) ON DELETE CASCADE,
    path BLOB NOT NULL,
    parent_path BLOB NOT NULL,
    name TEXT NOT NULL,
    kind INTEGER NOT NULL,
    logical_bytes INTEGER NOT NULL,
    allocated_bytes INTEGER,
    modified_unix INTEGER,
    file_identity BLOB,
    link_count INTEGER,
    PRIMARY KEY (scan_id, path)
);
CREATE INDEX IF NOT EXISTS entries_parent ON entries(scan_id, parent_path);
CREATE TABLE IF NOT EXISTS directory_totals (
    scan_id INTEGER NOT NULL REFERENCES scans(id) ON DELETE CASCADE,
    path BLOB NOT NULL,
    parent_path BLOB NOT NULL,
    direct_files INTEGER NOT NULL DEFAULT 0,
    direct_directories INTEGER NOT NULL DEFAULT 0,
    files INTEGER NOT NULL DEFAULT 0,
    directories INTEGER NOT NULL DEFAULT 0,
    logical_bytes INTEGER NOT NULL DEFAULT 0,
    allocated_bytes INTEGER,
    PRIMARY KEY (scan_id, path)
);
CREATE INDEX IF NOT EXISTS directory_parent ON directory_totals(scan_id, parent_path);
CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS operations (
    id INTEGER PRIMARY KEY,
    path BLOB NOT NULL,
    action TEXT NOT NULL,
    bytes INTEGER NOT NULL,
    completed_at INTEGER NOT NULL,
    result TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS state (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS benchmarks (
    id INTEGER PRIMARY KEY,
    version TEXT NOT NULL,
    os TEXT NOT NULL,
    root BLOB NOT NULL,
    entries INTEGER NOT NULL,
    files INTEGER NOT NULL,
    millis INTEGER NOT NULL,
    workers INTEGER NOT NULL,
    recorded_at INTEGER NOT NULL
);
";

struct FileTotals {
    grandparent: Vec<u8>,
    count: u64,
    logical: u64,
    allocated: Option<u64>,
}

/// Smallest scan (in entries) that is meaningful as a speed measurement.
pub const BENCH_MIN_ENTRIES: u64 = 2_000;

/// One completed scan's speed, kept locally so versions can be compared on the same folder.
#[derive(Debug, Clone)]
pub struct BenchRecord {
    pub version: String,
    pub os: String,
    pub root: PathBuf,
    pub entries: u64,
    pub files: u64,
    pub millis: u64,
    pub workers: u64,
    pub recorded_at: i64,
}

impl BenchRecord {
    pub fn entries_per_second(&self) -> f64 {
        self.entries as f64 / (self.millis.max(1) as f64 / 1000.0)
    }
}

/// What the Home screen shows: this version's newest scan and, when one exists, an earlier
/// version's scan of the same folder to compare against.
#[derive(Debug, Clone, Default)]
pub struct BenchView {
    pub current: Option<BenchRecord>,
    /// Earlier version, same folder, similar size: a fair comparison.
    pub baseline: Option<BenchRecord>,
    /// Newest scan from another version when no fair comparison exists yet.
    pub other: Option<BenchRecord>,
}

impl BenchView {
    /// Percent change in speed versus the baseline (positive = faster).
    pub fn improvement_percent(&self) -> Option<f64> {
        let (current, baseline) = (self.current.as_ref()?, self.baseline.as_ref()?);
        let before = baseline.entries_per_second();
        (before > 0.0).then(|| (current.entries_per_second() / before - 1.0) * 100.0)
    }

    /// `records` must be newest first. Only scans from the same OS are compared.
    pub fn from_records(records: &[BenchRecord], version: &str) -> Self {
        let os = std::env::consts::OS;
        let same_os = |record: &&BenchRecord| record.os == os;
        let current = records
            .iter()
            .filter(same_os)
            .find(|record| record.version == version)
            .cloned();
        let others = || {
            records
                .iter()
                .filter(same_os)
                .filter(|record| record.version != version)
        };
        let baseline = current.as_ref().and_then(|current| {
            others()
                .find(|other| {
                    let (a, b) = (other.entries as f64, current.entries as f64);
                    other.root == current.root && a >= b * 0.75 && a <= b * 1.25
                })
                .cloned()
        });
        let other = if baseline.is_none() {
            others().next().cloned()
        } else {
            None
        };
        Self {
            current,
            baseline,
            other,
        }
    }
}

#[derive(Debug, Clone)]
pub struct IndexedEntry {
    pub path: PathBuf,
    pub parent_path: PathBuf,
    pub name: String,
    pub kind: EntryKind,
    pub logical_bytes: u64,
    pub allocated_bytes: Option<u64>,
    pub modified_unix: Option<i64>,
    pub file_identity: Option<Vec<u8>>,
    pub link_count: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct IndexedChild {
    pub row_id: i64,
    pub path: PathBuf,
    pub name: String,
    pub kind: EntryKind,
    pub logical_bytes: u64,
    pub allocated_bytes: Option<u64>,
    pub modified_unix: Option<i64>,
    pub files: u64,
    pub directories: u64,
    pub file_identity: Option<Vec<u8>>,
    pub link_count: Option<u64>,
}

#[derive(Debug, Clone, Copy)]
pub enum SortOrder {
    Largest,
    Name,
}

pub type FileMetadata = (PathBuf, Option<Vec<u8>>, Option<u64>);
pub type DirectoryTotals = (u64, u64, u64, Option<u64>);

pub struct Store {
    pub(crate) connection: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("cannot create {}", parent.display()))?;
        }
        let connection = Connection::open(path)
            .with_context(|| format!("cannot open database {}", path.display()))?;
        connection.busy_timeout(Duration::from_secs(10))?;
        connection.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA temp_store=FILE; PRAGMA foreign_keys=ON; PRAGMA cache_size=-65536;")?;
        connection.execute_batch(SCHEMA)?;
        connection.execute(
            "UPDATE scans SET status='abandoned' WHERE status='running'",
            [],
        )?;
        Ok(Self { connection })
    }

    pub fn record_benchmark(&self, record: &BenchRecord) -> Result<()> {
        if record.entries < BENCH_MIN_ENTRIES || record.millis == 0 {
            return Ok(());
        }
        self.connection.execute(
            "INSERT INTO benchmarks(version,os,root,entries,files,millis,workers,recorded_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                record.version,
                record.os,
                path_to_bytes(&record.root),
                record.entries,
                record.files,
                record.millis,
                record.workers,
                record.recorded_at
            ],
        )?;
        // Keep the table small: the newest 200 measurements are plenty.
        self.connection.execute(
            "DELETE FROM benchmarks WHERE id NOT IN (SELECT id FROM benchmarks ORDER BY id DESC LIMIT 200)",
            [],
        )?;
        Ok(())
    }

    /// Newest benchmark records first.
    pub fn benchmarks(&self, limit: u32) -> Result<Vec<BenchRecord>> {
        let mut statement = self.connection.prepare(
            "SELECT version,os,root,entries,files,millis,workers,recorded_at
             FROM benchmarks ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = statement.query_map([limit], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Vec<u8>>(2)?,
                row.get::<_, u64>(3)?,
                row.get::<_, u64>(4)?,
                row.get::<_, u64>(5)?,
                row.get::<_, u64>(6)?,
                row.get::<_, i64>(7)?,
            ))
        })?;
        let mut records = Vec::new();
        for row in rows {
            let (version, os, root, entries, files, millis, workers, recorded_at) = row?;
            records.push(BenchRecord {
                version,
                os,
                root: bytes_to_path(root)?,
                entries,
                files,
                millis,
                workers,
                recorded_at,
            });
        }
        Ok(records)
    }

    pub fn start_scan(&mut self, root: &Path, started_at: i64) -> Result<i64> {
        self.connection.execute(
            "INSERT INTO scans(root, started_at, status) VALUES (?1, ?2, 'running')",
            params![path_to_bytes(root), started_at],
        )?;
        Ok(self.connection.last_insert_rowid())
    }

    pub fn insert_batch(&mut self, scan_id: i64, entries: &[IndexedEntry]) -> Result<()> {
        if entries.is_empty() {
            return Ok(());
        }
        let transaction = self.connection.transaction()?;
        {
            let mut insert_entry = transaction.prepare_cached(
                "INSERT OR REPLACE INTO entries(scan_id,path,parent_path,name,kind,logical_bytes,allocated_bytes,modified_unix,file_identity,link_count)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            )?;
            let mut ensure_directory = transaction.prepare_cached(
                "INSERT INTO directory_totals(scan_id,path,parent_path,allocated_bytes) VALUES (?1,?2,?3,?4)
                 ON CONFLICT(scan_id,path) DO UPDATE SET
                    allocated_bytes=CASE WHEN directory_totals.allocated_bytes IS NULL AND excluded.allocated_bytes IS NOT NULL
                    THEN excluded.allocated_bytes ELSE directory_totals.allocated_bytes END",
            )?;
            let mut add_file = transaction.prepare_cached(
                "INSERT INTO directory_totals(scan_id,path,parent_path,direct_files,files,logical_bytes,allocated_bytes)
                 VALUES (?1,?2,?3,?4,?4,?5,?6)
                 ON CONFLICT(scan_id,path) DO UPDATE SET
                    direct_files=direct_files+excluded.direct_files, files=files+excluded.files,
                    logical_bytes=logical_bytes+excluded.logical_bytes,
                    allocated_bytes=CASE WHEN allocated_bytes IS NULL OR excluded.allocated_bytes IS NULL THEN NULL ELSE allocated_bytes+excluded.allocated_bytes END",
            )?;
            let mut add_directory = transaction.prepare_cached(
                "INSERT INTO directory_totals(scan_id,path,parent_path,direct_directories,directories,allocated_bytes)
                 VALUES (?1,?2,?3,?4,?4,?5)
                 ON CONFLICT(scan_id,path) DO UPDATE SET direct_directories=direct_directories+excluded.direct_directories,directories=directories+excluded.directories",
            )?;

            // Files in one directory arrive together, so fold their totals per parent and
            // write each parent once per batch instead of once per file.
            let mut file_adds: HashMap<Vec<u8>, FileTotals> = HashMap::new();
            let mut directory_adds: HashMap<Vec<u8>, (Vec<u8>, u64)> = HashMap::new();
            for entry in entries {
                let path = path_to_bytes(&entry.path);
                let parent = path_to_bytes(&entry.parent_path);
                let grandparent =
                    path_to_bytes(entry.parent_path.parent().unwrap_or(Path::new("")));
                let kind = match entry.kind {
                    EntryKind::Directory => 0,
                    EntryKind::File => 1,
                    EntryKind::Symlink => 2,
                    EntryKind::Other => 3,
                };
                insert_entry.execute(params![
                    scan_id,
                    path,
                    parent,
                    entry.name,
                    kind,
                    entry.logical_bytes,
                    entry.allocated_bytes,
                    entry.modified_unix,
                    entry.file_identity,
                    entry.link_count
                ])?;
                match entry.kind {
                    EntryKind::Directory => {
                        ensure_directory.execute(params![
                            scan_id,
                            path,
                            parent,
                            entry.allocated_bytes
                        ])?;
                        if !entry.parent_path.as_os_str().is_empty() {
                            directory_adds
                                .entry(parent)
                                .or_insert_with(|| (grandparent, 0))
                                .1 += 1;
                        }
                    }
                    EntryKind::File => {
                        let totals = file_adds.entry(parent).or_insert_with(|| FileTotals {
                            grandparent,
                            count: 0,
                            logical: 0,
                            allocated: Some(0),
                        });
                        totals.count += 1;
                        totals.logical = totals.logical.saturating_add(entry.logical_bytes);
                        totals.allocated = match (totals.allocated, entry.allocated_bytes) {
                            (Some(sum), Some(bytes)) => Some(sum.saturating_add(bytes)),
                            _ => None,
                        };
                    }
                    EntryKind::Symlink | EntryKind::Other => {
                        ensure_directory.execute(params![
                            scan_id,
                            parent,
                            grandparent,
                            allocated_zero()
                        ])?;
                    }
                }
            }
            for (parent, totals) in &file_adds {
                add_file.execute(params![
                    scan_id,
                    parent,
                    totals.grandparent,
                    totals.count,
                    totals.logical,
                    totals.allocated
                ])?;
            }
            for (parent, (grandparent, count)) in &directory_adds {
                add_directory.execute(params![
                    scan_id,
                    parent,
                    grandparent,
                    count,
                    allocated_zero()
                ])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn finalize_scan(
        &mut self,
        scan_id: i64,
        root: &Path,
        mut summary: ScanSummary,
        completed_at: i64,
    ) -> Result<ScanSummary> {
        self.recalculate_direct_allocations(scan_id)?;
        self.roll_up_directories(scan_id)?;
        if let Some((files, directories, logical_bytes, allocated_bytes)) =
            self.directory_totals(scan_id, root)?
        {
            summary.files = files;
            summary.directories = directories.saturating_add(1);
            summary.logical_bytes = u128::from(logical_bytes);
            summary.allocated_bytes = allocated_bytes.map(u128::from);
        }

        summary.complete = summary.errors == 0;
        let summary_json = serde_json::to_string(&summary)?;
        let status = if summary.complete {
            "complete"
        } else {
            "partial"
        };
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "UPDATE scans SET status=?4,completed_at=?2,summary_json=?3 WHERE id=?1 AND status='running'",
            params![scan_id, completed_at, summary_json, status],
        )?;
        transaction.execute(
            "INSERT INTO state(key,value) VALUES ('active_scan',?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![scan_id.to_string()],
        )?;
        transaction.commit()?;
        Ok(summary)
    }

    fn recalculate_direct_allocations(&mut self, scan_id: i64) -> Result<()> {
        #[cfg(unix)]
        {
            self.connection.execute(
                "UPDATE directory_totals AS d
                 SET allocated_bytes = CASE
                     WHEN EXISTS (
                         SELECT 1 FROM entries e
                         WHERE e.scan_id=d.scan_id AND e.parent_path=d.path AND e.kind=1
                           AND (e.allocated_bytes IS NULL OR e.link_count IS NULL
                                OR (e.link_count<>1 AND e.file_identity IS NULL))
                     ) THEN NULL
                     ELSE COALESCE((
                         SELECT SUM(e.allocated_bytes) FROM entries e
                         WHERE e.scan_id=d.scan_id AND e.parent_path=d.path AND e.kind=1
                           AND (e.link_count=1 OR e.path=(
                               SELECT MIN(alias.path) FROM entries alias
                               WHERE alias.scan_id=e.scan_id AND alias.kind=1
                                 AND alias.file_identity=e.file_identity
                           ))
                     ),0)
                 END
                 WHERE d.scan_id=?1",
                [scan_id],
            )?;
        }
        #[cfg(not(unix))]
        let _ = scan_id;
        Ok(())
    }

    pub fn fail_scan(&mut self, scan_id: i64, completed_at: i64, status: &str) -> Result<()> {
        if status != "partial" && status != "cancelled" {
            bail!("invalid failed scan status");
        }
        self.connection.execute(
            "UPDATE scans SET status=?2,completed_at=?3 WHERE id=?1 AND status='running'",
            params![scan_id, status, completed_at],
        )?;
        Ok(())
    }

    fn roll_up_directories(&mut self, scan_id: i64) -> Result<()> {
        self.connection.execute_batch(
            "DROP TABLE IF EXISTS temp.rollup_order;
             CREATE TEMP TABLE rollup_order(path BLOB,parent_path BLOB);",
        )?;
        self.connection.execute(
            "INSERT INTO temp.rollup_order(path,parent_path)
             SELECT path,parent_path FROM directory_totals WHERE scan_id=?1 ORDER BY length(path) DESC",
            [scan_id],
        )?;
        let transaction = self.connection.transaction()?;
        {
            let mut rows = transaction.prepare(
                "SELECT path,parent_path FROM temp.rollup_order ORDER BY length(path) DESC",
            )?;
            let mut cursor = rows.query([])?;
            let mut totals = transaction.prepare_cached(
                "SELECT files,directories,logical_bytes,allocated_bytes FROM directory_totals WHERE scan_id=?1 AND path=?2",
            )?;
            let mut update_parent = transaction.prepare_cached(
                "UPDATE directory_totals SET files=files+?3,directories=directories+?4,
                 logical_bytes=logical_bytes+?5,
                 allocated_bytes=CASE WHEN allocated_bytes IS NULL OR ?6 IS NULL THEN NULL ELSE allocated_bytes+?6 END
                 WHERE scan_id=?1 AND path=?2",
            )?;
            while let Some(row) = cursor.next()? {
                let path: Vec<u8> = row.get(0)?;
                let parent: Vec<u8> = row.get(1)?;
                if parent.is_empty() {
                    continue;
                }
                let (files, directories, bytes, allocated): (u64, u64, u64, Option<u64>) =
                    totals.query_row(params![scan_id, path], |row| {
                        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                    })?;
                update_parent.execute(params![
                    scan_id,
                    parent,
                    files,
                    directories,
                    bytes,
                    allocated
                ])?;
            }
        }
        transaction.commit()?;
        self.connection
            .execute("DROP TABLE IF EXISTS temp.rollup_order", [])?;
        Ok(())
    }

    pub fn active_scan(&self) -> Result<Option<i64>> {
        let value: Option<String> = self
            .connection
            .query_row(
                "SELECT value FROM state WHERE key='active_scan'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        value
            .map(|value| value.parse::<i64>().context("invalid active scan id"))
            .transpose()
    }

    pub fn root(&self, scan_id: i64) -> Result<Option<PathBuf>> {
        let bytes: Option<Vec<u8>> = self
            .connection
            .query_row(
                "SELECT root FROM scans WHERE id=?1 AND status IN ('complete','partial')",
                [scan_id],
                |row| row.get(0),
            )
            .optional()?;
        bytes.map(bytes_to_path).transpose()
    }

    pub fn summary(&self, scan_id: i64) -> Result<Option<ScanSummary>> {
        let json: Option<String> = self
            .connection
            .query_row(
                "SELECT summary_json FROM scans WHERE id=?1 AND status IN ('complete','partial')",
                [scan_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        json.map(|json| serde_json::from_str(&json).context("invalid stored scan summary"))
            .transpose()
    }

    pub fn children(
        &self,
        scan_id: i64,
        parent: &Path,
        offset: u64,
        limit: u64,
        order: SortOrder,
    ) -> Result<Vec<IndexedChild>> {
        self.children_matching(scan_id, parent, offset, limit, order, "")
    }

    pub fn children_matching(
        &self,
        scan_id: i64,
        parent: &Path,
        offset: u64,
        limit: u64,
        order: SortOrder,
        name_filter: &str,
    ) -> Result<Vec<IndexedChild>> {
        let ordering = match order {
            SortOrder::Largest => {
                "COALESCE(d.logical_bytes,e.logical_bytes) DESC,e.name COLLATE NOCASE"
            }
            SortOrder::Name => "e.name COLLATE NOCASE",
        };
        let escaped_filter = name_filter
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let pattern = format!("%{escaped_filter}%");
        let sql = format!(
            "SELECT e.path,e.name,e.kind,e.logical_bytes,e.allocated_bytes,e.modified_unix,
             COALESCE(d.files,0),COALESCE(d.directories,0),d.logical_bytes,d.allocated_bytes,e.file_identity,e.link_count,e.rowid
             FROM entries e LEFT JOIN directory_totals d ON d.scan_id=e.scan_id AND d.path=e.path
             WHERE e.scan_id=?1 AND e.parent_path=?2 AND (?3='' OR e.name LIKE ?4 ESCAPE '\\')
             ORDER BY {ordering} LIMIT ?5 OFFSET ?6"
        );
        let mut statement = self.connection.prepare(&sql)?;
        let rows = statement.query_map(
            params![
                scan_id,
                path_to_bytes(parent),
                name_filter,
                pattern,
                limit,
                offset
            ],
            |row| {
                let kind: i64 = row.get(2)?;
                let path: Vec<u8> = row.get(0)?;
                let size: u64 = row.get(3)?;
                let allocated: Option<u64> = row.get(4)?;
                let dir_size: Option<u64> = row.get(8)?;
                let dir_allocated: Option<u64> = row.get(9)?;
                Ok((
                    path,
                    row.get::<_, String>(1)?,
                    kind,
                    if kind == 0 {
                        dir_size.unwrap_or(size)
                    } else {
                        size
                    },
                    if kind == 0 { dir_allocated } else { allocated },
                    row.get::<_, Option<i64>>(5)?,
                    row.get::<_, u64>(6)?,
                    row.get::<_, u64>(7)?,
                    row.get::<_, Option<Vec<u8>>>(10)?,
                    row.get::<_, Option<u64>>(11)?,
                    row.get::<_, i64>(12)?,
                ))
            },
        )?;
        rows.map(|row| {
            let (
                path,
                name,
                kind,
                logical_bytes,
                allocated_bytes,
                modified_unix,
                files,
                directories,
                file_identity,
                link_count,
                row_id,
            ) = row?;
            Ok(IndexedChild {
                row_id,
                path: bytes_to_path(path)?,
                name,
                kind: match kind {
                    0 => EntryKind::Directory,
                    1 => EntryKind::File,
                    2 => EntryKind::Symlink,
                    _ => EntryKind::Other,
                },
                logical_bytes,
                allocated_bytes,
                modified_unix,
                files,
                directories,
                file_identity,
                link_count,
            })
        })
        .collect()
    }

    pub fn all_entries(&self, scan_id: i64) -> Result<Vec<IndexedChild>> {
        let mut statement = self.connection.prepare(
            "SELECT e.path,e.name,e.kind,e.logical_bytes,e.allocated_bytes,e.modified_unix,
             COALESCE(d.files,0),COALESCE(d.directories,0),e.file_identity,e.link_count,e.rowid
             FROM entries e LEFT JOIN directory_totals d ON d.scan_id=e.scan_id AND d.path=e.path
             WHERE e.scan_id=?1 AND e.kind=1 ORDER BY e.logical_bytes DESC",
        )?;
        let rows = statement.query_map([scan_id], |row| {
            Ok((
                row.get::<_, Vec<u8>>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, u64>(3)?,
                row.get::<_, Option<u64>>(4)?,
                row.get::<_, Option<i64>>(5)?,
                row.get::<_, u64>(6)?,
                row.get::<_, u64>(7)?,
                row.get::<_, Option<Vec<u8>>>(8)?,
                row.get::<_, Option<u64>>(9)?,
                row.get::<_, i64>(10)?,
            ))
        })?;
        rows.map(|row| {
            let (
                path,
                name,
                kind,
                logical_bytes,
                allocated_bytes,
                modified_unix,
                files,
                directories,
                file_identity,
                link_count,
                row_id,
            ) = row?;
            Ok(IndexedChild {
                row_id,
                path: bytes_to_path(path)?,
                name,
                kind: if kind == 0 {
                    EntryKind::Directory
                } else {
                    EntryKind::File
                },
                logical_bytes,
                allocated_bytes,
                modified_unix,
                files,
                directories,
                file_identity,
                link_count,
            })
        })
        .collect()
    }

    pub fn files_by_size(
        &self,
        scan_id: i64,
        size: u64,
        offset: u64,
        limit: u64,
    ) -> Result<Vec<FileMetadata>> {
        let mut statement = self.connection.prepare(
            "SELECT path,file_identity,link_count FROM entries
             WHERE scan_id=?1 AND kind=1 AND logical_bytes=?2 ORDER BY path LIMIT ?3 OFFSET ?4",
        )?;
        let rows = statement.query_map(params![scan_id, size, limit, offset], |row| {
            Ok((
                row.get::<_, Vec<u8>>(0)?,
                row.get::<_, Option<Vec<u8>>>(1)?,
                row.get::<_, Option<u64>>(2)?,
            ))
        })?;
        rows.map(|row| {
            let (path, identity, links) = row?;
            Ok((bytes_to_path(path)?, identity, links))
        })
        .collect()
    }

    pub fn largest_entries(&self, scan_id: i64, limit: u64) -> Result<Vec<IndexedChild>> {
        let mut statement = self.connection.prepare(
            "SELECT e.path,e.name,e.kind,e.logical_bytes,e.allocated_bytes,e.modified_unix,
                    COALESCE(d.logical_bytes,e.logical_bytes),COALESCE(d.allocated_bytes,e.allocated_bytes),
                    COALESCE(d.files,0),COALESCE(d.directories,0),e.file_identity,e.link_count,e.rowid
             FROM entries e
             LEFT JOIN directory_totals d ON d.scan_id=e.scan_id AND d.path=e.path
             WHERE e.scan_id=?1 AND e.kind IN (0,1) AND length(e.parent_path)>0
             ORDER BY COALESCE(d.logical_bytes,e.logical_bytes) DESC,e.name COLLATE NOCASE
             LIMIT ?2",
        )?;
        let rows = statement.query_map(params![scan_id, limit], |row| {
            Ok((
                row.get::<_, Vec<u8>>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, u64>(6)?,
                row.get::<_, Option<u64>>(7)?,
                row.get::<_, Option<i64>>(5)?,
                row.get::<_, u64>(8)?,
                row.get::<_, u64>(9)?,
                row.get::<_, Option<Vec<u8>>>(10)?,
                row.get::<_, Option<u64>>(11)?,
                row.get::<_, i64>(12)?,
            ))
        })?;
        rows.map(|row| {
            let (
                path,
                name,
                kind,
                logical_bytes,
                allocated_bytes,
                modified_unix,
                files,
                directories,
                file_identity,
                link_count,
                row_id,
            ) = row?;
            Ok(IndexedChild {
                row_id,
                path: bytes_to_path(path)?,
                name,
                kind: if kind == 0 {
                    EntryKind::Directory
                } else {
                    EntryKind::File
                },
                logical_bytes,
                allocated_bytes,
                modified_unix,
                files,
                directories,
                file_identity,
                link_count,
            })
        })
        .collect()
    }

    pub fn duplicate_sizes(&self, scan_id: i64) -> Result<Vec<(u64, u64)>> {
        let mut statement = self.connection.prepare(
            "SELECT logical_bytes,COUNT(*) FROM entries WHERE scan_id=?1 AND kind=1
             GROUP BY logical_bytes HAVING COUNT(*) > 1 ORDER BY logical_bytes DESC",
        )?;
        let rows = statement.query_map([scan_id], |row| {
            Ok((row.get::<_, u64>(0)?, row.get::<_, u64>(1)?))
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    pub fn is_complete(&self, scan_id: i64) -> Result<bool> {
        let status: Option<String> = self
            .connection
            .query_row("SELECT status FROM scans WHERE id=?1", [scan_id], |row| {
                row.get(0)
            })
            .optional()?;
        Ok(status.as_deref() == Some("complete"))
    }

    pub fn directory_totals(&self, scan_id: i64, path: &Path) -> Result<Option<DirectoryTotals>> {
        self.connection
            .query_row(
                "SELECT files,directories,logical_bytes,allocated_bytes FROM directory_totals
             WHERE scan_id=?1 AND path=?2",
                params![scan_id, path_to_bytes(path)],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn entries_page(
        &self,
        scan_id: i64,
        after_row_id: i64,
        limit: u64,
    ) -> Result<Vec<IndexedChild>> {
        let mut statement = self.connection.prepare(
            "SELECT e.path,e.name,e.kind,e.logical_bytes,e.allocated_bytes,e.modified_unix,
             COALESCE(d.logical_bytes,e.logical_bytes),COALESCE(d.allocated_bytes,e.allocated_bytes),
             COALESCE(d.files,0),COALESCE(d.directories,0),e.file_identity,e.link_count,e.rowid
             FROM entries e LEFT JOIN directory_totals d ON d.scan_id=e.scan_id AND d.path=e.path
             WHERE e.scan_id=?1 AND e.rowid>?2 ORDER BY e.rowid LIMIT ?3",
        )?;
        let rows = statement.query_map(params![scan_id, after_row_id, limit], |row| {
            Ok((
                row.get::<_, Vec<u8>>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, u64>(3)?,
                row.get::<_, Option<u64>>(4)?,
                row.get::<_, Option<i64>>(5)?,
                row.get::<_, u64>(6)?,
                row.get::<_, Option<u64>>(7)?,
                row.get::<_, u64>(8)?,
                row.get::<_, u64>(9)?,
                row.get::<_, Option<Vec<u8>>>(10)?,
                row.get::<_, Option<u64>>(11)?,
                row.get::<_, i64>(12)?,
            ))
        })?;
        rows.map(|row| {
            let (
                path,
                name,
                kind,
                logical_bytes,
                allocated_bytes,
                modified_unix,
                dir_bytes,
                dir_allocated,
                files,
                directories,
                file_identity,
                link_count,
                row_id,
            ) = row?;
            Ok(IndexedChild {
                row_id,
                path: bytes_to_path(path)?,
                name,
                kind: match kind {
                    0 => EntryKind::Directory,
                    1 => EntryKind::File,
                    2 => EntryKind::Symlink,
                    _ => EntryKind::Other,
                },
                logical_bytes: if kind == 0 { dir_bytes } else { logical_bytes },
                allocated_bytes: if kind == 0 {
                    dir_allocated
                } else {
                    allocated_bytes
                },
                modified_unix,
                files,
                directories,
                file_identity,
                link_count,
            })
        })
        .collect()
    }

    pub fn operation(&self, path: &Path, bytes: u64, result: &str, time: i64) -> Result<()> {
        self.connection.execute(
            "INSERT INTO operations(path,action,bytes,completed_at,result) VALUES (?1,'trash',?2,?3,?4)",
            params![path_to_bytes(path), bytes, time, result],
        )?;
        Ok(())
    }

    pub fn history(&self) -> Result<Vec<(PathBuf, String, i64, String)>> {
        let mut statement = self.connection.prepare(
            "SELECT path,action,bytes,result FROM operations ORDER BY completed_at DESC LIMIT 100",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, Vec<u8>>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        rows.map(|row| {
            let (path, action, bytes, result) = row?;
            Ok((bytes_to_path(path)?, action, bytes, result))
        })
        .collect()
    }

    pub fn scans(&self) -> Result<Vec<(i64, PathBuf, i64, String)>> {
        let mut statement = self.connection.prepare(
            "SELECT id,root,started_at,status FROM scans ORDER BY started_at DESC LIMIT 50",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Vec<u8>>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        rows.map(|row| {
            let (id, root, started, status) = row?;
            Ok((id, bytes_to_path(root)?, started, status))
        })
        .collect()
    }

    pub fn data_dir() -> Result<PathBuf> {
        let root = crate::platform::data_local_dir()
            .context("cannot determine application data directory")?;
        Ok(root.join("tree-analyzer"))
    }

    pub fn database_path() -> Result<PathBuf> {
        Ok(Self::data_dir()?.join("index.sqlite3"))
    }
}

pub fn checked_epoch_seconds() -> i64 {
    chrono::Utc::now().timestamp()
}

pub fn allocated_bytes(metadata: &std::fs::Metadata) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        metadata.blocks().checked_mul(512)
    }
    #[cfg(windows)]
    {
        // Ordinary NTFS files report their size as allocation (cluster slack is not
        // counted). Sparse/compressed files need a path-based query, so they are unknown here.
        windows_plain_allocation(metadata)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = metadata;
        None
    }
}

#[cfg(windows)]
const WINDOWS_SPARSE_OR_COMPRESSED: u32 = 0x200 | 0x800;

#[cfg(windows)]
fn windows_plain_allocation(metadata: &std::fs::Metadata) -> Option<u64> {
    use std::os::windows::fs::MetadataExt;
    (metadata.file_attributes() & WINDOWS_SPARSE_OR_COMPRESSED == 0).then_some(metadata.len())
}

/// Allocation size using the path when the platform needs it (Windows sparse/compressed files).
pub fn allocated_bytes_at(path: &std::path::Path, metadata: &std::fs::Metadata) -> Option<u64> {
    #[cfg(windows)]
    {
        use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};
        if metadata.file_attributes() & WINDOWS_SPARSE_OR_COMPRESSED == 0 {
            return Some(metadata.len());
        }
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut high = 0u32;
        // SAFETY: wide is NUL-terminated and outlives the call; high is a valid out pointer.
        let low = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetCompressedFileSizeW(
                wide.as_ptr(),
                &mut high,
            )
        };
        if low == u32::MAX && std::io::Error::last_os_error().raw_os_error() != Some(0) {
            return None;
        }
        Some((u64::from(high) << 32) | u64::from(low))
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        allocated_bytes(metadata)
    }
}

fn allocated_zero() -> Option<u64> {
    #[cfg(unix)]
    {
        Some(0)
    }
    #[cfg(not(unix))]
    {
        None
    }
}

#[cfg(test)]
mod bench_tests {
    use super::*;

    fn record(version: &str, entries: u64, millis: u64, root: &str) -> BenchRecord {
        BenchRecord {
            version: version.to_owned(),
            os: std::env::consts::OS.to_owned(),
            root: PathBuf::from(root),
            entries,
            files: entries,
            millis,
            workers: 4,
            recorded_at: 0,
        }
    }

    #[test]
    fn benchmark_view_compares_only_same_folder_and_similar_size() {
        let records = vec![
            record("2.0.0", 100_000, 5_000, "/data"),
            record("1.0.0", 10, 1, "/tiny"),
            record("1.0.0", 100_000, 10_000, "/data"),
        ];
        let view = BenchView::from_records(&records, "2.0.0");
        let gain = view.improvement_percent().expect("fair baseline");
        assert!((gain - 100.0).abs() < 0.001, "gain was {gain}");

        let unrelated = vec![
            record("2.0.0", 100_000, 5_000, "/data"),
            record("1.0.0", 100_000, 10_000, "/other"),
        ];
        let view = BenchView::from_records(&unrelated, "2.0.0");
        assert!(view.improvement_percent().is_none());
        assert!(view.other.is_some());
    }

    #[test]
    fn tiny_scans_are_not_recorded_and_real_ones_round_trip() {
        let dir = tempfile::tempdir().expect("fixture");
        let store = Store::open(&dir.path().join("db.sqlite3")).expect("open");
        store
            .record_benchmark(&record("1.0.0", 10, 5, "/x"))
            .expect("skip tiny");
        assert!(store.benchmarks(10).expect("list").is_empty());
        store
            .record_benchmark(&record("1.0.0", 5_000, 500, "/x"))
            .expect("record");
        let stored = store.benchmarks(10).expect("list");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].entries, 5_000);
    }
}
