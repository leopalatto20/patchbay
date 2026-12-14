pub(crate) mod atomic;
pub(crate) mod backup;
mod prompts;
mod schema;
mod skills;
mod snapshot;

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::error::{Result, StoreError};
use crate::model::{AgentId, ResourceKind, Scope, StoreSettings, SyncStrategy};
use crate::paths::{PathContext, ScopeLayout, StoreLayout};
use crate::slug::Slug;
use crate::store::atomic::{acquire_exclusive_lock, acquire_shared_lock, atomic_write_bytes};
use crate::store::backup::DEFAULT_MAX_BACKUPS_PER_RESOURCE;
use crate::store::schema::{
    Catalog, parse_and_verify_scope, parse_catalog, parse_config, serialize_catalog,
    serialize_config, serialize_scope,
};
use crate::sync::DEFAULT_MAX_SYNC_BACKUPS;

/// Canonical local source-of-truth store (`~/.config/patchbay/`) for skills and system prompts.
///
/// All filesystem operations are rooted at the injected `PathContext` and never read `$HOME`.
#[derive(Debug, Clone)]
pub struct PatchbayStore {
    layout: StoreLayout,
    max_backups_per_resource: usize,
    max_sync_backups: usize,
}

impl PatchbayStore {
    /// Creates a store handle for the given `PathContext` without performing any filesystem I/O.
    pub fn new(ctx: &PathContext) -> Self {
        Self {
            layout: StoreLayout::new(&ctx.patchbay_dir),
            max_backups_per_resource: DEFAULT_MAX_BACKUPS_PER_RESOURCE,
            max_sync_backups: DEFAULT_MAX_SYNC_BACKUPS,
        }
    }

    /// Configures how many sync backup snapshots are retained per scope (clamped to at least 1).
    pub fn with_max_sync_backups(mut self, max_sync_backups: usize) -> Self {
        self.max_sync_backups = max_sync_backups;
        self
    }

    pub fn layout(&self) -> &StoreLayout {
        &self.layout
    }

    /// Returns `true` if the canonical store has been initialized on disk (`config.toml` exists).
    pub fn is_initialized(&self) -> bool {
        self.layout.config_file().is_file()
    }

    /// Returns `true` if a canonical resource of `kind` with `slug` exists on disk in `scope`.
    /// Never creates files or directories.
    pub fn contains(&self, scope: &Scope, kind: ResourceKind, slug: &Slug) -> Result<bool> {
        let scope_layout = self.layout.scope_layout(scope)?;
        let _lock = acquire_shared_lock(&self.layout.lock_file())?;
        Ok(match kind {
            ResourceKind::Skill => scope_layout.skill_dir(slug).exists(),
            ResourceKind::Prompt => scope_layout.prompt_file(slug).exists(),
        })
    }

    /// Loads the sync manifest for `scope` (read-only; returns empty manifest if none exists yet).
    pub fn load_manifest(&self, scope: &Scope) -> Result<crate::sync::SyncManifest> {
        crate::sync::load_manifest(&self.layout, scope)
    }

    /// Applies a computed [`crate::sync::SyncPlan`] atomically with pre-sync backup and rollback-on-error.
    pub fn apply_sync_plan(&self, plan: &crate::sync::SyncPlan) -> Result<crate::sync::ApplyReport> {
        crate::sync::apply_sync_plan_with_retention(&self.layout, plan, self.max_sync_backups)
    }

    /// Lists retained sync backup snapshots for `scope`, sorted newest-first.
    pub fn list_sync_backups(&self, scope: &Scope) -> Result<Vec<crate::sync::SyncBackupSummary>> {
        crate::sync::list_sync_backups(&self.layout, scope)
    }

