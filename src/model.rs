use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EntryKind {
    Directory,
    File,
    Symlink,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Risk {
    Safe,
    Low,
    Review,
    Protected,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntryRecord {
    pub path: PathBuf,
    pub kind: EntryKind,
    pub logical_bytes: u64,
    pub allocated_bytes: Option<u64>,
    pub modified_unix: Option<i64>,
    pub file_identity: Option<Vec<u8>>,
    pub link_count: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanProgress {
    pub entries: u64,
    pub files: u64,
    pub directories: u64,
    pub logical_bytes: u128,
    pub errors: u64,
    pub current_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanSummary {
    pub entries: u64,
    pub files: u64,
    pub directories: u64,
    pub symlinks: u64,
    pub logical_bytes: u128,
    pub allocated_bytes: Option<u128>,
    pub errors: u64,
    pub complete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectorySummary {
    pub path: PathBuf,
    pub files: u64,
    pub directories: u64,
    pub logical_bytes: u128,
    pub allocated_bytes: Option<u128>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateGroup {
    pub digest: String,
    pub logical_bytes: u64,
    pub paths: Vec<PathBuf>,
    pub reclaimable_bytes: u128,
    pub paths_truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupAdvice {
    pub path: PathBuf,
    pub logical_bytes: u64,
    pub allocated_bytes: Option<u64>,
    pub risk: Risk,
    pub reason: String,
    pub consequence: String,
    pub modified_unix: Option<i64>,
    pub file_identity: Option<Vec<u8>>,
    pub link_count: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Json,
    Csv,
    Html,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateReport {
    pub groups: Vec<DuplicateGroup>,
    pub truncated: bool,
    pub files_skipped: u64,
    pub reclaimable_bytes: u128,
}
