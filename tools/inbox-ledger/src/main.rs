fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::ExitCode::from(inbox_ledger::cli::main_entry(&args, "deadlines"))
}
