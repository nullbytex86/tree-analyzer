use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use crossbeam_channel::Sender;

use crate::model::{CleanupAdvice, EntryKind, EntryRecord, Risk, ScanProgress};
use crate::platform::{
    file_identity, file_link_count, has_reparse_component_below, is_protected_path,
    is_reparse_or_symlink, is_within,
};
use crate::scanner::Analyzer;
use crate::store::{Store, checked_epoch_seconds};

const PAGE_SIZE: u64 = 512;
const TEMP_AGE_SECONDS: i64 = 7 * 24 * 60 * 60;
const CACHE_AGE_SECONDS: i64 = 30 * 24 * 60 * 60;
const REVIEW_AGE_SECONDS: i64 = 180 * 24 * 60 * 60;
const LARGE_FILE_BYTES: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RootKind {
    Temporary,
    Cache,
    Review,
    Installer,
}

#[derive(Debug, Clone)]
struct CleanupRoot {
    path: PathBuf,
    kind: RootKind,
    name: &'static str,
}

#[derive(Debug, Default)]
pub struct CleanupScanReport {
    pub recommendations: Vec<CleanupAdvice>,
    pub issues: Vec<String>,
}

pub fn scan_known_locations(
    analyzer: &Analyzer,
    cancel: Arc<AtomicBool>,
    progress_sender: Option<Sender<ScanProgress>>,
) -> Result<CleanupScanReport> {
    let roots = known_roots();
    let mut advice_by_path = std::collections::BTreeMap::new();
    let mut issues = Vec::new();
    for root in roots {
        if cancel.load(Ordering::Relaxed) {
            bail!("cleanup scan cancelled");
        }
        let (scan_id, summary) =
            match analyzer.scan(&root.path, cancel.clone(), progress_sender.clone()) {
                Ok(result) => result,
                Err(error) => {
                    issues.push(format!("{}: {error:#}", root.path.display()));
                    continue;
                }
            };
        if !summary.complete {
            issues.push(format!(
                "{}: scan was incomplete ({} unreadable entries)",
                root.path.display(),
                summary.errors
            ));
            continue;
        }
        let items = recommendations(analyzer, scan_id)?;
        for item in items {
            advice_by_path.entry(item.path.clone()).or_insert(item);
        }
    }
    Ok(CleanupScanReport {
        recommendations: advice_by_path.into_values().collect(),
        issues,
    })
}

pub fn recommendations(analyzer: &Analyzer, scan_id: i64) -> Result<Vec<CleanupAdvice>> {
    let store = Store::open(analyzer.database_path())?;
    let Some(summary) = store.summary(scan_id)? else {
        bail!("cleanup requires a finished scan snapshot");
    };
    if !summary.complete {
        bail!("cleanup recommendations are disabled for incomplete scans");
    }

    let roots = known_roots();
    let now = checked_epoch_seconds();
    let mut advice = Vec::new();
    let mut cursor = 0i64;
    loop {
        let page = store.entries_page(scan_id, cursor, PAGE_SIZE)?;
        if page.is_empty() {
            break;
        }
        cursor = page.last().map(|entry| entry.row_id).unwrap_or(cursor);
        for entry in page {
            if entry.kind != EntryKind::File || is_protected_path(&entry.path) {
                continue;
            }
            let record = EntryRecord {
                path: entry.path,
                kind: entry.kind,
                logical_bytes: entry.logical_bytes,
                allocated_bytes: entry.allocated_bytes,
                modified_unix: entry.modified_unix,
                file_identity: entry.file_identity,
                link_count: entry.link_count,
            };
            if let Some(item) = classify_entry(&record, now, &roots) {
                advice.push(item);
            }
        }
    }
    advice.sort_by(|left, right| {
        right
            .logical_bytes
            .cmp(&left.logical_bytes)
            .then_with(|| left.path.cmp(&right.path))
    });
    Ok(advice)
}

