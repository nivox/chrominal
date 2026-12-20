use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};

use chrominal_harness::executor::StepExecutor;
use chrominal_harness::profile::{all_builtin_profiles, builtin_profile, TermProfile};
use chrominal_harness::protocol::{MatrixVariant, ScenarioFile, Step};

#[derive(Parser)]
#[command(
    name = "chrominal-harness",
    about = "Unified E2E scenario runner and interactive agent driver for chrominal"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run a declarative JSON scenario file across its terminal matrix
    Run {
        scenario: PathBuf,
        /// Path to the chrominal executable (defaults to sibling `chrominal` binary)
        #[arg(long)]
        bin: Option<PathBuf>,
        #[arg(long)]
        chrome: Option<String>,
        #[arg(long, default_value = "target/e2e")]
        out_dir: PathBuf,
        /// Run only variants matching this profile/variant name
        #[arg(long)]
        profile: Option<String>,
        /// Override scenario URL
        #[arg(long)]
        url: Option<String>,
        /// Override PTY read throttle in bytes/sec (0 = unlimited)
        #[arg(long)]
        pty_bps: Option<u64>,
        /// Write summary.txt and print trace summary after each variant
        #[arg(long)]
        summary: bool,
    },
    /// Analyze a JSONL trace file emitted by chrominal --trace
    Analyze { trace: PathBuf },
    /// Interactive JSONL mode for agents (one Step JSON per line in, one StepResult JSON out)
    Interactive {
        /// Path to the chrominal executable (defaults to sibling `chrominal` binary)
        #[arg(long)]
        bin: Option<PathBuf>,
        #[arg(long)]
        chrome: Option<String>,
        #[arg(long)]
        url: Option<String>,
        #[arg(long)]
        fixture: Option<String>,
        #[arg(long)]
        fixture_dir: Option<PathBuf>,
        #[arg(long, default_value = "1x-standard")]
        profile: String,
        #[arg(long)]
        cols: Option<u16>,
        #[arg(long)]
        rows: Option<u16>,
        #[arg(long)]
        cell_w: Option<u16>,
        #[arg(long)]
        cell_h: Option<u16>,
        #[arg(long)]
        scale: Option<f64>,
        #[arg(long)]
        render_scale: Option<String>,
        #[arg(long)]
        no_top_bar: bool,
        #[arg(long)]
        local_fs: Option<bool>,
        #[arg(long, default_value = "target/e2e/interactive")]
        out_dir: PathBuf,
        #[arg(long)]
        record: Option<PathBuf>,
    },
    /// Print built-in terminal profiles as JSON
    Profiles,
}

fn main() {
    let cli = Cli::parse();
    let code = match cli.cmd {
        Cmd::Run {
            scenario,
            bin,
            chrome,
            out_dir,
            profile,
            url,
            pty_bps,
            summary,
        } => cmd_run(
            &scenario,
            bin.as_deref(),
            chrome.as_deref(),
            &out_dir,
            profile.as_deref(),
            url.as_deref(),
            pty_bps,
            summary,
        ),
        Cmd::Analyze { trace } => cmd_analyze(&trace),
        Cmd::Interactive {
            bin,
            chrome,
            url,
            fixture,
            fixture_dir,
            profile,
            cols,
            rows,
            cell_w,
            cell_h,
            scale,
            render_scale,
            no_top_bar,
            local_fs,
            out_dir,
            record,
        } => cmd_interactive(
            bin.as_deref(),
            chrome.as_deref(),
            url.as_deref(),
            fixture.as_deref(),
            fixture_dir.as_deref(),
            &profile,
            cols,
            rows,
            cell_w,
            cell_h,
            scale,
            render_scale,
            no_top_bar,
            local_fs,
            &out_dir,
            record.as_deref(),
        ),
        Cmd::Profiles => {
            println!(
                "{}",
                serde_json::to_string_pretty(&all_builtin_profiles()).unwrap()
            );
            0
        }
    };
    std::process::exit(code);
}

fn resolve_bin_arg(bin: Option<&Path>) -> PathBuf {
    if let Some(p) = bin {
        return p.to_path_buf();
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join("chrominal");
            if sibling.exists() {
                return sibling;
            }
        }
    }
    PathBuf::from("target/debug/chrominal")
}

