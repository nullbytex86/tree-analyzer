use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

pub fn path_to_bytes(path: &Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        path.as_os_str()
            .encode_wide()
            .flat_map(u16::to_le_bytes)
            .collect()
    }
    #[cfg(not(any(unix, windows)))]
    {
        path.to_string_lossy().as_bytes().to_vec()
    }
}

pub fn bytes_to_path(bytes: Vec<u8>) -> Result<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Ok(PathBuf::from(OsString::from_vec(bytes)))
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        if !bytes.len().is_multiple_of(2) {
            bail!("invalid Windows path encoding");
        }
        let (pairs, _) = bytes.as_chunks::<2>();
        let wide: Vec<u16> = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
        Ok(PathBuf::from(OsString::from_wide(&wide)))
    }
    #[cfg(not(any(unix, windows)))]
    {
        Ok(PathBuf::from(
            String::from_utf8(bytes).context("invalid UTF-8 path")?,
        ))
    }
}

pub fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
}

pub fn disk_usage(path: &Path) -> Result<(u64, u64)> {
    let disks = sysinfo::Disks::new_with_refreshed_list();
    let path = path
        .canonicalize()
        .with_context(|| format!("cannot resolve {}", path.display()))?;
    let Some(disk) = disks
        .iter()
        .filter(|disk| path.starts_with(disk.mount_point()))
        .max_by_key(|disk| disk.mount_point().components().count())
    else {
        bail!("no mounted filesystem found for {}", path.display());
    };
    let total = disk.total_space();
    let available = disk.available_space();
    Ok((total, available))
}

pub fn mounted_filesystems() -> Vec<(String, PathBuf, u64, u64, String)> {
    sysinfo::Disks::new_with_refreshed_list()
        .iter()
        .map(|disk| {
            let name = disk.name().to_string_lossy().into_owned();
            let mount = disk.mount_point().to_path_buf();
            let total = disk.total_space();
            let available = disk.available_space();
            let filesystem = disk.file_system().to_string_lossy().into_owned();
            (name, mount, total, available, filesystem)
        })
        .collect()
}

pub fn is_protected_path(path: &Path) -> bool {
    let Ok(candidate) = path.canonicalize() else {
        return true;
    };

    #[cfg(windows)]
    let protected = [
        std::env::var_os("WINDIR").map(PathBuf::from),
        std::env::var_os("ProgramFiles").map(PathBuf::from),
        std::env::var_os("ProgramFiles(x86)").map(PathBuf::from),
        std::env::var_os("ProgramData").map(PathBuf::from),
    ];

    #[cfg(target_os = "linux")]
    let protected = [
        Some(PathBuf::from("/")),
        Some(PathBuf::from("/bin")),
        Some(PathBuf::from("/boot")),
        Some(PathBuf::from("/dev")),
        Some(PathBuf::from("/etc")),
        Some(PathBuf::from("/lib")),
        Some(PathBuf::from("/lib64")),
        Some(PathBuf::from("/proc")),
        Some(PathBuf::from("/root")),
        Some(PathBuf::from("/run")),
        Some(PathBuf::from("/sbin")),
        Some(PathBuf::from("/sys")),
        Some(PathBuf::from("/usr")),
        Some(PathBuf::from("/var/lib")),
    ];

    #[cfg(not(any(windows, target_os = "linux")))]
    let protected: [Option<PathBuf>; 0] = [];

    protected.into_iter().flatten().any(|root| {
        if root == Path::new("/") {
            candidate == root
        } else {
            candidate.starts_with(root)
        }
    })
}

pub fn is_within(path: &Path, root: &Path) -> bool {
    let (Ok(path), Ok(root)) = (path.canonicalize(), root.canonicalize()) else {
        return false;
    };
    path.starts_with(root)
}

pub fn is_reparse_or_symlink(path: &Path) -> Result<bool> {
    let metadata = std::fs::symlink_metadata(path)
        .with_context(|| format!("cannot inspect {}", path.display()))?;
    Ok(is_reparse_metadata(&metadata))
}

/// Symlink / reparse-point check from metadata that was already read (no extra syscall).
pub fn is_reparse_metadata(metadata: &std::fs::Metadata) -> bool {
    let is_symlink = metadata.file_type().is_symlink();
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        is_symlink || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    is_symlink
}

/// File identity using already-read metadata where the platform allows it.
/// On Unix this is byte-for-byte what `file_identity` returns, minus one `stat`.
pub fn file_identity_from(path: &Path, metadata: &std::fs::Metadata) -> Option<Vec<u8>> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = path;
        let mut bytes = Vec::with_capacity(17);
        bytes.push(0);
        bytes.extend_from_slice(&metadata.dev().to_le_bytes());
        bytes.extend_from_slice(&metadata.ino().to_le_bytes());
        Some(bytes)
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        file_identity(path)
    }
}

