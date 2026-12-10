use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use tempfile::NamedTempFile;

use crate::error::{Result, StoreError};
use crate::store::atomic::{copy_tree_safe, sync_dir};

static TMP_LINK_COUNTER: AtomicU64 = AtomicU64::new(0);

pub(crate) fn atomic_write_file_in_parent(
    target: &Path,
    bytes: &[u8],
    mode: Option<u32>,
) -> Result<()> {
    let parent = target.parent().ok_or_else(|| StoreError::UnsafePath {
        path: target.to_path_buf(),
        reason: "target file has no parent directory",
    })?;
    fs::create_dir_all(parent).map_err(|err| StoreError::io("create_dir_all", parent, err))?;

    // Preserve existing regular file permissions when updating; default to 0644 for new files.
    let effective_mode = mode
        .or_else(|| existing_regular_file_mode(target))
        .or(Some(0o644));

    let mut tmp = NamedTempFile::new_in(parent)
        .map_err(|err| StoreError::io("create temp file", parent, err))?;
    tmp.write_all(bytes)
        .map_err(|err| StoreError::io("write temp file", tmp.path(), err))?;
    apply_optional_mode(tmp.path(), effective_mode)?;
    tmp.as_file()
        .sync_all()
        .map_err(|err| StoreError::io("sync temp file", tmp.path(), err))?;

    tmp.persist(target)
        .map_err(|err| StoreError::io("persist temp file", target, err.error))?;
    sync_dir(parent)?;
    Ok(())
}

#[cfg(unix)]
fn existing_regular_file_mode(path: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.is_file() {
        Some(meta.permissions().mode() & 0o777)
    } else {
        None
    }
}

#[cfg(not(unix))]
fn existing_regular_file_mode(_path: &Path) -> Option<u32> {
    None
}

#[cfg(unix)]
fn apply_optional_mode(path: &Path, mode: Option<u32>) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(m) = mode {
        fs::set_permissions(path, fs::Permissions::from_mode(m))
            .map_err(|err| StoreError::io("set_permissions", path, err))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn apply_optional_mode(_path: &Path, _mode: Option<u32>) -> Result<()> {
    Ok(())
}

#[cfg(unix)]
pub(crate) fn atomic_write_symlink_in_parent(target: &Path, link_target: &Path) -> Result<()> {
    use std::os::unix::fs::symlink;

    let parent = target.parent().ok_or_else(|| StoreError::UnsafePath {
        path: target.to_path_buf(),
        reason: "target symlink has no parent directory",
    })?;
    fs::create_dir_all(parent).map_err(|err| StoreError::io("create_dir_all", parent, err))?;

    let pid = std::process::id();
    for _ in 0..1024 {
        let counter = TMP_LINK_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp_link = parent.join(format!(".patchbay-link-{pid}-{counter}"));
        match symlink(link_target, &tmp_link) {
            Ok(()) => {
                if let Err(err) = fs::rename(&tmp_link, target) {
                    let _ = fs::remove_file(&tmp_link);
                    return Err(StoreError::io("rename symlink", target, err));
                }
                sync_dir(parent)?;
                return Ok(());
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(StoreError::io("symlink", &tmp_link, err)),
        }
    }

    Err(StoreError::io(
        "symlink",
        target,
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "failed to allocate temporary symlink path",
        ),
    ))
}

#[cfg(not(unix))]
pub(crate) fn atomic_write_symlink_in_parent(target: &Path, _link_target: &Path) -> Result<()> {
    Err(StoreError::UnsafePath {
        path: target.to_path_buf(),
        reason: "symlink sync strategy is only supported on Unix platforms",
    })
}

pub(crate) fn atomic_replace_dir_in_parent(target: &Path, source_dir: &Path) -> Result<()> {
    let parent = target.parent().ok_or_else(|| StoreError::UnsafePath {
        path: target.to_path_buf(),
        reason: "target directory has no parent directory",
    })?;
    fs::create_dir_all(parent).map_err(|err| StoreError::io("create_dir_all", parent, err))?;

    let staging_parent = tempfile::Builder::new()
        .prefix(".patchbay-dir-")
        .tempdir_in(parent)
        .map_err(|err| StoreError::io("create temp dir", parent, err))?;
    let staged_dir = staging_parent.path().join("new");
    copy_tree_safe(source_dir, &staged_dir, false)?;

    match fs::symlink_metadata(target) {
        Ok(meta) if meta.is_dir() => {
            let old_slot = staging_parent.path().join("old");
            fs::rename(target, &old_slot).map_err(|err| StoreError::io("rename", target, err))?;
            if let Err(err) = fs::rename(&staged_dir, target) {
                let _ = fs::rename(&old_slot, target);
                return Err(StoreError::io("rename", target, err));
            }
        }
        Ok(_) => {
            remove_file_or_symlink(target)?;
            fs::rename(&staged_dir, target)
                .map_err(|err| StoreError::io("rename", target, err))?;
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            fs::rename(&staged_dir, target)
                .map_err(|err| StoreError::io("rename", target, err))?;
        }
        Err(err) => return Err(StoreError::io("symlink_metadata", target, err)),
    }

    sync_dir(parent)?;
    drop(staging_parent);
    Ok(())
}

pub(crate) fn remove_file_or_symlink(target: &Path) -> Result<()> {
    match fs::remove_file(target) {
        Ok(()) => {
            if let Some(parent) = target.parent() {
                sync_dir(parent)?;
            }
            Ok(())
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(StoreError::io("remove_file", target, err)),
    }
}

pub(crate) fn remove_dir_in_parent(target: &Path) -> Result<()> {
    match fs::symlink_metadata(target) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(StoreError::io("symlink_metadata", target, err)),
        Ok(_) => {}
    }

    let parent = target.parent().ok_or_else(|| StoreError::UnsafePath {
        path: target.to_path_buf(),
        reason: "target directory has no parent directory",
    })?;
    let staging_parent = tempfile::Builder::new()
        .prefix(".patchbay-rm-")
        .tempdir_in(parent)
        .map_err(|err| StoreError::io("create temp dir", parent, err))?;
    let staged = staging_parent.path().join("old");
    fs::rename(target, &staged).map_err(|err| StoreError::io("rename", target, err))?;
    sync_dir(parent)?;
    drop(staging_parent);
    Ok(())
}

pub(crate) fn remove_any_entry(target: &Path) -> Result<()> {
    let meta = match fs::symlink_metadata(target) {
        Ok(m) => m,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(StoreError::io("symlink_metadata", target, err)),
    };

    if meta.file_type().is_symlink() || meta.is_file() {
        remove_file_or_symlink(target)
    } else if meta.is_dir() {
        remove_dir_in_parent(target)
    } else {
        Err(StoreError::UnsafePath {
            path: target.to_path_buf(),
            reason: "cannot remove unsupported special filesystem entry",
        })
    }
}
