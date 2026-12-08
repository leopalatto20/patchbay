use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use patchbay_core::{AgentId, PathContext, Slug, parse_prompt_md, parse_skill_md};
use serde::{Deserialize, Serialize};

use crate::fs_inspect::{
    EntryLinkKind, ManagedTargetSet, Ownership, inspect_path, scan_skill_tree,
};
use crate::slugify::normalize_slug;
use crate::{AgentAdapter, PromptTarget};

/// Where a discovered skill was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DiscoverySource {
    Agent(AgentId),
    SharedSkillsPool,
}

/// Whether an agent sees a skill via its own `skills/` directory or implicitly via `~/.agents/skills/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SkillPresence {
    /// Entry exists directly inside the agent's own `skills/` directory (or the shared pool itself).
    Explicit,
    /// Agent implicitly scans `~/.agents/skills/` (e.g., OpenCode) without a local entry.
    ImplicitSharedPool,
}

/// Classification of non-fatal warnings and problems surfaced during discovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DiscoveryDiagnosticKind {
    BrokenSymlink,
    CyclicSymlink,
    ExternalSymlink,
    MissingSkillMd,
    InvalidFrontmatter,
    NestedSymlink,
    InvalidSlug,
    SizeLimitExceeded,
    OpenCodeSharedShadow,
    DivergedDuplicate,
    IoError,
}

/// Non-fatal diagnostic attached to a discovered entry, agent, or cross-agent report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryDiagnostic {
    pub kind: DiscoveryDiagnosticKind,
    pub path: PathBuf,
    pub message: String,
}

/// A skill directory (or symlink) discovered in an agent config dir or `~/.agents/skills/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredSkill {
    pub source: DiscoverySource,
    pub presence: SkillPresence,
    pub raw_name: String,
    pub suggested_slug: Option<Slug>,
    pub path: PathBuf,
    pub link_kind: EntryLinkKind,
    pub ownership: Ownership,
    pub canonical_dir: Option<PathBuf>,
    pub content_hash: Option<String>,
    pub parsed_name: Option<String>,
    pub description: Option<String>,
    pub has_nested_symlinks: bool,
    pub diagnostics: Vec<DiscoveryDiagnostic>,
}

impl DiscoveredSkill {
    pub fn is_unmanaged(&self) -> bool {
        self.ownership == Ownership::Unmanaged
    }

    pub fn is_external_symlink(&self) -> bool {
        self.link_kind.is_external_symlink()
    }

    /// True if this skill has a valid slug, resolved directory, valid `SKILL.md` frontmatter,
    /// and no nested symlinks that would cause `PatchbayStore::create_skill_from_dir` to reject it.
    pub fn is_importable(&self) -> bool {
        self.suggested_slug.is_some()
            && self.canonical_dir.is_some()
            && self.content_hash.is_some()
            && self.parsed_name.is_some()
            && !self.has_nested_symlinks
            && !self.link_kind.is_broken_or_cyclic()
    }
}

/// A global system prompt / rule file discovered in an agent config dir.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredPrompt {
    pub agent: AgentId,
    pub raw_name: String,
    pub suggested_slug: Option<Slug>,
    pub path: PathBuf,
    pub link_kind: EntryLinkKind,
    pub ownership: Ownership,
    pub canonical_path: Option<PathBuf>,
    pub content_hash: Option<String>,
    pub byte_len: Option<usize>,
    pub exceeds_byte_limit: Option<usize>,
    pub title: Option<String>,
    pub diagnostics: Vec<DiscoveryDiagnostic>,
}

impl DiscoveredPrompt {
    pub fn is_unmanaged(&self) -> bool {
        self.ownership == Ownership::Unmanaged
    }

    pub fn is_external_symlink(&self) -> bool {
        self.link_kind.is_external_symlink()
    }

