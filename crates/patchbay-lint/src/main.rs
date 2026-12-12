use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let root = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .and_then(|p| p.parent())
                .expect("workspace root")
                .to_path_buf()
        });

    match patchbay_lint::lint_workspace(&root) {
        Ok(violations) if violations.is_empty() => {
            println!("patchbay-lint: ok (0 implicit state machine violations)");
            ExitCode::SUCCESS
        }
        Ok(violations) => {
            for v in &violations {
                eprintln!("error: {v}");
            }
            eprintln!(
                "patchbay-lint: found {} implicit state machine violation(s)",
                violations.len()
            );
            ExitCode::from(1)
        }
        Err(err) => {
            eprintln!("patchbay-lint: {err}");
            ExitCode::from(2)
        }
    }
}
