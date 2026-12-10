use std::path::{Component, Path, PathBuf};

use crate::error::{Result, StoreError};
use crate::model::{ResourceKind, Scope};
use crate::slug::Slug;

const PROJECT_ID_DOMAIN: &[u8] = b"patchbay-project-v1\0";

/// Injectable filesystem roots so adapters and sync logic can be tested without touching `$HOME`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathContext {
    pub home_dir: PathBuf,
    pub patchbay_dir: PathBuf,
}

impl PathContext {
    pub fn from_home(home_dir: impl Into<PathBuf>) -> Self {
        let home_dir = home_dir.into();
        let patchbay_dir = home_dir.join(".config").join("patchbay");
        Self {
            home_dir,
            patchbay_dir,
        }
    }

    pub fn system_default() -> Option<Self> {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(Self::from_home)
    }

    pub fn shared_skills_dir(&self) -> PathBuf {
        self.home_dir.join(".agents").join("skills")
    }
}

/// Top-level filesystem layout under `PathContext.patchbay_dir`.
///
/// This is the single source of truth for all filenames inside PatchBay's canonical store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreLayout {
    root: PathBuf,
}

impl StoreLayout {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn config_file(&self) -> PathBuf {
        self.root.join("config.toml")
    }

    pub fn lock_file(&self) -> PathBuf {
        self.root.join("store.lock")
    }

    pub fn tmp_dir(&self) -> PathBuf {
        self.root.join(".tmp")
    }

    pub fn projects_dir(&self) -> PathBuf {
        self.root.join("projects")
    }

    pub fn store_backups_dir(&self) -> PathBuf {
        self.root.join("backups").join("store")
    }

    pub fn sync_backups_dir(&self) -> PathBuf {
        self.root.join("backups").join("sync")
    }

    pub fn scope_layout(&self, scope: &Scope) -> Result<ScopeLayout> {
        match scope {
            Scope::Global => Ok(ScopeLayout {
                scope_id: "global".to_owned(),
                root: self.root.clone(),
                backups_root: self.store_backups_dir(),
                sync_backups_root: self.sync_backups_dir(),
                normalized_project_root: None,
            }),
            Scope::Project(path) => {
                let normalized = normalize_project_path(path)?;
                let project_id = project_id_for_normalized(&normalized);
                Ok(ScopeLayout {
                    root: self.projects_dir().join(&project_id),
                    backups_root: self.store_backups_dir(),
                    sync_backups_root: self.sync_backups_dir(),
                    scope_id: project_id,
                    normalized_project_root: Some(normalized),
                })
            }
        }
    }
}

/// Resolved directory layout for a single `Scope` (`Global` or `Project`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeLayout {
    scope_id: String,
    root: PathBuf,
    backups_root: PathBuf,
    sync_backups_root: PathBuf,
    normalized_project_root: Option<String>,
}

impl ScopeLayout {
    pub fn scope_id(&self) -> &str {
        &self.scope_id
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn normalized_project_root(&self) -> Option<&str> {
        self.normalized_project_root.as_deref()
    }

    pub fn scope_file(&self) -> Option<PathBuf> {
        self.normalized_project_root
            .as_ref()
            .map(|_| self.root.join("scope.toml"))
    }

    pub fn catalog_file(&self) -> PathBuf {
        self.root.join("catalog.toml")
    }

    pub fn manifest_file(&self) -> PathBuf {
        self.root.join("manifest.toml")
    }

    pub fn sync_backups_dir(&self) -> PathBuf {
        self.sync_backups_root.join(&self.scope_id)
    }

    pub fn skills_dir(&self) -> PathBuf {
        self.root.join("skills")
    }

    pub fn skill_dir(&self, slug: &Slug) -> PathBuf {
        self.skills_dir().join(slug.as_str())
    }

    pub fn skill_md(&self, slug: &Slug) -> PathBuf {
        self.skill_dir(slug).join("SKILL.md")
    }

    pub fn prompts_dir(&self) -> PathBuf {
        self.root.join("prompts")
    }

    pub fn prompt_file(&self, slug: &Slug) -> PathBuf {
        self.prompts_dir().join(format!("{}.md", slug.as_str()))
    }

    pub fn backup_resource_dir(&self, kind: ResourceKind, slug: &Slug) -> PathBuf {
        let kind_dir = match kind {
            ResourceKind::Skill => "skills",
            ResourceKind::Prompt => "prompts",
        };
        self.backups_root
            .join(&self.scope_id)
            .join(kind_dir)
            .join(slug.as_str())
    }
}

/// Lexically normalizes an absolute UTF-8 project path without touching the filesystem.
///
/// Known v1 limitation: on case-insensitive filesystems (e.g., default macOS APFS),
/// paths differing only by ASCII case map to distinct project IDs.
pub fn normalize_project_path(path: &Path) -> Result<String> {
    if !path.is_absolute() {
        return Err(StoreError::InvalidScope {
            path: path.to_path_buf(),
            reason: "project scope path must be absolute",
        });
    }
    if path.to_str().is_none() {
        return Err(StoreError::InvalidScope {
            path: path.to_path_buf(),
            reason: "project scope path must be valid UTF-8",
        });
    }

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
                }
            }
            Component::Normal(part) => {
                out.push(part);
                normal_depth += 1;
            }
        }
    }

    let normalized = out.to_str().ok_or_else(|| StoreError::InvalidScope {
        path: path.to_path_buf(),
        reason: "normalized project scope path must be valid UTF-8",
    })?;

    Ok(normalized.to_owned())
}

/// Computes the deterministic 64-char lowercase BLAKE3 hex ID for a normalized project path.
pub fn project_id_for_normalized(normalized: &str) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(PROJECT_ID_DOMAIN);
    hasher.update(normalized.as_bytes());
    hasher.finalize().to_hex().to_string()
}

/// Validates that `rel` is a safe relative path containing only `Component::Normal` segments.
pub fn validate_relative_path(rel: &Path) -> Result<()> {
    let mut count = 0usize;
    for comp in rel.components() {
        match comp {
            Component::Normal(seg) => {
                if seg.is_empty() {
                    return Err(StoreError::UnsafePath {
                        path: rel.to_path_buf(),
                        reason: "path contains empty component",
                    });
                }
                count += 1;
            }
            Component::ParentDir => {
                return Err(StoreError::UnsafePath {
                    path: rel.to_path_buf(),
                    reason: "path must not contain `..`",
                });
            }
            Component::CurDir => {
                return Err(StoreError::UnsafePath {
                    path: rel.to_path_buf(),
                    reason: "path must not contain `.`",
                });
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(StoreError::UnsafePath {
                    path: rel.to_path_buf(),
                    reason: "path must be relative",
                });
            }
        }
    }

    if count == 0 {
        return Err(StoreError::UnsafePath {
            path: rel.to_path_buf(),
            reason: "relative path must not be empty",
        });
    }

    Ok(())
}