pub fn has_reparse_component(path: &Path) -> bool {
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component.as_os_str());
        match is_reparse_or_symlink(&current) {
            Ok(true) | Err(_) => return true,
            Ok(false) => {}
        }
    }
    false
}

pub fn has_reparse_component_below(path: &Path, trusted_base: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(trusted_base) else {
        return true;
    };
    let mut current = trusted_base.to_path_buf();
    for component in relative.components() {
        current.push(component.as_os_str());
        match is_reparse_or_symlink(&current) {
            Ok(true) | Err(_) => return true,
            Ok(false) => {}
        }
    }
    false
}

pub fn temp_dir() -> PathBuf {
    std::env::temp_dir()
}

/// Optional sandbox profile root (used for demos and tests). When
/// TREE_ANALYZER_HOME is set, all per-user locations resolve below it.
fn profile_override() -> Option<PathBuf> {
    std::env::var_os("TREE_ANALYZER_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

pub fn home_dir() -> Option<PathBuf> {
    profile_override().or_else(dirs::home_dir)
}

pub fn cache_dir() -> Option<PathBuf> {
    match profile_override() {
        Some(root) => Some(root.join(".cache")),
        None => dirs::cache_dir(),
    }
}

pub fn data_local_dir() -> Option<PathBuf> {
    match profile_override() {
        Some(root) => Some(root.join("AppData").join("Local")),
        None => dirs::data_local_dir(),
    }
}

pub fn config_dir() -> Option<PathBuf> {
    match profile_override() {
        Some(root) => Some(root.join("AppData").join("Roaming")),
        None => dirs::config_dir(),
    }
}

pub fn os_str_from_bytes(bytes: Vec<u8>) -> Result<OsString> {
    Ok(bytes_to_path(bytes)?.into_os_string())
}

pub fn path_name(path: &Path) -> &OsStr {
    path.file_name().unwrap_or(path.as_os_str())
}

pub fn file_identity(path: &Path) -> Option<Vec<u8>> {
    let identity = file_id::get_file_id(path).ok()?;
    let mut bytes = Vec::with_capacity(17);
    match identity {
        file_id::FileId::Inode {
            device_id,
            inode_number,
        } => {
            bytes.push(0);
            bytes.extend_from_slice(&device_id.to_le_bytes());
            bytes.extend_from_slice(&inode_number.to_le_bytes());
        }
        file_id::FileId::LowRes {
            volume_serial_number,
            file_index,
        } => {
            bytes.push(1);
            bytes.extend_from_slice(&volume_serial_number.to_le_bytes());
            bytes.extend_from_slice(&file_index.to_le_bytes());
        }
        file_id::FileId::HighRes {
            volume_serial_number,
            file_id,
        } => {
            bytes.push(2);
            bytes.extend_from_slice(&volume_serial_number.to_le_bytes());
            bytes.extend_from_slice(&file_id.to_le_bytes());
        }
    }
    Some(bytes)
}

pub fn file_link_count(path: &Path, metadata: &std::fs::Metadata) -> Option<u64> {
    #[cfg(unix)]
    {
        let _ = path;
        use std::os::unix::fs::MetadataExt;
        Some(metadata.nlink())
    }

    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
            FILE_SHARE_WRITE, GetFileInformationByHandle, OPEN_EXISTING,
        };

        let _ = metadata;
        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        wide.push(0);
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut information = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
        let success = unsafe { GetFileInformationByHandle(handle, information.as_mut_ptr()) };
        unsafe {
            CloseHandle(handle);
        }
        if success == 0 {
            None
        } else {
            Some(unsafe { information.assume_init() }.nNumberOfLinks as u64)
        }
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        let _ = metadata;
        None
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    use super::{Path, is_protected_path};

    #[test]
    fn identity_from_metadata_matches_identity_lookup() {
        let dir = tempfile::tempdir().expect("fixture");
        let file = dir.path().join("a.txt");
        std::fs::write(&file, b"x").expect("write");
        let metadata = std::fs::symlink_metadata(&file).expect("meta");
        assert_eq!(
            super::file_identity_from(&file, &metadata),
            super::file_identity(&file)
        );
        assert!(!super::is_reparse_metadata(&metadata));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_protection_does_not_mark_every_absolute_path_as_system() {
        assert!(is_protected_path(Path::new("/")));
        assert!(is_protected_path(Path::new("/etc")));
        assert!(is_protected_path(Path::new("/usr")));
        assert!(!is_protected_path(Path::new("/tmp")));
        assert!(!is_protected_path(Path::new("/home")));
    }
}