    /// Rolls back targets and `manifest.toml` from a retained sync backup snapshot.
    ///
    /// Pass `snapshot_id = None` to restore the newest retained snapshot for `scope`
    /// (resolved atomically under the store's exclusive lock).
    pub fn rollback_sync(
        &self,
        scope: &Scope,
        snapshot_id: Option<&str>,
        options: &crate::sync::RollbackOptions,
    ) -> Result<crate::sync::RollbackReport> {
        crate::sync::rollback_sync_with_retention(
            &self.layout,
            scope,
            snapshot_id,
            options,
            self.max_sync_backups,
        )
    }

    /// Idempotently initializes the canonical store root, directories, lock file,
    /// `config.toml`, and global `catalog.toml`. Never overwrites existing config or catalog files.
    pub fn init(&self) -> Result<()> {
        let _lock = acquire_exclusive_lock(&self.layout.lock_file())?;
        self.init_locked()
    }

    pub(super) fn init_locked(&self) -> Result<()> {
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

    pub(super) fn ensure_scope_initialized_locked(&self, scope_layout: &ScopeLayout) -> Result<()> {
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

    // Store-wide settings

    /// Loads store-wide settings (`config.toml`). Never creates files on an uninitialized store.
    pub fn load_settings(&self) -> Result<StoreSettings> {
        let _lock = acquire_shared_lock(&self.layout.lock_file())?;
        self.read_settings_unchecked()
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

    // Shared internal helpers

    /// Resolves `scope`, acquires a shared lock (never creating files), verifies project
    /// scope identity if present, and loads the scope's catalog.
    pub(super) fn with_scope_read<T>(
        &self,
        scope: &Scope,
        f: impl FnOnce(&ScopeLayout, &Catalog) -> Result<T>,
    ) -> Result<T> {
        let scope_layout = self.layout.scope_layout(scope)?;
        let _lock = acquire_shared_lock(&self.layout.lock_file())?;
        self.verify_scope_if_exists(&scope_layout)?;
        let catalog = self.read_catalog_unchecked(&scope_layout)?;
        f(&scope_layout, &catalog)
    }

    /// Resolves `scope`, acquires an exclusive lock, ensures the store and scope directories
    /// are initialized, and passes a mutable catalog into `f`.
    pub(super) fn with_scope_write<T>(
        &self,
        scope: &Scope,
        f: impl FnOnce(&ScopeLayout, &mut Catalog) -> Result<T>,
    ) -> Result<T> {
        let scope_layout = self.layout.scope_layout(scope)?;
        let _lock = acquire_exclusive_lock(&self.layout.lock_file())?;
        self.init_locked()?;
        self.ensure_scope_initialized_locked(&scope_layout)?;
        let mut catalog = self.read_catalog_unchecked(&scope_layout)?;
        f(&scope_layout, &mut catalog)
    }

    pub(super) fn read_settings_unchecked(&self) -> Result<StoreSettings> {
        let config_path = self.layout.config_file();
        match fs::read_to_string(&config_path) {
            Ok(raw) => parse_config(&raw, &config_path),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(StoreSettings::default()),
            Err(err) => Err(StoreError::io("read_to_string", &config_path, err)),
        }
    }

    pub(super) fn verify_scope_if_exists(&self, scope_layout: &ScopeLayout) -> Result<()> {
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

    pub(super) fn read_catalog_unchecked(&self, scope_layout: &ScopeLayout) -> Result<Catalog> {
        let catalog_path = scope_layout.catalog_file();
        match fs::read_to_string(&catalog_path) {
            Ok(raw) => parse_catalog(&raw, &catalog_path),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Catalog::default()),
            Err(err) => Err(StoreError::io("read_to_string", &catalog_path, err)),
        }
    }

    pub(super) fn write_catalog_locked(
        &self,
        scope_layout: &ScopeLayout,
        catalog: &Catalog,
    ) -> Result<()> {
        let catalog_path = scope_layout.catalog_file();
        let bytes = serialize_catalog(catalog, &catalog_path)?;
        atomic_write_bytes(&catalog_path, &self.layout.tmp_dir(), bytes.as_bytes())
    }
}

pub(super) fn read_dir_sorted(dir: &Path) -> Result<Option<Vec<(String, PathBuf)>>> {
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
