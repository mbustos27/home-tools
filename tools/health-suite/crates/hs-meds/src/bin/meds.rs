//! `meds`: the command line for the Medications app (`meds --help` lists the commands). A console program, so output
//! shows in the terminal; the app itself (`hs-meds`) has no console.
fn main() {
    std::process::exit(hs_meds::cli::main(std::env::args().skip(1).collect()));
}
