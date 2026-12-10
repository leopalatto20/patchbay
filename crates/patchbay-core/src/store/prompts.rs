use std::collections::{BTreeSet, HashSet};
use std::fs;

use crate::error::{Result, StoreError};
use crate::model::{AgentId, ResourceKind, Scope};
use crate::paths::ScopeLayout;
use crate::prompt::{PromptModule, parse_prompt_md};
use crate::slug::Slug;
use crate::store::atomic::{acquire_exclusive_lock, atomic_write_bytes, reject_if_symlink, sync_dir};
use crate::store::backup::backup_file;
use crate::store::schema::{Catalog, PromptCatalogEntry};
use crate::store::{PatchbayStore, read_dir_sorted};

const PROMPT_ORDER_STEP: u32 = 10;

impl PatchbayStore {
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
