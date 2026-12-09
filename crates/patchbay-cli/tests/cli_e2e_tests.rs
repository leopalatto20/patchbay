use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

fn patchbay_bin() -> &'static str {
    env!("CARGO_BIN_EXE_patchbay")
}

fn run_cli(home: &Path, args: &[&str]) -> Output {
    Command::new(patchbay_bin())
        .arg("--home")
        .arg(home)
        .args(args)
        .env_remove("HOME")
        .output()
        .expect("failed to execute patchbay binary")
}

fn stdout_str(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr_str(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

struct TestFixture {
    _tmp: TempDir,
    home: PathBuf,
    external_target: PathBuf,
    kiro_external_link: PathBuf,
}

impl TestFixture {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path().join("home");
        fs::create_dir_all(&home).unwrap();

        // Antigravity: config + 1 skill + GEMINI.md
        write_file(
            &home.join(".gemini/config/skills/code-review/SKILL.md"),
            "---\nname: code-review\ndescription: Thorough code review skill\n---\n\nReview carefully.\n",
        );
        write_file(
            &home.join(".gemini/config/GEMINI.md"),
            "# Antigravity Rules\n\nKeep diffs small.\n",
        );

        // OpenCode: config + AGENTS.md
        write_file(
            &home.join(".config/opencode/AGENTS.md"),
            "# OpenCode Rules\n\nPrefer pure functions.\n",
        );

        // Kiro: config + steering file + unmanaged external symlink that must never be touched
        write_file(
            &home.join(".kiro/steering/style.md"),
            "# Kiro Style\n\nUse rustfmt.\n",
        );
        let external_target = tmp.path().join("external-steering.md");
        write_file(&external_target, "# External Unmanaged Steering\n");
        let kiro_external_link = home.join(".kiro/steering/ext-link.md");
        symlink(&external_target, &kiro_external_link).unwrap();

        Self {
            _tmp: tmp,
            home,
            external_target,
            kiro_external_link,
        }
    }

    fn store_dir(&self) -> PathBuf {
        self.home.join(".config/patchbay")
    }
}

#[test]
fn read_only_commands_never_create_store_when_uninitialized() {
    let fx = TestFixture::new();
    assert!(!fx.store_dir().exists());

    for args in [
        vec!["discover"],
        vec!["status"],
        vec!["diff"],
        vec!["import", "--dry-run"],
        vec!["sync", "--dry-run"],
        vec!["rollback", "--list"],
    ] {
        let out = run_cli(&fx.home, &args);
        assert!(
            out.status.success(),
            "command {args:?} failed: stderr={}",
            stderr_str(&out)
        );
        assert!(
            !fx.store_dir().exists(),
            "read-only command {args:?} unexpectedly created store dir"
        );
    }
}

#[test]
fn end_to_end_discover_import_status_diff_sync_and_rollback() {
    let fx = TestFixture::new();

    // 1. Discover (read-only)
    let disc = run_cli(&fx.home, &["discover"]);
    assert!(disc.status.success(), "{}", stderr_str(&disc));
    let disc_out = stdout_str(&disc);
    assert!(disc_out.contains("Antigravity [detected]"));
    assert!(disc_out.contains("OpenCode [detected]"));
    assert!(disc_out.contains("Kiro [detected]"));
    assert!(disc_out.contains("code-review [unmanaged]"));

    // 2. Import into canonical store (external symlink skipped by default)
    let imp = run_cli(&fx.home, &["import"]);
    assert!(imp.status.success(), "{}", stderr_str(&imp));
    let imp_out = stdout_str(&imp);
    assert!(imp_out.contains("Import complete"));
    assert!(imp_out.contains("code-review"));
    assert!(imp_out.contains("unmanaged external symlink"));

    // 3. Status reports initialized store + unmanaged collisions
    let st = run_cli(&fx.home, &["status"]);
    assert!(st.status.success(), "{}", stderr_str(&st));
    let st_out = stdout_str(&st);
    assert!(st_out.contains("(initialized)"));
    assert!(st_out.contains("1 skill(s), 3 prompt(s)"));
    assert!(st_out.contains("Collisions:"));

    // 4. Diff shows blocking unmanaged collisions and --adopt hint without mutating disk
    let diff = run_cli(&fx.home, &["diff"]);
    assert!(diff.status.success(), "{}", stderr_str(&diff));
    let diff_out = stdout_str(&diff);
    assert!(diff_out.contains("[UNMANAGED]"));
    assert!(diff_out.contains("--adopt"));

    // 5. Sync without --adopt is blocked (exit 1), including --dry-run
    let blocked = run_cli(&fx.home, &["sync"]);
    assert_eq!(blocked.status.code(), Some(1));
    let blocked_err = stderr_str(&blocked);
    assert!(blocked_err.contains("blocking conflict"));
    assert!(blocked_err.contains("--adopt"));

    let dry_blocked = run_cli(&fx.home, &["sync", "--dry-run"]);
    assert_eq!(dry_blocked.status.code(), Some(1));
    assert!(stderr_str(&dry_blocked).contains("blocking conflict"));

    // 6. Sync --dry-run --adopt previews ops without mutating disk or creating backups
    let agy_skill = fx.home.join(".gemini/config/skills/code-review");
    let dry = run_cli(&fx.home, &["sync", "--dry-run", "--adopt"]);
    assert!(dry.status.success(), "{}", stderr_str(&dry));
    let dry_out = stdout_str(&dry);
    assert!(dry_out.contains("Planned changes:"));
    assert!(dry_out.contains("Dry run: no files were modified."));
    assert!(
        !fs::symlink_metadata(&agy_skill)
            .unwrap()
            .file_type()
            .is_symlink(),
        "sync --dry-run --adopt must not mutate agent directories"
    );

    let list_before = run_cli(&fx.home, &["rollback", "--list"]);
    assert!(list_before.status.success());
    assert!(stdout_str(&list_before).contains("No sync backup snapshots found."));

    // 7. Sync --adopt applies changes and creates a backup snapshot
    let synced = run_cli(&fx.home, &["sync", "--adopt"]);
    assert!(synced.status.success(), "{}", stderr_str(&synced));
    let synced_out = stdout_str(&synced);
    assert!(synced_out.contains("Sync complete:"));
    assert!(synced_out.contains("Backup snapshot:"));
    assert!(synced_out.contains(&format!("--home {} rollback ", fx.home.display())));

    // Kiro external symlink must remain completely untouched
    assert!(
        fs::symlink_metadata(&fx.kiro_external_link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        fs::read_link(&fx.kiro_external_link).unwrap(),
        fx.external_target
    );

    // Antigravity skill should now be a symlink into PatchBay's store
    assert!(
        fs::symlink_metadata(&agy_skill)
            .unwrap()
            .file_type()
            .is_symlink()
    );

    // 8. Status & discover after sync reflect managed state and up-to-date status
    let st_after = run_cli(&fx.home, &["status"]);
    assert!(st_after.status.success());
    let st_after_out = stdout_str(&st_after);
    assert!(st_after_out.contains("Up to date"));
    assert!(st_after_out.contains("1 retained"));

    let disc_after = run_cli(&fx.home, &["discover"]);
    assert!(disc_after.status.success());
    assert!(stdout_str(&disc_after).contains("code-review [managed]"));

    // 9. Second sync is a clean no-op and does not create another backup
    let noop = run_cli(&fx.home, &["sync"]);
    assert!(noop.status.success());
    assert!(stdout_str(&noop).contains("Already up to date"));

    // 10. Rollback --list shows the single snapshot, and `rollback` (no ID) restores it
    let list_after = run_cli(&fx.home, &["rollback", "--list"]);
    assert!(list_after.status.success());
    assert!(stdout_str(&list_after).contains("Sync backup snapshots (1, newest first):"));

    let rb = run_cli(&fx.home, &["rollback"]);
    assert!(rb.status.success(), "{}", stderr_str(&rb));
    let rb_out = stdout_str(&rb);
    assert!(rb_out.contains("Rollback complete"));
    assert!(rb_out.contains("Safety snapshot:"));

    // Antigravity skill is restored back to a direct directory (pre-sync state)
    assert!(
        !fs::symlink_metadata(&agy_skill)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(agy_skill.join("SKILL.md").is_file());

    // Kiro external symlink is still intact after rollback
    assert_eq!(
        fs::read_link(&fx.kiro_external_link).unwrap(),
        fx.external_target
    );
}

#[test]
fn drift_blocks_sync_and_rollback_until_force() {
    let fx = TestFixture::new();

    assert!(run_cli(&fx.home, &["import"]).status.success());
    assert!(run_cli(&fx.home, &["sync", "--adopt"]).status.success());

    // Externally edit OpenCode's managed AGENTS.md to induce drift
    let oc_agents = fx.home.join(".config/opencode/AGENTS.md");
    fs::write(&oc_agents, "# Manual local edit\n").unwrap();

    // Status and diff both detect managed drift
    let st = run_cli(&fx.home, &["status"]);
    assert!(st.status.success());
    assert!(stdout_str(&st).contains("Drift:       1 target(s)"));

    let diff = run_cli(&fx.home, &["diff"]);
    assert!(diff.status.success());
    let diff_out = stdout_str(&diff);
    assert!(diff_out.contains("[DRIFT]"));
    assert!(diff_out.contains("--force"));

    // Sync without --force fails with exit 1 and preserves local edit
    let sync_blocked = run_cli(&fx.home, &["sync"]);
    assert_eq!(sync_blocked.status.code(), Some(1));
    assert!(stderr_str(&sync_blocked).contains("--force"));
    assert_eq!(
        fs::read_to_string(&oc_agents).unwrap(),
        "# Manual local edit\n"
    );

    // Sync --force succeeds and restores canonical content
    let sync_forced = run_cli(&fx.home, &["sync", "--force"]);
    assert!(sync_forced.status.success(), "{}", stderr_str(&sync_forced));
    assert!(
        fs::read_to_string(&oc_agents)
            .unwrap()
            .contains("Prefer pure functions.")
    );

    // Induce post-sync drift again, then verify rollback requires --force
    fs::write(&oc_agents, "# Another manual edit\n").unwrap();
    let rb_blocked = run_cli(&fx.home, &["rollback"]);
    assert_eq!(rb_blocked.status.code(), Some(1));
    let rb_blocked_err = stderr_str(&rb_blocked);
    assert!(rb_blocked_err.contains("rollback blocked"));
    assert!(rb_blocked_err.contains("--force"));

    // Rollback --force --no-safety-backup succeeds and skips creating a safety snapshot
    let rb_forced = run_cli(&fx.home, &["rollback", "--force", "--no-safety-backup"]);
    assert!(rb_forced.status.success(), "{}", stderr_str(&rb_forced));
    let rb_forced_out = stdout_str(&rb_forced);
    assert!(rb_forced_out.contains("Rollback complete"));
    assert!(!rb_forced_out.contains("Safety snapshot:"));
    assert!(rb_forced_out.contains("Overwritten drifted targets"));
    assert_eq!(
        fs::read_to_string(&oc_agents).unwrap(),
        "# Manual local edit\n"
    );
}

#[test]
fn agent_filter_scopes_status_diff_and_sync() {
    let fx = TestFixture::new();
    assert!(run_cli(&fx.home, &["import"]).status.success());

    let st = run_cli(&fx.home, &["status", "--agent", "opencode"]);
    assert!(st.status.success());
    let st_out = stdout_str(&st);
    assert!(st_out.contains("OpenCode [detected]"));
    assert!(!st_out.contains("Antigravity [detected]"));
    assert!(!st_out.contains("Kiro [detected]"));

    let diff = run_cli(&fx.home, &["diff", "--agent", "opencode", "--adopt"]);
    assert!(diff.status.success(), "{}", stderr_str(&diff));
    let diff_out = stdout_str(&diff);
    assert!(diff_out.contains("[opencode]"));
    assert!(!diff_out.contains("[antigravity]"));
    assert!(!diff_out.contains("[kiro]"));

    let synced = run_cli(&fx.home, &["sync", "--agent", "opencode", "--adopt"]);
    assert!(synced.status.success(), "{}", stderr_str(&synced));

    // OpenCode's AGENTS.md is now managed and up to date
    let st_after = run_cli(&fx.home, &["status", "--agent", "opencode"]);
    assert!(st_after.status.success());
    let st_after_out = stdout_str(&st_after);
    assert!(st_after_out.contains("prompts: 1 managed, 0 unmanaged"));
    assert!(st_after_out.contains("Up to date"));

    // Antigravity skill was NOT synced when scoped to opencode
    let agy_skill = fx.home.join(".gemini/config/skills/code-review");
    assert!(
        !fs::symlink_metadata(&agy_skill)
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[test]
fn relative_home_and_store_paths_work_end_to_end() {
    let fx = TestFixture::new();
    let workdir = fx._tmp.path();

    let run_rel = |args: &[&str]| -> Output {
        Command::new(patchbay_bin())
            .current_dir(workdir)
            .args(["--home", "home", "--store", "custom-store"])
            .args(args)
            .env_remove("HOME")
            .output()
            .expect("failed to execute patchbay binary")
    };

    let imp = run_rel(&["import"]);
    assert!(imp.status.success(), "{}", stderr_str(&imp));
    assert!(workdir.join("custom-store/config.toml").is_file());
    assert!(!fx.store_dir().exists());

    let synced = run_rel(&["sync", "--adopt"]);
    assert!(synced.status.success(), "{}", stderr_str(&synced));
    let synced_out = stdout_str(&synced);
    assert!(synced_out.contains("Sync complete:"));
    assert!(synced_out.contains("--home home --store custom-store rollback "));

    let rb = run_rel(&["rollback"]);
    assert!(rb.status.success(), "{}", stderr_str(&rb));
    assert!(stdout_str(&rb).contains("Rollback complete"));
}

#[test]
fn invalid_usage_and_missing_snapshots_return_clean_exit_codes() {
    let fx = TestFixture::new();

    // Unknown subcommand -> clap usage error (exit 2)
    let bad_cmd = run_cli(&fx.home, &["unknown-cmd"]);
    assert_eq!(bad_cmd.status.code(), Some(2));

    // Invalid --agent value -> exit 2
    let bad_agent = run_cli(&fx.home, &["status", "--agent", "claude"]);
    assert_eq!(bad_agent.status.code(), Some(2));

    // Conflicting import flags -> exit 2
    let conflict_import = run_cli(&fx.home, &["import", "--replace", "--fail-on-conflict"]);
    assert_eq!(conflict_import.status.code(), Some(2));

    // Conflicting rollback flags -> exit 2
    let conflict_rb = run_cli(&fx.home, &["rollback", "--list", "--force"]);
    assert_eq!(conflict_rb.status.code(), Some(2));

    // Rollback with no backups -> runtime error (exit 1), store stays uninitialized
    let no_backups = run_cli(&fx.home, &["rollback"]);
    assert_eq!(no_backups.status.code(), Some(1));
    assert!(stderr_str(&no_backups).contains("no sync backup snapshots found"));
    assert!(!fx.store_dir().exists());

    // Rollback with unknown snapshot ID -> runtime error (exit 1), store stays uninitialized
    let missing_snap = run_cli(&fx.home, &["rollback", "nonexistent-snapshot"]);
    assert_eq!(missing_snap.status.code(), Some(1));
    assert!(stderr_str(&missing_snap).contains("not found"));
    assert!(!fx.store_dir().exists());
}
