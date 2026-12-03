#![cfg(unix)]

fn main() -> std::process::ExitCode {
    tm::run(std::env::args().skip(1).collect())
}
