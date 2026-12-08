use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_yaml_ng::Value;

use crate::error::FrontmatterError;
use crate::frontmatter::{parse_yaml_mapping, split_frontmatter};
use crate::model::AgentId;
use crate::slug::Slug;

/// Parsed YAML frontmatter from a skill's `SKILL.md`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillFrontmatter {
    pub name: String,
    pub description: String,
    /// Additional unknown keys preserved for read-only inspection (e.g., `license`, `allowed-tools`).
    pub extra: BTreeMap<String, Value>,
}

/// Parsed metadata for a canonical PatchBay skill (`skills/<slug>/SKILL.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillMeta {
    pub slug: Slug,
    pub name: String,
    pub description: String,
    pub source_dir: PathBuf,
}

/// Complete canonical skill loaded from `PatchbayStore`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    pub meta: SkillMeta,
    /// Deterministic sorted relative paths of supporting files (excluding `SKILL.md`).
    pub supporting_files: Vec<PathBuf>,
    /// Exact verbatim `SKILL.md` contents as stored on disk.
    pub raw_markdown: String,
    /// Markdown body with YAML frontmatter stripped.
    pub body: String,
    /// Additional unknown frontmatter keys from `SKILL.md`.
    pub frontmatter_extra: BTreeMap<String, Value>,
    /// Agents for which this skill is enabled.
    pub enabled: BTreeSet<AgentId>,
}

impl Skill {
    pub fn slug(&self) -> &Slug {
        &self.meta.slug
    }

    pub fn name(&self) -> &str {
        &self.meta.name
    }

    pub fn description(&self) -> &str {
        &self.meta.description
    }

    pub fn dir(&self) -> &PathBuf {
        &self.meta.source_dir
    }
}

/// Parses and validates a `SKILL.md` document.
///
/// Requires YAML frontmatter with non-empty string `name` and `description` fields.
/// Unknown frontmatter keys are preserved in `SkillFrontmatter.extra`.
pub fn parse_skill_md(raw: &str) -> Result<(SkillFrontmatter, String), FrontmatterError> {
    let split = split_frontmatter(raw)?;
    let yaml = split.yaml.ok_or(FrontmatterError::MissingFrontmatter)?;
    let mut map = parse_yaml_mapping(yaml)?;

    let name = extract_required_string(&mut map, "name")?;
    let description = extract_required_string(&mut map, "description")?;

    Ok((
        SkillFrontmatter {
            name,
            description,
            extra: map,
        },
        split.body.to_owned(),
    ))
}

fn extract_required_string(
    map: &mut BTreeMap<String, Value>,
    field: &'static str,
) -> Result<String, FrontmatterError> {
    let value = map
        .remove(field)
        .ok_or(FrontmatterError::MissingField(field))?;
    let Value::String(s) = value else {
        return Err(FrontmatterError::InvalidFieldType {
            field,
            expected: "string",
        });
    };
    if s.trim().is_empty() {
        return Err(FrontmatterError::EmptyField(field));
    }
    Ok(s)
}
