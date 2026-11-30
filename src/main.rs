fn main() {
    if let Err(error) = mantice::run() {
        eprintln!("fatal: {error}");
        std::process::exit(1);
    }
}
