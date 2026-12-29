//! The only way this server writes files: stage next to the destination, sync,
//! and replace it in one step, never through a link.

use crate::error::{Error, ErrorCode, Result};
use std::{
    fs::File,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub(crate) fn is_symlink_or_reparse(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_type().is_symlink()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

/// Error when `path` is a symbolic link or another reparse point.
fn refuse_link(path: &Path) -> Result<()> {
    if let Ok(meta) = std::fs::symlink_metadata(path)
        && is_symlink_or_reparse(&meta)
    {
        return Err(Error::protected(format!(
            "Refusing to write through a symbolic link or reparse point: {}",
            path.display()
        )));
    }
    Ok(())
}

/// Unused temporary name in the folder of `path`, so replacing it never crosses volumes.
pub(crate) fn temp_sibling(path: &Path) -> Result<PathBuf> {
    let parent = path.parent().ok_or_else(|| {
        Error::invalid(format!(
            "Destination path has no parent directory: {}",
            path.display()
        ))
    })?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let name = path
        .file_name()
        .map_or("output".into(), |n| n.to_string_lossy());
    Ok(parent.join(format!(
        ".{name}.ce_tmp_{}_{}_{nanos}",
        std::process::id(),
        TMP_SEQ.fetch_add(1, Ordering::Relaxed)
    )))
}

/// Creates `path`; fails if anything, a link included, is already there.
pub(crate) fn create_new(path: &Path) -> std::io::Result<File> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}

/// Replaces `dest` with the staged `tmp`. If it fails, `dest` stays as it was and `tmp` is
/// deleted.
pub(crate) fn commit(tmp: &Path, dest: &Path) -> Result<()> {
    let done = refuse_link(dest).and_then(|()| {
        replace(tmp, dest).map_err(|e| {
            Error::new(
                ErrorCode::FileError,
                format!(
                    "Could not replace {} (original left untouched): {e}",
                    dest.display()
                ),
            )
        })
    });
    if done.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    done
}

/// Writes `bytes` to `path` safely:
/// - Checks cooperative `cancel` flag before touching disk and before commit.
/// - When `overwrite == false`, uses atomic `OpenOptions::create_new(true)` so
///   an existing file or symlink can never be clobbered.
/// - When `overwrite == true`, rejects symlinks/reparse points, writes to a
///   sibling temporary file with `sync_all()`, and atomically replaces `path`.
pub fn write_file_checked(
    path: &Path,
    bytes: &[u8],
    overwrite: bool,
    cancel: Option<&AtomicBool>,
) -> Result<()> {
    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        return Err(Error::new(
            ErrorCode::Cancelled,
            "Operation cancelled by MCP client before writing file",
        ));
    }

    if !overwrite {
        let mut f = create_new(path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                Error::overwrite_refused(format!(
                    "Destination already exists (pass overwrite=true to replace): {}",
                    path.display()
                ))
            } else {
                Error::new(
                    ErrorCode::FileError,
                    format!("Could not create {}: {e}", path.display()),
                )
            }
        })?;
        f.write_all(bytes).map_err(|e| {
            let _ = std::fs::remove_file(path);
            Error::new(
                ErrorCode::FileError,
                format!("Could not write {}: {e}", path.display()),
            )
        })?;
        let _ = f.sync_all();
        return Ok(());
    }

    refuse_link(path)?;
    let tmp_path = temp_sibling(path)?;
    let staged = create_new(&tmp_path).and_then(|mut f| {
        f.write_all(bytes)?;
        f.sync_all()
    });
    if let Err(e) = staged {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(Error::new(
            ErrorCode::FileError,
            format!("Could not stage temporary file for {}: {e}", path.display()),
        ));
    }

    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(Error::new(
            ErrorCode::Cancelled,
            "Operation cancelled by MCP client before committing write",
        ));
    }

    commit(&tmp_path, path)
}

#[cfg(windows)]
fn replace(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    use windows::core::PCWSTR;

    let wide = |p: &Path| -> Vec<u16> {
        p.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    };
    let (src, dst) = (wide(from), wide(to));
    // SAFETY: both buffers are NUL-terminated UTF-16 strings that outlive the call.
    unsafe {
        MoveFileExW(
            PCWSTR(src.as_ptr()),
            PCWSTR(dst.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(std::io::Error::other)
}

#[cfg(not(windows))]
fn replace(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::rename(from, to)
}
