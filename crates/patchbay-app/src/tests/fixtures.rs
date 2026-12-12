//! Pure in-memory `AppSnapshot` fixtures for headless view tests (no worker, no filesystem).

use std::path::PathBuf;

use patchbay_core::{AgentId, ResourceKind, Slug, SyncStrategy};
use rune::Runtime;

use super::{VIEWPORT, env};
use crate::snapshot::{
    AgentStatus, AppSnapshot, BackupCard, ConflictRow, DiffKind, DiffPayload, DiffRow, OpClass,
    OpRow, PromptCard, PromptTargets, ReviewModel, SkillCard, SnapshotPhase, TargetState,
    UnmanagedCard, UnmanagedResolution, UnmanagedSteeringFile,
};
use crate::state::State;
use crate::ui;

pub fn slug(s: &str) -> Slug {
    Slug::new(s).unwrap()
}

fn skill(slug_str: &str, name: &str, enabled: [bool; 3]) -> SkillCard {
    SkillCard {
        slug: slug(slug_str),
        name: name.to_owned(),
        description: format!("{name} description"),
        canonical_dir: format!("~/.config/patchbay/skills/{slug_str}/"),
        supporting_files: vec!["references/a.md".to_owned()],
        enabled,
        dirty: [false; 3],
        targets: enabled.map(|on| {
            if on {
                TargetState::Synced
            } else {
                TargetState::Off
            }
        }),
        preview: "---\nname: x\n---".to_owned(),
    }
}

fn unmanaged(slug_str: &str, observed: Vec<AgentId>, resolution: UnmanagedResolution) -> UnmanagedCard {
    let importable = matches!(
        resolution,
        UnmanagedResolution::OneClick | UnmanagedResolution::DivergedChoice { .. }
    );
    UnmanagedCard {
        slug: slug(slug_str),
        name: slug_str.to_owned(),
        description: importable.then(|| format!("{slug_str} description")),
        source_label: "~/.agents/skills".to_owned(),
        observed,
        path: format!("~/.agents/skills/{slug_str}"),
        link_kind: "Direct".to_owned(),
        resolution,
        diagnostics: if importable {
            vec![]
        } else {
            vec!["Missing SKILL.md".to_owned()]
        },
        preview: None,
    }
}

/// Hand-built snapshot for pure view tests (no worker, no filesystem).
pub fn fixture_snapshot() -> AppSnapshot {
    AppSnapshot {
        phase: SnapshotPhase::Loaded,
        store_path: "~/.config/patchbay".to_owned(),
        agents: AgentId::ALL
            .iter()
            .map(|&agent| AgentStatus {
                agent,
                installed: agent != AgentId::Kiro,
                enabled_skills: 1,
                strategy: SyncStrategy::Symlink,
            })
            .collect(),
        skills: vec![
            skill("rust-testing", "Rust Testing Patterns", [true, true, false]),
            skill(
                "release-notes",
                "Release Notes Writer",
                [false, true, false],
            ),
        ],
        unmanaged: vec![
            unmanaged(
                "playwright-cli",
                vec![AgentId::OpenCode],
                UnmanagedResolution::OneClick,
            ),
            unmanaged(
                "broken-helper",
                vec![AgentId::Kiro],
                UnmanagedResolution::NotImportable,
            ),
        ],
        prompts: vec![PromptCard {
            slug: slug("base-rules"),
            title: "Base Coding Rules".to_owned(),
            position: 1,
            bytes: 3420,
            body: "# Base Coding Rules\nKeep it simple.\n".to_owned(),
            raw_markdown: "# Base Coding Rules\nKeep it simple.\n".to_owned(),
            kiro_filename: "patchbay-base-rules.md".to_owned(),
            kiro_rendered: "# Base Coding Rules\nKeep it simple.\n".to_owned(),
            enabled: [true, true, true],
            dirty: [false; 3],
        }],
        prompt_targets: PromptTargets {
            kiro_unmanaged: vec![UnmanagedSteeringFile {
                filename: "team-external.md".to_owned(),
                path: "~/.kiro/steering/team-external.md".to_owned(),
                bytes: 120,
            }],
            ..PromptTargets::default()
        },
        gemini_bytes: 3420,
        gemini_cap: 24_000,
        review: ReviewModel {
            ops: vec![OpRow {
                key: "kiro:x".to_owned(),
                tag: "CREATE SYMLINK",
                class: OpClass::Create,
                agent: AgentId::Kiro,
                resource_kind: ResourceKind::Skill,
                title: "rust-testing".to_owned(),
                path: "~/.kiro/skills/rust-testing".to_owned(),
                note: None,
                additions: 1,
                deletions: 0,
                payload: DiffPayload::Symlink {
                    target: "~/.kiro/skills/rust-testing".to_owned(),
                    old_source: None,
                    new_source: Some("~/.config/patchbay/skills/rust-testing".to_owned()),
                },
            }],
            creates: 1,
            ..ReviewModel::default()
        },
        backups: vec![],
        latest_backup: None,
    }
}

