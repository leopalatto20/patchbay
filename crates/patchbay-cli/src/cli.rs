use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use clap::{Args, Parser, Subcommand, ValueEnum};
use patchbay_adapters::{ImportConflictPolicy, ImportEnablement, ImportOptions};
use patchbay_core::{AgentId, PathContext, PlanOptions, RollbackOptions};

#[derive(Debug, Parser)]
#[command(
    name = "patchbay",
    version,
    about = "PatchBay CLI — manage coding agent skills and global system prompts"
)]
pub struct Cli {
    /// Override the home directory instead of reading $HOME.
    #[arg(long, global = true, value_name = "PATH")]
    pub home: Option<PathBuf>,

    /// Override PatchBay's canonical store directory (defaults to <home>/.config/patchbay).
    #[arg(long, global = true, value_name = "PATH")]
    pub store: Option<PathBuf>,

    /// Subcommand to run (defaults to `discover` when omitted).
    #[command(subcommand)]
    pub command: Option<Command>,
}

impl Cli {
    pub fn resolve_path_context(&self) -> Result<PathContext, String> {
        let mut ctx = match &self.home {
            Some(home) => PathContext::from_home(make_absolute(home, "--home")?),
            None => PathContext::system_default().ok_or_else(|| {
                "could not determine HOME directory (pass --home <PATH>)".to_owned()
            })?,
        };
        if let Some(store) = &self.store {
            ctx.patchbay_dir = make_absolute(store, "--store")?;
        }
        Ok(ctx)
    }

    pub fn rollback_hint_prefix(&self) -> String {
        let mut parts = vec!["patchbay".to_owned()];
        if let Some(home) = &self.home {
            parts.push(format!("--home {}", shell_quote_path(home)));
        }
        if let Some(store) = &self.store {
            parts.push(format!("--store {}", shell_quote_path(store)));
        }
        parts.join(" ")
    }
}

fn shell_quote_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let needs_quotes = raw.is_empty()
        || raw.bytes().any(|b| {
            !(b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-' | b'+' | b':'))
        });
    if needs_quotes {
        format!("'{}'", raw.replace('\'', "'\\''"))
    } else {
        raw.into_owned()
    }
}