    /// True if this prompt has a valid slug, readable file, and no fatal parse/link errors.
    pub fn is_importable(&self) -> bool {
        self.suggested_slug.is_some()
            && self.canonical_path.is_some()
            && self.content_hash.is_some()
            && !self.link_kind.is_broken_or_cyclic()
            && !self.diagnostics.iter().any(|d| {
                matches!(
                    d.kind,
                    DiscoveryDiagnosticKind::InvalidFrontmatter | DiscoveryDiagnosticKind::IoError
                )
            })
    }
}

/// Summary of what an adapter discovered on disk for a given agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentDiscovery {
    pub agent: AgentId,
    pub installed: bool,
    pub config_root: PathBuf,
    pub skills_dir: PathBuf,
    pub prompt_target: PromptTarget,
    /// Sorted list of discovered skill names (for quick summaries).
    pub discovered_skills: Vec<String>,
    pub skills: Vec<DiscoveredSkill>,
    pub prompts: Vec<DiscoveredPrompt>,
    pub warnings: Vec<DiscoveryDiagnostic>,
}

/// Relationship among multiple discovered copies/links of the same resource slug.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GroupRelation {
    /// Only observed in a single location.
    Unique,
    /// Observed in multiple locations that all resolve to the same canonical target on disk.
    SameTarget,
    /// Distinct locations on disk with identical BLAKE3 content hashes.
    IdenticalCopies,
    /// Distinct locations on disk with different content hashes (requires user choice on import).
    Diverged,
}

/// Cross-agent deduplicated view of a discovered skill slug.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillGroup {
    pub slug: Slug,
    pub relation: GroupRelation,
    pub canonical_sources: Vec<PathBuf>,
    pub entries: Vec<DiscoveredSkill>,
    /// True when OpenCode has an explicit entry in `~/.config/opencode/skills/<name>`
    /// while `~/.agents/skills/<name>` also exists.
    pub opencode_shared_shadow: bool,
}

impl SkillGroup {
    /// Agents where this skill was observed (explicitly or via OpenCode's implicit shared-pool scan).
    pub fn observed_agents(&self) -> BTreeSet<AgentId> {
        self.entries
            .iter()
            .filter_map(|e| match e.source {
                DiscoverySource::Agent(agent) => Some(agent),
                DiscoverySource::SharedSkillsPool => None,
            })
            .collect()
    }
}

/// Cross-agent deduplicated view of a discovered prompt slug.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptGroup {
    pub slug: Slug,
    pub relation: GroupRelation,
    pub entries: Vec<DiscoveredPrompt>,
}

impl PromptGroup {
    pub fn observed_agents(&self) -> BTreeSet<AgentId> {
        self.entries.iter().map(|e| e.agent).collect()
    }
}

/// Complete, deterministic, read-only discovery report across all agents and `~/.agents/skills/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryReport {
    pub shared_skills_dir: PathBuf,
    pub shared_skills: Vec<DiscoveredSkill>,
    pub agents: Vec<AgentDiscovery>,
    pub skill_groups: Vec<SkillGroup>,
    pub prompt_groups: Vec<PromptGroup>,
    pub diagnostics: Vec<DiscoveryDiagnostic>,
}

/// Scans a single `skills/` directory (agent or shared pool) without mutating anything.
pub(crate) fn scan_skills_dir(
    skills_dir: &Path,
    source: DiscoverySource,
    ctx: &PathContext,
    managed: &ManagedTargetSet,
) -> (Vec<DiscoveredSkill>, Vec<DiscoveryDiagnostic>) {
    let mut skills = Vec::new();
    let mut warnings = Vec::new();

    let entries = match fs::read_dir(skills_dir) {
        Ok(rd) => rd,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return (skills, warnings),
        Err(err) => {
            warnings.push(DiscoveryDiagnostic {
                kind: DiscoveryDiagnosticKind::IoError,
                path: skills_dir.to_path_buf(),
                message: format!("failed to read skills directory: {err}"),
            });
            return (skills, warnings);
        }
    };

    let mut dir_entries: Vec<_> = entries.flatten().collect();
    dir_entries.sort_by_key(|e| e.file_name());

    for entry in dir_entries {
        let raw_name = entry.file_name().to_string_lossy().into_owned();
        if raw_name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if let Some(skill) = inspect_skill_entry(&path, raw_name, source, ctx, managed) {
            skills.push(skill);
        }
    }

    skills.sort_by(|a, b| (&a.raw_name, &a.path).cmp(&(&b.raw_name, &b.path)));
    (skills, warnings)
}