fn resolve_chrome_arg(chrome: Option<&str>) -> Option<String> {
    match chrome {
        Some("fake") => {
            if let Ok(exe) = std::env::current_exe() {
                if let Some(dir) = exe.parent() {
                    let sibling = dir.join("fake-chrome");
                    if sibling.exists() {
                        return Some(sibling.to_string_lossy().to_string());
                    }
                }
            }
            Some("fake-chrome".to_string())
        }
        Some(other) => Some(other.to_string()),
        None => None,
    }
}

fn cmd_analyze(trace: &Path) -> i32 {
    if !trace.is_file() {
        eprintln!("Could not read trace at {}", trace.display());
        return 1;
    }
    let report = chrominal_harness::trace::analyze_trace(trace, None);
    println!("{report}");
    0
}

fn resolve_variant(default_profile_name: &str, v: &MatrixVariant) -> Result<TermProfile, String> {
    let base_name = v.profile.as_deref().unwrap_or(default_profile_name);
    let mut p = builtin_profile(base_name)
        .ok_or_else(|| format!("unknown built-in profile: '{base_name}'"))?;
    if let Some(name) = &v.name {
        p.name = name.clone();
    }
    if let Some(c) = v.cols {
        p.cols = c;
    }
    if let Some(r) = v.rows {
        p.rows = r;
    }
    if let Some(cw) = v.cell_w {
        p.cell_w = cw;
    }
    if let Some(ch) = v.cell_h {
        p.cell_h = ch;
    }
    if let Some(rw) = v.report_winsize_px {
        p.report_winsize_px = rw;
    }
    if let Some(lf) = v.local_fs {
        p.local_fs = lf;
    }
    if let Some(s) = v.scale {
        p.scale = Some(s);
    }
    if let Some(rs) = &v.render_scale {
        p.render_scale = Some(rs.clone());
    }
    if let Some(ntb) = v.no_top_bar {
        p.no_top_bar = ntb;
    }
    if let Some(wf) = v.whole_frame {
        p.whole_frame = wf;
    }
    if let Some(bps) = v.pty_bps {
        p.pty_bps = bps;
    }
    p.extra_args.extend(v.extra_args.iter().cloned());
    Ok(p)
}

#[allow(clippy::too_many_arguments)]
fn cmd_run(
    scenario_path: &Path,
    bin: Option<&Path>,
    chrome_override: Option<&str>,
    out_dir: &Path,
    filter_profile: Option<&str>,
    url_override: Option<&str>,
    pty_bps_override: Option<u64>,
    write_summary: bool,
) -> i32 {
    let bin = resolve_bin_arg(bin);
    let raw = match std::fs::read_to_string(scenario_path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("failed to read scenario {}: {e}", scenario_path.display());
            return 1;
        }
    };
    let scenario: ScenarioFile = match serde_json::from_str(&raw) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("failed to parse scenario JSON: {e}");
            return 1;
        }
    };
    let default_name = scenario.default_profile.as_deref().unwrap_or("1x-standard");
    let variants: Vec<(TermProfile, Option<String>)> = if scenario.matrix.is_empty() {
        match builtin_profile(default_name) {
            Some(p) => vec![(p, None)],
            None => {
                eprintln!("unknown default profile '{default_name}'");
                return 1;
            }
        }
    } else {
        let mut out = Vec::new();
        for v in &scenario.matrix {
            match resolve_variant(default_name, v) {
                Ok(p) => out.push((p, v.url.clone())),
                Err(e) => {
                    eprintln!("{e}");
                    return 1;
                }
            }
        }
        out
    };

    let chrome = resolve_chrome_arg(chrome_override.or(scenario.chrome.as_deref()));
    let fixture_dir = scenario.fixture_dir.as_deref().map(Path::new);
    let mut all_ok = true;
    let mut ran = 0usize;

    for (mut prof, variant_url) in variants {
        if let Some(f) = filter_profile {
            if prof.name != f {
                continue;
            }
        }
        if let Some(bps) = pty_bps_override {
            prof.pty_bps = bps;
        }
        let url = url_override
            .or(variant_url.as_deref())
            .or(scenario.url.as_deref());
        ran += 1;
        let variant_dir = out_dir.join(&prof.name);
        println!("=== [{}] variant: {} ===", scenario.name, prof.name);
        let mut exec = match StepExecutor::start(
            &bin,
            chrome.as_deref(),
            url,
            scenario.fixture.as_deref(),
            fixture_dir,
            prof.clone(),
            variant_dir.clone(),
        ) {
            Ok(e) => e,
            Err(e) => {
                eprintln!("  FAIL to start: {e}");
                all_ok = false;
                continue;
            }
        };

        for step in scenario.steps.clone() {
            let res = exec.execute(step);
            if res.ok {
                println!(
                    "  [ok] {:02} {} ({}ms)",
                    res.step_index, res.op, res.elapsed_ms
                );
            } else {
                all_ok = false;
                eprintln!(
                    "  [FAIL] {:02} {} ({}ms): {}",
                    res.step_index,
                    res.op,
                    res.elapsed_ms,
                    res.error.as_deref().unwrap_or("unknown error")
                );
                if let Some(p) = &res.screenshot_path {
                    eprintln!("         artifact: {p}");
                }
                break;
            }
        }
        if write_summary {
            let report = exec.trace_summary();
            let _ = std::fs::write(variant_dir.join("summary.txt"), &report);
            println!("{report}");
        }
    }

    if ran == 0 {
        eprintln!("no matching variants ran");
        return 1;
    }
    if all_ok {
        0
    } else {
        1
    }
}

