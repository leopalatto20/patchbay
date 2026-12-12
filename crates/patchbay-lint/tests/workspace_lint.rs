use std::path::PathBuf;

#[test]
fn workspace_has_no_implicit_state_machines() {
    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .to_path_buf();

    let violations = patchbay_lint::lint_workspace(&workspace_root)
        .expect("patchbay-lint should parse all workspace source files");

    assert!(
        violations.is_empty(),
        "implicit state machine lint violations detected:\n{}",
        violations
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    );
}