fn inspect_skill_entry(
    path: &Path,
    raw_name: String,
    source: DiscoverySource,
    ctx: &PathContext,
    managed: &ManagedTargetSet,
) -> Option<DiscoveredSkill> {
    let inspected = match inspect_path(path, ctx, managed) {
        Ok(i) => i,
        Err(err) => {
            return Some(DiscoveredSkill {
                source,
                presence: SkillPresence::Explicit,
                suggested_slug: normalize_slug(&raw_name),
                raw_name,
                path: path.to_path_buf(),
                link_kind: EntryLinkKind::Direct,
                ownership: Ownership::Unmanaged,
                canonical_dir: None,
                content_hash: None,
                parsed_name: None,
                description: None,
                has_nested_symlinks: false,
                diagnostics: vec![DiscoveryDiagnostic {
                    kind: DiscoveryDiagnosticKind::IoError,
                    path: path.to_path_buf(),
                    message: format!("failed to inspect skill entry: {err}"),
                }],
            });
        }
    };

    // Ignore plain non-symlink files inside skills/ (like README.md or lockfiles).
    if !inspected.is_dir && !inspected.link_kind.is_symlink() {
        return None;
    }

    let suggested_slug = normalize_slug(&raw_name);
    let mut diagnostics = Vec::new();

    if suggested_slug.is_none() {
        diagnostics.push(DiscoveryDiagnostic {
            kind: DiscoveryDiagnosticKind::InvalidSlug,
            path: path.to_path_buf(),
            message: format!("skill directory name `{raw_name}` cannot be normalized into a slug"),
        });
    }

    match &inspected.link_kind {
        EntryLinkKind::BrokenSymlink { link_target } => {
            diagnostics.push(DiscoveryDiagnostic {
                kind: DiscoveryDiagnosticKind::BrokenSymlink,
                path: path.to_path_buf(),
                message: format!(
                    "broken symlink pointing to missing target `{}`",
                    link_target.display()
                ),
            });
            return Some(DiscoveredSkill {
                source,
                presence: SkillPresence::Explicit,
                raw_name,
                suggested_slug,
                path: path.to_path_buf(),
                link_kind: inspected.link_kind,
                ownership: inspected.ownership,
                canonical_dir: None,
                content_hash: None,
                parsed_name: None,
                description: None,
                has_nested_symlinks: false,
                diagnostics,
            });
        }
        EntryLinkKind::CyclicSymlink { link_target } => {
            diagnostics.push(DiscoveryDiagnostic {
                kind: DiscoveryDiagnosticKind::CyclicSymlink,
                path: path.to_path_buf(),
                message: format!(
                    "cyclic symlink detected starting at `{}`",
                    link_target.display()
                ),
            });
            return Some(DiscoveredSkill {
                source,
                presence: SkillPresence::Explicit,
                raw_name,
                suggested_slug,
                path: path.to_path_buf(),
                link_kind: inspected.link_kind,
                ownership: inspected.ownership,
                canonical_dir: None,
                content_hash: None,
                parsed_name: None,
                description: None,
                has_nested_symlinks: false,
                diagnostics,
            });
        }
        EntryLinkKind::ExternalSymlink {
            resolved_target, ..
        } => {
            diagnostics.push(DiscoveryDiagnostic {
                kind: DiscoveryDiagnosticKind::ExternalSymlink,
                path: path.to_path_buf(),
                message: format!(
                    "unmanaged external symlink resolving to `{}`",
                    resolved_target.display()
                ),
            });
        }
        EntryLinkKind::Direct
        | EntryLinkKind::SymlinkToPatchbay { .. }
        | EntryLinkKind::SymlinkToSharedPool { .. } => {}
    }

    if !inspected.is_dir {
        // Symlink that points to a regular file rather than a skill directory.
        return None;
    }

    let resolved_dir = inspected
        .canonical_path
        .clone()
        .unwrap_or_else(|| path.to_path_buf());

    let (content_hash, has_nested_symlinks) = match scan_skill_tree(&resolved_dir) {
        Ok(scan) => {
            for rel in &scan.nested_symlinks {
                diagnostics.push(DiscoveryDiagnostic {
                    kind: DiscoveryDiagnosticKind::NestedSymlink,
                    path: resolved_dir.join(rel),
                    message: format!(
                        "nested symlink `{}` inside skill directory cannot be imported safely",
                        rel.display()
                    ),
                });
            }
            (Some(scan.content_hash), !scan.nested_symlinks.is_empty())
        }
        Err(err) => {
            diagnostics.push(DiscoveryDiagnostic {
                kind: DiscoveryDiagnosticKind::IoError,
                path: resolved_dir.clone(),
                message: format!("failed to scan skill tree: {err}"),
            });
            (None, false)
        }
    };

    let skill_md_path = resolved_dir.join("SKILL.md");
    let (parsed_name, description) = match fs::symlink_metadata(&skill_md_path) {
        Ok(meta) if meta.is_file() => match fs::read_to_string(&skill_md_path) {
            Ok(raw_md) => match parse_skill_md(&raw_md) {
                Ok((fm, _body)) => (Some(fm.name), Some(fm.description)),
                Err(err) => {
                    diagnostics.push(DiscoveryDiagnostic {
                        kind: DiscoveryDiagnosticKind::InvalidFrontmatter,
                        path: skill_md_path,
                        message: format!("invalid SKILL.md frontmatter: {err}"),
                    });
                    (None, None)
                }
            },
            Err(err) => {
                diagnostics.push(DiscoveryDiagnostic {
                    kind: DiscoveryDiagnosticKind::IoError,
                    path: skill_md_path,
                    message: format!("failed to read SKILL.md: {err}"),
                });
                (None, None)
            }
        },
        Ok(meta) if meta.file_type().is_symlink() => {
            // Already flagged as a nested symlink by scan_skill_tree.
            (None, None)
        }
        Ok(_) | Err(_) => {
            diagnostics.push(DiscoveryDiagnostic {
                kind: DiscoveryDiagnosticKind::MissingSkillMd,
                path: skill_md_path,
                message: "skill directory is missing SKILL.md".to_owned(),
            });
            (None, None)
        }
    };

    Some(DiscoveredSkill {
        source,
        presence: SkillPresence::Explicit,
        raw_name,
        suggested_slug,
        path: path.to_path_buf(),
        link_kind: inspected.link_kind,
        ownership: inspected.ownership,
        canonical_dir: Some(resolved_dir),
        content_hash,
        parsed_name,
        description,
        has_nested_symlinks,
        diagnostics,
    })
}

