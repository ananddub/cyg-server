fn main() {
    if let Err(err) = cyg::run(std::env::args_os()) {
        eprintln!("cyg: error: {err:#}");
        std::process::exit(1);
    }
}
