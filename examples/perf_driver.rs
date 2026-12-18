#[path = "../tests/harness/http.rs"]
mod http;
#[path = "../tests/harness/render.rs"]
mod render;
#[path = "../tests/harness/vterm.rs"]
mod vterm;

use std::collections::HashMap;
use std::ffi::CStr;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::io::{FromRawFd, RawFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use vterm::{TermConfig, VirtualTerm};

struct Config {
    analyze: Option<PathBuf>,
    bin: PathBuf,
    url: Option<String>,
    fixture: Option<String>,
    cols: u16,
    rows: u16,
    cell_w: u16,
    cell_h: u16,
    local_fs: bool,
    pty_bps: u64,
    script: Option<PathBuf>,
    out_dir: PathBuf,
    extra_args: Vec<String>,
}

fn parse_config() -> Result<Config, String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut cfg = Config {
        analyze: None,
        bin: PathBuf::from("target/release/chrominal"),
        url: None,
        fixture: None,
        cols: 200,
        rows: 55,
        cell_w: 10,
        cell_h: 20,
        local_fs: true,
        pty_bps: 0,
        script: None,
        out_dir: PathBuf::from("target/perf/latest"),
        extra_args: Vec::new(),
    };
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--" {
            cfg.extra_args = args[i + 1..].to_vec();
            break;
        }
        let next = |idx: &mut usize, flag: &str| -> Result<String, String> {
            *idx += 1;
            args.get(*idx)
                .cloned()
                .ok_or_else(|| format!("{flag} requires a value"))
        };
        match args[i].as_str() {
            "--analyze" => cfg.analyze = Some(PathBuf::from(next(&mut i, "--analyze")?)),
            "--bin" => cfg.bin = PathBuf::from(next(&mut i, "--bin")?),
            "--url" => cfg.url = Some(next(&mut i, "--url")?),
            "--fixture" => cfg.fixture = Some(next(&mut i, "--fixture")?),
            "--cols" => cfg.cols = next(&mut i, "--cols")?.parse().map_err(|_| "bad --cols")?,
            "--rows" => cfg.rows = next(&mut i, "--rows")?.parse().map_err(|_| "bad --rows")?,
            "--cell-w" => {
                cfg.cell_w = next(&mut i, "--cell-w")?
                    .parse()
                    .map_err(|_| "bad --cell-w")?
            }
            "--cell-h" => {
                cfg.cell_h = next(&mut i, "--cell-h")?
                    .parse()
                    .map_err(|_| "bad --cell-h")?
            }
            "--local-fs" => {
                cfg.local_fs = next(&mut i, "--local-fs")? == "true";
            }
            "--pty-bps" => {
                cfg.pty_bps = next(&mut i, "--pty-bps")?
                    .parse()
                    .map_err(|_| "bad --pty-bps")?
            }
            "--script" => cfg.script = Some(PathBuf::from(next(&mut i, "--script")?)),
            "--out-dir" => cfg.out_dir = PathBuf::from(next(&mut i, "--out-dir")?),
            other => return Err(format!("unknown option: {other}")),
        }
        i += 1;
    }
    Ok(cfg)
}

fn main() {
    let cfg = match parse_config() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("perf_driver: {e}");
            std::process::exit(1);
        }
    };
    if let Some(trace_path) = cfg.analyze {
        let report = analyze_trace(&trace_path, None);
        println!("{report}");
        return;
    }
    if let Err(e) = run_driver(&cfg) {
        eprintln!("perf_driver: {e}");
        std::process::exit(1);
    }
}

