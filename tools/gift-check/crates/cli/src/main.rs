fn main() {
    std::process::exit(gift_check::main_entry(std::env::args().skip(1).collect()));
}
