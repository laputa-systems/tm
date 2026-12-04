#![cfg(unix)]

mod capture;
mod cells;
mod client;
mod colour;
mod command;
mod config;
mod copy_mode;
mod help;
mod model;
mod options;
#[doc(hidden)]
pub mod observation;
mod pane_stream;
mod protocol;
mod pty;
mod server;
mod style_text;
mod terminal;

use std::path::Path;
use std::process::ExitCode;

#[cfg(feature = "render-bench")]
#[doc(hidden)]
pub use server::RenderBenchmark;

#[doc(hidden)]
pub fn run(arguments: Vec<String>) -> ExitCode {
    if arguments.first().map(String::as_str) == Some("--daemon") {
        let Some(path) = arguments.get(1) else {
            eprintln!("tm --daemon requires a socket path");
            return ExitCode::from(2);
        };
        if let Err(error) = server::run_daemon(Path::new(path)) {
            eprintln!("tm daemon: {error}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }
    if arguments
        .first()
        .is_some_and(|arg| arg == "-V" || arg == "--version")
    {
        help::print_version();
        return ExitCode::SUCCESS;
    }
    match command::parse(&arguments).and_then(client::run) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) if command::is_help_request(&error) => {
            help::print();
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("tm: {error}");
            ExitCode::FAILURE
        }
    }
}