fn run_driver(cfg: &Config) -> Result<(), String> {
    std::fs::create_dir_all(&cfg.out_dir).map_err(|e| e.to_string())?;
    let _server = if cfg.fixture.is_some() {
        Some(http::FixtureServer::start())
    } else {
        None
    };
    let target_url = match (&cfg.url, &cfg.fixture, &_server) {
        (Some(u), _, _) => u.clone(),
        (None, Some(fix), Some(srv)) => {
            let path = match fix.as_str() {
                "hn" => "/hn",
                "scroll" => "/scroll",
                _ => "/",
            };
            format!("{}{path}", srv.base_url)
        }
        _ => "about:blank".to_string(),
    };

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let marker = format!("chrominal-perf-{}-{nanos}", std::process::id());
    let temp_root = std::env::temp_dir().join(&marker);
    let xdg_data = temp_root.join("data");
    let xdg_cfg = temp_root.join("config");
    let xdg_cache = temp_root.join("cache");
    std::fs::create_dir_all(&xdg_data).unwrap();
    std::fs::create_dir_all(&xdg_cfg).unwrap();
    std::fs::create_dir_all(&xdg_cache).unwrap();

    let trace_path = cfg.out_dir.join("trace.jsonl");
    let chrome_stderr = cfg.out_dir.join("chrome_stderr.log");

    let (master_fd, slave_fd) = open_pty(
        cfg.cols,
        cfg.rows,
        cfg.cols * cfg.cell_w,
        cfg.rows * cfg.cell_h,
    );

    let mut cmd = Command::new(&cfg.bin);
    cmd.args(&cfg.extra_args)
        .arg(&target_url)
        .env("XDG_DATA_HOME", &xdg_data)
        .env("XDG_CONFIG_HOME", &xdg_cfg)
        .env("XDG_CACHE_HOME", &xdg_cache)
        .env("CHROMINAL_TRACE", &trace_path)
        .env("CHROMINAL_CHROME_STDERR", &chrome_stderr)
        .env_remove("TMUX")
        .env_remove("STY")
        .env_remove("ZELLIJ")
        .stdin(unsafe { Stdio::from_raw_fd(libc::fcntl(slave_fd, libc::F_DUPFD_CLOEXEC, 3)) })
        .stdout(unsafe { Stdio::from_raw_fd(libc::fcntl(slave_fd, libc::F_DUPFD_CLOEXEC, 3)) })
        .stderr(unsafe { Stdio::from_raw_fd(libc::fcntl(slave_fd, libc::F_DUPFD_CLOEXEC, 3)) });
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            libc::ioctl(0, libc::TIOCSCTTY as _, 0);
            Ok(())
        });
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn {}: {e}", cfg.bin.display()))?;
    unsafe { libc::close(slave_fd) };

    let master_read_fd = unsafe { libc::fcntl(master_fd, libc::F_DUPFD_CLOEXEC, 3) };
    let mut master_read = unsafe { File::from_raw_fd(master_read_fd) };
    let mut master_write = unsafe { File::from_raw_fd(master_fd) };
    let reply_write_fd = unsafe { libc::fcntl(master_fd, libc::F_DUPFD_CLOEXEC, 3) };
    let mut reply_write = unsafe { File::from_raw_fd(reply_write_fd) };

    let term = Arc::new((
        Mutex::new(VirtualTerm::new(
            cfg.cols,
            cfg.rows,
            cfg.cell_w,
            cfg.cell_h,
            TermConfig {
                local_fs: cfg.local_fs,
                ..TermConfig::default()
            },
        )),
        Condvar::new(),
    ));
    let term_bg = Arc::clone(&term);
    let pty_bps = cfg.pty_bps;

    thread::spawn(move || {
        let mut buf = [0u8; 16384];
        loop {
            match master_read.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if let Some(delay_us) = (n as u64 * 1_000_000).checked_div(pty_bps) {
                        if delay_us > 0 {
                            thread::sleep(Duration::from_micros(delay_us));
                        }
                    }
                    let replies = {
                        let (lock, cvar) = &*term_bg;
                        let mut vt = lock.lock().unwrap();
                        let r = vt.feed(&buf[..n]);
                        cvar.notify_all();
                        r
                    };
                    for rep in replies {
                        let _ = reply_write.write_all(&rep);
                        let _ = reply_write.flush();
                    }
                }
            }
        }
    });

    let script_text = if let Some(ref sp) = cfg.script {
        std::fs::read_to_string(sp).map_err(|e| format!("read script: {e}"))?
    } else {
        "wait_image 20000\nsleep 500\ndump 01_initial\nkey :q\\r\nexit 10000\n".to_string()
    };

    let run_start = Instant::now();
    let mut exited = false;
    for raw_line in script_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let cmd_name = parts.next().unwrap_or("");
        let arg = parts.next().unwrap_or("").trim();
        match cmd_name {
            "wait_image" => {
                let ms: u64 = arg.parse().unwrap_or(10_000);
                let ok = wait_for(
                    &term,
                    |vt| !vt.placements.is_empty(),
                    Duration::from_millis(ms),
                );
                if !ok {
                    eprintln!(
                        "[{:.0}ms] WARN: wait_image timed out",
                        run_start.elapsed().as_secs_f64() * 1000.0
                    );
                }
            }
            "wait_next_image" => {
                let ms: u64 = arg.parse().unwrap_or(10_000);
                let prev = {
                    let (lock, _) = &*term;
                    let vt = lock.lock().unwrap();
                    (vt.kitty_stats.placements, vt.kitty_stats.image_uploads)
                };
                let ok = wait_for(
                    &term,
                    |vt| (vt.kitty_stats.placements, vt.kitty_stats.image_uploads) != prev,
                    Duration::from_millis(ms),
                );
                if !ok {
                    eprintln!(
                        "[{:.0}ms] WARN: wait_next_image timed out",
                        run_start.elapsed().as_secs_f64() * 1000.0
                    );
                }
            }
            "wait_text" => {
                let mut sp = arg.splitn(2, char::is_whitespace);
                let ms: u64 = sp.next().unwrap_or("5000").parse().unwrap_or(5000);
                let needle = sp.next().unwrap_or("");
                let ok = wait_for(
                    &term,
                    |vt| vt.to_text().contains(needle),
                    Duration::from_millis(ms),
                );
                if !ok {
                    eprintln!(
                        "[{:.0}ms] WARN: wait_text({needle}) timed out",
                        run_start.elapsed().as_secs_f64() * 1000.0
                    );
                }
            }
            "sleep" => {
                let ms: u64 = arg.parse().unwrap_or(100);
                thread::sleep(Duration::from_millis(ms));
            }
            "key" => {
                let bytes = unescape_key(arg);
                let _ = master_write.write_all(&bytes);
                let _ = master_write.flush();
            }
            "dump" => {
                let (lock, _) = &*term;
                let vt = lock.lock().unwrap();
                let _ = std::fs::write(cfg.out_dir.join(format!("{arg}.txt")), vt.to_text());
                let _ = render::save_png(&vt, &cfg.out_dir.join(format!("{arg}.png")));
            }
            "mark" => {
                eprintln!(
                    "[{:.0}ms] MARK: {arg}",
                    run_start.elapsed().as_secs_f64() * 1000.0
                );
            }
            "exit" => {
                let ms: u64 = arg.parse().unwrap_or(10_000);
                let _ = wait_exit(&mut child, Duration::from_millis(ms));
                exited = true;
            }
            _ => {}
        }
    }

    if !exited {
        let _ = master_write.write_all(b":q\r");
        let _ = master_write.flush();
        let _ = wait_exit(&mut child, Duration::from_secs(5));
    }

    let vt_summary = {
        let (lock, _) = &*term;
        let vt = lock.lock().unwrap();
        format!(
            "VirtualTerm: total_kitty_bytes={} uploads={} placements={} deletes={} active_placements={}",
            vt.kitty_stats.total_bytes,
            vt.kitty_stats.image_uploads,
            vt.kitty_stats.placements,
            vt.kitty_stats.deletes,
            vt.placements.len()
        )
    };

    let report = analyze_trace(&trace_path, Some(&vt_summary));
    let _ = std::fs::write(cfg.out_dir.join("summary.txt"), &report);
    println!("{report}");

    let _ = std::fs::remove_dir_all(&temp_root);
    Ok(())
}