fn classify_entry(entry: &EntryRecord, now: i64, roots: &[CleanupRoot]) -> Option<CleanupAdvice> {
    let modified = entry.modified_unix?;
    let age = now.saturating_sub(modified);
    let matching_root = roots
        .iter()
        .filter(|root| is_within(&entry.path, &root.path))
        .max_by_key(|root| root.path.components().count());

    let mut advice = match matching_root {
        Some(root) if root.kind == RootKind::Temporary && age >= TEMP_AGE_SECONDS => {
            let extension = entry
                .path
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or_default();
            if !matches!(extension.to_ascii_lowercase().as_str(), "tmp" | "temp") {
                return None;
            }
            CleanupAdvice {
                path: entry.path.clone(),
                logical_bytes: entry.logical_bytes,
                allocated_bytes: entry.allocated_bytes,
                risk: Risk::Safe,
                reason: format!("Temporary file in {} older than seven days", root.name),
                consequence: "A still-running application may have retained it; close applications first.".to_owned(),
                modified_unix: entry.modified_unix,
                file_identity: entry.file_identity.clone(),
                link_count: entry.link_count,
            }
        }
        Some(root) if root.kind == RootKind::Cache && age >= CACHE_AGE_SECONDS => CleanupAdvice {
            path: entry.path.clone(),
            logical_bytes: entry.logical_bytes,
            allocated_bytes: entry.allocated_bytes,
            risk: Risk::Low,
            reason: format!("Old file inside recognized {} cache", root.name),
            consequence: "The application may need to download or regenerate this data.".to_owned(),
            modified_unix: entry.modified_unix,
            file_identity: entry.file_identity.clone(),
            link_count: entry.link_count,
        },
        Some(root) if root.kind == RootKind::Review && age >= CACHE_AGE_SECONDS => CleanupAdvice {
            path: entry.path.clone(),
            logical_bytes: entry.logical_bytes,
            allocated_bytes: entry.allocated_bytes,
            risk: Risk::Review,
            reason: format!("Old {} report; verify before removing", root.name),
            consequence: "Crash reports may be useful for diagnosing or recovering an application.".to_owned(),
            modified_unix: entry.modified_unix,
            file_identity: entry.file_identity.clone(),
            link_count: entry.link_count,
        },
        Some(root)
            if root.kind == RootKind::Installer
                && age >= REVIEW_AGE_SECONDS
                && is_installer_package(&entry.path) =>
        {
            CleanupAdvice {
                path: entry.path.clone(),
                logical_bytes: entry.logical_bytes,
                allocated_bytes: entry.allocated_bytes,
                risk: Risk::Review,
                reason: format!(
                    "Old installer package in {}; verify that it is no longer needed",
                    root.name
                ),
                consequence: "The installer may be needed for repair, reinstall, or offline use; cleanup will not apply this recommendation.".to_owned(),
                modified_unix: entry.modified_unix,
                file_identity: entry.file_identity.clone(),
                link_count: entry.link_count,
            }
        }
        _ if age >= REVIEW_AGE_SECONDS && entry.logical_bytes >= LARGE_FILE_BYTES => {
            if is_user_content(&entry.path) {
                return None;
            }
            CleanupAdvice {
                path: entry.path.clone(),
                logical_bytes: entry.logical_bytes,
                allocated_bytes: entry.allocated_bytes,
                risk: Risk::Review,
                reason: "Large file not accessed for at least 180 days; age alone does not establish that it is disposable".to_owned(),
                consequence: "Verify ownership and purpose manually; this recommendation cannot be applied by cleanup.".to_owned(),
                modified_unix: entry.modified_unix,
                file_identity: entry.file_identity.clone(),
                link_count: entry.link_count,
            }
        }
        _ if generated_artifact_path(&entry.path) && age >= CACHE_AGE_SECONDS => CleanupAdvice {
            path: entry.path.clone(),
            logical_bytes: entry.logical_bytes,
            allocated_bytes: entry.allocated_bytes,
            risk: Risk::Review,
            reason: "Old file under a generated build/dependency directory".to_owned(),
            consequence: "Removing it may require rebuilding or reinstalling dependencies; verify the project first.".to_owned(),
            modified_unix: entry.modified_unix,
            file_identity: entry.file_identity.clone(),
            link_count: entry.link_count,
        },
        _ => return None,
    };

    if advice.risk == Risk::Safe && (entry.link_count != Some(1) || advice.file_identity.is_none())
    {
        advice.risk = Risk::Review;
        advice
            .reason
            .push_str("; file identity or hard-link count could not be verified");
        advice.consequence =
            "Hard links or uncertain identity mean this file will not be automatically applied."
                .to_owned();
    }
    if advice.risk == Risk::Low && (entry.link_count != Some(1) || advice.file_identity.is_none()) {
        advice.risk = Risk::Review;
        advice
            .reason
            .push_str("; file identity or hard-link count could not be verified");
        advice.consequence =
            "Hard links or uncertain identity mean this file will not be automatically applied."
                .to_owned();
    }
    Some(advice)
}

