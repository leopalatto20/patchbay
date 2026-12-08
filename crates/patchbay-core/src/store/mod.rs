pub mod atomic;
pub mod backup;
mod catalog;
pub(crate) mod config;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::io;
use std::path::Path;

use crate::error::{DiagnosticKind, ResourceKind, Result, StoreDiagnostic, StoreError};
use crate::model::{AgentId, OnConflict, Scope, StoreSettings, StoreSnapshot, SyncStrategy};
use crate::paths::{PathContext, ScopeLayout, StoreLayout};
use crate::prompt::{PromptModule, parse_prompt_md};
use crate::skill::{Skill, SkillMeta, parse_skill_md};
use crate::slug::Slug;
use crate::store::atomic::{
    acquire_exclusive_lock, acquire_shared_lock, atomic_write_bytes, copy_tree_safe,
    list_supporting_files, reject_if_symlink, remove_dir_via_tmp, sync_dir,
};
use crate::store::backup::{DEFAULT_MAX_BACKUPS_PER_RESOURCE, backup_dir_tree, backup_file};
use crate::store::catalog::{
    Catalog, PromptCatalogEntry, parse_and_verify_scope, parse_catalog, serialize_catalog,
    serialize_scope,
};
use crate::store::config::{parse_config, serialize_config};

const PROMPT_ORDER_STEP: u32 = 10;

/// Canonical local source-of-truth store (`~/.config/patchbay/`) for skills and system prompts.
///
/// All filesystem operations are rooted at the injected `PathContext` and never read `$HOME`.
#[derive(Debug, Clone)]
pub struct PatchbayStore {
    layout: StoreLayout,
    max_backups_per_resource: usize,
}

impl PatchbayStore {
    /// Creates a store handle for the given `PathContext` without performing any filesystem I/O.
    pub fn new(ctx: &PathContext) -> Self {
        Self {
            layout: StoreLayout::new(&ctx.patchbay_dir),
            max_backups_per_resource: DEFAULT_MAX_BACKUPS_PER_RESOURCE,
        }
    }

    pub fn layout(&self) -> &StoreLayout {
        &self.layout
    }

    /// Loads the sync manifest for `scope` (read-only; returns empty manifest if none exists yet).
    pub fn load_manifest(&self, scope: &Scope) -> Result<crate::sync::SyncManifest> {
        crate::sync::load_manifest(&self.layout, scope)
    }

    /// Applies a computed [`crate::sync::SyncPlan`] atomically with pre-sync backup and rollback-on-error.
    pub fn apply_sync_plan(&self, plan: &crate::sync::SyncPlan) -> Result<crate::sync::ApplyReport> {
        crate::sync::apply_sync_plan(&self.layout, plan)
    }

    /// Lists retained sync backup snapshots for `scope`, sorted newest-first.
    pub fn list_sync_backups(&self, scope: &Scope) -> Result<Vec<crate::sync::SyncBackupSummary>> {
        crate::sync::list_sync_backups(&self.layout, scope)
    }

    /// Rolls back targets and `manifest.toml` from a retained sync backup snapshot.
    pub fn rollback_sync(
        &self,
        scope: &Scope,
        snapshot_id: &str,
        options: &crate::sync::RollbackOptions,
    ) -> Result<crate::sync::RollbackReport> {
        crate::sync::rollback_sync(&self.layout, scope, snapshot_id, options)
    }

    /// Idempotently initializes the canonical store root, directories, lock file,
    /// `config.toml`, and global `catalog.toml`. Never overwrites existing config or catalog files.
    pub fn init(&self) -> Result<()> {
        let _lock = acquire_exclusive_lock(&self.layout.lock_file())?;
        self.init_locked()
    }

    fn init_locked(&self) -> Result<()> {
        fs::create_dir_all(self.layout.root())
            .map_err(|err| StoreError::io("create_dir_all", self.layout.root(), err))?;
        fs::create_dir_all(self.layout.tmp_dir())
            .map_err(|err| StoreError::io("create_dir_all", self.layout.tmp_dir(), err))?;

        let config_path = self.layout.config_file();
        if config_path.exists() {
            let _ = self.read_settings_unchecked()?;
        } else {
            let bytes = serialize_config(&StoreSettings::default(), &config_path)?;
            atomic_write_bytes(&config_path, &self.layout.tmp_dir(), bytes.as_bytes())?;
        }

        let global_layout = self.layout.scope_layout(&Scope::Global)?;
        self.ensure_scope_initialized_locked(&global_layout)?;
        Ok(())
    }

