use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::error::{Result, StoreError};
use crate::sync::manifest::{ManagedEntry, ManagedEntryKind};
use crate::sync::types::ObservedTargetState;

/// Deterministically hashes a directory tree (ignoring `.DS_Store` and recording nested symlinks).
///
/// Uses the `patchbay-skill-tree-v1\0` domain separator.
pub fn hash_dir_tree(dir: &Path) -> Result<(String, Vec<PathBuf>)> {
    let mut files = Vec::new();
    let mut nested_symlinks = Vec::new();
    walk_tree(dir, Path::new(""), &mut files, &mut nested_symlinks)?;

    files.sort();
    nested_symlinks.sort();

    let mut hasher = blake3::Hasher::new();
    hasher.update(b"patchbay-skill-tree-v1\0");

    for rel in &files {
        let abs = dir.join(rel);
        let bytes = fs::read(&abs).map_err(|err| StoreError::io("read", &abs, err))?;
        let rel_str = rel.to_string_lossy();
        hasher.update(rel_str.as_bytes());
        hasher.update(&[0u8]);
        hasher.update(&(bytes.len() as u64).to_le_bytes());
        hasher.update(&bytes);
        hasher.update(&[0u8]);
    }

    Ok((hasher.finalize().to_hex().to_string(), nested_symlinks))
}

fn walk_tree(
    root: &Path,
    rel_prefix: &Path,
    files: &mut Vec<PathBuf>,
    nested_symlinks: &mut Vec<PathBuf>,
) -> Result<()> {
    let current = if rel_prefix.as_os_str().is_empty() {
        root.to_path_buf()
    } else {
        root.join(rel_prefix)
    };

    let mut entries = Vec::new();
    for entry in fs::read_dir(&current).map_err(|err| StoreError::io("read_dir", &current, err))? {
        let entry = entry.map_err(|err| StoreError::io("read_dir entry", &current, err))?;
        entries.push(entry);
    }
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let name = entry.file_name();
        if name == ".DS_Store" {
            continue;
        }
        let rel = rel_prefix.join(&name);
        let abs = entry.path();
        let meta = fs::symlink_metadata(&abs)
            .map_err(|err| StoreError::io("symlink_metadata", &abs, err))?;

        if meta.file_type().is_symlink() {
            nested_symlinks.push(rel);
        } else if meta.is_dir() {
            walk_tree(root, &rel, files, nested_symlinks)?;
        } else if meta.is_file() {
            files.push(rel);
        }
    }
    Ok(())
}

/// Inspects a single target path on disk without following top-level symlinks.
pub(crate) fn observe_target(path: &Path) -> Result<(ObservedTargetState, Vec<PathBuf>)> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Ok((ObservedTargetState::Missing, Vec::new()));
        }
        Err(err) => return Err(StoreError::io("symlink_metadata", path, err)),
    };

    if meta.file_type().is_symlink() {
        let link_target =
            fs::read_link(path).map_err(|err| StoreError::io("read_link", path, err))?;
        return Ok((ObservedTargetState::Symlink { link_target }, Vec::new()));
    }

    if meta.is_file() {
        let bytes = fs::read(path).map_err(|err| StoreError::io("read", path, err))?;
        let content_hash = blake3::hash(&bytes).to_hex().to_string();
        return Ok((ObservedTargetState::File { content_hash }, Vec::new()));
    }

    if meta.is_dir() {
        let (content_hash, nested_symlinks) = hash_dir_tree(path)?;
        return Ok((ObservedTargetState::Dir { content_hash }, nested_symlinks));
    }

    Ok((ObservedTargetState::Other, Vec::new()))
}

/// Checks whether the observed disk state still matches the last-synced manifest entry.
pub(crate) fn matches_manifest_entry(
    observed: &ObservedTargetState,
    entry: &ManagedEntry,
) -> bool {
    match (observed, entry.entry_kind) {
        (ObservedTargetState::File { content_hash }, ManagedEntryKind::File) => {
            entry.content_hash.as_deref() == Some(content_hash.as_str())
        }
        (ObservedTargetState::Symlink { link_target }, ManagedEntryKind::Symlink) => {
            entry.symlink_target.as_deref() == Some(link_target.as_path())
        }
        (ObservedTargetState::Dir { content_hash }, ManagedEntryKind::DirCopy) => {
            entry.content_hash.as_deref() == Some(content_hash.as_str())
        }
        _ => false,
    }
}
