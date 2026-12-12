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

/// Filesystem entry kind at the end of a resolved path (or `Unresolved` for broken/cyclic symlinks).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedTargetKind {
    Dir,
    File,
    Other,
    Unresolved,
}

/// Result of inspecting a single filesystem path without mutating anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectedPath {
    pub link_kind: EntryLinkKind,
    pub ownership: Ownership,
    /// Canonical path on disk if the entry (or symlink target) exists.
    pub canonical_path: Option<PathBuf>,
    pub target_kind: ResolvedTargetKind,
}

impl InspectedPath {
    pub fn is_dir(&self) -> bool {
        self.target_kind == ResolvedTargetKind::Dir
    }

    pub fn is_file(&self) -> bool {
        self.target_kind == ResolvedTargetKind::File
    }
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

        let target_kind = if lmeta.is_dir() {
            ResolvedTargetKind::Dir
        } else if lmeta.is_file() {
            ResolvedTargetKind::File
        } else {
            ResolvedTargetKind::Other
        };

        return Ok(InspectedPath {
            link_kind: EntryLinkKind::Direct,
            ownership,
            canonical_path: canonical,
            target_kind,
        });
    }

    let first_target = fs::read_link(path)?;
    match resolve_symlink_chain(path) {
        SymlinkResolution::Resolved {
            canonical_target,
            target_kind,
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
                target_kind,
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
                target_kind: ResolvedTargetKind::Unresolved,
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
                target_kind: ResolvedTargetKind::Unresolved,
            })
        }
    }
}

enum SymlinkResolution {
    Resolved {
        canonical_target: PathBuf,
        target_kind: ResolvedTargetKind,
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
            let target_kind = if meta.is_dir() {
                ResolvedTargetKind::Dir
            } else if meta.is_file() {
                ResolvedTargetKind::File
            } else {
                ResolvedTargetKind::Other
            };
            return SymlinkResolution::Resolved {
                canonical_target,
                target_kind,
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