    fn ensure_scope_initialized_locked(&self, scope_layout: &ScopeLayout) -> Result<()> {
        fs::create_dir_all(scope_layout.root())
            .map_err(|err| StoreError::io("create_dir_all", scope_layout.root(), err))?;
        fs::create_dir_all(scope_layout.skills_dir())
            .map_err(|err| StoreError::io("create_dir_all", scope_layout.skills_dir(), err))?;
        fs::create_dir_all(scope_layout.prompts_dir())
            .map_err(|err| StoreError::io("create_dir_all", scope_layout.prompts_dir(), err))?;

        if let (Some(scope_file), Some(normalized_root)) = (
            scope_layout.scope_file(),
            scope_layout.normalized_project_root(),
        ) {
            if scope_file.exists() {
                let raw = fs::read_to_string(&scope_file)
                    .map_err(|err| StoreError::io("read_to_string", &scope_file, err))?;
                parse_and_verify_scope(
                    &raw,
                    &scope_file,
                    scope_layout.scope_id(),
                    normalized_root,
                )?;
            } else {
                let bytes = serialize_scope(normalized_root, &scope_file)?;
                atomic_write_bytes(&scope_file, &self.layout.tmp_dir(), bytes.as_bytes())?;
            }
        }

        let catalog_path = scope_layout.catalog_file();
        if catalog_path.exists() {
            let _ = self.read_catalog_unchecked(scope_layout)?;
        } else {
            let bytes = serialize_catalog(&Catalog::default(), &catalog_path)?;
            atomic_write_bytes(&catalog_path, &self.layout.tmp_dir(), bytes.as_bytes())?;
        }

        Ok(())
    }

    // -------------------------------------------------------------------------
    // Store-wide settings
    // -------------------------------------------------------------------------

    /// Loads store-wide settings (`config.toml`). Never creates files on an uninitialized store.
    pub fn load_settings(&self) -> Result<StoreSettings> {
        let _lock = acquire_shared_lock(&self.layout.lock_file())?;
        self.read_settings_unchecked()
    }

    /// Saves store-wide settings atomically to `config.toml`.
    pub fn save_settings(&self, settings: &StoreSettings) -> Result<()> {
        let _lock = acquire_exclusive_lock(&self.layout.lock_file())?;
        self.init_locked()?;
        let config_path = self.layout.config_file();
        let bytes = serialize_config(settings, &config_path)?;
        atomic_write_bytes(&config_path, &self.layout.tmp_dir(), bytes.as_bytes())
    }

    /// Sets the skill sync strategy (`Symlink` or `Copy`) for a specific agent.
    pub fn set_agent_strategy(&self, agent: AgentId, strategy: SyncStrategy) -> Result<()> {
        let _lock = acquire_exclusive_lock(&self.layout.lock_file())?;
        self.init_locked()?;
        let mut settings = self.read_settings_unchecked()?;
        settings.set_strategy(agent, strategy);
        let config_path = self.layout.config_file();
        let bytes = serialize_config(&settings, &config_path)?;
        atomic_write_bytes(&config_path, &self.layout.tmp_dir(), bytes.as_bytes())
    }

    // -------------------------------------------------------------------------
    // Snapshots & Queries
    // -------------------------------------------------------------------------

    /// Loads an immutable snapshot of a single scope's canonical store state.
    ///
    /// - Never creates directories or files on disk.
    /// - Malformed individual skills/prompts are surfaced in `diagnostics` rather than
    ///   aborting the entire snapshot.
    /// - Corrupt `config.toml` or `catalog.toml` returns a hard `StoreError`.
    pub fn snapshot(&self, scope: &Scope) -> Result<StoreSnapshot> {
        let scope_layout = self.layout.scope_layout(scope)?;
        let _lock = acquire_shared_lock(&self.layout.lock_file())?;
        self.snapshot_locked(scope, &scope_layout)
    }

    fn snapshot_locked(&self, scope: &Scope, scope_layout: &ScopeLayout) -> Result<StoreSnapshot> {
        let settings = self.read_settings_unchecked()?;
        self.verify_scope_if_exists(scope_layout)?;
        let catalog = self.read_catalog_unchecked(scope_layout)?;

        let mut diagnostics = Vec::new();
        let mut skills = Vec::new();
        let mut seen_skill_slugs = BTreeSet::new();

        self.scan_skills(scope_layout, &catalog, &mut skills, &mut seen_skill_slugs, &mut diagnostics)?;

        for slug in catalog.skills.keys() {
            if !seen_skill_slugs.contains(slug) {
                diagnostics.push(StoreDiagnostic {
                    kind: ResourceKind::Skill,
                    slug: Some(slug.as_str().to_owned()),
                    path: scope_layout.skill_dir(slug),
                    problem: DiagnosticKind::OrphanCatalogEntry,
                    message: format!("catalog references missing skill `{slug}`"),
                });
            }
        }

        let mut prompts = Vec::new();
        let mut seen_prompt_slugs = BTreeSet::new();

        self.scan_prompts(
            scope_layout,
            &catalog,
            &mut prompts,
            &mut seen_prompt_slugs,
            &mut diagnostics,
        )?;

        for slug in catalog.prompts.keys() {
            if !seen_prompt_slugs.contains(slug) {
                diagnostics.push(StoreDiagnostic {
                    kind: ResourceKind::Prompt,
                    slug: Some(slug.as_str().to_owned()),
                    path: scope_layout.prompt_file(slug),
                    problem: DiagnosticKind::OrphanCatalogEntry,
                    message: format!("catalog references missing prompt `{slug}`"),
                });
            }
        }

        skills.sort_by(|a, b| a.meta.slug.cmp(&b.meta.slug));
        prompts.sort_by(|a, b| (a.order, &a.slug).cmp(&(b.order, &b.slug)));
        diagnostics.sort_by(|a, b| (&a.path, a.problem).cmp(&(&b.path, b.problem)));

        Ok(StoreSnapshot {
            scope: scope.clone(),
            root: scope_layout.root().to_path_buf(),
            skills,
            prompts,
            settings,
            diagnostics,
        })
    }

