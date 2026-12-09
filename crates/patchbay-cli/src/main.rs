mod cli;
mod commands;
mod format;

use std::io;
use std::process::ExitCode;

use clap::Parser;

use crate::cli::{Cli, Command};

fn main() -> ExitCode {
    let cli = Cli::parse();
    let ctx = match cli.resolve_path_context() {
        Ok(ctx) => ctx,
        Err(msg) => {
            eprintln!("error: {msg}");
            return ExitCode::from(1);
        }
    };

    let rollback_prefix = cli.rollback_hint_prefix();
    let command = cli.command.unwrap_or(Command::Discover);
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();
    commands::dispatch(command, &ctx, &rollback_prefix, &mut stdout, &mut stderr)
}