/// Inspects a single prompt file if present (including broken/cyclic symlinks).
pub(crate) fn inspect_prompt_file(
    path: &Path,
    agent: AgentId,
    raw_name: String,
    suggested_slug: Option<Slug>,
    max_bytes: Option<usize>,
    ctx: &PathContext,
    managed: &ManagedTargetSet,
) -> Option<DiscoveredPrompt> {
    let inspected = match inspect_path(path, ctx, managed) {
        Ok(i) => i,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return None,
        Err(err) => {
            return Some(DiscoveredPrompt {
                agent,
                raw_name,
                suggested_slug,
                path: path.to_path_buf(),
                link_kind: EntryLinkKind::Direct,
                ownership: Ownership::Unmanaged,
                canonical_path: None,
                content_hash: None,
                byte_len: None,
                exceeds_byte_limit: None,
                title: None,
                diagnostics: vec![DiscoveryDiagnostic {
                    kind: DiscoveryDiagnosticKind::IoError,
                    path: path.to_path_buf(),
                    message: format!("failed to inspect prompt file: {err}"),
                }],
            });
        }
    };

    let mut diagnostics = Vec::new();
    if suggested_slug.is_none() {
        diagnostics.push(DiscoveryDiagnostic {
            kind: DiscoveryDiagnosticKind::InvalidSlug,
            path: path.to_path_buf(),
            message: format!("prompt filename `{raw_name}` cannot be normalized into a slug"),
        });
    }

    match &inspected.link_kind {
        EntryLinkKind::BrokenSymlink { link_target } => {
            diagnostics.push(DiscoveryDiagnostic {
                kind: DiscoveryDiagnosticKind::BrokenSymlink,
                path: path.to_path_buf(),
                message: format!(
                    "broken prompt symlink pointing to missing target `{}`",
                    link_target.display()
                ),
            });
            return Some(DiscoveredPrompt {
                agent,
                raw_name,
                suggested_slug,
                path: path.to_path_buf(),
                link_kind: inspected.link_kind,
                ownership: inspected.ownership,
                canonical_path: None,
                content_hash: None,
                byte_len: None,
                exceeds_byte_limit: None,
                title: None,
                diagnostics,
            });
        }
        EntryLinkKind::CyclicSymlink { link_target } => {
            diagnostics.push(DiscoveryDiagnostic {
                kind: DiscoveryDiagnosticKind::CyclicSymlink,
                path: path.to_path_buf(),
                message: format!(
                    "cyclic prompt symlink detected starting at `{}`",
                    link_target.display()
                ),
            });
            return Some(DiscoveredPrompt {
                agent,
                raw_name,
                suggested_slug,
                path: path.to_path_buf(),
                link_kind: inspected.link_kind,
                ownership: inspected.ownership,
                canonical_path: None,
                content_hash: None,
                byte_len: None,
                exceeds_byte_limit: None,
                title: None,
                diagnostics,
            });
        }
        EntryLinkKind::ExternalSymlink {
            resolved_target, ..
        } => {
            diagnostics.push(DiscoveryDiagnostic {
                kind: DiscoveryDiagnosticKind::ExternalSymlink,
                path: path.to_path_buf(),
                message: format!(
                    "unmanaged external symlink resolving to `{}`",
                    resolved_target.display()
                ),
            });
        }
        EntryLinkKind::Direct
        | EntryLinkKind::SymlinkToPatchbay { .. }
        | EntryLinkKind::SymlinkToSharedPool { .. } => {}
    }

    if !inspected.is_file {
        return None;
    }

    let resolved_path = inspected
        .canonical_path
        .clone()
        .unwrap_or_else(|| path.to_path_buf());

    let (content_hash, byte_len, exceeds_byte_limit, title) = match fs::read(&resolved_path) {
        Ok(bytes) => {
            let len = bytes.len();
            let hash = blake3::hash(&bytes).to_hex().to_string();
            let exceeded = max_bytes.filter(|&limit| len > limit);
            if let Some(limit) = exceeded {
                diagnostics.push(DiscoveryDiagnostic {
                    kind: DiscoveryDiagnosticKind::SizeLimitExceeded,
                    path: path.to_path_buf(),
                    message: format!(
                        "prompt file is {len} bytes, exceeding {}'s {limit}-byte limit",
                        agent.display_name()
                    ),
                });
            }

            let title = match String::from_utf8(bytes) {
                Ok(text) => {
                    let fallback_slug = suggested_slug
                        .clone()
                        .unwrap_or_else(|| Slug::new("prompt").expect("valid fallback slug"));
                    match parse_prompt_md(&fallback_slug, &text) {
                        Ok((_fm, resolved_title, _body)) => Some(resolved_title),
                        Err(err) => {
                            diagnostics.push(DiscoveryDiagnostic {
                                kind: DiscoveryDiagnosticKind::InvalidFrontmatter,
                                path: path.to_path_buf(),
                                message: format!("invalid prompt YAML frontmatter: {err}"),
                            });
                            None
                        }
                    }
                }
                Err(err) => {
                    diagnostics.push(DiscoveryDiagnostic {
                        kind: DiscoveryDiagnosticKind::IoError,
                        path: path.to_path_buf(),
                        message: format!("prompt file is not valid UTF-8: {err}"),
                    });
                    None
                }
            };

            (Some(hash), Some(len), exceeded, title)
        }
        Err(err) => {
            diagnostics.push(DiscoveryDiagnostic {
                kind: DiscoveryDiagnosticKind::IoError,
                path: path.to_path_buf(),
                message: format!("failed to read prompt file: {err}"),
            });
            (None, None, None, None)
        }
    };

    Some(DiscoveredPrompt {
        agent,
        raw_name,
        suggested_slug,
        path: path.to_path_buf(),
        link_kind: inspected.link_kind,
        ownership: inspected.ownership,
        canonical_path: Some(resolved_path),
        content_hash,
        byte_len,
        exceeds_byte_limit,
        title,
        diagnostics,
    })
}

