use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use tempfile::NamedTempFile;

use crate::error::{Result, StoreError};
use crate::paths::validate_relative_path;

/// RAII guard for an advisory file lock held via `std::fs::File::lock` / `lock_shared`.
pub(crate) struct LockGuard {
    file: File,
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

/// Acquires a shared advisory lock on `lock_path` if it exists.
///
/// Returns `Ok(None)` when `lock_path` does not exist so pre-init reads never create files.
pub(crate) fn acquire_shared_lock(lock_path: &Path) -> Result<Option<LockGuard>> {
    match File::open(lock_path) {
        Ok(file) => {
            file.lock_shared()
                .map_err(|err| StoreError::io("lock_shared", lock_path, err))?;
            Ok(Some(LockGuard { file }))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(StoreError::io("open lock file", lock_path, err)),
    }
}

/// Acquires an exclusive advisory lock on `lock_path`, creating it if necessary.
///
/// `store.lock` is never deleted or replaced so mutual exclusion holds across processes.
pub(crate) fn acquire_exclusive_lock(lock_path: &Path) -> Result<LockGuard> {
    if let Some(parent) = lock_path.parent() {
        fs::create_dir_all(parent).map_err(|err| StoreError::io("create_dir_all", parent, err))?;
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)
        .map_err(|err| StoreError::io("open lock file", lock_path, err))?;
    file.lock()
        .map_err(|err| StoreError::io("lock", lock_path, err))?;
    Ok(LockGuard { file })
}

/// Rejects symlinks on `path` if it already exists.
pub(crate) fn reject_if_symlink(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(StoreError::SymlinkEncountered {
            path: path.to_path_buf(),
        }),
        Ok(_) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(StoreError::io("symlink_metadata", path, err)),
    }
}

/// Atomically writes `bytes` to `target` by staging a temp file in `tmp_dir`, syncing it,
/// renaming it onto `target`, and syncing the target's parent directory.
pub fn atomic_write_bytes(target: &Path, tmp_dir: &Path, bytes: &[u8]) -> Result<()> {
    reject_if_symlink(target)?;

    fs::create_dir_all(tmp_dir).map_err(|err| StoreError::io("create_dir_all", tmp_dir, err))?;
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|err| StoreError::io("create_dir_all", parent, err))?;
    }

    let mut tmp = NamedTempFile::new_in(tmp_dir)
        .map_err(|err| StoreError::io("create temp file", tmp_dir, err))?;
    tmp.write_all(bytes)
        .map_err(|err| StoreError::io("write temp file", tmp.path(), err))?;
    tmp.as_file()
        .sync_all()
        .map_err(|err| StoreError::io("sync temp file", tmp.path(), err))?;

    tmp.persist(target)
        .map_err(|err| StoreError::io("persist temp file", target, err.error))?;

    if let Some(parent) = target.parent() {
        sync_dir(parent)?;
    }
    Ok(())
}

/// Best-effort directory fsync after renames/deletes.
pub(crate) fn sync_dir(dir: &Path) -> Result<()> {
    match File::open(dir) {
        Ok(file) => {
            // Some filesystems/platforms return EINVAL on directory sync; ignore only unsupported errors.
            if let Err(err) = file.sync_all()
                && err.kind() != io::ErrorKind::InvalidInput
                && err.kind() != io::ErrorKind::Unsupported
                && err.kind() != io::ErrorKind::PermissionDenied
            {
                return Err(StoreError::io("sync_dir", dir, err));
            }
            Ok(())
        }
        Err(err) => Err(StoreError::io("open dir for sync", dir, err)),
    }
}

/// Recursively copies a directory tree from `src` to `dst`, rejecting nested symlinks and
/// special files.
///
/// When `resolve_top_level_symlink` is `true`, `src` itself may be a symlink to a directory
/// (supporting imports from `~/.agents/skills/`), while any symlink nested inside `src`
/// still fails with `StoreError::SymlinkEncountered`.
pub fn copy_tree_safe(src: &Path, dst: &Path, resolve_top_level_symlink: bool) -> Result<()> {
    let root_meta = if resolve_top_level_symlink {
        fs::metadata(src).map_err(|err| StoreError::io("metadata", src, err))?
    } else {
        let meta =
            fs::symlink_metadata(src).map_err(|err| StoreError::io("symlink_metadata", src, err))?;
        if meta.file_type().is_symlink() {
            return Err(StoreError::SymlinkEncountered {
                path: src.to_path_buf(),
            });
        }
        meta
    };

    if !root_meta.is_dir() {
        return Err(StoreError::UnsafePath {
            path: src.to_path_buf(),
            reason: "source skill path is not a directory",
        });
    }

    fs::create_dir_all(dst).map_err(|err| StoreError::io("create_dir_all", dst, err))?;
    copy_dir_recursive(src, dst, Path::new(""))
}