fn make_absolute(path: &Path, flag: &str) -> Result<PathBuf, String> {
    std::path::absolute(path)
        .map_err(|err| format!("failed to resolve {flag} path `{}`: {err}", path.display()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum AgentArg {
    #[value(name = "antigravity")]
    Antigravity,
    #[value(name = "opencode")]
    OpenCode,
    #[value(name = "kiro")]
    Kiro,
}

impl From<AgentArg> for AgentId {
    fn from(arg: AgentArg) -> Self {
        match arg {
            AgentArg::Antigravity => AgentId::Antigravity,
            AgentArg::OpenCode => AgentId::OpenCode,
            AgentArg::Kiro => AgentId::Kiro,
        }
    }
}

pub fn agents_to_set(agents: &[AgentArg]) -> BTreeSet<AgentId> {
    agents.iter().copied().map(AgentId::from).collect()
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Read-only scan of Antigravity, OpenCode, Kiro, and ~/.agents/skills/.
    Discover,

    /// Show detected agents, managed vs. unmanaged skills/prompts, pending syncs, and drift.
    Status(StatusArgs),

    /// Copy discovered skills and global prompts into PatchBay's canonical store.
    Import(ImportArgs),

    /// Preview exact pending file and symlink changes without touching disk.
    Diff(DiffArgs),

    /// Apply planned changes to agent directories with automatic pre-sync backups.
    Sync(SyncArgs),

    /// List retained sync backups or restore a previous snapshot.
    Rollback(RollbackArgs),
}

#[derive(Debug, Args)]
pub struct StatusArgs {
    /// Limit status output to specific agent(s) (repeatable).
    #[arg(long = "agent", value_enum)]
    pub agents: Vec<AgentArg>,
}

#[derive(Debug, Args)]
#[allow(clippy::struct_excessive_bools)] // Clap CLI flags parsed independently into ImportOptions
pub struct ImportArgs {
    /// Show discovery report without writing to the canonical store.
    #[arg(long)]
    pub dry_run: bool,

    /// Replace existing canonical entries in the store (with backup).
    #[arg(long, conflicts_with = "fail_on_conflict")]
    pub replace: bool,

    /// Abort if a discovered slug already exists in the store.
    #[arg(long, conflicts_with = "replace")]
    pub fail_on_conflict: bool,

    /// Import items disabled for all agents instead of enabled for detected agents.
    #[arg(long)]
    pub disabled: bool,

    /// Also import unmanaged external symlinks (skipped by default).
    #[arg(long)]
    pub include_external_symlinks: bool,
}

impl ImportArgs {
    pub fn to_import_options(&self) -> ImportOptions {
        let mut options = ImportOptions::default();
        if self.replace {
            options.on_conflict = ImportConflictPolicy::Replace;
        } else if self.fail_on_conflict {
            options.on_conflict = ImportConflictPolicy::Fail;
        }
        if self.disabled {
            options.enablement = ImportEnablement::Disabled;
        }
        options.include_external_symlinks = self.include_external_symlinks;
        options
    }
}

#[derive(Debug, Args)]
pub struct PlanArgs {
    /// Limit operation to specific agent(s) (repeatable).
    #[arg(long = "agent", value_enum)]
    pub agents: Vec<AgentArg>,

    /// Approve adopting unmanaged collisions at target paths (backed up before overwrite).
    #[arg(long)]
    pub adopt: bool,

    /// Approve overwriting or removing drifted managed targets (backed up before overwrite).
    #[arg(long)]
    pub force: bool,
}

impl PlanArgs {
    pub fn to_plan_options(&self) -> PlanOptions {
        PlanOptions {
            agents: agents_to_set(&self.agents),
            adopt_all_unmanaged: self.adopt,
            allow_drift: self.force,
            ..PlanOptions::default()
        }
    }
}

#[derive(Debug, Args)]
pub struct DiffArgs {
    #[command(flatten)]
    pub plan: PlanArgs,
}

impl DiffArgs {
    pub fn to_plan_options(&self) -> PlanOptions {
        self.plan.to_plan_options()
    }
}

#[derive(Debug, Args)]
pub struct SyncArgs {
    #[command(flatten)]
    pub plan: PlanArgs,

    /// Compute and print the sync plan without modifying disk or creating backups.
    #[arg(long)]
    pub dry_run: bool,
}

impl SyncArgs {
    pub fn to_plan_options(&self) -> PlanOptions {
        self.plan.to_plan_options()
    }
}

#[derive(Debug, Args)]
pub struct RollbackArgs {
    /// List retained sync backup snapshots (newest first) without modifying disk.
    #[arg(
        long,
        conflicts_with_all = ["snapshot_id", "force", "no_safety_backup"]
    )]
    pub list: bool,

    /// Snapshot ID to restore (defaults to the newest retained backup, including pre-rollback safety snapshots).
    #[arg(value_name = "SNAPSHOT_ID")]
    pub snapshot_id: Option<String>,

    /// Overwrite targets even if they were modified externally after the snapshot.
    #[arg(long)]
    pub force: bool,

    /// Skip creating a safety snapshot of current state before rolling back.
    #[arg(long)]
    pub no_safety_backup: bool,
}

impl RollbackArgs {
    pub fn to_rollback_options(&self) -> RollbackOptions {
        RollbackOptions {
            force: self.force,
            create_safety_snapshot: !self.no_safety_backup,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_quote_path_handles_safe_and_special_chars() {
        assert_eq!(shell_quote_path(Path::new("/tmp/home")), "/tmp/home");
        assert_eq!(
            shell_quote_path(Path::new("/tmp/my home")),
            "'/tmp/my home'"
        );
        assert_eq!(
            shell_quote_path(Path::new("/tmp/o'brien")),
            "'/tmp/o'\\''brien'"
        );
        assert_eq!(shell_quote_path(Path::new("")), "''");
    }
}