/// Scans a directory of `.md` prompt files (such as Kiro `steering/` or Antigravity `rules/`).
pub(crate) fn scan_prompts_dir(
    dir: &Path,
    agent: AgentId,
    name_prefix: Option<&str>,
    max_bytes: Option<usize>,
    ctx: &PathContext,
    managed: &ManagedTargetSet,
) -> (Vec<DiscoveredPrompt>, Vec<DiscoveryDiagnostic>) {
    let mut prompts = Vec::new();
    let mut warnings = Vec::new();

    let entries = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return (prompts, warnings),
        Err(err) => {
            warnings.push(DiscoveryDiagnostic {
                kind: DiscoveryDiagnosticKind::IoError,
                path: dir.to_path_buf(),
                message: format!("failed to read prompts directory: {err}"),
            });
            return (prompts, warnings);
        }
    };

    let mut dir_entries: Vec<_> = entries.flatten().collect();
    dir_entries.sort_by_key(|e| e.file_name());

    for entry in dir_entries {
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if file_name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let is_md = Path::new(&file_name)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"));
        if !is_md {
            continue;
        }

        let stem = Path::new(&file_name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&file_name);
        let suggested_slug = normalize_slug(stem);
        let raw_name = match name_prefix {
            Some(prefix) => format!("{prefix}/{file_name}"),
            None => file_name,
        };

        if let Some(prompt) =
            inspect_prompt_file(&path, agent, raw_name, suggested_slug, max_bytes, ctx, managed)
        {
            prompts.push(prompt);
        }
    }

    prompts.sort_by(|a, b| (&a.raw_name, &a.path).cmp(&(&b.raw_name, &b.path)));
    (prompts, warnings)
}

