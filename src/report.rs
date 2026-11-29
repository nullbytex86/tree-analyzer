use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::model::{EntryKind, ExportFormat};
use crate::platform::display_path;
use crate::scanner::Analyzer;
use crate::store::Store;

const PAGE_SIZE: u64 = 512;

pub fn export_snapshot(
    analyzer: &Analyzer,
    scan_id: i64,
    format: ExportFormat,
    output: &Path,
) -> Result<()> {
    let store = Store::open(analyzer.database_path())?;
    let summary = store
        .summary(scan_id)?
        .context("scan snapshot does not exist")?;
    if let Some(parent) = output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    let file =
        File::create(output).with_context(|| format!("cannot create {}", output.display()))?;
    let mut writer = BufWriter::new(file);
    match format {
        ExportFormat::Json => {
            write!(
                writer,
                "{{\"summary\":{},\"entries\":[",
                serde_json::to_string(&summary)?
            )?;
            let mut first = true;
            let mut cursor = 0i64;
            loop {
                let page = store.entries_page(scan_id, cursor, PAGE_SIZE)?;
                if page.is_empty() {
                    break;
                }
                cursor = page.last().map(|entry| entry.row_id).unwrap_or(cursor);
                for entry in page {
                    if !first {
                        writer.write_all(b",")?;
                    }
                    first = false;
                    let item = serde_json::json!({
                        "path": display_path(&entry.path),
                        "name": entry.name,
                        "kind": kind_name(entry.kind),
                        "logical_bytes": entry.logical_bytes,
                        "allocated_bytes": entry.allocated_bytes,
                        "modified_unix": entry.modified_unix,
                        "files": entry.files,
                        "directories": entry.directories,
                    });
                    serde_json::to_writer(&mut writer, &item)?;
                }
            }
            writer.write_all(b"]}\n")?;
        }
        ExportFormat::Csv => {
            let mut csv = csv::Writer::from_writer(&mut writer);
            csv.write_record([
                "record_type",
                "path",
                "kind",
                "logical_bytes",
                "allocated_bytes",
                "files",
                "directories",
                "complete",
                "errors",
            ])?;
            csv.write_record([
                "summary",
                "",
                "",
                &summary.logical_bytes.to_string(),
                &summary
                    .allocated_bytes
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
                &summary.files.to_string(),
                &summary.directories.to_string(),
                &summary.complete.to_string(),
                &summary.errors.to_string(),
            ])?;
            let mut cursor = 0i64;
            loop {
                let page = store.entries_page(scan_id, cursor, PAGE_SIZE)?;
                if page.is_empty() {
                    break;
                }
                cursor = page.last().map(|entry| entry.row_id).unwrap_or(cursor);
                for entry in page {
                    csv.write_record([
                        "entry",
                        &display_path(&entry.path),
                        kind_name(entry.kind),
                        &entry.logical_bytes.to_string(),
                        &entry
                            .allocated_bytes
                            .map(|value| value.to_string())
                            .unwrap_or_default(),
                        &entry.files.to_string(),
                        &entry.directories.to_string(),
                        "",
                        "",
                    ])?;
                }
            }
            csv.flush()?;
        }
        ExportFormat::Html => {
            writeln!(
                writer,
                "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>Tree Analyzer report</title><style>body{{background:#111827;color:#e5e7eb;font:14px system-ui;margin:2rem}}table{{border-collapse:collapse;width:100%}}th,td{{padding:.5rem;border-bottom:1px solid #374151;text-align:left}}th{{color:#93c5fd}}.num{{text-align:right}}code{{overflow-wrap:anywhere}}</style><h1>Tree Analyzer report</h1><p>{} files · {} directories · {} logical bytes · {} unreadable entries</p><table><thead><tr><th>Path</th><th>Kind</th><th class=\"num\">Logical bytes</th><th class=\"num\">Allocated bytes</th><th class=\"num\">Files</th><th class=\"num\">Directories</th></tr></thead><tbody>",
                summary.files, summary.directories, summary.logical_bytes, summary.errors
            )?;
            let mut cursor = 0i64;
            loop {
                let page = store.entries_page(scan_id, cursor, PAGE_SIZE)?;
                if page.is_empty() {
                    break;
                }
                cursor = page.last().map(|entry| entry.row_id).unwrap_or(cursor);
                for entry in page {
                    writeln!(
                        writer,
                        "<tr><td><code>{}</code></td><td>{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td></tr>",
                        html_escape(&display_path(&entry.path)),
                        kind_name(entry.kind),
                        entry.logical_bytes,
                        entry
                            .allocated_bytes
                            .map(|value| value.to_string())
                            .unwrap_or_else(|| "unknown".to_owned()),
                        entry.files,
                        entry.directories
                    )?;
                }
            }
            writer.write_all(b"</tbody></table></html>\n")?;
        }
    }
    writer.flush()?;
    if writer.get_ref().metadata()?.len() == 0 {
        bail!("report export produced an empty file");
    }
    Ok(())
}

pub fn format_from_path(path: &Path) -> Result<ExportFormat> {
    match path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "json" => Ok(ExportFormat::Json),
        "csv" => Ok(ExportFormat::Csv),
        "html" | "htm" => Ok(ExportFormat::Html),
        other => bail!("unsupported report extension: {other} (use .json, .csv, or .html)"),
    }
}

fn kind_name(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::Directory => "directory",
        EntryKind::File => "file",
        EntryKind::Symlink => "symlink",
        EntryKind::Other => "other",
    }
}

fn html_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_escapes_untrusted_paths() {
        assert_eq!(
            html_escape("<x a=\"b\">&'"),
            "&lt;x a=&quot;b&quot;&gt;&amp;&#39;"
        );
    }
}
