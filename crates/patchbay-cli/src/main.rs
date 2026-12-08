use std::env;
use std::process;

use patchbay_adapters::{
    DiscoveryReport, DiscoverySource, EntryLinkKind, GroupRelation, ImportConflictPolicy,
    ImportEnablement, ImportOptions, ImportSkipReason, Ownership, SkillPresence, discover_all,
    import_discovered,
};
use patchbay_core::{PathContext, PatchbayStore};

fn main() {
    let Some(ctx) = PathContext::system_default() else {
        eprintln!("error: could not determine HOME directory");
        process::exit(1);
    };

    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("discover") => {
            let report = discover_all(&ctx);
            print_discovery_report(&ctx, &report);
        }
        Some("import") => {
            let mut options = ImportOptions::default();
            let mut dry_run = false;

            for flag in args.iter().skip(1) {
                match flag.as_str() {
                    "--dry-run" => dry_run = true,
                    "--replace" => options.on_conflict = ImportConflictPolicy::Replace,
                    "--fail-on-conflict" => options.on_conflict = ImportConflictPolicy::Fail,
                    "--disabled" => options.enablement = ImportEnablement::Disabled,
                    "--include-external-symlinks" => options.include_external_symlinks = true,
                    "--help" | "-h" => {
                        print_usage();
                        return;
                    }
                    other => {
                        eprintln!("error: unknown flag `{other}`");
                        print_usage();
                        process::exit(2);
                    }
                }
            }

            let report = discover_all(&ctx);
            if dry_run {
                print_discovery_report(&ctx, &report);
                println!("Dry run: no files were written to {}", ctx.patchbay_dir.display());
                return;
            }

            let store = PatchbayStore::new(&ctx);
            match import_discovered(&store, &report, &options) {
                Ok(result) => {
                    println!("Import complete (store: {})", ctx.patchbay_dir.display());
                    println!("  Imported: {}", result.imported.len());
                    for item in &result.imported {
                        let agents: Vec<&str> =
                            item.enabled_agents.iter().map(|a| a.as_str()).collect();
                        let enabled_str = if agents.is_empty() {
                            "disabled".to_owned()
                        } else {
                            format!("enabled for [{}]", agents.join(", "))
                        };
                        let action = if item.replaced_existing {
                            "replaced"
                        } else {
                            "imported"
                        };
                        println!(
                            "    - {} `{}` ({action}, {enabled_str}) from {}",
                            item.kind,
                            item.slug,
                            item.source_path.display()
                        );
                    }
                    if !result.skipped.is_empty() {
                        println!("  Skipped:  {}", result.skipped.len());
                        for item in &result.skipped {
                            let slug = item
                                .slug
                                .as_ref()
                                .map(|s| s.as_str())
                                .unwrap_or("<no-slug>");
                            println!(
                                "    - {} `{slug}` ({}) at {}",
                                item.kind,
                                format_skip_reason(&item.reason),
                                item.source_path.display()
                            );
                        }
                    }
                }
                Err(err) => {
                    eprintln!("error: import failed: {err}");
                    process::exit(1);
                }
            }
        }
        Some("--help") | Some("-h") | Some("help") => {
            print_usage();
        }
        Some(other) => {
            eprintln!("error: unknown subcommand `{other}`");
            print_usage();
            process::exit(2);
        }
    }
}

fn print_usage() {
    println!("Usage: patchbay-cli [discover | import [OPTIONS]]");
    println!();
    println!("Subcommands:");
    println!("  discover    Read-only scan of Antigravity, OpenCode, Kiro, and ~/.agents/skills/");
    println!("  import      Copy discovered skills and prompts into PatchBay's canonical store");
    println!();
    println!("Import options:");
    println!("  --dry-run                    Show discovery report without writing to store");
    println!("  --replace                    Replace existing canonical entries (with backup)");
    println!("  --fail-on-conflict           Abort if a slug already exists in the store");
    println!("  --disabled                   Import disabled for all agents");
    println!("  --include-external-symlinks  Also import unmanaged external symlinks");
}

