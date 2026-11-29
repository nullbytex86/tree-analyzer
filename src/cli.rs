use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Subcommand, ValueEnum};
use crossbeam_channel::bounded;

use crate::cleanup;
use crate::duplicates;
use crate::model::{ExportFormat, Risk};
use crate::report;
use crate::scanner::{Analyzer, available_parallelism};
use crate::settings::Settings;
use crate::store::{Store, checked_epoch_seconds};

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Scan a directory and store a snapshot (optionally export it)
    Scan {
        /// Directory to scan
        path: PathBuf,
        /// Export the snapshot in this format
        #[arg(long, value_enum)]
        format: Option<FormatArg>,
        /// File to write the export to
        #[arg(long)]
        output: Option<PathBuf>,
        /// Number of scanner worker threads
        #[arg(long, conflicts_with = "resource_saver")]
        workers: Option<usize>,
        /// Use fewer threads to stay light on the system
        #[arg(long)]
        resource_saver: bool,
    },
    /// Show cleanup recommendations for the latest snapshot (dry run by default)
    Cleanup {
        /// Only list recommendations (default)
        #[arg(long, conflicts_with = "apply")]
        dry_run: bool,
        /// Move confirmed SAFE/LOW items to the system trash (asks first)
        #[arg(long)]
        apply: bool,
    },
    /// Find content-verified duplicate files in the latest snapshot
    Duplicates,
    /// Export the latest snapshot as JSON, CSV or HTML
    Report {
        /// Export format
        #[arg(long, value_enum)]
        format: Option<FormatArg>,
        /// File to write the report to
        #[arg(long)]
        output: Option<PathBuf>,
    },
    /// List recent scans
    History,
    /// View or change settings
    Settings {
        /// Default number of scanner worker threads
        #[arg(long)]
        workers: Option<usize>,
        /// Use ASCII-only drawing characters
        #[arg(long, conflicts_with = "disable_ascii")]
        ascii: bool,
        /// Turn ASCII mode off
        #[arg(long)]
        disable_ascii: bool,
        /// Enable resource-saver mode
        #[arg(long, conflicts_with = "disable_resource_saver")]
        resource_saver: bool,
        /// Disable resource-saver mode
        #[arg(long)]
        disable_resource_saver: bool,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum FormatArg {
    Json,
    Csv,
    Html,
}

impl From<FormatArg> for ExportFormat {
    fn from(value: FormatArg) -> Self {
        match value {
            FormatArg::Json => Self::Json,
            FormatArg::Csv => Self::Csv,
            FormatArg::Html => Self::Html,
        }
    }
}

pub fn run(command: Command) -> Result<()> {
    match command {
        Command::Scan {
            path,
            format,
            output,
            workers,
            resource_saver,
        } => scan(path, format, output, workers, resource_saver),
        Command::Cleanup { dry_run, apply } => cleanup_command(dry_run, apply),
        Command::Duplicates => duplicates_command(),
        Command::Report { format, output } => report_command(format, output),
        Command::History => history_command(),
        Command::Settings {
            workers,
            ascii,
            disable_ascii,
            resource_saver,
            disable_resource_saver,
        } => settings_command(
            workers,
            ascii,
            disable_ascii,
            resource_saver,
            disable_resource_saver,
        ),
    }
}

fn scan(
    path: PathBuf,
    format: Option<FormatArg>,
    output: Option<PathBuf>,
    workers: Option<usize>,
    resource_saver: bool,
) -> Result<()> {
    let mut settings = Settings::load()?;
    if resource_saver {
        settings.resource_saver = true;
    }
    let worker_count = workers.unwrap_or_else(|| {
        if settings.resource_saver {
            1
        } else {
            settings.workers.min(available_parallelism())
        }
    });
    let analyzer = Analyzer::default_location(worker_count)?;
    let cancel = Arc::new(AtomicBool::new(false));
    let ctrl_c_cancel = cancel.clone();
    ctrlc::set_handler(move || ctrl_c_cancel.store(true, Ordering::Relaxed))
        .context("cannot install Ctrl+C cancellation handler")?;
    let (progress_tx, progress_rx) = bounded(8);
    let thread_analyzer = analyzer.clone();
    let thread_path = path.clone();
    let thread_cancel = cancel.clone();
    let worker =
        thread::spawn(move || thread_analyzer.scan(&thread_path, thread_cancel, Some(progress_tx)));
    while !worker.is_finished() {
        while let Ok(progress) = progress_rx.try_recv() {
            let current = progress
                .current_path
                .as_deref()
                .map(crate::platform::display_path)
                .unwrap_or_default();
            print!(
                "\r{} files · {} dirs · {} · {}",
                progress.files,
                progress.directories,
                format_bytes(progress.logical_bytes),
                current
            );
            let _ = std::io::stdout().flush();
        }
        thread::sleep(Duration::from_millis(100));
    }
    let result = worker
        .join()
        .map_err(|_| anyhow::anyhow!("scan worker panicked"))??;
    println!();
    let (scan_id, summary) = result;
    println!(
        "Scan {}: {} files, {} directories, {} logical, {} allocated, {} errors{}",
        scan_id,
        summary.files,
        summary.directories,
        format_bytes(summary.logical_bytes),
        summary
            .allocated_bytes
            .map(format_bytes)
            .unwrap_or_else(|| "unknown".to_owned()),
        summary.errors,
        if summary.complete {
            ""
        } else {
            " (partial or cancelled)"
        }
    );
    if let Some(output) = output {
        let output_format = format
            .map(Into::into)
            .map(Ok)
            .unwrap_or_else(|| report::format_from_path(&output))?;
        report::export_snapshot(&analyzer, scan_id, output_format, &output)?;
        println!("Report written to {}", output.display());
    }
    Ok(())
}

fn active_snapshot(analyzer: &Analyzer) -> Result<i64> {
    Store::open(analyzer.database_path())?
        .active_scan()?
        .context("no scan history yet; run `tree-analyzer scan <directory>` first")
}

fn cleanup_command(dry_run: bool, apply: bool) -> Result<()> {
    if !dry_run && !apply {
        return cleanup_command(true, false);
    }
    let analyzer = Analyzer::default_location(1)?;
    let cleanup_report =
        cleanup::scan_known_locations(&analyzer, Arc::new(AtomicBool::new(false)), None)?;
    let advice = cleanup_report.recommendations;
    for issue in cleanup_report.issues {
        eprintln!("Cleanup scan warning: {issue}");
    }
    if advice.is_empty() {
        println!("No cleanup recommendations were found in this complete scan.");
        return Ok(());
    }
    for (index, item) in advice.iter().enumerate() {
        println!(
            "{:>3}. {:<16} logical {:>10} · reclaimable {:>10}  {}",
            index + 1,
            risk_name(item.risk),
            format_bytes(u128::from(item.logical_bytes)),
            item.allocated_bytes
                .map(|bytes| format_bytes(u128::from(bytes)))
                .unwrap_or_else(|| "unknown".to_owned()),
            crate::platform::display_path(&item.path)
        );
        println!("     {} Consequence: {}", item.reason, item.consequence);
    }
    if !apply {
        let eligible = advice
            .iter()
            .filter(|item| matches!(item.risk, Risk::Safe | Risk::Low))
            .count();
        println!(
            "{eligible} SAFE/LOW items can be moved to system trash with `tree-analyzer cleanup --apply`."
        );
        println!("Dry run only; no files were changed.");
        return Ok(());
    }
    if !std::io::stdin().is_terminal() {
        bail!("cleanup --apply requires an interactive terminal for confirmation");
    }
    let eligible = advice
        .iter()
        .filter(|item| matches!(item.risk, Risk::Safe | Risk::Low))
        .count();
    if eligible == 0 {
        println!("No SAFE or LOW RISK items are eligible for cleanup.");
        return Ok(());
    }
    let permanent = crate::settings::Settings::load()?.delete_permanently;
    if permanent {
        print!(
            "PERMANENTLY DELETE {eligible} SAFE/LOW items (no trash, cannot be undone)? Type 'yes' to confirm: "
        );
    } else {
        print!("Move {eligible} SAFE/LOW items to the system trash? Type 'yes' to confirm: ");
    }
    std::io::stdout().flush()?;
    let mut confirmation = String::new();
    std::io::stdin().read_line(&mut confirmation)?;
    if confirmation.trim() != "yes" {
        println!("Cancelled; no files were changed.");
        return Ok(());
    }
    let mut moved = 0usize;
    let mut failed = 0usize;
    for item in advice
        .iter()
        .filter(|item| matches!(item.risk, Risk::Safe | Risk::Low))
    {
        match cleanup::apply_to_trash(&analyzer, item, permanent) {
            Ok(()) => moved += 1,
            Err(error) => {
                failed += 1;
                eprintln!(
                    "Could not move {} to trash: {error:#}",
                    crate::platform::display_path(&item.path)
                );
            }
        }
    }
    let verb = if permanent { "Deleted" } else { "Moved" };
    let target = if permanent { "permanently" } else { "to trash" };
    println!("{verb} {moved} item(s) {target}; {failed} failed.");
    Ok(())
}

fn duplicates_command() -> Result<()> {
    let analyzer = Analyzer::default_location(1)?;
    let scan_id = active_snapshot(&analyzer)?;
    let report = duplicates::find_duplicates(&analyzer, scan_id)?;
    if report.groups.is_empty() {
        println!("No duplicate files found.");
    }
    for (index, group) in report.groups.iter().enumerate() {
        println!(
            "Group {} · {} bytes each · reclaimable {} · BLAKE3 {}",
            index + 1,
            group.logical_bytes,
            format_bytes(group.reclaimable_bytes),
            group.digest
        );
        for path in &group.paths {
            println!("  {}", crate::platform::display_path(path));
        }
        if group.paths_truncated {
            println!("  (path list truncated)");
        }
    }
    if report.truncated {
        println!("Duplicate group list was capped at 500 groups.");
    }
    if report.files_skipped > 0 {
        println!(
            "{} files changed or could not be read during hashing; those candidates were excluded.",
            report.files_skipped
        );
    }
    println!(
        "Estimated reclaimable space: {}",
        format_bytes(report.reclaimable_bytes)
    );
    Ok(())
}

fn report_command(format: Option<FormatArg>, output: Option<PathBuf>) -> Result<()> {
    let analyzer = Analyzer::default_location(1)?;
    let scan_id = active_snapshot(&analyzer)?;
    let store = Store::open(analyzer.database_path())?;
    let summary = store
        .summary(scan_id)?
        .context("active scan summary is unavailable")?;
    let Some(output) = output else {
        if format.is_some() {
            bail!("provide --output when selecting an export format");
        }
        println!(
            "Scan {scan_id}: {} files, {} directories, {}, {} errors{}",
            summary.files,
            summary.directories,
            format_bytes(summary.logical_bytes),
            summary.errors,
            if summary.complete { "" } else { " (partial)" }
        );
        return Ok(());
    };
    let format = format
        .map(Into::into)
        .map(Ok)
        .unwrap_or_else(|| report::format_from_path(&output))?;
    report::export_snapshot(&analyzer, scan_id, format, &output)?;
    println!("Report written to {}", output.display());
    Ok(())
}

fn history_command() -> Result<()> {
    let analyzer = Analyzer::default_location(1)?;
    let store = Store::open(analyzer.database_path())?;
    println!("Recent scans:");
    for (id, root, started, status) in store.scans()? {
        let when = chrono::DateTime::from_timestamp(started, 0)
            .map(|date| date.to_rfc3339())
            .unwrap_or_else(|| "unknown time".to_owned());
        println!("  #{id:<5} {status:<10} {when}  {}", root.display());
    }
    println!("Recent cleanup operations:");
    for (path, action, bytes, result) in store.history()? {
        println!(
            "  {action:<8} {:>10}  {}  ({result})",
            format_bytes(bytes as u128),
            crate::platform::display_path(&path)
        );
    }
    Ok(())
}

fn settings_command(
    workers: Option<usize>,
    ascii: bool,
    disable_ascii: bool,
    resource_saver: bool,
    disable_resource_saver: bool,
) -> Result<()> {
    let mut settings = Settings::load()?;
    let changed =
        workers.is_some() || ascii || disable_ascii || resource_saver || disable_resource_saver;
    if let Some(workers) = workers {
        settings.workers = workers;
    }
    if ascii {
        settings.ascii = true;
    }
    if disable_ascii {
        settings.ascii = false;
    }
    if resource_saver {
        settings.resource_saver = true;
    }
    if disable_resource_saver {
        settings.resource_saver = false;
    }
    if changed {
        settings.save()?;
    }
    println!(
        "Workers: {}\nASCII mode: {}\nResource saver: {}",
        settings.workers, settings.ascii, settings.resource_saver
    );
    if changed {
        println!("Settings saved.");
    }
    Ok(())
}

pub fn risk_name(risk: Risk) -> &'static str {
    match risk {
        Risk::Safe => "SAFE",
        Risk::Low => "LOW RISK",
        Risk::Review => "REVIEW",
        Risk::Protected => "PROTECTED",
    }
}

pub fn format_bytes(bytes: u128) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

pub fn scan_history(analyzer: &Analyzer) -> Result<Vec<(i64, PathBuf, i64, String)>> {
    Store::open(analyzer.database_path())?.scans()
}

pub fn now() -> i64 {
    checked_epoch_seconds()
}
