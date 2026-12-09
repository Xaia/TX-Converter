use clap::Parser;
use tx_converter::cli::{CliArgs, run_cli};
use tx_converter::ui::run_gui;

fn main() {
    let args = CliArgs::parse();
    if args.should_run_cli() {
        std::process::exit(run_cli(args));
    }

    if let Err(err) = run_gui() {
        eprintln!("Failed to launch TX Converter UI: {err}");
        std::process::exit(1);
    }
}
