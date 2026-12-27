fn main() {
    std::process::exit(rdt::main_entry(std::env::args_os().skip(1), "rdt"));
}
