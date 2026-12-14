use std::fs;
use std::path::Path;

use crate::error::{FrontmatterError, Result, StoreError};
use crate::model::{AgentId, OnConflict, ResourceKind, Scope};
use crate::skill::{Skill, parse_skill_md};
use crate::slug::Slug;
use crate::store::PatchbayStore;
use crate::store::atomic::{
    atomic_write_bytes, copy_tree_safe, reject_if_symlink, remove_dir_via_tmp, swap_dir_atomic,
    sync_dir,
};
use crate::store::backup::{backup_dir_tree, backup_file};
use crate::store::snapshot::list_supporting_files;

impl PatchbayStore {
    /// Creates a brand-new single-file skill (`skills/<slug>/SKILL.md`), defaulting to disabled
    /// for all agents. Fails with `AlreadyExists` if the skill already exists.
    pub fn create_skill(&self, scope: &Scope, slug: &Slug, skill_md: &str) -> Result<Skill> {
        let preview_path = self.layout.scope_layout(scope)?.skill_md(slug);
        parse_skill_md(skill_md).map_err(|source| StoreError::InvalidSkill {
            path: preview_path,
            source,
        })?;

        self.with_scope_write(scope, |scope_layout, catalog| {
            let target_dir = scope_layout.skill_dir(slug);
            reject_if_symlink(&target_dir)?;
            if target_dir.exists() {
                return Err(StoreError::AlreadyExists {
                    kind: ResourceKind::Skill,
                    slug: slug.clone(),
                });
            }

            let staging_parent = tempfile::Builder::new()
                .prefix("skill-")
                .tempdir_in(self.layout.tmp_dir())
                .map_err(|err| StoreError::io("create temp dir", self.layout.tmp_dir(), err))?;
            let staged_dir = staging_parent.path().join("staged");
            fs::create_dir(&staged_dir)
                .map_err(|err| StoreError::io("create_dir", &staged_dir, err))?;
            atomic_write_bytes(
                &staged_dir.join("SKILL.md"),
                self.layout.tmp_dir().as_path(),
                skill_md.as_bytes(),
            )?;

            fs::rename(&staged_dir, &target_dir)
                .map_err(|err| StoreError::io("rename", &target_dir, err))?;
            sync_dir(&scope_layout.skills_dir())?;

            catalog.skills.entry(slug.clone()).or_default();
            self.write_catalog_locked(scope_layout, catalog)?;

            self.load_skill_unchecked(scope_layout, catalog, slug)
        })
    }

    /// Creates or replaces a canonical skill from a source directory (`SKILL.md` + supporting files).
    ///
    /// - Resolves a top-level symlink on `src` once (supporting imports from `~/.agents/skills/`),
    ///   while rejecting any nested symlinks inside the skill tree.
    /// - Stages and validates the complete tree in `.tmp/` before touching the target.
    /// - On `OnConflict::Replace`, backs up the entire existing skill tree before swapping and
    ///   preserves existing catalog enablement.
    pub fn create_skill_from_dir(
        &self,
        scope: &Scope,
        slug: &Slug,
        src: &Path,
        on_conflict: OnConflict,
    ) -> Result<Skill> {
        self.with_scope_write(scope, |scope_layout, catalog| {
            let target_dir = scope_layout.skill_dir(slug);
            reject_if_symlink(&target_dir)?;

            let target_exists = target_dir.exists();
            if target_exists && on_conflict == OnConflict::Fail {
                return Err(StoreError::AlreadyExists {
                    kind: ResourceKind::Skill,
                    slug: slug.clone(),
                });
            }

            let staging_parent = tempfile::Builder::new()
                .prefix("skill-import-")
                .tempdir_in(self.layout.tmp_dir())
                .map_err(|err| StoreError::io("create temp dir", self.layout.tmp_dir(), err))?;
            let staged_dir = staging_parent.path().join("staged");

            copy_tree_safe(src, &staged_dir, true)?;

            let staged_skill_md = staged_dir.join("SKILL.md");
            if !staged_skill_md.is_file() {
                return Err(StoreError::InvalidSkill {
                    path: staged_skill_md,
                    source: FrontmatterError::MissingFrontmatter,
                });
            }
            let raw_md = fs::read_to_string(&staged_skill_md)
                .map_err(|err| StoreError::io("read_to_string", &staged_skill_md, err))?;
            parse_skill_md(&raw_md).map_err(|source| StoreError::InvalidSkill {
                path: staged_skill_md.clone(),
                source,
            })?;
            let _ = list_supporting_files(&staged_dir)?;

            if target_exists {
                backup_dir_tree(
                    scope_layout,
                    ResourceKind::Skill,
                    slug,
                    &target_dir,
                    self.max_backups_per_resource,
                )?;
                swap_dir_atomic(&staged_dir, &target_dir, staging_parent.path())?;
            } else {
                fs::rename(&staged_dir, &target_dir)
                    .map_err(|err| StoreError::io("rename", &target_dir, err))?;
            }
            sync_dir(&scope_layout.skills_dir())?;

            catalog.skills.entry(slug.clone()).or_default();
            self.write_catalog_locked(scope_layout, catalog)?;

            self.load_skill_unchecked(scope_layout, catalog, slug)
        })
    }