/// Removes one re-validated cleanup candidate: to the system trash, or for good when permanent.
/// A failure never falls back to the other method.
pub fn apply_to_trash(analyzer: &Analyzer, advice: &CleanupAdvice, permanent: bool) -> Result<()> {
    if !matches!(advice.risk, Risk::Safe | Risk::Low) {
        bail!("only SAFE or LOW RISK recommendations can be applied");
    }
    if is_reparse_or_symlink(&advice.path)? {
        bail!("candidate path contains a symbolic link or reparse point");
    }
    let metadata = std::fs::symlink_metadata(&advice.path)
        .with_context(|| format!("cannot re-check {}", advice.path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        bail!("candidate is no longer a regular, non-link file");
    }
    if is_protected_path(&advice.path) {
        bail!("candidate is inside a protected system location");
    }
    if metadata.len() != advice.logical_bytes {
        bail!("candidate size changed since the scan");
    }
    if crate::store::allocated_bytes(&metadata) != advice.allocated_bytes {
        bail!("candidate allocated size changed or could not be verified");
    }
    let modified_unix = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .and_then(|duration| i64::try_from(duration.as_secs()).ok());
    if modified_unix != advice.modified_unix {
        bail!("candidate modification time changed since the scan");
    }
    if advice.file_identity.is_none() || file_identity(&advice.path) != advice.file_identity {
        bail!("candidate file identity changed or is unavailable");
    }
    if advice.link_count != Some(1) || file_link_count(&advice.path, &metadata) != advice.link_count
    {
        bail!("candidate hard-link count is not exactly one");
    }
    let allowed_root = known_roots()
        .into_iter()
        .find(|root| is_within(&advice.path, &root.path))
        .map(|root| root.path)
        .context("candidate is no longer inside a recognized cleanup location")?;
    if has_reparse_component_below(&advice.path, &allowed_root) {
        bail!("candidate path contains a symbolic link or reparse point");
    }

    let final_metadata = std::fs::symlink_metadata(&advice.path)?;
    let final_modified = final_metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .and_then(|duration| i64::try_from(duration.as_secs()).ok());
    if is_reparse_or_symlink(&advice.path)?
        || is_protected_path(&advice.path)
        || !known_roots().iter().any(|root| {
            is_within(&advice.path, &root.path)
                && !has_reparse_component_below(&advice.path, &root.path)
        })
        || final_metadata.len() != advice.logical_bytes
        || crate::store::allocated_bytes(&final_metadata) != advice.allocated_bytes
        || final_modified != advice.modified_unix
        || file_identity(&advice.path) != advice.file_identity
        || file_link_count(&advice.path, &final_metadata) != advice.link_count
    {
        bail!("candidate changed during final validation; refusing to move it");
    }

    if permanent {
        std::fs::remove_file(&advice.path)
            .with_context(|| format!("cannot delete {}", advice.path.display()))?;
    } else {
        trash::delete(&advice.path).with_context(|| {
            format!("cannot move {} to the system trash", advice.path.display())
        })?;
    }
    let store = Store::open(analyzer.database_path())?;
    store.operation(
        &advice.path,
        advice.logical_bytes,
        if permanent {
            "permanently deleted"
        } else {
            "moved to system trash"
        },
        checked_epoch_seconds(),
    )?;
    Ok(())
}

fn known_roots() -> Vec<CleanupRoot> {
    let mut roots = Vec::new();
    add_root(
        &mut roots,
        std::env::temp_dir(),
        RootKind::Temporary,
        "system temporary",
    );
    if let Some(home) = crate::platform::home_dir() {
        let cache = crate::platform::cache_dir().unwrap_or_else(|| home.join(".cache"));
        add_root(&mut roots, cache.join("pip"), RootKind::Cache, "pip");
        add_root(
            &mut roots,
            cache.join("go-build"),
            RootKind::Cache,
            "Go build",
        );
        add_root(
            &mut roots,
            cache.join("yarn").join("v6"),
            RootKind::Cache,
            "Yarn",
        );
        add_root(&mut roots, cache.join("pnpm"), RootKind::Cache, "pnpm");
        add_root(
            &mut roots,
            cache.join("google-chrome").join("Default").join("Cache"),
            RootKind::Cache,
            "Chrome",
        );
        add_root(
            &mut roots,
            cache.join("chromium").join("Default").join("Cache"),
            RootKind::Cache,
            "Chromium",
        );
        add_root(
            &mut roots,
            cache
                .join("BraveSoftware")
                .join("Brave-Browser")
                .join("Default")
                .join("Cache"),
            RootKind::Cache,
            "Brave",
        );
        add_root(
            &mut roots,
            cache.join("mesa_shader_cache"),
            RootKind::Cache,
            "Mesa shader",
        );
        add_root(
            &mut roots,
            cache.join("nvidia").join("GLCache"),
            RootKind::Cache,
            "NVIDIA shader",
        );
        add_root(
            &mut roots,
            home.join(".npm").join("_cacache"),
            RootKind::Cache,
            "npm",
        );
        add_root(
            &mut roots,
            home.join(".cargo").join("registry").join("cache"),
            RootKind::Cache,
            "Cargo registry",
        );
        add_profile_cache_roots(
            &mut roots,
            &cache.join("mozilla").join("firefox"),
            "Firefox",
        );
        if let Some(data) = crate::platform::data_local_dir() {
            add_root(
                &mut roots,
                data.join("Steam").join("steamapps").join("shadercache"),
                RootKind::Cache,
                "Steam shader",
            );
            add_root(
                &mut roots,
                data.join("discord").join("Cache"),
                RootKind::Cache,
                "Discord",
            );
            add_root(
                &mut roots,
                data.join("discord").join("Code Cache"),
                RootKind::Cache,
                "Discord code",
            );
            add_root(
                &mut roots,
                data.join("discord").join("GPUCache"),
                RootKind::Cache,
                "Discord GPU",
            );
            add_profile_cache_roots(
                &mut roots,
                &data.join("Mozilla").join("Firefox").join("Profiles"),
                "Firefox",
            );
        }
        if let Some(config) = crate::platform::config_dir() {
            for directory in ["Cache", "Code Cache", "GPUCache"] {
                add_root(
                    &mut roots,
                    config.join("discord").join(directory),
                    RootKind::Cache,
                    "Discord",
                );
            }
            add_root(
                &mut roots,
                config
                    .join("BraveSoftware")
                    .join("Brave-Browser")
                    .join("Default")
                    .join("Cache"),
                RootKind::Cache,
                "Brave",
            );
        }
        add_root(
            &mut roots,
            home.join("Downloads"),
            RootKind::Installer,
            "Downloads",
        );
    }
    if let Some(local) = crate::platform::data_local_dir() {
        add_root(
            &mut roots,
            local.join("Temp"),
            RootKind::Temporary,
            "Windows temporary",
        );
        add_root(
            &mut roots,
            local
                .join("Google")
                .join("Chrome")
                .join("User Data")
                .join("Default")
                .join("Cache"),
            RootKind::Cache,
            "Chrome",
        );
        add_root(
            &mut roots,
            local
                .join("Microsoft")
                .join("Edge")
                .join("User Data")
                .join("Default")
                .join("Cache"),
            RootKind::Cache,
            "Edge",
        );
        add_root(
            &mut roots,
            local
                .join("BraveSoftware")
                .join("Brave-Browser")
                .join("User Data")
                .join("Default")
                .join("Cache"),
            RootKind::Cache,
            "Brave",
        );
        add_root(
            &mut roots,
            local
                .join("Opera Software")
                .join("Opera Stable")
                .join("Cache"),
            RootKind::Cache,
            "Opera",
        );
        add_root(
            &mut roots,
            local.join("D3DSCache"),
            RootKind::Cache,
            "DirectX shader",
        );
        add_root(
            &mut roots,
            local.join("NVIDIA").join("DXCache"),
            RootKind::Cache,
            "NVIDIA DirectX shader",
        );
        add_root(
            &mut roots,
            local.join("NVIDIA").join("GLCache"),
            RootKind::Cache,
            "NVIDIA shader",
        );
        add_root(
            &mut roots,
            local.join("AMD").join("DxCache"),
            RootKind::Cache,
            "AMD DirectX shader",
        );
        add_root(
            &mut roots,
            local.join("AMD").join("GLCache"),
            RootKind::Cache,
            "AMD shader",
        );
        add_root(
            &mut roots,
            local.join("Discord").join("Cache"),
            RootKind::Cache,
            "Discord",
        );
        add_root(
            &mut roots,
            local.join("Discord").join("Code Cache"),
            RootKind::Cache,
            "Discord code",
        );
        add_root(
            &mut roots,
            local.join("Discord").join("GPUCache"),
            RootKind::Cache,
            "Discord GPU",
        );
        add_root(
            &mut roots,
            local.join("CrashDumps"),
            RootKind::Review,
            "crash dump",
        );
        add_root(
            &mut roots,
            local.join("Microsoft").join("Windows").join("WER"),
            RootKind::Review,
            "Windows error report",
        );
        add_root(
            &mut roots,
            local.join("pip").join("Cache"),
            RootKind::Cache,
            "pip",
        );
        add_root(
            &mut roots,
            local.join("NuGet").join("v3-cache"),
            RootKind::Cache,
            "NuGet",
        );
        add_profile_cache_roots(
            &mut roots,
            &local.join("Mozilla").join("Firefox").join("Profiles"),
            "Firefox",
        );
        if let Some(home) = crate::platform::home_dir() {
            add_root(
                &mut roots,
                home.join("Downloads"),
                RootKind::Installer,
                "Downloads",
            );
        }
    }
    for (path, name) in [
        (PathBuf::from("/var/cache/apt/archives"), "APT package"),
        (PathBuf::from("/var/cache/dnf"), "DNF package"),
        (PathBuf::from("/var/cache/pacman/pkg"), "Pacman package"),
        (PathBuf::from("/var/crash"), "system crash"),
    ] {
        add_root(&mut roots, path, RootKind::Review, name);
    }
    roots
}

fn is_installer_package(path: &Path) -> bool {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(
        extension.as_str(),
        "exe" | "msi" | "msix" | "appx" | "deb" | "rpm" | "pkg" | "dmg" | "appimage"
    )
}

fn add_profile_cache_roots(roots: &mut Vec<CleanupRoot>, profiles: &Path, name: &'static str) {
    let Some(base) = trusted_base(profiles) else {
        return;
    };
    if is_reparse_or_symlink(&base).unwrap_or(true)
        || has_reparse_component_below(profiles, &base)
        || is_reparse_or_symlink(profiles).unwrap_or(true)
    {
        return;
    }
    let Ok(entries) = std::fs::read_dir(profiles) else {
        return;
    };
    for entry in entries.flatten() {
        let profile = entry.path();
        if has_reparse_component_below(&profile, profiles) {
            continue;
        }
        for directory in ["cache2", "startupCache"] {
            add_root(roots, profile.join(directory), RootKind::Cache, name);
        }
    }
}

fn add_root(roots: &mut Vec<CleanupRoot>, path: PathBuf, kind: RootKind, name: &'static str) {
    let Some(base) = trusted_base(&path) else {
        return;
    };
    if !path.is_dir()
        || is_reparse_or_symlink(&base).unwrap_or(true)
        || has_reparse_component_below(&path, &base)
        || is_reparse_or_symlink(&path).unwrap_or(true)
    {
        return;
    }
    let Ok(path) = path.canonicalize() else {
        return;
    };
    if is_protected_path(&path) {
        return;
    }
    if !roots.iter().any(|root| root.path == path) {
        roots.push(CleanupRoot { path, kind, name });
    }
}

fn trusted_base(path: &Path) -> Option<PathBuf> {
    let temporary = std::env::temp_dir();
    if path.starts_with(&temporary) {
        return Some(temporary);
    }
    [
        crate::platform::home_dir(),
        crate::platform::cache_dir(),
        crate::platform::data_local_dir(),
        crate::platform::config_dir(),
        Some(PathBuf::from("/var")),
    ]
    .into_iter()
    .flatten()
    .find(|base| path.starts_with(base))
}

fn generated_artifact_path(path: &Path) -> bool {
    path.components().any(|component| {
        let name = component.as_os_str().to_string_lossy().to_ascii_lowercase();
        matches!(
            name.as_str(),
            "node_modules" | "target" | "build" | "dist" | "__pycache__"
        ) || name == ".gradle"
    })
}

fn is_user_content(path: &Path) -> bool {
    let protected_directories = [
        "documents",
        "desktop",
        "downloads",
        "pictures",
        "photos",
        "videos",
        "music",
        "saved games",
        "saves",
        "savegames",
        "projects",
        "src",
        ".git",
        ".ssh",
        ".gnupg",
        ".config",
        "appdata",
        "application data",
        "userdata",
        "user data",
    ];
    if path.components().any(|component| {
        let name = component.as_os_str().to_string_lossy().to_ascii_lowercase();
        protected_directories.contains(&name.as_str())
    }) {
        return true;
    }
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(
        extension.as_str(),
        "rs" | "c"
            | "h"
            | "cpp"
            | "py"
            | "js"
            | "ts"
            | "tsx"
            | "jsx"
            | "go"
            | "java"
            | "cs"
            | "php"
            | "lua"
            | "md"
            | "txt"
            | "pdf"
            | "doc"
            | "docx"
            | "odt"
            | "xls"
            | "xlsx"
            | "ppt"
            | "pptx"
            | "jpg"
            | "jpeg"
            | "png"
            | "gif"
            | "mp3"
            | "mp4"
            | "mov"
            | "mkv"
            | "sav"
            | "save"
            | "dat"
            | "sqlite"
            | "sqlite3"
            | "db"
            | "log"
            | "json"
            | "yaml"
            | "yml"
            | "toml"
            | "ini"
            | "cfg"
            | "conf"
            | "xml"
            | "plist"
            | "pem"
            | "key"
            | "pub"
            | "kdbx"
            | "wallet"
    )
}

pub fn age_of(modified_unix: Option<i64>) -> Option<Duration> {
    let seconds = checked_epoch_seconds().checked_sub(modified_unix?)?;
    Some(Duration::from_secs(u64::try_from(seconds).ok()?))
}

pub fn modified_time(time: SystemTime) -> Option<i64> {
    time.duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|value| i64::try_from(value.as_secs()).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn record(
        path: &Path,
        logical_bytes: u64,
        allocated_bytes: Option<u64>,
        modified_unix: Option<i64>,
        file_identity: Option<Vec<u8>>,
        link_count: Option<u64>,
    ) -> EntryRecord {
        EntryRecord {
            path: path.to_path_buf(),
            kind: EntryKind::File,
            logical_bytes,
            allocated_bytes,
            modified_unix,
            file_identity,
            link_count,
        }
    }

    #[test]
    fn only_old_temp_files_are_safe_recommendations() {
        let fixture = tempfile::tempdir().expect("create isolated cleanup fixture");
        let root = fixture.path();
        let stale_path = root.join("stale.tmp");
        fs::write(&stale_path, b"temporary").expect("write fixture");
        let timestamp = SystemTime::now() - Duration::from_secs(TEMP_AGE_SECONDS as u64 + 1);
        fs::OpenOptions::new()
            .write(true)
            .open(&stale_path)
            .expect("open fixture")
            .set_times(fs::FileTimes::new().set_modified(timestamp))
            .expect("age fixture");
        let test_root = CleanupRoot {
            path: root.to_path_buf(),
            kind: RootKind::Temporary,
            name: "test temp",
        };
        let old = checked_epoch_seconds() - TEMP_AGE_SECONDS - 1;
        let size = fs::metadata(&stale_path)
            .expect("read fixture metadata")
            .len();
        let advice = classify_entry(
            &record(
                &stale_path,
                size,
                crate::store::allocated_bytes(&fs::metadata(&stale_path).expect("metadata")),
                Some(old),
                Some(vec![1]),
                Some(1),
            ),
            checked_epoch_seconds(),
            std::slice::from_ref(&test_root),
        )
        .expect("recognized old temp file should be recommended");
        assert_eq!(advice.risk, Risk::Safe);

        assert!(
            classify_entry(
                &record(
                    &root.join("important.pdf"),
                    size,
                    Some(size),
                    Some(old),
                    Some(vec![1]),
                    Some(1),
                ),
                checked_epoch_seconds(),
                std::slice::from_ref(&test_root),
            )
            .is_none()
        );
        let hardlinked = classify_entry(
            &record(
                &stale_path,
                size,
                Some(size),
                Some(old),
                Some(vec![1]),
                Some(2),
            ),
            checked_epoch_seconds(),
            &[test_root],
        )
        .expect("hard-linked files remain visible for review");
        assert_eq!(hardlinked.risk, Risk::Review);
    }

    #[test]
    fn apply_refuses_review_recommendations_before_filesystem_actions() {
        let fixture = tempfile::tempdir().expect("create isolated cleanup fixture");
        let analyzer =
            Analyzer::open(fixture.path().join("index.sqlite3"), 1).expect("open test database");
        let advice = CleanupAdvice {
            path: fixture.path().join("nonexistent"),
            logical_bytes: 0,
            allocated_bytes: Some(0),
            risk: Risk::Review,
            reason: "needs review".to_owned(),
            consequence: "none".to_owned(),
            modified_unix: None,
            file_identity: None,
            link_count: None,
        };
        assert!(apply_to_trash(&analyzer, &advice, false).is_err());
        assert!(!advice.path.exists());
    }

    #[test]
    fn apply_rechecks_size_before_trashing_a_test_fixture() {
        let fixture = tempfile::tempdir().expect("create isolated cleanup fixture");
        let path = fixture.path().join("candidate.tmp");
        fs::write(&path, b"changed").expect("write fixture");
        let metadata = fs::symlink_metadata(&path).expect("read fixture metadata");
        let advice = CleanupAdvice {
            path: path.clone(),
            logical_bytes: metadata.len() + 1,
            allocated_bytes: crate::store::allocated_bytes(&metadata),
            risk: Risk::Safe,
            reason: "fixture".to_owned(),
            consequence: "fixture".to_owned(),
            modified_unix: modified_time(metadata.modified().expect("mtime")),
            file_identity: crate::platform::file_identity(&path),
            link_count: crate::platform::file_link_count(&path, &metadata),
        };
        let analyzer =
            Analyzer::open(fixture.path().join("index.sqlite3"), 1).expect("open test database");
        assert!(apply_to_trash(&analyzer, &advice, false).is_err());
        assert!(path.exists());
    }

    #[test]
    fn permanent_apply_rechecks_size_before_deleting_a_test_fixture() {
        let fixture = tempfile::tempdir().expect("create isolated cleanup fixture");
        let path = fixture.path().join("candidate.tmp");
        fs::write(&path, b"data").expect("write fixture");
        let metadata = fs::symlink_metadata(&path).expect("read fixture metadata");
        let advice = CleanupAdvice {
            path: path.clone(),
            logical_bytes: metadata.len() + 1,
            allocated_bytes: crate::store::allocated_bytes(&metadata),
            risk: Risk::Safe,
            reason: "fixture".to_owned(),
            consequence: "fixture".to_owned(),
            modified_unix: modified_time(metadata.modified().expect("mtime")),
            file_identity: crate::platform::file_identity(&path),
            link_count: crate::platform::file_link_count(&path, &metadata),
        };
        let analyzer =
            Analyzer::open(fixture.path().join("index.sqlite3"), 1).expect("open test database");
        // A stale size must block permanent deletion exactly like the trash path.
        assert!(apply_to_trash(&analyzer, &advice, true).is_err());
        assert!(path.exists());
    }

    #[test]
    fn protects_documents_projects_saved_games_and_application_configuration() {
        let fixture = tempfile::tempdir().expect("create isolated user-data fixture");
        for path in [
            fixture.path().join("Documents/archive.zip"),
            fixture.path().join("Projects/backup.bin"),
            fixture.path().join("Saved Games/world.bin"),
            fixture.path().join(".config/app/settings.toml"),
            fixture.path().join(".ssh/private.key"),
            fixture.path().join("Downloads/notes.json"),
        ] {
            assert!(
                is_user_content(&path),
                "expected protected user data: {}",
                path.display()
            );
        }
    }

    #[test]
    fn old_installers_are_review_only_recommendations() {
        let fixture = tempfile::tempdir().expect("create isolated installer fixture");
        let root = fixture.path().join("Downloads");
        fs::create_dir(&root).expect("create fixture Downloads directory");
        let installer = root.join("old-installer.msi");
        fs::write(&installer, b"synthetic installer").expect("write fixture installer");
        let root_rule = CleanupRoot {
            path: root,
            kind: RootKind::Installer,
            name: "test Downloads",
        };
        let advice = classify_entry(
            &record(
                &installer,
                19,
                Some(19),
                Some(checked_epoch_seconds() - REVIEW_AGE_SECONDS - 1),
                Some(vec![1]),
                Some(1),
            ),
            checked_epoch_seconds(),
            &[root_rule],
        )
        .expect("old installer should require review");
        assert_eq!(advice.risk, Risk::Review);
        assert!(advice.reason.contains("installer"));

        let analyzer =
            Analyzer::open(fixture.path().join("index.sqlite3"), 1).expect("open test database");
        assert!(apply_to_trash(&analyzer, &advice, false).is_err());
        assert!(installer.exists());
    }
}
