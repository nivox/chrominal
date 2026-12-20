mod app;
mod cli;
mod engine;
mod hints;
mod input;
#[cfg(test)]
mod js_tests;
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
        let render_scale_str = match args.render_scale {
            cli::RenderScale::Auto => "auto".to_string(),
            cli::RenderScale::Fixed(v) => format!("{v}"),
        };
        trace::log(
            "startup",
            serde_json::json!({
                "scale": args.scale,
                "render_scale": render_scale_str,
                "format": format!("{:?}", args.format),
                "quality": args.quality,
                "max_fps": args.max_fps,
                "no_autoplay": args.no_autoplay,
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
