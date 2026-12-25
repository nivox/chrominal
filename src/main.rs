mod app;
mod cli;
mod config;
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
    trace::init(args.config.debug.trace.as_deref());
    if trace::is_enabled() {
        let render_scale_str = match args.config.display.render_scale {
            cli::RenderScale::Auto => "auto".to_string(),
            cli::RenderScale::Fixed(v) => format!("{v}"),
        };
        let scale_str = match args.config.display.scale {
            config::LayoutScale::Auto => "auto".to_string(),
            config::LayoutScale::Fixed(v) => format!("{v}"),
        };
        trace::log(
            "startup",
            serde_json::json!({
                "scale": scale_str,
                "render_scale": render_scale_str,
                "format": format!("{:?}", args.config.display.format),
                "quality": args.config.display.quality,
                "max_fps": args.config.display.max_fps,
                "no_autoplay": !args.config.browser.autoplay,
                "whole_frame": args.config.display.whole_frame,
                "url": args.url,
            }),
        );
    }
    if let Err(e) = app::run(args) {
        eprintln!("chrominal: {e}");
        std::process::exit(1);
    }
}
