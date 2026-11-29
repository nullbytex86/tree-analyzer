use std::fs::{self, File};
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use crossbeam_channel::bounded;
use tree_analyzer::scanner::{Analyzer, available_parallelism};

fn main() -> Result<()> {
    let count = std::env::args()
        .nth(1)
        .context("usage: benchmark <file-count>")?
        .parse::<usize>()
        .context("file-count must be a positive integer")?;
    if count == 0 {
        bail!("file-count must be greater than zero");
    }

    let fixture = tempfile::tempdir().context("create synthetic benchmark directory")?;
    let root = fixture.path().join("files");
    fs::create_dir(&root).context("create benchmark root")?;
    let mut buffer = [0u8; 128];
    for index in 0..count {
        let name = format!("file-{index:08}.dat");
        buffer[..8].copy_from_slice(&(index as u64).to_le_bytes());
        let mut file = File::create(root.join(name)).context("create benchmark file")?;
        file.write_all(&buffer).context("write benchmark file")?;
    }

    let analyzer = Analyzer::open(
        fixture.path().join("index.sqlite3"),
        available_parallelism(),
    )?;
    let (progress_tx, progress_rx) = bounded(8);
    let worker_analyzer = analyzer.clone();
    let worker_root = root.clone();
    let worker = thread::spawn(move || {
        worker_analyzer.scan(
            &worker_root,
            Arc::new(AtomicBool::new(false)),
            Some(progress_tx),
        )
    });

    let started = Instant::now();
    let mut progress_events = 0u64;
    let mut last_update = None;
    let mut max_progress_gap = Duration::ZERO;
    while !worker.is_finished() {
        if progress_rx.recv_timeout(Duration::from_millis(100)).is_ok() {
            let now = Instant::now();
            if let Some(previous) = last_update {
                max_progress_gap = max_progress_gap.max(now.duration_since(previous));
            }
            last_update = Some(now);
            progress_events = progress_events.saturating_add(1);
        }
    }
    while progress_rx.try_recv().is_ok() {
        let now = Instant::now();
        if let Some(previous) = last_update {
            max_progress_gap = max_progress_gap.max(now.duration_since(previous));
        }
        last_update = Some(now);
        progress_events = progress_events.saturating_add(1);
    }
    let (scan_id, summary) = worker
        .join()
        .map_err(|_| anyhow::anyhow!("benchmark scan thread panicked"))??;
    let elapsed = started.elapsed();
    if !summary.complete || summary.files != count as u64 {
        bail!(
            "incomplete benchmark scan: expected {count} files, indexed {}, errors {}",
            summary.files,
            summary.errors
        );
    }
    let rate = summary.files as f64 / elapsed.as_secs_f64().max(0.001);
    println!("requested_files={count}");
    println!("scanned_files={}", summary.files);
    println!("scan_id={scan_id}");
    println!("elapsed_ms={}", elapsed.as_millis());
    println!("files_per_second={rate:.0}");
    println!("progress_events={progress_events}");
    println!("max_progress_gap_ms={}", max_progress_gap.as_millis());
    println!("fixture_cleanup=automatic temporary-directory removal");
    Ok(())
}