fn analyze_trace(path: &Path, vt_summary: Option<&str>) -> String {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return format!("Could not read trace at {}", path.display());
    };
    let events: Vec<Value> = raw
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .collect();

    let mut out = String::new();
    out.push_str(&format!("=== Trace Summary ({}) ===\n", path.display()));
    out.push_str(&format!("Total events: {}\n", events.len()));

    let first_t = |ev_name: &str| -> Option<f64> {
        events
            .iter()
            .find(|e| e.get("ev").and_then(|v| v.as_str()) == Some(ev_name))
            .and_then(|e| e.get("t_ms").and_then(|v| v.as_f64()))
    };

    if let Some(caps) = events
        .iter()
        .find(|e| e.get("ev").and_then(|v| v.as_str()) == Some("caps"))
    {
        out.push_str(&format!(
            "Caps: transfer={} local_fs={} force_whole={} probe_ms={} xtversion={:?} reply={:?}\n",
            caps.get("transfer").and_then(|v| v.as_str()).unwrap_or("?"),
            caps.get("local_fs")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            caps.get("force_whole")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            caps.get("probe_ms").and_then(|v| v.as_f64()).unwrap_or(0.0),
            caps.get("xtversion").and_then(|v| v.as_str()).unwrap_or(""),
            caps.get("raw_reply_preview")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
        ));
    }
    if let Some(ts) = events
        .iter()
        .find(|e| e.get("ev").and_then(|v| v.as_str()) == Some("term_size"))
    {
        out.push_str(&format!(
            "TermSize: {}x{} ({}x{} px, cell {}x{})\n",
            ts["cols"], ts["rows"], ts["width_px"], ts["height_px"], ts["cell_w"], ts["cell_h"]
        ));
    }

    out.push_str(&format!(
        "Milestones (t_ms): caps={:?} first_cdp_frame={:?} first_render={:?} first_flush={:?} first_load={:?}\n",
        first_t("caps"),
        first_t("cdp_frame"),
        first_t("frame_render"),
        first_t("writer_flush"),
        first_t("cdp_load"),
    ));

    let mut modes: HashMap<String, usize> = HashMap::new();
    let mut formats: HashMap<String, usize> = HashMap::new();
    let mut b64_ms = Vec::new();
    let mut dec_ms = Vec::new();
    let mut lay_ms = Vec::new();
    let mut tot_ms = Vec::new();
    let mut enc_kb = Vec::new();
    let mut bytes_out = Vec::new();
    for e in &events {
        if e.get("ev").and_then(|v| v.as_str()) == Some("frame_render") {
            let m = e
                .get("mode")
                .and_then(|v| v.as_str())
                .unwrap_or("?")
                .to_string();
            *modes.entry(m).or_insert(0) += 1;
            let f = e
                .get("format")
                .and_then(|v| v.as_str())
                .unwrap_or("?")
                .to_string();
            *formats.entry(f).or_insert(0) += 1;
            if let Some(v) = e.get("png_len").and_then(|v| v.as_f64()) {
                enc_kb.push(v / 1024.0);
            }
            if let Some(v) = e.get("b64_ms").and_then(|v| v.as_f64()) {
                b64_ms.push(v);
            }
            if let Some(v) = e.get("decode_ms").and_then(|v| v.as_f64()) {
                dec_ms.push(v);
            }
            if let Some(v) = e.get("layers_ms").and_then(|v| v.as_f64()) {
                lay_ms.push(v);
            }
            if let Some(v) = e.get("total_ms").and_then(|v| v.as_f64()) {
                tot_ms.push(v);
            }
            if let Some(v) = e.get("bytes_out").and_then(|v| v.as_f64()) {
                bytes_out.push(v);
            }
        }
    }
    let format_switches = events
        .iter()
        .filter(|e| e.get("ev").and_then(|v| v.as_str()) == Some("screencast_format"))
        .count();
    let write_ms: Vec<f64> = events
        .iter()
        .filter(|e| e.get("ev").and_then(|v| v.as_str()) == Some("writer_flush"))
        .filter_map(|e| e.get("write_ms").and_then(|v| v.as_f64()))
        .collect();

    let mut wait_ms: Vec<f64> = events
        .iter()
        .filter(|e| e.get("ev").and_then(|v| v.as_str()) == Some("writer_flush"))
        .filter_map(|e| e.get("wait_ms").and_then(|v| v.as_f64()))
        .collect();
    let dropped_submits = events
        .iter()
        .filter(|e| {
            e.get("ev").and_then(|v| v.as_str()) == Some("writer_submit")
                && e.get("dropped").and_then(|v| v.as_bool()) == Some(true)
        })
        .count();
    let idle_flattens = events
        .iter()
        .filter(|e| e.get("ev").and_then(|v| v.as_str()) == Some("idle_flatten"))
        .count();

    out.push_str(&format!(
        "Frame renders: {} modes={:?} formats={:?} format_switches={} idle_flattens={} dropped_submits={}\n",
        tot_ms.len(),
        modes,
        formats,
        format_switches,
        idle_flattens,
        dropped_submits
    ));
    out.push_str(&format!("  enc_kb:    {}\n", stats_line(&mut enc_kb)));
    out.push_str(&format!("  b64_ms:    {}\n", stats_line(&mut b64_ms)));
    out.push_str(&format!("  decode_ms: {}\n", stats_line(&mut dec_ms)));
    out.push_str(&format!("  layers_ms: {}\n", stats_line(&mut lay_ms)));
    out.push_str(&format!("  total_ms:  {}\n", stats_line(&mut tot_ms)));
    out.push_str(&format!("  wait_ms:   {}\n", stats_line(&mut wait_ms)));
    out.push_str(&format!(
        "  write_ms:  {}\n",
        stats_line(&mut write_ms.clone())
    ));
    out.push_str(&format!("  bytes_out: {}\n", stats_line(&mut bytes_out)));

    // Key-to-frame latency table for j/k
    out.push_str("Key-to-frame latency (j/k):\n");
    for (idx, e) in events.iter().enumerate() {
        if e.get("ev").and_then(|v| v.as_str()) != Some("input_key") {
            continue;
        }
        let code = e.get("code").and_then(|v| v.as_str()).unwrap_or("");
        if code != "Char('j')" && code != "Char('k')" {
            continue;
        }
        let t_key = e.get("t_ms").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let next_cdp = events[idx + 1..]
            .iter()
            .find(|x| x.get("ev").and_then(|v| v.as_str()) == Some("cdp_frame"));
        let next_ren = events[idx + 1..]
            .iter()
            .enumerate()
            .find(|(_, x)| x.get("ev").and_then(|v| v.as_str()) == Some("frame_render"));
        let next_flu = next_ren.and_then(|(off, _)| {
            events[idx + 1 + off + 1..]
                .iter()
                .find(|x| x.get("ev").and_then(|v| v.as_str()) == Some("writer_flush"))
        });
        let dt = |ev: Option<&Value>| {
            ev.and_then(|x| x.get("t_ms").and_then(|v| v.as_f64()))
                .map(|t| format!("{:.1}ms", t - t_key))
                .unwrap_or_else(|| "-".to_string())
        };
        let mode = next_ren
            .and_then(|(_, x)| x.get("mode").and_then(|v| v.as_str()))
            .unwrap_or("-");
        let fmt = next_ren
            .and_then(|(_, x)| x.get("format").and_then(|v| v.as_str()))
            .unwrap_or("-");
        let bytes = next_ren
            .and_then(|(_, x)| x.get("bytes_out").and_then(|v| v.as_u64()))
            .unwrap_or(0);
        let wms = next_flu
            .and_then(|x| x.get("write_ms").and_then(|v| v.as_f64()))
            .unwrap_or(0.0);
        out.push_str(&format!(
            "  {code} @ {t_key:.1}ms -> cdp_frame={} render={} flush={} (write={wms:.2}ms) fmt={fmt} mode={mode} bytes={bytes}\n",
            dt(next_cdp),
            dt(next_ren.map(|(_, x)| x)),
            dt(next_flu),
        ));
    }

    if let Some(vt) = vt_summary {
        out.push_str(vt);
        out.push('\n');
    }
    out
}

