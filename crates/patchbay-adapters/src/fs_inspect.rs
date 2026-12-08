use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use patchbay_core::PathContext;
use serde::{Deserialize, Serialize};

const MAX_SYMLINK_DEPTH: usize = 40;

/// Ownership classification of a discovered file or directory in an agent's config tree.
///
/// Unmanaged files and external symlinks are never modified or deleted by PatchBay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Ownership {
    /// Tracked in PatchBay's manifest or symlinked directly into PatchBay's canonical store.
    Managed,
    /// Not managed by PatchBay (user file, shared pool entry, external symlink, or broken link).
    Unmanaged,
}

/// How an entry exists on disk and, if it is a symlink, where it resolves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum EntryLinkKind {
    /// Regular file or directory (not a symlink).
    Direct,
    /// Symlink resolving inside `ctx.patchbay_dir`.
    SymlinkToPatchbay {
        link_target: PathBuf,
        resolved_target: PathBuf,
    },
    /// Symlink resolving inside `ctx.shared_skills_dir()` (`~/.agents/skills/`).
    SymlinkToSharedPool {
        link_target: PathBuf,
        resolved_target: PathBuf,
    },
    /// Symlink resolving outside both PatchBay's store and the shared skills pool.
    ExternalSymlink {
        link_target: PathBuf,
        resolved_target: PathBuf,
    },
    /// Symlink whose target does not exist.
    BrokenSymlink { link_target: PathBuf },
    /// Symlink chain that loops back on itself or exceeds max depth.
    CyclicSymlink { link_target: PathBuf },
}

impl EntryLinkKind {
    pub fn is_symlink(&self) -> bool {
        !matches!(self, EntryLinkKind::Direct)
    }

    pub fn is_external_symlink(&self) -> bool {
        matches!(self, EntryLinkKind::ExternalSymlink { .. })
    }

    pub fn is_broken_or_cyclic(&self) -> bool {
        matches!(
            self,
            EntryLinkKind::BrokenSymlink { .. } | EntryLinkKind::CyclicSymlink { .. }
        )
    }

    pub fn resolved_target(&self) -> Option<&Path> {
        match self {
            EntryLinkKind::SymlinkToPatchbay {
                resolved_target, ..
            }
            | EntryLinkKind::SymlinkToSharedPool {
                resolved_target, ..
            }
            | EntryLinkKind::ExternalSymlink {
                resolved_target, ..
            } => Some(resolved_target.as_path()),
            EntryLinkKind::Direct
            | EntryLinkKind::BrokenSymlink { .. }
            | EntryLinkKind::CyclicSymlink { .. } => None,
        }
    }
}

/// Set of target paths currently tracked as managed by PatchBay (e.g., supplied by a sync manifest).
///
/// Until a sync manifest exists, an empty `ManagedTargetSet` still classifies symlinks pointing
/// into `ctx.patchbay_dir` as [`Ownership::Managed`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ManagedTargetSet {
    paths: BTreeSet<PathBuf>,
}

impl ManagedTargetSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_paths(paths: impl IntoIterator<Item = PathBuf>) -> Self {
        let paths = paths.into_iter().map(|p| lexical_normalize(&p)).collect();
        Self { paths }
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.paths.contains(&lexical_normalize(path))
    }
}

/// Result of inspecting a single filesystem path without mutating anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectedPath {
    pub link_kind: EntryLinkKind,
    pub ownership: Ownership,
    /// Canonical path on disk if the entry (or symlink target) exists.
    pub canonical_path: Option<PathBuf>,
    /// Whether the final resolved target is a directory (false if broken/cyclic/file).
    pub is_dir: bool,
    /// Whether the final resolved target is a regular file (false if broken/cyclic/dir).
    pub is_file: bool,
}

/// Inspects `path` using `symlink_metadata`, bounded symlink chain resolution, and
/// `ManagedTargetSet` + `PathContext` ownership classification.
pub fn inspect_path(
    path: &Path,
    ctx: &PathContext,
    managed: &ManagedTargetSet,
) -> io::Result<InspectedPath> {
    let lmeta = fs::symlink_metadata(path)?;
    let patchbay_root = canonical_or_lexical(&ctx.patchbay_dir);
    let shared_root = canonical_or_lexical(&ctx.shared_skills_dir());

    if !lmeta.file_type().is_symlink() {
        let canonical = fs::canonicalize(path).ok();
        let ownership = if managed.contains(path)
            || canonical
                .as_deref()
                .is_some_and(|c| c.starts_with(&patchbay_root))
        {
            Ownership::Managed
        } else {
            Ownership::Unmanaged
        };

        return Ok(InspectedPath {
            link_kind: EntryLinkKind::Direct,
            ownership,
            canonical_path: canonical,
            is_dir: lmeta.is_dir(),
            is_file: lmeta.is_file(),
        });
    }

    let first_target = fs::read_link(path)?;
    match resolve_symlink_chain(path) {
        SymlinkResolution::Resolved {
            canonical_target,
            is_dir,
            is_file,
        } => {
            let link_kind = if canonical_target.starts_with(&patchbay_root) {
                EntryLinkKind::SymlinkToPatchbay {
                    link_target: first_target,
                    resolved_target: canonical_target.clone(),
                }
            } else if canonical_target.starts_with(&shared_root) {
                EntryLinkKind::SymlinkToSharedPool {
                    link_target: first_target,
                    resolved_target: canonical_target.clone(),
                }
            } else {
                EntryLinkKind::ExternalSymlink {
                    link_target: first_target,
                    resolved_target: canonical_target.clone(),
                }
            };

            let ownership = if managed.contains(path)
                || matches!(link_kind, EntryLinkKind::SymlinkToPatchbay { .. })
            {
                Ownership::Managed
            } else {
                Ownership::Unmanaged
            };

            Ok(InspectedPath {
                link_kind,
                ownership,
                canonical_path: Some(canonical_target),
                is_dir,
                is_file,
            })
        }
        SymlinkResolution::Broken => {
            let ownership = if managed.contains(path) {
                Ownership::Managed
            } else {
                Ownership::Unmanaged
            };
            Ok(InspectedPath {
                link_kind: EntryLinkKind::BrokenSymlink {
                    link_target: first_target,
                },
                ownership,
                canonical_path: None,
                is_dir: false,
                is_file: false,
            })
        }
        SymlinkResolution::Cycle => {
            let ownership = if managed.contains(path) {
                Ownership::Managed
            } else {
                Ownership::Unmanaged
            };
            Ok(InspectedPath {
                link_kind: EntryLinkKind::CyclicSymlink {
                    link_target: first_target,
                },
                ownership,
                canonical_path: None,
                is_dir: false,
                is_file: false,
            })
        }
    }
}