/// Runs full cross-agent discovery across all `adapters` and the shared `~/.agents/skills/` pool.
pub fn discover_all_with_managed(
    adapters: &[Box<dyn AgentAdapter>],
    ctx: &PathContext,
    managed: &ManagedTargetSet,
) -> DiscoveryReport {
    let shared_skills_dir = ctx.shared_skills_dir();
    let (shared_skills, mut diagnostics) =
        scan_skills_dir(&shared_skills_dir, DiscoverySource::SharedSkillsPool, ctx, managed);

    let mut agents: Vec<AgentDiscovery> = adapters
        .iter()
        .map(|adapter| adapter.discover_with_managed(ctx, managed))
        .collect();

    let mut opencode_shadow_slugs: BTreeSet<Slug> = BTreeSet::new();

    // OpenCode implicitly scans `~/.agents/skills/` in addition to `~/.config/opencode/skills/`.
    if let Some(oc) = agents.iter_mut().find(|a| a.agent == AgentId::OpenCode)
        && oc.installed
    {
        // Snapshot explicit local skills before adding implicit entries so two shared skills
        // normalizing to the same slug cannot trigger a false shadow warning.
        let explicit_skills: Vec<DiscoveredSkill> = oc.skills.clone();

        for shared in &shared_skills {
            let Some(shared_slug) = shared.suggested_slug.as_ref() else {
                continue;
            };

            let explicit_match = explicit_skills
                .iter()
                .find(|s| s.suggested_slug.as_ref() == Some(shared_slug));

            if let Some(explicit) = explicit_match {
                opencode_shadow_slugs.insert(shared_slug.clone());
                let detail = if explicit.canonical_dir == shared.canonical_dir {
                    "points to the same ~/.agents/skills/ target (redundant symlink/shadow)"
                } else if explicit.content_hash.is_some()
                    && explicit.content_hash == shared.content_hash
                {
                    "duplicates identical content already visible via ~/.agents/skills/"
                } else {
                    "shadows a different version of the same skill in ~/.agents/skills/"
                };
                diagnostics.push(DiscoveryDiagnostic {
                    kind: DiscoveryDiagnosticKind::OpenCodeSharedShadow,
                    path: explicit.path.clone(),
                    message: format!(
                        "OpenCode already sees skill `{shared_slug}` via ~/.agents/skills/; local entry {detail}"
                    ),
                });
            } else if shared.is_importable() {
                let mut implicit = shared.clone();
                implicit.source = DiscoverySource::Agent(AgentId::OpenCode);
                implicit.presence = SkillPresence::ImplicitSharedPool;
                oc.skills.push(implicit);
                if !oc.discovered_skills.contains(&shared.raw_name) {
                    oc.discovered_skills.push(shared.raw_name.clone());
                }
            }
        }

        oc.skills
            .sort_by(|a, b| (&a.raw_name, &a.path, a.presence).cmp(&(&b.raw_name, &b.path, b.presence)));
        oc.discovered_skills.sort();
        oc.discovered_skills.dedup();
    }

    let skill_groups = build_skill_groups(&shared_skills, &agents, &opencode_shadow_slugs, &mut diagnostics);
    let prompt_groups = build_prompt_groups(&agents, &mut diagnostics);

    diagnostics.sort_by(|a, b| (&a.path, a.kind, &a.message).cmp(&(&b.path, b.kind, &b.message)));
    diagnostics.dedup();

    DiscoveryReport {
        shared_skills_dir,
        shared_skills,
        agents,
        skill_groups,
        prompt_groups,
        diagnostics,
    }
}

