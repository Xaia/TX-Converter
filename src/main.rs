#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

use clap::Parser;
use tx_converter::cli::{CliArgs, run_cli};
use tx_converter::ui::run_gui;

#[cfg(target_os = "windows")]
fn attach_parent_console_if_cli() {
    if std::env::args_os().len() > 1 {
        const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
        unsafe extern "system" {
            fn AttachConsole(dw_process_id: u32) -> i32;
        }
        unsafe {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

fn main() {
    #[cfg(target_os = "windows")]
    attach_parent_console_if_cli();

    let args = CliArgs::parse();
    if args.should_run_cli() {
        std::process::exit(run_cli(args));
    }

    if let Err(err) = run_gui() {
        eprintln!("Failed to launch TX Converter UI: {err}");
        std::process::exit(1);
    }
}
