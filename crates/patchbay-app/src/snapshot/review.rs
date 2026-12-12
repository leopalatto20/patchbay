use std::path::Path;

use patchbay_core::{
    AgentId, ConflictKind, DiffLineKind, FileDiff, PathContext, Slug, StoreSnapshot, SyncOpKind,
    SyncOpOrigin, SyncPlan, TargetDiff,
};

use crate::snapshot::build::tilde;
use crate::snapshot::{ConflictRow, DiffKind, DiffPayload, DiffRow, OpClass, OpRow, ReviewModel};

const DIFF_MAX_LINES: usize = 80;

pub(super) fn review_model(
    ctx: &PathContext,
    store: &StoreSnapshot,
    plan: &SyncPlan,
    plan_id: u64,
) -> ReviewModel {
    let mut model = ReviewModel {
        plan_id,
        unchanged: plan.unchanged_count,
        ..ReviewModel::default()
    };
    for op in &plan.ops {
        let class = op_class(&op.kind);
        match class {
            OpClass::Create => model.creates += 1,
            OpClass::Update => model.updates += 1,
            OpClass::Remove => model.removes += 1,
        }
        let note = match op.origin {
            SyncOpOrigin::AdoptUnmanaged => Some("adopts existing"),
            SyncOpOrigin::OverwriteDrift => Some("drifted"),
            SyncOpOrigin::Normal => None,
        };
        let (payload, additions, deletions) = diff_payload(ctx, &op.diff);
        model.ops.push(OpRow {
            key: row_key(ctx, op.agent, &op.target_path),
            tag: op_tag(&op.kind),
            class,
            agent: op.agent,
            resource_kind: op.resource_kind,
            title: target_title(op.slug.as_ref(), &op.target_path),
            path: tilde(ctx, &op.target_path),
            note,
            additions,
            deletions,
            payload,
        });
    }
    for conflict in &plan.conflicts {
        let kind_label = match conflict.kind {
            ConflictKind::UnmanagedExists => "Unmanaged target",
            ConflictKind::ManagedDrift => "External drift",
            ConflictKind::UnexpectedEntryKind => "Unexpected entry",
        };
        let payload = conflict.diff.as_ref().map(|diff| diff_payload(ctx, diff).0);
        model.conflicts.push(ConflictRow {
            key: row_key(ctx, conflict.agent, &conflict.target_path),
            agent: conflict.agent,
            resource_kind: conflict.resource_kind,
            title: target_title(conflict.slug.as_ref(), &conflict.target_path),
            path: tilde(ctx, &conflict.target_path),
            target_path: conflict.target_path.clone(),
            kind_label,
            message: conflict.message.clone(),
            adoptable: conflict.kind == ConflictKind::UnmanagedExists,
            payload,
        });
    }
    model.warnings = plan.warnings.iter().map(|w| w.message.clone()).collect();
    model
        .warnings
        .extend(store.diagnostics.iter().map(|d| d.message.clone()));
    model
}

pub(super) fn op_class(kind: &SyncOpKind) -> OpClass {
    match kind {
        SyncOpKind::CreateFile { .. }
        | SyncOpKind::CreateSymlink { .. }
        | SyncOpKind::CreateDirCopy { .. } => OpClass::Create,
        SyncOpKind::RemoveFile { .. }
        | SyncOpKind::RemoveSymlink { .. }
        | SyncOpKind::RemoveDirCopy { .. } => OpClass::Remove,
        SyncOpKind::UpdateFile { .. }
        | SyncOpKind::UpdateSymlink { .. }
        | SyncOpKind::UpdateDirCopy { .. }
        | SyncOpKind::ReplaceEntry { .. } => OpClass::Update,
    }
}

fn op_tag(kind: &SyncOpKind) -> &'static str {
    match kind {
        SyncOpKind::CreateFile { .. } => "CREATE FILE",
        SyncOpKind::UpdateFile { .. } => "UPDATE FILE",
        SyncOpKind::RemoveFile { .. } => "REMOVE FILE",
        SyncOpKind::CreateSymlink { .. } => "CREATE SYMLINK",
        SyncOpKind::UpdateSymlink { .. } => "UPDATE SYMLINK",
        SyncOpKind::RemoveSymlink { .. } => "REMOVE SYMLINK",
        SyncOpKind::CreateDirCopy { .. } => "CREATE COPY",
        SyncOpKind::UpdateDirCopy { .. } => "UPDATE COPY",
        SyncOpKind::RemoveDirCopy { .. } => "REMOVE COPY",
        SyncOpKind::ReplaceEntry { .. } => "REPLACE",
    }
}