fn copy_dir_recursive(src_root: &Path, dst_root: &Path, rel_dir: &Path) -> Result<()> {
    let src_dir = if rel_dir.as_os_str().is_empty() {
        src_root.to_path_buf()
    } else {
        src_root.join(rel_dir)
    };

    let mut entries = Vec::new();
    for entry in fs::read_dir(&src_dir).map_err(|err| StoreError::io("read_dir", &src_dir, err))? {
        let entry = entry.map_err(|err| StoreError::io("read_dir entry", &src_dir, err))?;
        entries.push(entry);
    }
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let name = entry.file_name();
        let src_path = entry.path();
        let rel_path = if rel_dir.as_os_str().is_empty() {
            PathBuf::from(&name)
        } else {
            rel_dir.join(&name)
        };
        validate_relative_path(&rel_path)?;

        let meta = fs::symlink_metadata(&src_path)
            .map_err(|err| StoreError::io("symlink_metadata", &src_path, err))?;
        let file_type = meta.file_type();

        if file_type.is_symlink() {
            return Err(StoreError::SymlinkEncountered { path: src_path });
        }

        let dst_path = dst_root.join(&rel_path);
        if file_type.is_dir() {
            fs::create_dir_all(&dst_path)
                .map_err(|err| StoreError::io("create_dir_all", &dst_path, err))?;
            copy_dir_recursive(src_root, dst_root, &rel_path)?;
        } else if file_type.is_file() {
            copy_regular_file(&src_path, &dst_path, &meta)?;
        } else {
            return Err(StoreError::UnsafePath {
                path: src_path,
                reason: "unsupported special file type in skill directory",
            });
        }
    }

    Ok(())
}

fn copy_regular_file(src: &Path, dst: &Path, src_meta: &fs::Metadata) -> Result<()> {
    fs::copy(src, dst).map_err(|err| StoreError::io("copy", dst, err))?;
    apply_safe_permissions(dst, src_meta)?;
    Ok(())
}

#[cfg(unix)]
fn apply_safe_permissions(dst: &Path, src_meta: &fs::Metadata) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let exec_bits = src_meta.permissions().mode() & 0o111;
    let safe_mode = 0o644 | exec_bits;
    fs::set_permissions(dst, fs::Permissions::from_mode(safe_mode))
        .map_err(|err| StoreError::io("set_permissions", dst, err))?;
    Ok(())
}

#[cfg(not(unix))]
fn apply_safe_permissions(_dst: &Path, _src_meta: &fs::Metadata) -> Result<()> {
    Ok(())
}

/// Enumerates all regular supporting files inside a canonical skill directory,
/// returning sorted relative paths excluding the top-level `SKILL.md`.
///
/// Rejects any symlink encountered inside the skill tree.
pub(crate) fn list_supporting_files(skill_dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    collect_supporting_files(skill_dir, Path::new(""), &mut files)?;
    files.sort();
    Ok(files)
}

fn collect_supporting_files(
    skill_root: &Path,
    rel_dir: &Path,
    out: &mut Vec<PathBuf>,
) -> Result<()> {
    let cur = if rel_dir.as_os_str().is_empty() {
        skill_root.to_path_buf()
    } else {
        skill_root.join(rel_dir)
    };

    let mut entries = Vec::new();
    for entry in fs::read_dir(&cur).map_err(|err| StoreError::io("read_dir", &cur, err))? {
        let entry = entry.map_err(|err| StoreError::io("read_dir entry", &cur, err))?;
        entries.push(entry);
    }
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let name = entry.file_name();
        let full_path = entry.path();
        let rel_path = if rel_dir.as_os_str().is_empty() {
            PathBuf::from(&name)
        } else {
            rel_dir.join(&name)
        };

        let meta = fs::symlink_metadata(&full_path)
            .map_err(|err| StoreError::io("symlink_metadata", &full_path, err))?;
        let ft = meta.file_type();

        if ft.is_symlink() {
            return Err(StoreError::SymlinkEncountered { path: full_path });
        }
        if ft.is_dir() {
            collect_supporting_files(skill_root, &rel_path, out)?;
        } else if ft.is_file() && rel_path != Path::new("SKILL.md") {
            out.push(rel_path);
        }
    }

    Ok(())
}

/// Safely removes a directory by renaming it into `tmp_dir` on the same filesystem,
/// then deleting the staged copy.
pub(crate) fn remove_dir_via_tmp(target: &Path, tmp_dir: &Path) -> Result<()> {
    fs::create_dir_all(tmp_dir).map_err(|err| StoreError::io("create_dir_all", tmp_dir, err))?;
    let staging_parent = tempfile::Builder::new()
        .prefix("rm-")
        .tempdir_in(tmp_dir)
        .map_err(|err| StoreError::io("create temp dir", tmp_dir, err))?;
    let staged = staging_parent.path().join("old");
    fs::rename(target, &staged).map_err(|err| StoreError::io("rename", target, err))?;
    if let Some(parent) = target.parent() {
        sync_dir(parent)?;
    }
    drop(staging_parent);
    Ok(())
}
