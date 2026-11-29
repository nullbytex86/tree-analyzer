use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use rusqlite::params;

use crate::model::{DuplicateGroup, DuplicateReport};
use crate::platform::{
    file_identity, file_link_count, has_reparse_component, is_protected_path,
    is_reparse_or_symlink, path_to_bytes,
};
use crate::scanner::Analyzer;
use crate::store::{Store, allocated_bytes, checked_epoch_seconds};

const HASH_PAGE_SIZE: u64 = 256;
const MAX_GROUPS: usize = 500;
const MAX_PATHS_PER_GROUP: usize = 100;
const SAMPLE_BYTES: u64 = 4096;

struct Candidate {
    path: PathBuf,
    size: u64,
    allocated_bytes: Option<u64>,
    identity: Option<Vec<u8>>,
    link_count: Option<u64>,
    modified: Option<i64>,
}

pub fn trash_duplicate(
    analyzer: &Analyzer,
    path: &std::path::Path,
    expected_size: u64,
    expected_digest: &str,
    permanent: bool,
) -> Result<()> {
    let before = std::fs::symlink_metadata(path)
        .with_context(|| format!("cannot inspect {}", path.display()))?;
    if has_reparse_component(path)
        || is_reparse_or_symlink(path)?
        || !before.is_file()
        || before.len() != expected_size
    {
        bail!("selected duplicate is no longer the same regular file");
    }
    if is_protected_path(path) {
        bail!("selected duplicate is inside a protected system location");
    }
    let identity = file_identity(path);
    if identity.is_none() {
        bail!("file identity is unavailable; refusing to move a duplicate");
    }
    let link_count = file_link_count(path, &before);
    let modified = modified_unix(&before);
    let candidate = Candidate {
        path: path.to_path_buf(),
        size: expected_size,
        allocated_bytes: allocated_bytes(&before),
        identity: identity.clone(),
        link_count,
        modified,
    };
    let Some(actual_digest) = hash_file(&candidate, false)? else {
        bail!("selected duplicate changed while it was being verified");
    };
    if hex_digest(&actual_digest) != expected_digest {
        bail!("selected file no longer matches the duplicate group");
    }
    let after = std::fs::symlink_metadata(path)?;
    if has_reparse_component(path)
        || is_reparse_or_symlink(path)?
        || !after.is_file()
        || after.len() != expected_size
        || file_identity(path) != identity
        || allocated_bytes(&after) != candidate.allocated_bytes
        || file_link_count(path, &after) != link_count
        || modified_unix(&after) != modified
    {
        bail!("selected duplicate changed before it could be moved to trash");
    }
    if permanent {
        std::fs::remove_file(path).with_context(|| format!("cannot delete {}", path.display()))?;
    } else {
        trash::delete(path)
            .with_context(|| format!("cannot move {} to the system trash", path.display()))?;
    }
    Store::open(analyzer.database_path())?.operation(
        path,
        expected_size,
        if permanent {
            "duplicate permanently deleted"
        } else {
            "duplicate moved to system trash"
        },
        checked_epoch_seconds(),
    )?;
    Ok(())
}