fn target_title(slug: Option<&Slug>, path: &Path) -> String {
    if let Some(slug) = slug {
        return slug.as_str().to_owned();
    }
    path.file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Stable element key for a target row (no `/`, which Rune reads as a key path separator).
fn row_key(ctx: &PathContext, agent: AgentId, path: &Path) -> String {
    format!("{}:{}", agent.as_str(), tilde(ctx, path).replace('/', "_"))
}

fn diff_payload(ctx: &PathContext, diff: &TargetDiff) -> (DiffPayload, usize, usize) {
    match diff {
        TargetDiff::File(file) => {
            let mut rows = Vec::new();
            push_file_diff(&mut rows, file);
            truncate_diff_rows(&mut rows);
            (
                DiffPayload::File {
                    additions: file.additions,
                    deletions: file.deletions,
                    rows,
                },
                file.additions,
                file.deletions,
            )
        }
        TargetDiff::Symlink {
            path,
            old_target,
            new_target,
        } => {
            let additions = usize::from(new_target.is_some());
            let deletions = usize::from(old_target.is_some());
            (
                DiffPayload::Symlink {
                    target: tilde(ctx, path),
                    old_source: old_target.as_deref().map(|p| tilde(ctx, p)),
                    new_source: new_target.as_deref().map(|p| tilde(ctx, p)),
                },
                additions,
                deletions,
            )
        }
        TargetDiff::DirCopy {
            path,
            added_files,
            removed_files,
            modified_files,
            skill_md_diff,
        } => {
            let mut skill_md_rows = Vec::new();
            let (skill_md_additions, skill_md_deletions) = match skill_md_diff {
                Some(file) => {
                    push_file_diff(&mut skill_md_rows, file);
                    truncate_diff_rows(&mut skill_md_rows);
                    (file.additions, file.deletions)
                }
                None => (0, 0),
            };
            let additions = added_files.len() + skill_md_additions;
            let deletions = removed_files.len() + skill_md_deletions;
            (
                DiffPayload::DirCopy {
                    target: tilde(ctx, path),
                    added_files: added_files
                        .iter()
                        .map(|f| f.display().to_string())
                        .collect(),
                    removed_files: removed_files
                        .iter()
                        .map(|f| f.display().to_string())
                        .collect(),
                    modified_files: modified_files
                        .iter()
                        .map(|f| f.display().to_string())
                        .collect(),
                    skill_md_additions,
                    skill_md_deletions,
                    skill_md_rows,
                },
                additions,
                deletions,
            )
        }
        TargetDiff::Summary { description, .. } => {
            (DiffPayload::Summary(description.clone()), 0, 0)
        }
    }
}

fn truncate_diff_rows(rows: &mut Vec<DiffRow>) {
    if rows.len() > DIFF_MAX_LINES {
        let hidden = rows.len() - DIFF_MAX_LINES;
        rows.truncate(DIFF_MAX_LINES);
        rows.push(DiffRow {
            kind: DiffKind::Meta,
            old_line: None,
            new_line: None,
            text: format!("… {hidden} more line(s)"),
        });
    }
}

fn push_file_diff(rows: &mut Vec<DiffRow>, file: &FileDiff) {
    for hunk in &file.hunks {
        rows.push(DiffRow {
            kind: DiffKind::Hunk,
            old_line: None,
            new_line: None,
            text: format!(
                "@@ -{},{} +{},{} @@",
                hunk.old_start, hunk.old_len, hunk.new_start, hunk.new_len
            ),
        });
        let mut old_ln = hunk.old_start;
        let mut new_ln = hunk.new_start;
        for line in &hunk.lines {
            let text = line.text.trim_end_matches('\n').to_owned();
            match line.kind {
                DiffLineKind::Insert => {
                    rows.push(DiffRow {
                        kind: DiffKind::Add,
                        old_line: None,
                        new_line: Some(new_ln),
                        text,
                    });
                    new_ln += 1;
                }
                DiffLineKind::Delete => {
                    rows.push(DiffRow {
                        kind: DiffKind::Del,
                        old_line: Some(old_ln),
                        new_line: None,
                        text,
                    });
                    old_ln += 1;
                }
                DiffLineKind::Context => {
                    rows.push(DiffRow {
                        kind: DiffKind::Context,
                        old_line: Some(old_ln),
                        new_line: Some(new_ln),
                        text,
                    });
                    old_ln += 1;
                    new_ln += 1;
                }
            }
        }
    }
}
