//! Entry point for `bae-convert`: starts GUI when run with no arguments or
//! `gui`, otherwise executes the CLI subcommand.

// Release builds on Windows are GUI-subsystem executables (no console window on
// double-click); `bae_platform::console` re-attaches to a parent terminal.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::process::ExitCode;

use bae_convert::{cli, gui};

fn main() -> ExitCode {
    let _ = bae_platform::console::attach_parent_console();
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .try_init();

    match cli::dispatch(std::env::args_os()) {
        Ok(cli::Action::Cli(code)) => code,
        Ok(cli::Action::Gui(initial_paths)) => match gui::run(initial_paths) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("图形界面启动失败：{err:#}");
                ExitCode::FAILURE
            }
        },
        Err(err) => {
            eprintln!("错误：{err:#}");
            ExitCode::FAILURE
        }
    }
}