enum SymlinkResolution {
    Resolved {
        canonical_target: PathBuf,
        is_dir: bool,
        is_file: bool,
    },
    Broken,
    Cycle,
}

fn resolve_symlink_chain(start: &Path) -> SymlinkResolution {
    let mut current = lexical_normalize(start);
    let mut visited = HashSet::new();

    for _ in 0..MAX_SYMLINK_DEPTH {
        if !visited.insert(current.clone()) {
            return SymlinkResolution::Cycle;
        }

        let meta = match fs::symlink_metadata(&current) {
            Ok(meta) => meta,
            Err(_) => return SymlinkResolution::Broken,
        };

        if !meta.file_type().is_symlink() {
            let canonical_target = fs::canonicalize(&current).unwrap_or(current);
            return SymlinkResolution::Resolved {
                canonical_target,
                is_dir: meta.is_dir(),
                is_file: meta.is_file(),
            };
        }

        let Ok(raw_target) = fs::read_link(&current) else {
            return SymlinkResolution::Broken;
        };
        let next = if raw_target.is_absolute() {
            raw_target
        } else {
            let parent = current.parent().unwrap_or_else(|| Path::new("/"));
            let resolved_parent = fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
            resolved_parent.join(raw_target)
        };
        current = lexical_normalize(&next);
    }

    SymlinkResolution::Cycle
}

fn canonical_or_lexical(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| lexical_normalize(path))
}

pub(crate) fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    let mut normal_depth: usize = 0;

    for comp in path.components() {
        match comp {
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => out.push(Component::RootDir.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if normal_depth > 0 {
                    out.pop();
                    normal_depth -= 1;
                } else if !out.is_absolute() {
                    out.push(Component::ParentDir.as_os_str());
                }
            }
            Component::Normal(part) => {
                out.push(part);
                normal_depth += 1;
            }
        }
    }
    out
}

/// Computes the deterministic BLAKE3 hex digest of a regular file's bytes.
pub fn hash_file(path: &Path) -> io::Result<String> {
    let bytes = fs::read(path)?;
    Ok(blake3::hash(&bytes).to_hex().to_string())
}

/// Summary of hashing a skill directory tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillTreeScan {
    /// Deterministic BLAKE3 digest over all relative file paths and file bytes.
    pub content_hash: String,
    /// Relative paths of any nested symlinks encountered inside the skill tree.
    pub nested_symlinks: Vec<PathBuf>,
}

/// Deterministically hashes a resolved skill directory tree and detects any nested symlinks.
///
/// Nested symlinks are recorded in `nested_symlinks` rather than followed so a cyclic or
/// malicious symlink inside a skill directory can never loop or escape the tree.
pub fn scan_skill_tree(dir: &Path) -> io::Result<SkillTreeScan> {
    let mut files: Vec<PathBuf> = Vec::new();
    let mut nested_symlinks: Vec<PathBuf> = Vec::new();
    walk_skill_dir(dir, Path::new(""), &mut files, &mut nested_symlinks)?;

    files.sort();
    nested_symlinks.sort();

    let mut hasher = blake3::Hasher::new();
    hasher.update(b"patchbay-skill-tree-v1\0");

    for rel in &files {
        let abs = dir.join(rel);
        let bytes = fs::read(&abs)?;
        let rel_str = rel.to_string_lossy();
        hasher.update(rel_str.as_bytes());
        hasher.update(&[0u8]);
        hasher.update(&(bytes.len() as u64).to_le_bytes());
        hasher.update(&bytes);
        hasher.update(&[0u8]);
    }

    Ok(SkillTreeScan {
        content_hash: hasher.finalize().to_hex().to_string(),
        nested_symlinks,
    })
}

fn walk_skill_dir(
    root: &Path,
    rel_prefix: &Path,
    files: &mut Vec<PathBuf>,
    nested_symlinks: &mut Vec<PathBuf>,
) -> io::Result<()> {
    let current = if rel_prefix.as_os_str().is_empty() {
        root.to_path_buf()
    } else {
        root.join(rel_prefix)
    };

    let mut entries: Vec<_> = fs::read_dir(&current)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let name = entry.file_name();
        if name == ".DS_Store" {
            continue;
        }
        let rel = rel_prefix.join(&name);
        let abs = entry.path();
        let meta = fs::symlink_metadata(&abs)?;

        if meta.file_type().is_symlink() {
            nested_symlinks.push(rel);
        } else if meta.is_dir() {
            walk_skill_dir(root, &rel, files, nested_symlinks)?;
        } else if meta.is_file() {
            files.push(rel);
        }
    }

    Ok(())
}