#[allow(clippy::too_many_arguments)]
fn cmd_interactive(
    bin: Option<&Path>,
    chrome: Option<&str>,
    url: Option<&str>,
    fixture: Option<&str>,
    fixture_dir: Option<&Path>,
    profile_name: &str,
    cols: Option<u16>,
    rows: Option<u16>,
    cell_w: Option<u16>,
    cell_h: Option<u16>,
    scale: Option<f64>,
    render_scale: Option<String>,
    no_top_bar: bool,
    local_fs: Option<bool>,
    out_dir: &Path,
    record: Option<&Path>,
) -> i32 {
    let mut prof = match builtin_profile(profile_name) {
        Some(p) => p,
        None => {
            eprintln!("unknown profile '{profile_name}'");
            return 1;
        }
    };
    if let Some(c) = cols {
        prof.cols = c;
    }
    if let Some(r) = rows {
        prof.rows = r;
    }
    if let Some(cw) = cell_w {
        prof.cell_w = cw;
    }
    if let Some(ch) = cell_h {
        prof.cell_h = ch;
    }
    if let Some(s) = scale {
        prof.scale = Some(s);
    }
    if let Some(rs) = render_scale {
        prof.render_scale = Some(rs);
    }
    if no_top_bar {
        prof.no_top_bar = true;
    }
    if let Some(lf) = local_fs {
        prof.local_fs = lf;
    }

    let bin = resolve_bin_arg(bin);
    let chrome = resolve_chrome_arg(chrome);
    let mut exec = match StepExecutor::start(
        &bin,
        chrome.as_deref(),
        url,
        fixture,
        fixture_dir,
        prof.clone(),
        out_dir.to_path_buf(),
    ) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("failed to start interactive session: {e}");
            return 1;
        }
    };

    let stdout = io::stdout();
    let mut out = stdout.lock();
    let ready = serde_json::json!({
        "ready": true,
        "profile": prof.name,
        "cols": prof.cols,
        "rows": prof.rows,
        "cell_w": prof.cell_w,
        "cell_h": prof.cell_h,
        "out_dir": out_dir.to_string_lossy(),
    });
    let _ = writeln!(out, "{ready}");
    let _ = out.flush();

    let stdin = io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let step: Step = match serde_json::from_str(trimmed) {
            Ok(s) => s,
            Err(e) => {
                let err = serde_json::json!({"ok": false, "error": format!("bad step JSON: {e}")});
                let _ = writeln!(out, "{err}");
                let _ = out.flush();
                continue;
            }
        };
        let is_exit = matches!(step, Step::Exit { .. });
        let res = exec.execute(step);
        let json = serde_json::to_string(&res).unwrap();
        let _ = writeln!(out, "{json}");
        let _ = out.flush();
        if is_exit {
            break;
        }
    }

    if let Some(rec_path) = record {
        if let Err(e) = exec.save_recording(rec_path, "recorded_session") {
            eprintln!("failed to save recording: {e}");
            return 1;
        }
    }
    0
}
