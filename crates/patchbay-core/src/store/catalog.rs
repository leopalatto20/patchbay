use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Result, StoreError};
use crate::model::AgentId;
use crate::slug::Slug;
use crate::store::config::{SCHEMA_VERSION, check_schema_version, normalize_toml_output};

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
    check_schema_version(raw, path)?;
    let doc: CatalogDoc = toml::from_str(raw).map_err(|err| StoreError::Config {
        path: path.to_path_buf(),
        message: err.to_string(),
    })?;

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

    let serialized = toml::to_string_pretty(&doc).map_err(|err| StoreError::Config {
        path: path.to_path_buf(),
        message: err.to_string(),
    })?;

    Ok(normalize_toml_output(serialized))
}

pub(crate) fn parse_and_verify_scope(
    raw: &str,
    path: &Path,
    project_id: &str,
    expected_root: &str,
) -> Result<()> {
    check_schema_version(raw, path)?;
    let doc: ScopeDoc = toml::from_str(raw).map_err(|err| StoreError::Config {
        path: path.to_path_buf(),
        message: err.to_string(),
    })?;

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

    let serialized = toml::to_string_pretty(&doc).map_err(|err| StoreError::Config {
        path: path.to_path_buf(),
        message: err.to_string(),
    })?;

    Ok(normalize_toml_output(serialized))
}
