use std::process::ExitCode;

fn main() -> ExitCode {
    ExitCode::from(release_scrub::main_entry(std::env::args_os().skip(1), "release-scrub"))
}
