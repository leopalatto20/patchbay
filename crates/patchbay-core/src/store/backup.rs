use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::{Result, StoreError};
use crate::model::ResourceKind;
use crate::paths::ScopeLayout;
use crate::slug::Slug;
use crate::store::atomic::copy_tree_safe;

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
    let gen_dir = create_generation_dir(&resource_dir)?;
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
    let gen_dir = create_generation_dir(&resource_dir)?;
    copy_tree_safe(src_dir, &gen_dir, false)?;
    prune_old_generations(&resource_dir, max_keep)?;
    Ok(gen_dir)
}

fn create_generation_dir(resource_dir: &Path) -> Result<PathBuf> {
    fs::create_dir_all(resource_dir)
        .map_err(|err| StoreError::io("create_dir_all", resource_dir, err))?;

    let dur = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = dur.as_secs();
    let nanos = dur.subsec_nanos();
    let pid = std::process::id();

    for _ in 0..1024 {
        let counter = BACKUP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let name = format!("{secs:020}-{nanos:09}-{pid:06}-{counter:06}");
        let candidate = resource_dir.join(name);
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(StoreError::io("create_dir", &candidate, err)),
        }
    }

    Err(StoreError::io(
        "create_dir",
        resource_dir,
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "failed to allocate unique backup generation directory",
        ),
    ))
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