fn stats_line(vals: &mut [f64]) -> String {
    if vals.is_empty() {
        return "none".to_string();
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    let n = vals.len();
    let p50 = vals[n / 2];
    let p95 = vals[(n * 95 / 100).min(n - 1)];
    format!(
        "min={:.2} p50={:.2} p95={:.2} max={:.2}",
        vals[0],
        p50,
        p95,
        vals[n - 1]
    )
}

fn unescape_key(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'r' => {
                    out.push(b'\r');
                    i += 2;
                    continue;
                }
                b'n' => {
                    out.push(b'\n');
                    i += 2;
                    continue;
                }
                b'x' if i + 3 < bytes.len() => {
                    if let Ok(hex) = std::str::from_utf8(&bytes[i + 2..i + 4]) {
                        if let Ok(v) = u8::from_str_radix(hex, 16) {
                            out.push(v);
                            i += 4;
                            continue;
                        }
                    }
                }
                _ => {}
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

fn wait_for<F>(term: &Arc<(Mutex<VirtualTerm>, Condvar)>, pred: F, timeout: Duration) -> bool
where
    F: Fn(&VirtualTerm) -> bool,
{
    let (lock, cvar) = &**term;
    let deadline = Instant::now() + timeout;
    let mut guard = lock.lock().unwrap();
    while !pred(&guard) {
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return false;
        }
        let (g, _) = cvar.wait_timeout(guard, rem).unwrap();
        guard = g;
    }
    true
}

fn wait_exit(child: &mut Child, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Ok(Some(_)) = child.try_wait() {
            return true;
        }
        thread::sleep(Duration::from_millis(25));
    }
    let _ = child.kill();
    let _ = child.wait();
    false
}

fn open_pty(cols: u16, rows: u16, xpixel: u16, ypixel: u16) -> (RawFd, RawFd) {
    unsafe {
        let master = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC);
        assert!(master >= 0, "posix_openpt failed");
        assert_eq!(libc::grantpt(master), 0, "grantpt failed");
        assert_eq!(libc::unlockpt(master), 0, "unlockpt failed");
        #[cfg(target_os = "linux")]
        let name = {
            let mut buf = [0 as libc::c_char; 128];
            assert_eq!(libc::ptsname_r(master, buf.as_mut_ptr(), buf.len()), 0);
            CStr::from_ptr(buf.as_ptr()).to_owned()
        };
        #[cfg(not(target_os = "linux"))]
        let name = CStr::from_ptr(libc::ptsname(master)).to_owned();
        let slave = libc::open(
            name.as_ptr(),
            libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC,
        );
        assert!(slave >= 0, "open slave pty failed");
        let ws = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: xpixel,
            ws_ypixel: ypixel,
        };
        libc::ioctl(master, libc::TIOCSWINSZ, &ws);
        (master, slave)
    }
}