    /// Validates and atomically replaces `SKILL.md` for an existing skill verbatim,
    /// saving a pre-overwrite backup first.
    pub fn write_skill_markdown(
        &self,
        scope: &Scope,
        slug: &Slug,
        markdown: &str,
    ) -> Result<Skill> {
        let preview_path = self.layout.scope_layout(scope)?.skill_md(slug);
        parse_skill_md(markdown).map_err(|source| StoreError::InvalidSkill {
            path: preview_path,
            source,
        })?;

        self.with_scope_write(scope, |scope_layout, catalog| {
            let skill_dir = scope_layout.skill_dir(slug);
            let skill_md_path = scope_layout.skill_md(slug);
            reject_if_symlink(&skill_dir)?;
            reject_if_symlink(&skill_md_path)?;
            if !skill_dir.is_dir() || !skill_md_path.is_file() {
                return Err(StoreError::NotFound {
                    kind: ResourceKind::Skill,
                    slug: slug.clone(),
                });
            }

            backup_file(
                scope_layout,
                ResourceKind::Skill,
                slug,
                &skill_md_path,
                self.max_backups_per_resource,
            )?;
            atomic_write_bytes(&skill_md_path, &self.layout.tmp_dir(), markdown.as_bytes())?;

            self.load_skill_unchecked(scope_layout, catalog, slug)
        })
    }

    /// Deletes a canonical skill after backing up its full directory tree, and removes
    /// its catalog entry.
    pub fn delete_skill(&self, scope: &Scope, slug: &Slug) -> Result<()> {
        self.with_scope_write(scope, |scope_layout, catalog| {
            let skill_dir = scope_layout.skill_dir(slug);
            reject_if_symlink(&skill_dir)?;
            if !skill_dir.is_dir() {
                return Err(StoreError::NotFound {
                    kind: ResourceKind::Skill,
                    slug: slug.clone(),
                });
            }

            backup_dir_tree(
                scope_layout,
                ResourceKind::Skill,
                slug,
                &skill_dir,
                self.max_backups_per_resource,
            )?;
            remove_dir_via_tmp(&skill_dir, &self.layout.tmp_dir())?;

            catalog.skills.remove(slug);
            self.write_catalog_locked(scope_layout, catalog)
        })
    }

    /// Enables or disables an existing skill for a specific agent.
    pub fn set_skill_enabled(
        &self,
        scope: &Scope,
        slug: &Slug,
        agent: AgentId,
        enabled: bool,
    ) -> Result<()> {
        self.with_scope_write(scope, |scope_layout, catalog| {
            let skill_dir = scope_layout.skill_dir(slug);
            reject_if_symlink(&skill_dir)?;
            if !skill_dir.is_dir() {
                return Err(StoreError::NotFound {
                    kind: ResourceKind::Skill,
                    slug: slug.clone(),
                });
            }

            let entry = catalog.skills.entry(slug.clone()).or_default();
            if enabled {
                entry.insert(agent);
            } else {
                entry.remove(&agent);
            }
            self.write_catalog_locked(scope_layout, catalog)
        })
    }
}
