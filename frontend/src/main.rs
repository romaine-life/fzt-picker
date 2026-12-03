fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(fzt_picker_frontend_cli::run(&args));
}