    pub fn list_skills(&self, scope: &Scope) -> Result<Vec<Skill>> {
        Ok(self.snapshot(scope)?.skills)
    }

    /// Loads a single skill strictly (returns `StoreError` if missing, symlinked, or malformed).
    pub fn load_skill(&self, scope: &Scope, slug: &Slug) -> Result<Skill> {
        let scope_layout = self.layout.scope_layout(scope)?;
        let _lock = acquire_shared_lock(&self.layout.lock_file())?;
        self.verify_scope_if_exists(&scope_layout)?;
        let catalog = self.read_catalog_unchecked(&scope_layout)?;
        self.load_skill_unchecked(&scope_layout, &catalog, slug)
    }

    pub fn list_prompts(&self, scope: &Scope) -> Result<Vec<PromptModule>> {
        Ok(self.snapshot(scope)?.prompts)
    }

    /// Loads a single prompt module strictly (returns `StoreError` if missing, symlinked, or malformed).
    pub fn load_prompt(&self, scope: &Scope, slug: &Slug) -> Result<PromptModule> {
        let scope_layout = self.layout.scope_layout(scope)?;
        let _lock = acquire_shared_lock(&self.layout.lock_file())?;
        self.verify_scope_if_exists(&scope_layout)?;
        let catalog = self.read_catalog_unchecked(&scope_layout)?;
        self.load_prompt_unchecked(&scope_layout, &catalog, slug)
    }

    // -------------------------------------------------------------------------
    // Skills CRUD
    // -------------------------------------------------------------------------

    /// Creates a brand-new single-file skill (`skills/<slug>/SKILL.md`), defaulting to disabled
    /// for all agents. Fails with `AlreadyExists` if the skill already exists.
    pub fn create_skill(&self, scope: &Scope, slug: &Slug, skill_md: &str) -> Result<Skill> {
        let scope_layout = self.layout.scope_layout(scope)?;
        let skill_md_target = scope_layout.skill_md(slug);
        parse_skill_md(skill_md).map_err(|source| StoreError::InvalidSkill {
            path: skill_md_target.clone(),
            source,
        })?;

        let _lock = acquire_exclusive_lock(&self.layout.lock_file())?;
        self.init_locked()?;
        self.ensure_scope_initialized_locked(&scope_layout)?;

        let mut catalog = self.read_catalog_unchecked(&scope_layout)?;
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
        self.write_catalog_locked(&scope_layout, &catalog)?;

        self.load_skill_unchecked(&scope_layout, &catalog, slug)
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
        let scope_layout = self.layout.scope_layout(scope)?;
        let _lock = acquire_exclusive_lock(&self.layout.lock_file())?;
        self.init_locked()?;
        self.ensure_scope_initialized_locked(&scope_layout)?;

        let mut catalog = self.read_catalog_unchecked(&scope_layout)?;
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
                source: crate::error::FrontmatterError::MissingFrontmatter,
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
                &scope_layout,
                ResourceKind::Skill,
                slug,
                &target_dir,
                self.max_backups_per_resource,
            )?;

