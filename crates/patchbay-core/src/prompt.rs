use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde_yaml_ng::Value;

use crate::error::FrontmatterError;
use crate::frontmatter::{parse_yaml_mapping, split_frontmatter};
use crate::model::AgentId;
use crate::slug::Slug;

/// Optional YAML frontmatter parsed from `prompts/<slug>.md`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PromptFrontmatter {
    pub title: Option<String>,
    /// Passthrough keys (such as Kiro's `inclusion:`) preserved for downstream adapters/renderers.
    pub extra: BTreeMap<String, Value>,
}

/// A composable system prompt / rule module managed by PatchBay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptModule {
    pub slug: Slug,
    pub title: String,
    pub order: u32,
    /// Verbatim Markdown body with YAML frontmatter stripped (for single-file agent rendering).
    pub body: String,
    /// Exact verbatim `prompts/<slug>.md` contents as stored on disk.
    pub raw_markdown: String,
    /// Passthrough YAML frontmatter keys (excluding PatchBay's `title`).
    pub frontmatter_extra: BTreeMap<String, Value>,
    /// Agents for which this prompt module is enabled.
    pub enabled: BTreeSet<AgentId>,
    /// Canonical file path (`prompts/<slug>.md`).
    pub source_path: PathBuf,
}

/// Parses a `prompts/<slug>.md` document.
///
/// Frontmatter is optional. Title is resolved in priority order:
/// 1. `title` string in YAML frontmatter
/// 2. First level-1 ATX heading (`# Heading`) outside fenced code blocks
/// 3. The module's `slug`
pub fn parse_prompt_md(
    slug: &Slug,
    raw: &str,
) -> Result<(PromptFrontmatter, String, String), FrontmatterError> {
    let split = split_frontmatter(raw)?;
    let frontmatter = match split.yaml {
        Some(yaml) => {
            let mut map = parse_yaml_mapping(yaml)?;
            let title = match map.remove("title") {
                None => None,
                Some(Value::String(s)) => {
                    if s.trim().is_empty() {
                        return Err(FrontmatterError::EmptyField("title"));
                    }
                    Some(s)
                }
                Some(_) => {
                    return Err(FrontmatterError::InvalidFieldType {
                        field: "title",
                        expected: "string",
                    });
                }
            };
            PromptFrontmatter { title, extra: map }
        }
        None => PromptFrontmatter::default(),
    };

    let body = split.body.to_owned();
    let resolved_title = frontmatter
        .title
        .clone()
        .or_else(|| extract_first_h1(&body))
        .unwrap_or_else(|| slug.as_str().to_owned());

    Ok((frontmatter, resolved_title, body))
}

/// Convenience helper for formatting a brand-new prompt module as Markdown with optional `title` frontmatter.
pub fn format_prompt_markdown(title: Option<&str>, body: &str) -> String {
    match title.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => {
            let escaped = serde_yaml_ng::to_string(t).unwrap_or_else(|_| format!("{t:?}\n"));
            let yaml_val = escaped.trim_end_matches('\n');
            if body.is_empty() {
                format!("---\ntitle: {yaml_val}\n---\n")
            } else {
                format!("---\ntitle: {yaml_val}\n---\n{body}")
            }
        }
        None => body.to_owned(),
    }
}

/// Deterministically renders a prompt module for multi-file agents (such as Kiro steering files),
/// preserving passthrough YAML frontmatter keys (`extra`) while stripping PatchBay's internal `title`.
pub fn render_prompt_with_passthrough_frontmatter(
    extra: &BTreeMap<String, Value>,
    body: &str,
) -> std::result::Result<String, FrontmatterError> {
    let normalized_body = normalize_markdown_newlines(body);
    if extra.is_empty() {
        return Ok(normalized_body);
    }

    let yaml = serde_yaml_ng::to_string(extra).map_err(|err| FrontmatterError::Yaml(err.to_string()))?;
    let yaml_trimmed = yaml.trim_end_matches('\n');
    if normalized_body.is_empty() {
        Ok(format!("---\n{yaml_trimmed}\n---\n"))
    } else {
        Ok(format!("---\n{yaml_trimmed}\n---\n{normalized_body}"))
    }
}

/// Normalizes line endings to `\n` and ensures a single trailing newline when non-empty.
pub fn normalize_markdown_newlines(text: &str) -> String {
    let mut s = if text.contains('\r') {
        text.replace("\r\n", "\n")
    } else {
        text.to_owned()
    };
    if s.is_empty() {
        return s;
    }
    while s.ends_with('\n') {
        s.pop();
    }
    if !s.is_empty() {
        s.push('\n');
    }
    s
}

fn extract_first_h1(body: &str) -> Option<String> {
    let mut in_fence: Option<char> = None;

    for raw_line in body.lines() {
        let trimmed = raw_line.trim_start();
        if let Some(fence_char) = in_fence {
            if trimmed.starts_with(fence_char)
                && trimmed.chars().take_while(|&c| c == fence_char).count() >= 3
            {
                in_fence = None;
            }
            continue;
        }

        if trimmed.starts_with("```") {
            in_fence = Some('`');
            continue;
        }
        if trimmed.starts_with("~~~") {
            in_fence = Some('~');
            continue;
        }

        if let Some(rest) = trimmed.strip_prefix("# ") {
            let heading = rest.trim().trim_end_matches('#').trim();
            if !heading.is_empty() {
                return Some(heading.to_owned());
            }
        } else if let Some(rest) = trimmed.strip_prefix("#\t") {
            let heading = rest.trim().trim_end_matches('#').trim();
            if !heading.is_empty() {
                return Some(heading.to_owned());
            }
        }
    }

    None
}