pub fn find_duplicates(analyzer: &Analyzer, scan_id: i64) -> Result<DuplicateReport> {
    let store = Store::open(analyzer.database_path())?;
    let summary = store
        .summary(scan_id)?
        .context("scan snapshot does not exist")?;
    if !summary.complete {
        bail!("duplicate analysis requires a complete scan snapshot");
    }
    store.connection.execute_batch(
        "DROP TABLE IF EXISTS temp.duplicate_work;
         CREATE TEMP TABLE duplicate_work(
             path BLOB PRIMARY KEY,
             size INTEGER NOT NULL,
             allocated_bytes INTEGER,
             sample BLOB,
             digest BLOB,
             identity BLOB,
             link_count INTEGER,
             modified_unix INTEGER
         );",
    )?;
    store.connection.execute(
        "INSERT INTO temp.duplicate_work(path,size,allocated_bytes,identity,link_count,modified_unix)
         SELECT e.path,e.logical_bytes,e.allocated_bytes,e.file_identity,e.link_count,e.modified_unix
         FROM entries e
         JOIN (
             SELECT logical_bytes FROM entries
             WHERE scan_id=?1 AND kind=1
             GROUP BY logical_bytes HAVING COUNT(*) > 1
         ) groups ON groups.logical_bytes=e.logical_bytes
         WHERE e.scan_id=?1 AND e.kind=1",
        [scan_id],
    )?;

    let mut skipped_files = 0u64;
    let mut after = None;
    loop {
        let page = candidate_page(&store, after.as_deref())?;
        if page.is_empty() {
            break;
        }
        for candidate in page.iter() {
            match hash_file(candidate, true) {
                Ok(Some(sample)) => {
                    store.connection.execute(
                        "UPDATE temp.duplicate_work SET sample=?2 WHERE path=?1",
                        params![path_to_bytes(&candidate.path), sample.as_slice()],
                    )?;
                }
                Ok(None) | Err(_) => {
                    skipped_files = skipped_files.saturating_add(1);
                    store.connection.execute(
                        "DELETE FROM temp.duplicate_work WHERE path=?1",
                        [path_to_bytes(&candidate.path)],
                    )?;
                }
            }
        }
        after = page.last().map(|candidate| path_to_bytes(&candidate.path));
    }
    store.connection.execute(
        "DELETE FROM temp.duplicate_work AS d WHERE NOT EXISTS (
             SELECT 1 FROM temp.duplicate_work g
             WHERE g.size=d.size AND g.sample=d.sample
             GROUP BY g.size,g.sample HAVING COUNT(*) > 1
         )",
        [],
    )?;
    let mut after = None;
    loop {
        let page = candidate_page(&store, after.as_deref())?;
        if page.is_empty() {
            break;
        }
        for candidate in page.iter() {
            match hash_file(candidate, false) {
                Ok(Some(digest)) => {
                    store.connection.execute(
                        "UPDATE temp.duplicate_work SET digest=?2 WHERE path=?1",
                        params![path_to_bytes(&candidate.path), digest.as_slice()],
                    )?;
                }
                Ok(None) | Err(_) => {
                    skipped_files = skipped_files.saturating_add(1);
                    store.connection.execute(
                        "DELETE FROM temp.duplicate_work WHERE path=?1",
                        [path_to_bytes(&candidate.path)],
                    )?;
                }
            }
        }
        after = page.last().map(|candidate| path_to_bytes(&candidate.path));
    }

    let total_groups: u64 = store.connection.query_row(
        "SELECT COUNT(*) FROM (
             SELECT size,digest FROM temp.duplicate_work
             WHERE digest IS NOT NULL GROUP BY size,digest HAVING COUNT(*) > 1
         )",
        [],
        |row| row.get(0),
    )?;
    let mut statement = store.connection.prepare(
        "SELECT size,digest FROM temp.duplicate_work
         WHERE digest IS NOT NULL GROUP BY size,digest HAVING COUNT(*) > 1
         ORDER BY size DESC,digest LIMIT ?1",
    )?;
    let groups = statement
        .query_map([MAX_GROUPS + 1], |row| {
            Ok((row.get::<_, u64>(0)?, row.get::<_, Vec<u8>>(1)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);

    let mut report = DuplicateReport {
        groups: Vec::new(),
        truncated: total_groups > MAX_GROUPS as u64,
        files_skipped: skipped_files,
        reclaimable_bytes: 0,
    };
    for (size, digest) in groups.into_iter().take(MAX_GROUPS) {
        let identities = {
            let mut statement = store.connection.prepare(
                "SELECT identity,MAX(link_count),MAX(allocated_bytes)
                 FROM temp.duplicate_work WHERE size=?1 AND digest=?2 GROUP BY identity",
            )?;
            statement
                .query_map(params![size, digest], |row| {
                    Ok((
                        row.get::<_, Option<Vec<u8>>>(0)?,
                        row.get::<_, Option<u64>>(1)?,
                        row.get::<_, Option<u64>>(2)?,
                    ))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?
        };
        let allocation_is_known = identities.iter().all(|(identity, links, allocated)| {
            identity.is_some() && links.is_some() && allocated.is_some()
        });
        let has_hardlinks = identities
            .iter()
            .any(|(_, links, _)| links.is_some_and(|links| links > 1));
        let single_link_allocations = identities
            .iter()
            .filter(|(_, links, _)| *links == Some(1))
            .filter_map(|(_, _, allocated)| *allocated)
            .map(u128::from)
            .collect::<Vec<_>>();
        let allocated_total = single_link_allocations
            .iter()
            .try_fold(0u128, |total, bytes| {
                total
                    .checked_add(*bytes)
                    .context("duplicate allocated byte total overflow")
            })?;
        let reclaimable_bytes = if !allocation_is_known {
            0
        } else if has_hardlinks {
            allocated_total
        } else {
            allocated_total
                .saturating_sub(single_link_allocations.iter().copied().max().unwrap_or(0))
        };
        report.reclaimable_bytes = report
            .reclaimable_bytes
            .checked_add(reclaimable_bytes)
            .context("duplicate reclaimable byte total overflow")?;

        let mut paths_statement = store.connection.prepare(
            "SELECT path FROM temp.duplicate_work WHERE size=?1 AND digest=?2 ORDER BY path LIMIT ?3",
        )?;
        let paths = paths_statement
            .query_map(params![size, digest, MAX_PATHS_PER_GROUP + 1], |row| {
                row.get::<_, Vec<u8>>(0)
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let paths_truncated = paths.len() > MAX_PATHS_PER_GROUP;
        let paths = paths
            .into_iter()
            .take(MAX_PATHS_PER_GROUP)
            .map(crate::platform::bytes_to_path)
            .collect::<Result<Vec<_>>>()?;
        report.groups.push(DuplicateGroup {
            digest: hex_digest(&digest),
            logical_bytes: size,
            paths,
            reclaimable_bytes,
            paths_truncated,
        });
    }
    Ok(report)
}

fn candidate_page(store: &Store, after: Option<&[u8]>) -> Result<Vec<Candidate>> {
    let mut statement = store.connection.prepare(
        "SELECT path,size,allocated_bytes,identity,link_count,modified_unix FROM temp.duplicate_work
         WHERE ?1 IS NULL OR path>?1 ORDER BY path LIMIT ?2",
    )?;
    let rows = statement.query_map(params![after, HASH_PAGE_SIZE], |row| {
        Ok((
            row.get::<_, Vec<u8>>(0)?,
            row.get::<_, u64>(1)?,
            row.get::<_, Option<u64>>(2)?,
            row.get::<_, Option<Vec<u8>>>(3)?,
            row.get::<_, Option<u64>>(4)?,
            row.get::<_, Option<i64>>(5)?,
        ))
    })?;
    rows.map(|row| {
        let (path, size, allocated_bytes, identity, link_count, modified) = row?;
        Ok(Candidate {
            path: crate::platform::bytes_to_path(path)?,
            size,
            allocated_bytes,
            identity,
            link_count,
            modified,
        })
    })
    .collect()
}

fn hash_file(candidate: &Candidate, sample_only: bool) -> Result<Option<[u8; 32]>> {
    let before = std::fs::symlink_metadata(&candidate.path)
        .with_context(|| format!("cannot inspect {}", candidate.path.display()))?;
    if is_reparse_or_symlink(&candidate.path)?
        || !before.is_file()
        || before.len() != candidate.size
    {
        return Ok(None);
    }
    if file_identity(&candidate.path) != candidate.identity
        || allocated_bytes(&before) != candidate.allocated_bytes
        || file_link_count(&candidate.path, &before) != candidate.link_count
        || modified_unix(&before) != candidate.modified
    {
        return Ok(None);
    }

    let mut file = File::open(&candidate.path)?;
    let digest = if sample_only {
        sample_hash(&mut file, candidate.size)?
    } else {
        let mut hasher = blake3::Hasher::new();
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let count = file.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            hasher.update(&buffer[..count]);
        }
        *hasher.finalize().as_bytes()
    };

    let after = std::fs::symlink_metadata(&candidate.path)?;
    if is_reparse_or_symlink(&candidate.path)?
        || !after.is_file()
        || after.len() != candidate.size
        || file_identity(&candidate.path) != candidate.identity
        || allocated_bytes(&after) != candidate.allocated_bytes
        || modified_unix(&after) != candidate.modified
    {
        return Ok(None);
    }
    Ok(Some(digest))
}

fn sample_hash(file: &mut File, size: u64) -> Result<[u8; 32]> {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&size.to_le_bytes());
    let mut offsets = vec![
        0,
        size.saturating_sub(SAMPLE_BYTES) / 2,
        size.saturating_sub(SAMPLE_BYTES),
    ];
    offsets.sort_unstable();
    offsets.dedup();
    for offset in offsets {
        file.seek(SeekFrom::Start(offset))?;
        let count = usize::try_from(SAMPLE_BYTES.min(size.saturating_sub(offset))).unwrap_or(0);
        let mut buffer = vec![0; count];
        file.read_exact(&mut buffer)?;
        hasher.update(&offset.to_le_bytes());
        hasher.update(&buffer);
    }
    Ok(*hasher.finalize().as_bytes())
}

fn modified_unix(metadata: &std::fs::Metadata) -> Option<i64> {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|duration| i64::try_from(duration.as_secs()).ok())
}

fn hex_digest(digest: &[u8]) -> String {
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn groups_identical_content_and_does_not_count_hardlink_aliases_as_reclaimable() {
        let fixture = tempfile::tempdir().expect("create isolated duplicate fixture");
        let root = fixture.path().join("scan");
        fs::create_dir(&root).expect("create scan root");
        fs::write(root.join("first.bin"), b"same content").expect("write first");
        fs::write(root.join("copy.bin"), b"same content").expect("write copy");
        fs::hard_link(root.join("first.bin"), root.join("alias.bin")).expect("create hard link");
        let analyzer =
            Analyzer::open(fixture.path().join("index.sqlite3"), 2).expect("open database");
        let (scan_id, summary) = analyzer
            .scan(&root, Arc::new(AtomicBool::new(false)), None)
            .expect("scan fixture");
        assert!(summary.complete);

        let report = find_duplicates(&analyzer, scan_id).expect("find duplicate files");
        assert_eq!(report.groups.len(), 1);
        assert_eq!(report.groups[0].paths.len(), 3);
        let expected =
            allocated_bytes(&fs::metadata(root.join("copy.bin")).expect("read copy metadata"))
                .map(u128::from)
                .unwrap_or_default();
        assert_eq!(report.reclaimable_bytes, expected);
    }

    #[cfg(unix)]
    #[test]
    fn sparse_duplicate_reclaimable_size_uses_allocated_blocks() {
        use std::io::{Seek, SeekFrom, Write};

        let fixture = tempfile::tempdir().expect("create isolated sparse-file fixture");
        let root = fixture.path().join("scan");
        fs::create_dir(&root).expect("create scan root");
        for name in ["sparse-a.bin", "sparse-b.bin"] {
            let mut file = File::create(root.join(name)).expect("create sparse file");
            file.set_len(16 * 1024 * 1024).expect("extend sparse file");
            file.seek(SeekFrom::Start(0)).expect("seek sparse file");
            file.write_all(b"identical").expect("write sparse content");
        }
        let expected_allocated = allocated_bytes(
            &fs::metadata(root.join("sparse-b.bin")).expect("read sparse metadata"),
        )
        .expect("Unix allocated size is available");
        let analyzer =
            Analyzer::open(fixture.path().join("index.sqlite3"), 2).expect("open database");
        let (scan_id, summary) = analyzer
            .scan(&root, Arc::new(AtomicBool::new(false)), None)
            .expect("scan sparse fixture");
        assert!(summary.complete);

        let report = find_duplicates(&analyzer, scan_id).expect("find sparse duplicates");
        assert_eq!(report.groups.len(), 1);
        assert_eq!(report.reclaimable_bytes, u128::from(expected_allocated));
        assert!(report.reclaimable_bytes < u128::from(16 * 1024 * 1024u64));
    }

    #[test]
    fn same_size_different_contents_are_not_duplicates() {
        let fixture = tempfile::tempdir().expect("create isolated duplicate fixture");
        let root = fixture.path().join("scan");
        fs::create_dir(&root).expect("create scan root");
        fs::write(root.join("first.bin"), b"aaaaaaaa").expect("write first");
        fs::write(root.join("second.bin"), b"bbbbbbbb").expect("write second");
        let analyzer =
            Analyzer::open(fixture.path().join("index.sqlite3"), 1).expect("open database");
        let (scan_id, _) = analyzer
            .scan(&root, Arc::new(AtomicBool::new(false)), None)
            .expect("scan fixture");
        let report = find_duplicates(&analyzer, scan_id).expect("find duplicate files");
        assert!(report.groups.is_empty());
    }
}
