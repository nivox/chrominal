mod app;
mod base64;
mod cli;
mod engine;
mod hints;
mod input;
mod profile;
mod tabs;
mod term;
mod trace;
mod ui;

fn main() {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if raw_args.first().map(String::as_str) == Some("--internal-chrome-host") {
        if let Err(e) = engine::host::run_host_cli(&raw_args[1..]) {
            eprintln!("chrominal host: {e}");
            std::process::exit(1);
        }
        return;
    }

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
    trace::init(args.trace.as_deref());
    if trace::is_enabled() {
        trace::log(
            "startup",
            serde_json::json!({
                "scale": args.scale,
                "whole_frame": args.whole_frame,
                "url": args.url,
            }),
        );
    }
    if let Err(e) = app::run(args) {
        eprintln!("chrominal: {e}");
        std::process::exit(1);
    }
}