fn print_discovery_report(ctx: &PathContext, report: &DiscoveryReport) {
    println!("PatchBay discovery (read-only)");
    println!("  Store:         {}", ctx.patchbay_dir.display());
    println!(
        "  Shared skills: {} ({} found)",
        report.shared_skills_dir.display(),
        report.shared_skills.len()
    );
    for skill in &report.shared_skills {
        println!(
            "    - {} [{}] ({})",
            skill.raw_name,
            format_ownership(skill.ownership),
            format_link_kind(&skill.link_kind)
        );
        for diag in &skill.diagnostics {
            println!("      ! [{:?}] {}", diag.kind, diag.message);
        }
    }
    println!();

    for agent in &report.agents {
        let status = if agent.installed {
            "detected"
        } else {
            "not found"
        };
        println!("{} [{}]", agent.agent.display_name(), status);
        println!("  config: {}", agent.config_root.display());
        println!(
            "  skills: {} ({} visible)",
            agent.skills_dir.display(),
            agent.skills.len()
        );
        for skill in &agent.skills {
            let presence = match skill.presence {
                SkillPresence::Explicit => "explicit",
                SkillPresence::ImplicitSharedPool => "implicit via ~/.agents/skills/",
            };
            println!(
                "    - {} [{}] ({}, {presence})",
                skill.raw_name,
                format_ownership(skill.ownership),
                format_link_kind(&skill.link_kind)
            );
            for diag in &skill.diagnostics {
                println!("      ! [{:?}] {}", diag.kind, diag.message);
            }
        }
        println!("  prompts: {} found", agent.prompts.len());
        for prompt in &agent.prompts {
            let slug = prompt
                .suggested_slug
                .as_ref()
                .map(|s| s.as_str())
                .unwrap_or("<invalid-slug>");
            let size = prompt
                .byte_len
                .map(|b| format!("{b} B"))
                .unwrap_or_else(|| "?".to_owned());
            let limit_flag = prompt
                .exceeds_byte_limit
                .map(|cap| format!(" [EXCEEDS {cap} B CAP]"))
                .unwrap_or_default();
            println!(
                "    - {} -> slug `{slug}` ({size}, {}, {}){limit_flag}",
                prompt.raw_name,
                format_ownership(prompt.ownership),
                format_link_kind(&prompt.link_kind)
            );
            for diag in &prompt.diagnostics {
                println!("      ! [{:?}] {}", diag.kind, diag.message);
            }
        }
        for warn in &agent.warnings {
            println!("  warning: {:?}: {}", warn.kind, warn.message);
        }
        println!();
    }

    if !report.skill_groups.is_empty() {
        println!("Deduplicated skill groups ({}):", report.skill_groups.len());
        for group in &report.skill_groups {
            let sources: Vec<String> = group
                .entries
                .iter()
                .map(|e| match e.source {
                    DiscoverySource::Agent(a) => match e.presence {
                        SkillPresence::Explicit => a.as_str().to_owned(),
                        SkillPresence::ImplicitSharedPool => format!("{}(shared)", a.as_str()),
                    },
                    DiscoverySource::SharedSkillsPool => "shared-pool".to_owned(),
                })
                .collect();
            let shadow = if group.opencode_shared_shadow {
                " [opencode-shadow]"
            } else {
                ""
            };
            println!(
                "  - `{}` [{:?}]{shadow} <- {}",
                group.slug,
                group.relation,
                sources.join(", ")
            );
        }
        println!();
    }

    if !report.prompt_groups.is_empty() {
        println!("Deduplicated prompt groups ({}):", report.prompt_groups.len());
        for group in &report.prompt_groups {
            let agents: Vec<&str> = group
                .entries
                .iter()
                .map(|e| e.agent.as_str())
                .collect();
            let relation = match group.relation {
                GroupRelation::Unique => "unique",
                GroupRelation::SameTarget => "same-target",
                GroupRelation::IdenticalCopies => "identical-copies",
                GroupRelation::Diverged => "DIVERGED",
            };
            println!(
                "  - `{}` [{relation}] <- {}",
                group.slug,
                agents.join(", ")
            );
        }
        println!();
    }

    if !report.diagnostics.is_empty() {
        println!("Diagnostics ({}):", report.diagnostics.len());
        for diag in &report.diagnostics {
            println!("  - [{:?}] {}: {}", diag.kind, diag.path.display(), diag.message);
        }
    }
}

fn format_ownership(ownership: Ownership) -> &'static str {
    match ownership {
        Ownership::Managed => "managed",
        Ownership::Unmanaged => "unmanaged",
    }
}

fn format_link_kind(kind: &EntryLinkKind) -> String {
    match kind {
        EntryLinkKind::Direct => "direct".to_owned(),
        EntryLinkKind::SymlinkToPatchbay { link_target, .. } => {
            format!("symlink->patchbay ({})", link_target.display())
        }
        EntryLinkKind::SymlinkToSharedPool { link_target, .. } => {
            format!("symlink->shared ({})", link_target.display())
        }
        EntryLinkKind::ExternalSymlink { link_target, .. } => {
            format!("EXTERNAL symlink ({})", link_target.display())
        }
        EntryLinkKind::BrokenSymlink { link_target } => {
            format!("BROKEN symlink ({})", link_target.display())
        }
        EntryLinkKind::CyclicSymlink { link_target } => {
            format!("CYCLIC symlink ({})", link_target.display())
        }
    }
}

fn format_skip_reason(reason: &ImportSkipReason) -> String {
    match reason {
        ImportSkipReason::AlreadyInStore => "already in store".to_owned(),
        ImportSkipReason::AlreadyManaged => "already managed".to_owned(),
        ImportSkipReason::DivergedConflict { paths } => {
            format!("diverged conflict across {} paths", paths.len())
        }
        ImportSkipReason::ExternalSymlink => "unmanaged external symlink".to_owned(),
        ImportSkipReason::NotImportable { reason } => format!("not importable: {reason}"),
    }
}
