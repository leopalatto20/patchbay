use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use similar::{ChangeTag, TextDiff};

/// Line change classification within a unified diff hunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    Context,
    Insert,
    Delete,
}

/// A single line inside a [`DiffHunk`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub text: String,
}

/// A single unified diff hunk with 1-based line ranges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffHunk {
    pub old_start: usize,
    pub old_len: usize,
    pub new_start: usize,
    pub new_len: usize,
    pub lines: Vec<DiffLine>,
}

/// Structured unified diff for a text file target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiff {
    pub path: PathBuf,
    pub old_label: String,
    pub new_label: String,
    pub hunks: Vec<DiffHunk>,
    pub unified_text: String,
    pub additions: usize,
    pub deletions: usize,
}

/// Preview diff for any sync target (file, symlink, or copied skill directory).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetDiff {
    File(FileDiff),
    Symlink {
        path: PathBuf,
        old_target: Option<PathBuf>,
        new_target: Option<PathBuf>,
    },
    DirCopy {
        path: PathBuf,
        added_files: Vec<PathBuf>,
        removed_files: Vec<PathBuf>,
        modified_files: Vec<PathBuf>,
        skill_md_diff: Option<FileDiff>,
    },
    Summary {
        path: PathBuf,
        description: String,
    },
}

/// Computes a deterministic unified diff between `old_text` and `new_text` (3 lines of context).
pub fn compute_file_diff(path: &Path, old_text: Option<&str>, new_text: Option<&str>) -> FileDiff {
    let old_str = old_text.unwrap_or("");
    let new_str = new_text.unwrap_or("");
    let path_display = path.display();
    let old_label = if old_text.is_some() {
        format!("a/{path_display}")
    } else {
        "/dev/null".to_owned()
    };
    let new_label = if new_text.is_some() {
        format!("b/{path_display}")
    } else {
        "/dev/null".to_owned()
    };

    let diff = TextDiff::from_lines(old_str, new_str);
    let unified_text = diff
        .unified_diff()
        .context_radius(3)
        .header(&old_label, &new_label)
        .to_string();

    let mut hunks = Vec::new();
    let mut additions = 0usize;
    let mut deletions = 0usize;

    for group in diff.grouped_ops(3) {
        let mut old_start = usize::MAX;
        let mut old_end = 0usize;
        let mut new_start = usize::MAX;
        let mut new_end = 0usize;
        let mut lines = Vec::new();

        for op in &group {
            let old_r = op.old_range();
            let new_r = op.new_range();
            old_start = old_start.min(old_r.start);
            old_end = old_end.max(old_r.end);
            new_start = new_start.min(new_r.start);
            new_end = new_end.max(new_r.end);

            for change in diff.iter_changes(op) {
                let kind = match change.tag() {
                    ChangeTag::Equal => DiffLineKind::Context,
                    ChangeTag::Insert => {
                        additions += 1;
                        DiffLineKind::Insert
                    }
                    ChangeTag::Delete => {
                        deletions += 1;
                        DiffLineKind::Delete
                    }
                };
                lines.push(DiffLine {
                    kind,
                    text: change.value().to_owned(),
                });
            }
        }

        let old_len = old_end.saturating_sub(old_start);
        let new_len = new_end.saturating_sub(new_start);
        hunks.push(DiffHunk {
            old_start: if old_len == 0 { old_start } else { old_start + 1 },
            old_len,
            new_start: if new_len == 0 { new_start } else { new_start + 1 },
            new_len,
            lines,
        });
    }

    FileDiff {
        path: path.to_path_buf(),
        old_label,
        new_label,
        hunks,
        unified_text,
        additions,
        deletions,
    }
}

/// Computes a deterministic preview diff between two skill directories (either side may be `None`).
pub fn compute_dir_diff(
    target_path: &Path,
    old_dir: Option<&Path>,
    new_dir: Option<&Path>,
) -> TargetDiff {
    let old_files = old_dir.map(collect_file_hashes).unwrap_or_default();
    let new_files = new_dir.map(collect_file_hashes).unwrap_or_default();

    let mut added_files = Vec::new();
    let mut removed_files = Vec::new();
    let mut modified_files = Vec::new();

    for (rel, new_hash) in &new_files {
        match old_files.get(rel) {
            None => added_files.push(rel.clone()),
            Some(old_hash) if old_hash != new_hash => modified_files.push(rel.clone()),
            Some(_) => {}
        }
    }
    for rel in old_files.keys() {
        if !new_files.contains_key(rel) {
            removed_files.push(rel.clone());
        }
    }

    let old_skill_md = old_dir.and_then(|d| fs::read_to_string(d.join("SKILL.md")).ok());
    let new_skill_md = new_dir.and_then(|d| fs::read_to_string(d.join("SKILL.md")).ok());
    let skill_md_diff = if old_skill_md != new_skill_md {
        Some(compute_file_diff(
            &target_path.join("SKILL.md"),
            old_skill_md.as_deref(),
            new_skill_md.as_deref(),
        ))
    } else {
        None
    };

    TargetDiff::DirCopy {
        path: target_path.to_path_buf(),
        added_files,
        removed_files,
        modified_files,
        skill_md_diff,
    }
}

fn collect_file_hashes(root: &Path) -> BTreeMap<PathBuf, String> {
    let mut out = BTreeMap::new();
    let _ = walk_regular_files(root, Path::new(""), &mut out);
    out
}

fn walk_regular_files(
    root: &Path,
    rel_prefix: &Path,
    out: &mut BTreeMap<PathBuf, String>,
) -> std::io::Result<()> {
    let current = if rel_prefix.as_os_str().is_empty() {
        root.to_path_buf()
    } else {
        root.join(rel_prefix)
    };
    let mut entries: Vec<_> = fs::read_dir(&current)?.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let name = entry.file_name();
        if name == ".DS_Store" {
            continue;
        }
        let rel = rel_prefix.join(&name);
        let abs = entry.path();
        let meta = fs::symlink_metadata(&abs)?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            walk_regular_files(root, &rel, out)?;
        } else if meta.is_file() {
            let bytes = fs::read(&abs)?;
            out.insert(rel, blake3::hash(&bytes).to_hex().to_string());
        }
    }
    Ok(())
}
