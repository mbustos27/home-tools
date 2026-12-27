fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(buy_check_ui::command(buy_check_core::Edition::Business, &args));
}
