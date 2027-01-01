//! glossary-server の CLI（`glossary`）。使い方は `glossary --help`。
use std::process::ExitCode;

use clap::Parser;
use glossary_cli::{Cli, Env, run};

fn main() -> ExitCode {
    let cli = Cli::parse();
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("glossary: runtime を作れない: {e}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run(cli, &Env::real())) {
        Ok(out) => {
            print!("{out}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("glossary: {e}");
            ExitCode::FAILURE
        }
    }
}
