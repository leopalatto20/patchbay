use std::collections::BTreeSet;
use std::path::PathBuf;

use patchbay_core::{AgentId, Slug};
use serde::{Deserialize, Serialize};

use crate::adapters::PromptTarget;
use crate::fs_inspect::{EntryLinkKind, Ownership};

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

/// Explicit importability classification for a discovered skill or prompt entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Importability {
    /// Valid slug, resolved target, readable content, and no blocking issues.
    Ready,
    /// Valid content, but behind an external symlink (requires `include_external_symlinks`).
    ExternalSymlink,
    /// Missing slug, broken/cyclic symlink, nested symlinks, invalid frontmatter, or read error.
    Blocked,
}

impl Importability {
    pub fn allows_import(self, include_external_symlinks: bool) -> bool {
        match self {
            Importability::Ready => true,
            Importability::ExternalSymlink => include_external_symlinks,
            Importability::Blocked => false,
        }
    }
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

    /// Classifies whether this skill can be imported directly, only with external symlinks
    /// allowed, or is blocked by validation/symlink issues.
    pub fn importability(&self) -> Importability {
        let valid = self.suggested_slug.is_some()
            && self.canonical_dir.is_some()
            && self.content_hash.is_some()
            && self.parsed_name.is_some()
            && !self.has_nested_symlinks
            && !self.link_kind.is_broken_or_cyclic();
        if !valid {
            Importability::Blocked
        } else if self.is_external_symlink() {
            Importability::ExternalSymlink
        } else {
            Importability::Ready
        }
    }

    /// True if this skill has a valid slug, resolved directory, valid `SKILL.md` frontmatter,
    /// and no nested symlinks that would cause `PatchbayStore::create_skill_from_dir` to reject it.
    pub fn is_importable(&self) -> bool {
        self.importability() != Importability::Blocked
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

    /// Classifies whether this prompt can be imported directly, only with external symlinks
    /// allowed, or is blocked by validation/symlink/read issues.
    pub fn importability(&self) -> Importability {
        let valid = self.suggested_slug.is_some()
            && self.canonical_path.is_some()
            && self.content_hash.is_some()
            && !self.link_kind.is_broken_or_cyclic()
            && !self.diagnostics.iter().any(|d| {
                matches!(
                    d.kind,
                    DiscoveryDiagnosticKind::InvalidFrontmatter | DiscoveryDiagnosticKind::IoError
                )
            });
        if !valid {
            Importability::Blocked
        } else if self.is_external_symlink() {
            Importability::ExternalSymlink
        } else {
            Importability::Ready
        }
    }

    /// True if this prompt has a valid slug, readable file, and no fatal parse/link errors.
    pub fn is_importable(&self) -> bool {
        self.importability() != Importability::Blocked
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
