use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::error::{DiagnosticKind, FrontmatterError, Result, StoreDiagnostic, StoreError};
use crate::model::{ResourceKind, Scope, StoreSnapshot};
use crate::paths::ScopeLayout;
use crate::prompt::{PromptModule, parse_prompt_md};
use crate::skill::{Skill, SkillMeta, parse_skill_md};
use crate::slug::Slug;
use crate::store::atomic::acquire_shared_lock;
use crate::store::schema::Catalog;
use crate::store::{PatchbayStore, read_dir_sorted};

impl PatchbayStore {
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

        self.scan_skills(
            scope_layout,
            &catalog,
            &mut skills,
            &mut seen_skill_slugs,
            &mut diagnostics,
        )?;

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

    pub(super) fn load_skill_unchecked(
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
                    source: FrontmatterError::MissingFrontmatter,
                });
            }
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Err(StoreError::InvalidSkill {
                    path: skill_md_path,
                    source: FrontmatterError::MissingFrontmatter,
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
        let enabled = catalog.skills.get(slug).cloned().unwrap_or_default();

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

    pub(super) fn load_prompt_unchecked(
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
}

/// Enumerates all regular supporting files inside a canonical skill directory,
/// returning sorted relative paths excluding the top-level `SKILL.md`.
///
/// Rejects any symlink encountered inside the skill tree.
pub(super) fn list_supporting_files(skill_dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    collect_supporting_files(skill_dir, Path::new(""), &mut files)?;
    files.sort();
    Ok(files)
}

fn collect_supporting_files(
    skill_root: &Path,
    rel_dir: &Path,
    out: &mut Vec<PathBuf>,
) -> Result<()> {
    let cur = if rel_dir.as_os_str().is_empty() {
        skill_root.to_path_buf()
    } else {
        skill_root.join(rel_dir)
    };

    let mut entries = Vec::new();
    for entry in fs::read_dir(&cur).map_err(|err| StoreError::io("read_dir", &cur, err))? {
        let entry = entry.map_err(|err| StoreError::io("read_dir entry", &cur, err))?;
        entries.push(entry);
    }
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let name = entry.file_name();
        let full_path = entry.path();
        let rel_path = if rel_dir.as_os_str().is_empty() {
            PathBuf::from(&name)
        } else {
            rel_dir.join(&name)
        };

        let meta = fs::symlink_metadata(&full_path)
            .map_err(|err| StoreError::io("symlink_metadata", &full_path, err))?;
        let ft = meta.file_type();

        if ft.is_symlink() {
            return Err(StoreError::SymlinkEncountered { path: full_path });
        }
        if ft.is_dir() {
            collect_supporting_files(skill_root, &rel_path, out)?;
        } else if ft.is_file() && rel_path != Path::new("SKILL.md") {
            out.push(rel_path);
        }
    }

    Ok(())
}
