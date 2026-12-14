use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;

use crate::error::{Result, StoreError};
use crate::model::ResourceKind;
use crate::paths::ScopeLayout;
use crate::slug::Slug;
use crate::store::atomic::{allocate_timestamped_dir, copy_tree_safe};

/// Default number of backup generations retained per resource.
pub const DEFAULT_MAX_BACKUPS_PER_RESOURCE: usize = 10;

static BACKUP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Backs up a single canonical file (e.g., `SKILL.md` or `<slug>.md`) into
/// `backups/store/<scope-id>/{skills,prompts}/<slug>/<generation>/`.
pub(crate) fn backup_file(
    scope_layout: &ScopeLayout,
    kind: ResourceKind,
    slug: &Slug,
    src_file: &Path,
    max_keep: usize,
) -> Result<PathBuf> {
    let resource_dir = scope_layout.backup_resource_dir(kind, slug);
    let (_, _, gen_dir) = allocate_timestamped_dir(&resource_dir, &BACKUP_COUNTER)?;
    let file_name = src_file
        .file_name()
        .ok_or_else(|| StoreError::UnsafePath {
            path: src_file.to_path_buf(),
            reason: "backup source file has no filename",
        })?;
    let dst_file = gen_dir.join(file_name);
    fs::copy(src_file, &dst_file).map_err(|err| StoreError::io("backup copy", &dst_file, err))?;
    prune_old_generations(&resource_dir, max_keep)?;
    Ok(gen_dir)
}

/// Backs up an entire canonical skill directory tree into
/// `backups/store/<scope-id>/skills/<slug>/<generation>/`.
pub(crate) fn backup_dir_tree(
    scope_layout: &ScopeLayout,
    kind: ResourceKind,
    slug: &Slug,
    src_dir: &Path,
    max_keep: usize,
) -> Result<PathBuf> {
    let resource_dir = scope_layout.backup_resource_dir(kind, slug);
    let (_, _, gen_dir) = allocate_timestamped_dir(&resource_dir, &BACKUP_COUNTER)?;
    copy_tree_safe(src_dir, &gen_dir, false)?;
    prune_old_generations(&resource_dir, max_keep)?;
    Ok(gen_dir)
}

fn prune_old_generations(resource_dir: &Path, max_keep: usize) -> Result<()> {
    let mut gens = Vec::new();
    for entry in
        fs::read_dir(resource_dir).map_err(|err| StoreError::io("read_dir", resource_dir, err))?
    {
        let entry = entry.map_err(|err| StoreError::io("read_dir entry", resource_dir, err))?;
        if let Some(name) = entry.file_name().to_str() {
            gens.push((name.to_owned(), entry.path()));
        }
    }

    if gens.len() <= max_keep {
        return Ok(());
    }

    gens.sort_by(|a, b| a.0.cmp(&b.0));
    let to_remove = gens.len() - max_keep;
    for (_, path) in gens.into_iter().take(to_remove) {
        fs::remove_dir_all(&path).map_err(|err| StoreError::io("remove_dir_all", &path, err))?;
    }
    Ok(())
}
