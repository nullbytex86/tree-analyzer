pub mod cleanup;
pub mod cli;
pub mod duplicates;
pub mod model;
pub mod platform;
pub mod report;
pub mod scanner;
pub mod settings;
pub mod store;
pub mod tui;
pub mod update;

pub use model::{EntryKind, EntryRecord, Risk, ScanProgress, ScanSummary};