fn build_skill_groups(
    shared_skills: &[DiscoveredSkill],
    agents: &[AgentDiscovery],
    opencode_shadow_slugs: &BTreeSet<Slug>,
    diagnostics: &mut Vec<DiscoveryDiagnostic>,
) -> Vec<SkillGroup> {
    let mut by_slug: BTreeMap<Slug, Vec<DiscoveredSkill>> = BTreeMap::new();

    for skill in shared_skills {
        if let Some(slug) = &skill.suggested_slug {
            by_slug.entry(slug.clone()).or_default().push(skill.clone());
        }
    }
    for agent in agents {
        for skill in &agent.skills {
            if let Some(slug) = &skill.suggested_slug {
                by_slug.entry(slug.clone()).or_default().push(skill.clone());
            }
        }
    }

    let mut groups = Vec::with_capacity(by_slug.len());
    for (slug, mut entries) in by_slug {
        entries.sort_by(|a, b| {
            (a.source, a.presence, &a.path).cmp(&(b.source, b.presence, &b.path))
        });

        // Exclude PatchBay-managed entries when checking unmanaged divergence so editing a
        // skill inside PatchBay doesn't make the original unmanaged copy look like a conflict.
        let unmanaged: Vec<&DiscoveredSkill> = entries
            .iter()
            .filter(|e| e.ownership == Ownership::Unmanaged)
            .collect();
        let canonical_set: BTreeSet<PathBuf> = unmanaged
            .iter()
            .filter_map(|e| e.canonical_dir.clone())
            .collect();
        let hash_set: BTreeSet<String> = unmanaged
            .iter()
            .filter_map(|e| e.content_hash.clone())
            .collect();
        let any_missing_hash = unmanaged
            .iter()
            .any(|e| e.canonical_dir.is_some() && e.content_hash.is_none());

        let relation = classify_relation(
            entries.len(),
            canonical_set.len(),
            hash_set.len(),
            any_missing_hash,
        );
        if relation == GroupRelation::Diverged {
            let paths: Vec<String> = canonical_set
                .iter()
                .map(|p| p.display().to_string())
                .collect();
            diagnostics.push(DiscoveryDiagnostic {
                kind: DiscoveryDiagnosticKind::DivergedDuplicate,
                path: canonical_set.iter().next().cloned().unwrap_or_default(),
                message: format!(
                    "skill `{slug}` has diverged content across locations: {}",
                    paths.join(", ")
                ),
            });
        }

        groups.push(SkillGroup {
            opencode_shared_shadow: opencode_shadow_slugs.contains(&slug),
            slug,
            relation,
            canonical_sources: canonical_set.into_iter().collect(),
            entries,
        });
    }

    groups
}

