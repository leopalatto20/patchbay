use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Result, StoreError};
use crate::model::{AgentId, AgentSettings, StoreSettings, SyncStrategy};
use crate::slug::Slug;
use crate::toml_util::{SCHEMA_VERSION, parse_versioned_toml, serialize_toml_pretty};

/// In-memory representation of a scope's `catalog.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Catalog {
    pub skills: BTreeMap<Slug, BTreeSet<AgentId>>,
    pub prompts: BTreeMap<Slug, PromptCatalogEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PromptCatalogEntry {
    pub order: u32,
    pub enabled: BTreeSet<AgentId>,
}

// ---------------------------------------------------------------------------
// config.toml
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigDoc {
    schema_version: u32,
    #[serde(default)]
    agents: BTreeMap<AgentId, AgentConfigDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentConfigDto {
    #[serde(default)]
    skill_strategy: SyncStrategy,
}

pub(crate) fn parse_config(raw: &str, path: &Path) -> Result<StoreSettings> {
    let doc: ConfigDoc = parse_versioned_toml(raw, path)?;
    let agents = doc
        .agents
        .into_iter()
        .map(|(agent, cfg)| {
            (
                agent,
                AgentSettings {
                    skill_strategy: cfg.skill_strategy,
                },
            )
        })
        .collect();
    Ok(StoreSettings { agents })
}

pub(crate) fn serialize_config(settings: &StoreSettings, path: &Path) -> Result<String> {
    let agents = settings
        .agents
        .iter()
        .map(|(&agent, cfg)| {
            (
                agent,
                AgentConfigDto {
                    skill_strategy: cfg.skill_strategy,
                },
            )
        })
        .collect();
    let doc = ConfigDoc {
        schema_version: SCHEMA_VERSION,
        agents,
    };
    serialize_toml_pretty(&doc, path)
}

// ---------------------------------------------------------------------------
// catalog.toml & scope.toml
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CatalogDoc {
    schema_version: u32,
    #[serde(default)]
    skills: BTreeMap<Slug, SkillEntryDto>,
    #[serde(default)]
    prompts: BTreeMap<Slug, PromptEntryDto>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SkillEntryDto {
    #[serde(default)]
    enabled: BTreeSet<AgentId>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PromptEntryDto {
    order: u32,
    #[serde(default)]
    enabled: BTreeSet<AgentId>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ScopeDoc {
    schema_version: u32,
    kind: String,
    root: String,
}

pub(crate) fn parse_catalog(raw: &str, path: &Path) -> Result<Catalog> {
    let doc: CatalogDoc = parse_versioned_toml(raw, path)?;
    let skills = doc
        .skills
        .into_iter()
        .map(|(slug, entry)| (slug, entry.enabled))
        .collect();
    let prompts = doc
        .prompts
        .into_iter()
        .map(|(slug, entry)| {
            (
                slug,
                PromptCatalogEntry {
                    order: entry.order,
                    enabled: entry.enabled,
                },
            )
        })
        .collect();
    Ok(Catalog { skills, prompts })
}

pub(crate) fn serialize_catalog(catalog: &Catalog, path: &Path) -> Result<String> {
    let skills = catalog
        .skills
        .iter()
        .map(|(slug, enabled)| {
            (
                slug.clone(),
                SkillEntryDto {
                    enabled: enabled.clone(),
                },
            )
        })
        .collect();
    let prompts = catalog
        .prompts
        .iter()
        .map(|(slug, entry)| {
            (
                slug.clone(),
                PromptEntryDto {
                    order: entry.order,
                    enabled: entry.enabled.clone(),
                },
            )
        })
        .collect();
    let doc = CatalogDoc {
        schema_version: SCHEMA_VERSION,
        skills,
        prompts,
    };
    serialize_toml_pretty(&doc, path)
}

pub(crate) fn parse_and_verify_scope(
    raw: &str,
    path: &Path,
    project_id: &str,
    expected_root: &str,
) -> Result<()> {
    let doc: ScopeDoc = parse_versioned_toml(raw, path)?;
    if doc.kind != "project" {
        return Err(StoreError::Config {
            path: path.to_path_buf(),
            message: format!("expected scope kind `project`, found `{}`", doc.kind),
        });
    }
    if doc.root != expected_root {
        return Err(StoreError::ScopeCollision {
            project_id: project_id.to_owned(),
            expected: PathBuf::from(expected_root),
            found: PathBuf::from(doc.root),
        });
    }
    Ok(())
}

pub(crate) fn serialize_scope(normalized_root: &str, path: &Path) -> Result<String> {
    let doc = ScopeDoc {
        schema_version: SCHEMA_VERSION,
        kind: "project".to_owned(),
        root: normalized_root.to_owned(),
    };
    serialize_toml_pretty(&doc, path)
}