pub fn fixture_runtime() -> Runtime<State> {
    let mut rt = Runtime::new(
        State::new(None, fixture_snapshot()),
        ui::view,
        VIEWPORT,
        env(),
    );
    rt.frame(0.0);
    rt
}

pub fn rich_review_snapshot() -> AppSnapshot {
    let mut snap = fixture_snapshot();
    snap.review = ReviewModel {
        plan_id: 7,
        ops: vec![
            OpRow {
                key: "antigravity:gemini".to_owned(),
                tag: "UPDATE FILE",
                class: OpClass::Update,
                agent: AgentId::Antigravity,
                resource_kind: ResourceKind::Prompt,
                title: "GEMINI.md".to_owned(),
                path: "~/.gemini/config/GEMINI.md".to_owned(),
                note: None,
                additions: 2,
                deletions: 1,
                payload: DiffPayload::File {
                    additions: 2,
                    deletions: 1,
                    rows: vec![
                        DiffRow {
                            kind: DiffKind::Hunk,
                            old_line: None,
                            new_line: None,
                            text: "@@ -1,2 +1,3 @@".to_owned(),
                        },
                        DiffRow {
                            kind: DiffKind::Del,
                            old_line: Some(1),
                            new_line: None,
                            text: "old rule".to_owned(),
                        },
                        DiffRow {
                            kind: DiffKind::Add,
                            old_line: None,
                            new_line: Some(1),
                            text: "new rule".to_owned(),
                        },
                    ],
                },
            },
            OpRow {
                key: "kiro:rust-testing".to_owned(),
                tag: "CREATE SYMLINK",
                class: OpClass::Create,
                agent: AgentId::Kiro,
                resource_kind: ResourceKind::Skill,
                title: "rust-testing".to_owned(),
                path: "~/.kiro/skills/rust-testing".to_owned(),
                note: None,
                additions: 1,
                deletions: 0,
                payload: DiffPayload::Symlink {
                    target: "~/.kiro/skills/rust-testing".to_owned(),
                    old_source: None,
                    new_source: Some("~/.config/patchbay/skills/rust-testing".to_owned()),
                },
            },
        ],
        conflicts: vec![ConflictRow {
            key: "opencode:agents-md".to_owned(),
            agent: AgentId::OpenCode,
            resource_kind: ResourceKind::Prompt,
            title: "AGENTS.md".to_owned(),
            path: "~/.config/opencode/AGENTS.md".to_owned(),
            target_path: PathBuf::from("/tmp/opencode/AGENTS.md"),
            kind_label: "Unmanaged target",
            message: "Unmanaged file exists at target".to_owned(),
            adoptable: true,
            payload: Some(DiffPayload::File {
                additions: 1,
                deletions: 1,
                rows: vec![DiffRow {
                    kind: DiffKind::Add,
                    old_line: None,
                    new_line: Some(1),
                    text: "# Managed".to_owned(),
                }],
            }),
        }],
        warnings: vec!["Antigravity prompt is near 24 KB limit".to_owned()],
        creates: 1,
        updates: 1,
        removes: 0,
        unchanged: 3,
    };
    snap.backups = vec![
        BackupCard {
            snapshot_id: "20261209T180000Z-a1".to_owned(),
            created_at_unix_secs: 1_796_839_200,
            reason: "sync".to_owned(),
            agents: vec![AgentId::Antigravity, AgentId::OpenCode],
            target_count: 3,
        },
        BackupCard {
            snapshot_id: "20261208T120000Z-b2".to_owned(),
            created_at_unix_secs: 1_796_731_200,
            reason: "pre-rollback".to_owned(),
            agents: vec![AgentId::Kiro],
            target_count: 1,
        },
    ];
    snap.latest_backup = Some("20261209T180000Z-a1".to_owned());
    snap
}
