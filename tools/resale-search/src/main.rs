fn main() {
    std::process::exit(resale_search::main_entry(std::env::args_os().skip(1), "resale"));
}