fn build_prompt_groups(
    agents: &[AgentDiscovery],
    diagnostics: &mut Vec<DiscoveryDiagnostic>,
) -> Vec<PromptGroup> {
    let mut by_slug: BTreeMap<Slug, Vec<DiscoveredPrompt>> = BTreeMap::new();

    for agent in agents {
        for prompt in &agent.prompts {
            if let Some(slug) = &prompt.suggested_slug {
                by_slug.entry(slug.clone()).or_default().push(prompt.clone());
            }
        }
    }

    let mut groups = Vec::with_capacity(by_slug.len());
    for (slug, mut entries) in by_slug {
        entries.sort_by(|a, b| (a.agent, &a.path).cmp(&(b.agent, &b.path)));

        let unmanaged: Vec<&DiscoveredPrompt> = entries
            .iter()
            .filter(|e| e.ownership == Ownership::Unmanaged)
            .collect();
        let canonical_set: BTreeSet<PathBuf> = unmanaged
            .iter()
            .filter_map(|e| e.canonical_path.clone())
            .collect();
        let hash_set: BTreeSet<String> = unmanaged
            .iter()
            .filter_map(|e| e.content_hash.clone())
            .collect();
        let any_missing_hash = unmanaged
            .iter()
            .any(|e| e.canonical_path.is_some() && e.content_hash.is_none());

        let relation = classify_relation(
            entries.len(),
            canonical_set.len(),
            hash_set.len(),
            any_missing_hash,
        );
        if relation == GroupRelation::Diverged {
            let paths: Vec<String> = canonical_set
                .iter()
                .map(|p| p.display().to_string())
                .collect();
            diagnostics.push(DiscoveryDiagnostic {
                kind: DiscoveryDiagnosticKind::DivergedDuplicate,
                path: canonical_set.iter().next().cloned().unwrap_or_default(),
                message: format!(
                    "prompt `{slug}` has diverged content across locations: {}",
                    paths.join(", ")
                ),
            });
        }

        groups.push(PromptGroup {
            slug,
            relation,
            entries,
        });
    }

    groups
}

fn classify_relation(
    entry_count: usize,
    unique_canonical_count: usize,
    unique_hash_count: usize,
    any_missing_hash: bool,
) -> GroupRelation {
    if entry_count <= 1 {
        GroupRelation::Unique
    } else if unique_canonical_count <= 1 {
        GroupRelation::SameTarget
    } else if any_missing_hash || unique_hash_count > 1 {
        GroupRelation::Diverged
    } else {
        GroupRelation::IdenticalCopies
    }
}