            let old_slot = staging_parent.path().join("old");
            fs::rename(&target_dir, &old_slot)
                .map_err(|err| StoreError::io("rename", &target_dir, err))?;
            if let Err(err) = fs::rename(&staged_dir, &target_dir) {
                // Attempt to restore previous skill directory if second rename fails.
                let _ = fs::rename(&old_slot, &target_dir);
                return Err(StoreError::io("rename", &target_dir, err));
            }
            sync_dir(&scope_layout.skills_dir())?;
        } else {
            fs::rename(&staged_dir, &target_dir)
                .map_err(|err| StoreError::io("rename", &target_dir, err))?;
            sync_dir(&scope_layout.skills_dir())?;
        }

        catalog.skills.entry(slug.clone()).or_default();
        self.write_catalog_locked(&scope_layout, &catalog)?;

        self.load_skill_unchecked(&scope_layout, &catalog, slug)
    }

    /// Validates and atomically replaces `SKILL.md` for an existing skill verbatim,
    /// saving a pre-overwrite backup first.
    pub fn write_skill_markdown(
        &self,
        scope: &Scope,
        slug: &Slug,
        markdown: &str,
    ) -> Result<Skill> {
        let scope_layout = self.layout.scope_layout(scope)?;
        let skill_md_path = scope_layout.skill_md(slug);
        parse_skill_md(markdown).map_err(|source| StoreError::InvalidSkill {
            path: skill_md_path.clone(),
            source,
        })?;

        let _lock = acquire_exclusive_lock(&self.layout.lock_file())?;
        self.init_locked()?;
        self.ensure_scope_initialized_locked(&scope_layout)?;

        let catalog = self.read_catalog_unchecked(&scope_layout)?;
        let skill_dir = scope_layout.skill_dir(slug);
        reject_if_symlink(&skill_dir)?;
        reject_if_symlink(&skill_md_path)?;
        if !skill_dir.is_dir() || !skill_md_path.is_file() {
            return Err(StoreError::NotFound {
                kind: ResourceKind::Skill,
                slug: slug.clone(),
            });
        }

        backup_file(
            &scope_layout,
            ResourceKind::Skill,
            slug,
            &skill_md_path,
            self.max_backups_per_resource,
        )?;
        atomic_write_bytes(&skill_md_path, &self.layout.tmp_dir(), markdown.as_bytes())?;

        self.load_skill_unchecked(&scope_layout, &catalog, slug)
    }

    /// Deletes a canonical skill after backing up its full directory tree, and removes
    /// its catalog entry.
    pub fn delete_skill(&self, scope: &Scope, slug: &Slug) -> Result<()> {
        let scope_layout = self.layout.scope_layout(scope)?;
        let _lock = acquire_exclusive_lock(&self.layout.lock_file())?;
        self.init_locked()?;
        self.ensure_scope_initialized_locked(&scope_layout)?;

        let mut catalog = self.read_catalog_unchecked(&scope_layout)?;
        let skill_dir = scope_layout.skill_dir(slug);
        reject_if_symlink(&skill_dir)?;
        if !skill_dir.is_dir() {
            return Err(StoreError::NotFound {
                kind: ResourceKind::Skill,
                slug: slug.clone(),
            });
        }

        backup_dir_tree(
            &scope_layout,
            ResourceKind::Skill,
            slug,
            &skill_dir,
            self.max_backups_per_resource,
        )?;
        remove_dir_via_tmp(&skill_dir, &self.layout.tmp_dir())?;

        catalog.skills.remove(slug);
        self.write_catalog_locked(&scope_layout, &catalog)?;
        Ok(())
    }

    /// Enables or disables an existing skill for a specific agent.
    pub fn set_skill_enabled(
        &self,
        scope: &Scope,
        slug: &Slug,
        agent: AgentId,
        enabled: bool,
    ) -> Result<()> {
        let scope_layout = self.layout.scope_layout(scope)?;
        let _lock = acquire_exclusive_lock(&self.layout.lock_file())?;
        self.init_locked()?;
        self.ensure_scope_initialized_locked(&scope_layout)?;

        let mut catalog = self.read_catalog_unchecked(&scope_layout)?;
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
        self.write_catalog_locked(&scope_layout, &catalog)
    }

    // -------------------------------------------------------------------------
    // Prompts CRUD
    // -------------------------------------------------------------------------

    /// Creates or updates a prompt module (`prompts/<slug>.md`), writing the validated
    /// Markdown verbatim.
    ///
    /// - Overwriting an existing prompt creates a pre-overwrite backup and preserves its
    ///   existing `order` and `enabled` agents.
    /// - Creating a new prompt assigns `order = max_order + 10` (or `10` if first) and
    ///   defaults to disabled for all agents.
    pub fn save_prompt(
        &self,
        scope: &Scope,
        slug: &Slug,
        markdown: &str,
    ) -> Result<PromptModule> {
        let scope_layout = self.layout.scope_layout(scope)?;
        let prompt_path = scope_layout.prompt_file(slug);
        parse_prompt_md(slug, markdown).map_err(|source| StoreError::InvalidPrompt {
            path: prompt_path.clone(),
            source,
        })?;

        let _lock = acquire_exclusive_lock(&self.layout.lock_file())?;
        self.init_locked()?;
        self.ensure_scope_initialized_locked(&scope_layout)?;

        let mut catalog = self.read_catalog_unchecked(&scope_layout)?;
        reject_if_symlink(&prompt_path)?;

        if prompt_path.exists() {
            backup_file(
                &scope_layout,
                ResourceKind::Prompt,
                slug,
                &prompt_path,
                self.max_backups_per_resource,
            )?;
        }

        atomic_write_bytes(&prompt_path, &self.layout.tmp_dir(), markdown.as_bytes())?;

        if !catalog.prompts.contains_key(slug) {
            let next_order = next_prompt_order(&catalog)?;
            catalog.prompts.insert(
                slug.clone(),
                PromptCatalogEntry {
                    order: next_order,
                    enabled: BTreeSet::new(),
                },
            );
            self.write_catalog_locked(&scope_layout, &catalog)?;
        }

        self.load_prompt_unchecked(&scope_layout, &catalog, slug)
    }

    /// Deletes an existing prompt module after backing it up, and removes its catalog entry.
    pub fn delete_prompt(&self, scope: &Scope, slug: &Slug) -> Result<()> {
        let scope_layout = self.layout.scope_layout(scope)?;
        let _lock = acquire_exclusive_lock(&self.layout.lock_file())?;
        self.init_locked()?;
        self.ensure_scope_initialized_locked(&scope_layout)?;

        let mut catalog = self.read_catalog_unchecked(&scope_layout)?;
        let prompt_path = scope_layout.prompt_file(slug);
        reject_if_symlink(&prompt_path)?;
        if !prompt_path.is_file() {
            return Err(StoreError::NotFound {
                kind: ResourceKind::Prompt,
                slug: slug.clone(),
            });
        }

        backup_file(
            &scope_layout,
            ResourceKind::Prompt,
            slug,
            &prompt_path,
            self.max_backups_per_resource,
        )?;
        fs::remove_file(&prompt_path)
            .map_err(|err| StoreError::io("remove_file", &prompt_path, err))?;
        sync_dir(&scope_layout.prompts_dir())?;

        catalog.prompts.remove(slug);
        self.write_catalog_locked(&scope_layout, &catalog)
    }

    /// Enables or disables an existing prompt module for a specific agent.
    pub fn set_prompt_enabled(
        &self,
        scope: &Scope,
        slug: &Slug,
        agent: AgentId,
        enabled: bool,
    ) -> Result<()> {
        let scope_layout = self.layout.scope_layout(scope)?;
        let _lock = acquire_exclusive_lock(&self.layout.lock_file())?;
        self.init_locked()?;
        self.ensure_scope_initialized_locked(&scope_layout)?;

        let mut catalog = self.read_catalog_unchecked(&scope_layout)?;
        let prompt_path = scope_layout.prompt_file(slug);
        reject_if_symlink(&prompt_path)?;
        if !prompt_path.is_file() {
            return Err(StoreError::NotFound {
                kind: ResourceKind::Prompt,
                slug: slug.clone(),
            });
        }

        let next_order = if catalog.prompts.contains_key(slug) {
            0
        } else {
            next_prompt_order(&catalog)?
        };

        let entry = catalog
            .prompts
            .entry(slug.clone())
            .or_insert_with(|| PromptCatalogEntry {
                order: next_order,
                enabled: BTreeSet::new(),
            });

        if enabled {
            entry.enabled.insert(agent);
        } else {
            entry.enabled.remove(&agent);
        }

        self.write_catalog_locked(&scope_layout, &catalog)
    }

    /// Sets the explicit sort order of an existing prompt module.
    pub fn set_prompt_order(&self, scope: &Scope, slug: &Slug, order: u32) -> Result<()> {
        let scope_layout = self.layout.scope_layout(scope)?;
        let _lock = acquire_exclusive_lock(&self.layout.lock_file())?;
        self.init_locked()?;
        self.ensure_scope_initialized_locked(&scope_layout)?;

        let mut catalog = self.read_catalog_unchecked(&scope_layout)?;
        let prompt_path = scope_layout.prompt_file(slug);
        reject_if_symlink(&prompt_path)?;
        if !prompt_path.is_file() {
            return Err(StoreError::NotFound {
                kind: ResourceKind::Prompt,
                slug: slug.clone(),
            });
        }

        let entry = catalog
            .prompts
            .entry(slug.clone())
            .or_insert_with(|| PromptCatalogEntry {
                order,
                enabled: BTreeSet::new(),
            });
        entry.order = order;

        self.write_catalog_locked(&scope_layout, &catalog)
    }

    /// Reorders prompt modules according to `ordered`, renumbering them `10, 20, 30, ...`.
    ///
    /// Any existing prompt modules not listed in `ordered` are appended afterward in their
    /// previous `(order, slug)` relative order. Unknown slugs return `StoreError::NotFound`.
    pub fn reorder_prompts(&self, scope: &Scope, ordered: &[Slug]) -> Result<()> {
        let scope_layout = self.layout.scope_layout(scope)?;
        let _lock = acquire_exclusive_lock(&self.layout.lock_file())?;
        self.init_locked()?;
        self.ensure_scope_initialized_locked(&scope_layout)?;

        let mut catalog = self.read_catalog_unchecked(&scope_layout)?;

        // Verify all requested slugs exist on disk and deduplicate while preserving order.
        let mut requested = Vec::with_capacity(ordered.len());
        let mut seen = HashSet::new();
        for slug in ordered {
            let prompt_path = scope_layout.prompt_file(slug);
            reject_if_symlink(&prompt_path)?;
            if !prompt_path.is_file() {
                return Err(StoreError::NotFound {
                    kind: ResourceKind::Prompt,
                    slug: slug.clone(),
                });
            }
            if seen.insert(slug.clone()) {
                requested.push(slug.clone());
            }
        }

        // Collect all remaining existing prompts on disk in their previous (order, slug) order.
        let mut remaining: Vec<(u32, Slug)> = Vec::new();
        for slug in self.existing_prompt_slugs(&scope_layout)? {
            if !seen.contains(&slug) {
                let prev_order = catalog
                    .prompts
                    .get(&slug)
                    .map(|e| e.order)
                    .unwrap_or(u32::MAX);
                remaining.push((prev_order, slug));
            }
        }
        remaining.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

        let mut final_sequence = requested;
        final_sequence.extend(remaining.into_iter().map(|(_, slug)| slug));

        let mut current_order: u32 = 0;
        for slug in final_sequence {
            current_order = current_order
                .checked_add(PROMPT_ORDER_STEP)
                .ok_or(StoreError::OrderOverflow)?;
            let entry = catalog
                .prompts
                .entry(slug)
                .or_insert_with(|| PromptCatalogEntry {
                    order: current_order,
                    enabled: BTreeSet::new(),
                });
            entry.order = current_order;
        }

        self.write_catalog_locked(&scope_layout, &catalog)
    }

    // -------------------------------------------------------------------------
    // Internal helpers
    // -------------------------------------------------------------------------

    fn read_settings_unchecked(&self) -> Result<StoreSettings> {
        let config_path = self.layout.config_file();
        match fs::read_to_string(&config_path) {
            Ok(raw) => parse_config(&raw, &config_path),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(StoreSettings::default()),
            Err(err) => Err(StoreError::io("read_to_string", &config_path, err)),
        }
    }

    fn verify_scope_if_exists(&self, scope_layout: &ScopeLayout) -> Result<()> {
        if let (Some(scope_file), Some(normalized_root)) = (
            scope_layout.scope_file(),
            scope_layout.normalized_project_root(),
        ) {
            match fs::read_to_string(&scope_file) {
                Ok(raw) => parse_and_verify_scope(
                    &raw,
                    &scope_file,
                    scope_layout.scope_id(),
                    normalized_root,
                )?,
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(StoreError::io("read_to_string", &scope_file, err)),
            }
        }
        Ok(())
    }

    fn read_catalog_unchecked(&self, scope_layout: &ScopeLayout) -> Result<Catalog> {
        let catalog_path = scope_layout.catalog_file();
        match fs::read_to_string(&catalog_path) {
            Ok(raw) => parse_catalog(&raw, &catalog_path),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Catalog::default()),
            Err(err) => Err(StoreError::io("read_to_string", &catalog_path, err)),
        }
    }

    fn write_catalog_locked(&self, scope_layout: &ScopeLayout, catalog: &Catalog) -> Result<()> {
        let catalog_path = scope_layout.catalog_file();
        let bytes = serialize_catalog(catalog, &catalog_path)?;
        atomic_write_bytes(&catalog_path, &self.layout.tmp_dir(), bytes.as_bytes())
    }

    fn load_skill_unchecked(
        &self,
        scope_layout: &ScopeLayout,
        catalog: &Catalog,
        slug: &Slug,
    ) -> Result<Skill> {
        let skill_dir = scope_layout.skill_dir(slug);
        match fs::symlink_metadata(&skill_dir) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(StoreError::SymlinkEncountered { path: skill_dir });
            }
            Ok(meta) if !meta.is_dir() => {
                return Err(StoreError::NotFound {
                    kind: ResourceKind::Skill,
                    slug: slug.clone(),
                });
            }
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Err(StoreError::NotFound {
                    kind: ResourceKind::Skill,
                    slug: slug.clone(),
                });
            }
            Err(err) => return Err(StoreError::io("symlink_metadata", &skill_dir, err)),
        }

        let skill_md_path = scope_layout.skill_md(slug);
        match fs::symlink_metadata(&skill_md_path) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(StoreError::SymlinkEncountered {
                    path: skill_md_path,
                });
            }
            Ok(meta) if !meta.is_file() => {
                return Err(StoreError::InvalidSkill {
                    path: skill_md_path,
                    source: crate::error::FrontmatterError::MissingFrontmatter,
                });
            }
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Err(StoreError::InvalidSkill {
                    path: skill_md_path,
                    source: crate::error::FrontmatterError::MissingFrontmatter,
                });
            }
            Err(err) => return Err(StoreError::io("symlink_metadata", &skill_md_path, err)),
        }

        let raw_markdown = fs::read_to_string(&skill_md_path)
            .map_err(|err| StoreError::io("read_to_string", &skill_md_path, err))?;
        let (frontmatter, body) =
            parse_skill_md(&raw_markdown).map_err(|source| StoreError::InvalidSkill {
                path: skill_md_path.clone(),
                source,
            })?;
        let supporting_files = list_supporting_files(&skill_dir)?;
        let enabled = catalog
            .skills
            .get(slug)
            .cloned()
            .unwrap_or_default();

        Ok(Skill {
            meta: SkillMeta {
                slug: slug.clone(),
                name: frontmatter.name,
                description: frontmatter.description,
                source_dir: skill_dir,
            },
            supporting_files,
            raw_markdown,
            body,
            frontmatter_extra: frontmatter.extra,
            enabled,
        })
    }

    fn load_prompt_unchecked(
        &self,
        scope_layout: &ScopeLayout,
        catalog: &Catalog,
        slug: &Slug,
    ) -> Result<PromptModule> {
        let prompt_path = scope_layout.prompt_file(slug);
        match fs::symlink_metadata(&prompt_path) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(StoreError::SymlinkEncountered { path: prompt_path });
            }
            Ok(meta) if !meta.is_file() => {
                return Err(StoreError::NotFound {
                    kind: ResourceKind::Prompt,
                    slug: slug.clone(),
                });
            }
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Err(StoreError::NotFound {
                    kind: ResourceKind::Prompt,
                    slug: slug.clone(),
                });
            }
            Err(err) => return Err(StoreError::io("symlink_metadata", &prompt_path, err)),
        }

        let raw_markdown = fs::read_to_string(&prompt_path)
            .map_err(|err| StoreError::io("read_to_string", &prompt_path, err))?;
        let (frontmatter, title, body) =
            parse_prompt_md(slug, &raw_markdown).map_err(|source| StoreError::InvalidPrompt {
                path: prompt_path.clone(),
                source,
            })?;

        let (order, enabled) = match catalog.prompts.get(slug) {
            Some(entry) => (entry.order, entry.enabled.clone()),
            None => (u32::MAX, BTreeSet::new()),
        };

        Ok(PromptModule {
            slug: slug.clone(),
            title,
            order,
            body,
            raw_markdown,
            frontmatter_extra: frontmatter.extra,
            enabled,
            source_path: prompt_path,
        })
    }

    fn scan_skills(
        &self,
        scope_layout: &ScopeLayout,
        catalog: &Catalog,
        skills: &mut Vec<Skill>,
        seen_slugs: &mut BTreeSet<Slug>,
        diagnostics: &mut Vec<StoreDiagnostic>,
    ) -> Result<()> {
        let skills_dir = scope_layout.skills_dir();
        let entries = match read_dir_sorted(&skills_dir)? {
            Some(entries) => entries,
            None => return Ok(()),
        };

        for (name, path) in entries {
            if name.starts_with('.') {
                continue;
            }

            let slug = match Slug::new(&name) {
                Ok(slug) => slug,
                Err(err) => {
                    diagnostics.push(StoreDiagnostic {
                        kind: ResourceKind::Skill,
                        slug: None,
                        path,
                        problem: DiagnosticKind::InvalidSlug,
                        message: err.to_string(),
                    });
                    continue;
                }
            };

            let meta = fs::symlink_metadata(&path)
                .map_err(|err| StoreError::io("symlink_metadata", &path, err))?;
            if meta.file_type().is_symlink() {
                diagnostics.push(StoreDiagnostic {
                    kind: ResourceKind::Skill,
                    slug: Some(slug.as_str().to_owned()),
                    path,
                    problem: DiagnosticKind::Symlink,
                    message: "canonical skill directory must not be a symlink".to_owned(),
                });
                continue;
            }
            if !meta.is_dir() {
                diagnostics.push(StoreDiagnostic {
                    kind: ResourceKind::Skill,
                    slug: Some(slug.as_str().to_owned()),
                    path,
                    problem: DiagnosticKind::MissingSkillMd,
                    message: "expected a skill directory containing SKILL.md".to_owned(),
                });
                continue;
            }

            let skill_md_path = path.join("SKILL.md");
            match fs::symlink_metadata(&skill_md_path) {
                Ok(m) if m.file_type().is_symlink() => {
                    diagnostics.push(StoreDiagnostic {
                        kind: ResourceKind::Skill,
                        slug: Some(slug.as_str().to_owned()),
                        path: skill_md_path,
                        problem: DiagnosticKind::Symlink,
                        message: "SKILL.md must not be a symlink".to_owned(),
                    });
                    continue;
                }
                Ok(m) if m.is_file() => {}
                _ => {
                    diagnostics.push(StoreDiagnostic {
                        kind: ResourceKind::Skill,
                        slug: Some(slug.as_str().to_owned()),
                        path: skill_md_path,
                        problem: DiagnosticKind::MissingSkillMd,
                        message: format!("skill `{slug}` is missing SKILL.md"),
                    });
                    continue;
                }
            }

            match self.load_skill_unchecked(scope_layout, catalog, &slug) {
                Ok(skill) => {
                    seen_slugs.insert(slug.clone());
                    if skill.meta.name != slug.as_str() {
                        diagnostics.push(StoreDiagnostic {
                            kind: ResourceKind::Skill,
                            slug: Some(slug.as_str().to_owned()),
                            path: skill_md_path.clone(),
                            problem: DiagnosticKind::NameMismatch,
                            message: format!(
                                "SKILL.md frontmatter name {:?} differs from folder slug `{slug}`",
                                skill.meta.name
                            ),
                        });
                    }
                    if !catalog.skills.contains_key(&slug) {
                        diagnostics.push(StoreDiagnostic {
                            kind: ResourceKind::Skill,
                            slug: Some(slug.as_str().to_owned()),
                            path: skill.meta.source_dir.clone(),
                            problem: DiagnosticKind::UnconfiguredResource,
                            message: format!(
                                "skill `{slug}` exists on disk without a catalog entry (defaulting to disabled)"
                            ),
                        });
                    }
                    skills.push(skill);
                }
                Err(StoreError::SymlinkEncountered { path: sym_path }) => {
                    diagnostics.push(StoreDiagnostic {
                        kind: ResourceKind::Skill,
                        slug: Some(slug.as_str().to_owned()),
                        path: sym_path,
                        problem: DiagnosticKind::Symlink,
                        message: format!("skill `{slug}` contains a nested symlink"),
                    });
                }
                Err(err) => {
                    diagnostics.push(StoreDiagnostic {
                        kind: ResourceKind::Skill,
                        slug: Some(slug.as_str().to_owned()),
                        path: skill_md_path,
                        problem: DiagnosticKind::ParseError,
                        message: err.to_string(),
                    });
                }
            }
        }

        Ok(())
    }

    fn scan_prompts(
        &self,
        scope_layout: &ScopeLayout,
        catalog: &Catalog,
        prompts: &mut Vec<PromptModule>,
        seen_slugs: &mut BTreeSet<Slug>,
        diagnostics: &mut Vec<StoreDiagnostic>,
    ) -> Result<()> {
        let prompts_dir = scope_layout.prompts_dir();
        let entries = match read_dir_sorted(&prompts_dir)? {
            Some(entries) => entries,
            None => return Ok(()),
        };

        for (name, path) in entries {
            if name.starts_with('.') {
                continue;
            }
            let Some(stem) = name.strip_suffix(".md") else {
                continue;
            };

            let slug = match Slug::new(stem) {
                Ok(slug) => slug,
                Err(err) => {
                    diagnostics.push(StoreDiagnostic {
                        kind: ResourceKind::Prompt,
                        slug: None,
                        path,
                        problem: DiagnosticKind::InvalidSlug,
                        message: err.to_string(),
                    });
                    continue;
                }
            };

            let meta = fs::symlink_metadata(&path)
                .map_err(|err| StoreError::io("symlink_metadata", &path, err))?;
            if meta.file_type().is_symlink() {
                diagnostics.push(StoreDiagnostic {
                    kind: ResourceKind::Prompt,
                    slug: Some(slug.as_str().to_owned()),
                    path,
                    problem: DiagnosticKind::Symlink,
                    message: "canonical prompt file must not be a symlink".to_owned(),
                });
                continue;
            }
            if !meta.is_file() {
                continue;
            }

            match self.load_prompt_unchecked(scope_layout, catalog, &slug) {
                Ok(prompt) => {
                    seen_slugs.insert(slug.clone());
                    if !catalog.prompts.contains_key(&slug) {
                        diagnostics.push(StoreDiagnostic {
                            kind: ResourceKind::Prompt,
                            slug: Some(slug.as_str().to_owned()),
                            path: prompt.source_path.clone(),
                            problem: DiagnosticKind::UnconfiguredResource,
                            message: format!(
                                "prompt `{slug}` exists on disk without a catalog entry (defaulting to disabled)"
                            ),
                        });
                    }
                    prompts.push(prompt);
                }
                Err(err) => {
                    diagnostics.push(StoreDiagnostic {
                        kind: ResourceKind::Prompt,
                        slug: Some(slug.as_str().to_owned()),
                        path,
                        problem: DiagnosticKind::ParseError,
                        message: err.to_string(),
                    });
                }
            }
        }

        Ok(())
    }

    fn existing_prompt_slugs(&self, scope_layout: &ScopeLayout) -> Result<Vec<Slug>> {
        let prompts_dir = scope_layout.prompts_dir();
        let Some(entries) = read_dir_sorted(&prompts_dir)? else {
            return Ok(Vec::new());
        };
        let mut slugs = Vec::new();
        for (name, path) in entries {
            if name.starts_with('.') {
                continue;
            }
            let Some(stem) = name.strip_suffix(".md") else {
                continue;
            };
            let Ok(slug) = Slug::new(stem) else {
                continue;
            };
            let meta = fs::symlink_metadata(&path)
                .map_err(|err| StoreError::io("symlink_metadata", &path, err))?;
            if meta.is_file() && !meta.file_type().is_symlink() {
                slugs.push(slug);
            }
        }
        Ok(slugs)
    }
}

fn next_prompt_order(catalog: &Catalog) -> Result<u32> {
    match catalog.prompts.values().map(|e| e.order).max() {
        Some(max) => max
            .checked_add(PROMPT_ORDER_STEP)
            .ok_or(StoreError::OrderOverflow),
        None => Ok(PROMPT_ORDER_STEP),
    }
}

fn read_dir_sorted(dir: &Path) -> Result<Option<Vec<(String, std::path::PathBuf)>>> {
    let read_dir = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(StoreError::io("read_dir", dir, err)),
    };

    let mut entries = BTreeMap::new();
    for entry in read_dir {
        let entry = entry.map_err(|err| StoreError::io("read_dir entry", dir, err))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        entries.insert(name, entry.path());
    }

    Ok(Some(entries.into_iter().collect()))
}
