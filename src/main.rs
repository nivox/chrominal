mod app;
mod base64;
mod cli;
mod engine;
mod hints;
mod input;
mod profile;
mod tabs;
mod term;
mod ui;

fn main() {
    let args = match cli::parse_env() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("chrominal: {e}");
            std::process::exit(1);
        }
    };
    if args.show_help {
        print!("{}", cli::usage());
        return;
    }
    if args.show_version {
        println!("chrominal {}", cli::VERSION);
        return;
    }
    if let Err(e) = app::run(args) {
        eprintln!("chrominal: {e}");
        std::process::exit(1);
    }
}
