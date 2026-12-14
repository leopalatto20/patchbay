use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use patchbay_core::{
    AgentId, PathContext, Slug, hash_dir_tree, normalize_slug, parse_prompt_md, parse_skill_md,
};

use crate::discovery::types::{
    DiscoveredPrompt, DiscoveredSkill, DiscoveryDiagnostic, DiscoveryDiagnosticKind,
    DiscoverySource, SkillPresence,
};
use crate::fs_inspect::{EntryLinkKind, ManagedTargetSet, Ownership, inspect_path};

/// Immutable filesystem context threaded through read-only discovery scans.
#[derive(Clone, Copy)]
pub(crate) struct ScanCtx<'a> {
    pub ctx: &'a PathContext,
    pub managed: &'a ManagedTargetSet,
}

impl<'a> ScanCtx<'a> {
    pub(crate) fn new(ctx: &'a PathContext, managed: &'a ManagedTargetSet) -> Self {
        Self { ctx, managed }
    }
}

/// Scans a single `skills/` directory (agent or shared pool) without mutating anything.
pub(crate) fn scan_skills_dir(
    skills_dir: &Path,
    source: DiscoverySource,
    scan: ScanCtx<'_>,
) -> (Vec<DiscoveredSkill>, Vec<DiscoveryDiagnostic>) {
    let mut skills = Vec::new();
    let mut warnings = Vec::new();

    let Some(dir_entries) = read_visible_entries_sorted(skills_dir, "skills", &mut warnings) else {
        return (skills, warnings);
    };

    for (raw_name, path) in dir_entries {
        if let Some(skill) = inspect_skill_entry(&path, raw_name, source, scan) {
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
    scan: ScanCtx<'_>,
) -> Option<DiscoveredSkill> {
    let inspected = match inspect_path(path, scan.ctx, scan.managed) {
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
    if !inspected.is_dir() && !inspected.link_kind.is_symlink() {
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

    if push_link_diagnostics(path, &inspected.link_kind, "symlink", &mut diagnostics) {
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

    if !inspected.is_dir() {
        // Symlink that points to a regular file rather than a skill directory.
        return None;
    }

    let resolved_dir = inspected
        .canonical_path
        .clone()
        .unwrap_or_else(|| path.to_path_buf());

    let (content_hash, has_nested_symlinks) = match hash_dir_tree(&resolved_dir) {
        Ok((hash, nested_symlinks)) => {
            for rel in &nested_symlinks {
                diagnostics.push(DiscoveryDiagnostic {
                    kind: DiscoveryDiagnosticKind::NestedSymlink,
                    path: resolved_dir.join(rel),
                    message: format!(
                        "nested symlink `{}` inside skill directory cannot be imported safely",
                        rel.display()
                    ),
                });
            }
            (Some(hash), !nested_symlinks.is_empty())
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
            // Already flagged as a nested symlink by hash_dir_tree.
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
    scan: ScanCtx<'_>,
) -> Option<DiscoveredPrompt> {
    let inspected = match inspect_path(path, scan.ctx, scan.managed) {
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

    if push_link_diagnostics(path, &inspected.link_kind, "prompt symlink", &mut diagnostics) {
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

    if !inspected.is_file() {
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
    scan: ScanCtx<'_>,
) -> (Vec<DiscoveredPrompt>, Vec<DiscoveryDiagnostic>) {
    let mut prompts = Vec::new();
    let mut warnings = Vec::new();

    let Some(dir_entries) = read_visible_entries_sorted(dir, "prompts", &mut warnings) else {
        return (prompts, warnings);
    };

    for (file_name, path) in dir_entries {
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
            inspect_prompt_file(&path, agent, raw_name, suggested_slug, max_bytes, scan)
        {
            prompts.push(prompt);
        }
    }

    prompts.sort_by(|a, b| (&a.raw_name, &a.path).cmp(&(&b.raw_name, &b.path)));
    (prompts, warnings)
}

/// Appends symlink diagnostics for `link_kind`. Returns `true` if the link is broken or cyclic
/// (so callers should short-circuit before attempting to read the target).
fn push_link_diagnostics(
    path: &Path,
    link_kind: &EntryLinkKind,
    noun: &str,
    diagnostics: &mut Vec<DiscoveryDiagnostic>,
) -> bool {
    match link_kind {
        EntryLinkKind::BrokenSymlink { link_target } => {
            diagnostics.push(DiscoveryDiagnostic {
                kind: DiscoveryDiagnosticKind::BrokenSymlink,
                path: path.to_path_buf(),
                message: format!(
                    "broken {noun} pointing to missing target `{}`",
                    link_target.display()
                ),
            });
            true
        }
        EntryLinkKind::CyclicSymlink { link_target } => {
            diagnostics.push(DiscoveryDiagnostic {
                kind: DiscoveryDiagnosticKind::CyclicSymlink,
                path: path.to_path_buf(),
                message: format!(
                    "cyclic {noun} detected starting at `{}`",
                    link_target.display()
                ),
            });
            true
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
            false
        }
        EntryLinkKind::Direct
        | EntryLinkKind::SymlinkToPatchbay { .. }
        | EntryLinkKind::SymlinkToSharedPool { .. } => false,
    }
}

fn read_visible_entries_sorted(
    dir: &Path,
    kind_label: &str,
    warnings: &mut Vec<DiscoveryDiagnostic>,
) -> Option<Vec<(String, PathBuf)>> {
    let entries = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return None,
        Err(err) => {
            warnings.push(DiscoveryDiagnostic {
                kind: DiscoveryDiagnosticKind::IoError,
                path: dir.to_path_buf(),
                message: format!("failed to read {kind_label} directory: {err}"),
            });
            return None;
        }
    };

    let mut dir_entries: Vec<_> = entries.flatten().collect();
    dir_entries.sort_by_key(|e| e.file_name());

    let visible = dir_entries
        .into_iter()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                None
            } else {
                Some((name, entry.path()))
            }
        })
        .collect();
    Some(visible)
}
