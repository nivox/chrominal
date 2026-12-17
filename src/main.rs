mod base64;
mod cli;
mod engine;
mod profile;
mod term;

use std::io::{self, Write};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

use crate::engine::cdp::{self, FrameDecoder};
use crate::engine::chrome::{self, ChromeProcess};
use crate::term::graphics;
use crate::term::size::TermSize;
use crate::term::tty::{self, RawTty};

enum Event {
    Key(u8),
    Cdp(Value),
    CdpClosed,
}

fn main() {
    if let Err(e) = run() {
        eprintln!("chrominal: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args = cli::parse_env()?;
    if args.show_help {
        print!("{}", cli::usage());
        return Ok(());
    }
    if args.show_version {
        println!("chrominal {}", cli::VERSION);
        return Ok(());
    }

    tty::install_signal_handlers();
    let chrome_bin = chrome::discover_chrome(args.chrome.as_deref())?;
    let profile_dir = profile::default_profile_dir()?;
    let _profile_guard = profile::prepare_profile(&profile_dir)?;

    let mut raw_tty = RawTty::enter()?;
    graphics::probe_kitty_graphics()?;
    let term_size = TermSize::query()?;
    raw_tty
        .enter_alt_screen()
        .map_err(|e| format!("failed to enter alt screen: {e}"))?;

    let (mut chrome, mut cdp_reader) = ChromeProcess::spawn(&chrome_bin, &profile_dir, args.scale)?;

    let (tx, rx) = mpsc::channel::<Event>();
    let cdp_tx = tx.clone();
    thread::spawn(move || {
        let mut decoder = FrameDecoder::default();
        let mut buf = [0u8; 65536];
        loop {
            match cdp::read_next_chunk(&mut cdp_reader, &mut buf) {
                Ok(0) | Err(_) => {
                    let _ = cdp_tx.send(Event::CdpClosed);
                    break;
                }
                Ok(n) => {
                    for val in decoder.push(&buf[..n]).into_iter().flatten() {
                        if cdp_tx.send(Event::Cdp(val)).is_err() {
                            return;
                        }
                    }
                }
            }
        }
    });

    let input_tx = tx;
    thread::spawn(move || {
        let mut buf = [0u8; 64];
        loop {
            let mut pfd = libc::pollfd {
                fd: libc::STDIN_FILENO,
                events: libc::POLLIN,
                revents: 0,
            };
            let rc = unsafe { libc::poll(&mut pfd, 1, 50) };
            if rc > 0 {
                let n = unsafe {
                    libc::read(libc::STDIN_FILENO, buf.as_mut_ptr() as *mut _, buf.len())
                };
                if n <= 0 {
                    break;
                }
                for &b in &buf[..n as usize] {
                    if input_tx.send(Event::Key(b)).is_err() {
                        return;
                    }
                }
            }
        }
    });

    let get_targets_id = chrome.send("Target.getTargets", json!({}), None)?;
    let mut attach_id: Option<u64> = None;
    let mut session_id: Option<String> = None;

    let css_w = ((term_size.width_px as f64) / args.scale).round().max(1.0) as u32;
    let css_h = ((term_size.height_px as f64) / args.scale).round().max(1.0) as u32;

    loop {
        if tty::exit_requested() {
            break;
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Event::Key(b)) => {
                if b == b'q' || b == 3 {
                    break;
                }
            }
            Ok(Event::CdpClosed) => {
                if chrome.watchdog_triggered() {
                    return Err("Chrome startup timed out".to_string());
                }
                break;
            }
            Ok(Event::Cdp(msg)) => {
                chrome.disarm_watchdog();
                if let Some(id) = msg.get("id").and_then(|v| v.as_u64()) {
                    if id == get_targets_id {
                        if let Some(tid) = first_page_target(&msg) {
                            attach_id = Some(chrome.send(
                                "Target.attachToTarget",
                                json!({ "targetId": tid, "flatten": true }),
                                None,
                            )?);
                        } else {
                            let create_id = chrome.send(
                                "Target.createTarget",
                                json!({ "url": args.url }),
                                None,
                            )?;
                            attach_id = Some(create_id);
                        }
                    } else if Some(id) == attach_id {
                        if let Some(sid) = msg.pointer("/result/sessionId").and_then(|v| v.as_str())
                        {
                            session_id = Some(sid.to_string());
                            start_page_session(
                                &mut chrome,
                                sid,
                                css_w,
                                css_h,
                                args.scale,
                                &args.url,
                            )?;
                        } else if let Some(tid) =
                            msg.pointer("/result/targetId").and_then(|v| v.as_str())
                        {
                            attach_id = Some(chrome.send(
                                "Target.attachToTarget",
                                json!({ "targetId": tid, "flatten": true }),
                                None,
                            )?);
                        }
                    }
                } else if msg.get("method").and_then(|v| v.as_str()) == Some("Page.screencastFrame")
                {
                    if let Some(sid) = session_id.as_deref() {
                        if let Some(frame_id) =
                            msg.pointer("/params/sessionId").and_then(|v| v.as_i64())
                        {
                            chrome.ack_queue.push_back(frame_id);
                        }
                        if let Some(data_b64) = msg.pointer("/params/data").and_then(|v| v.as_str())
                        {
                            if let Ok(png_bytes) = base64::decode(data_b64) {
                                let seq = graphics::encode_whole_png_frame(
                                    &png_bytes,
                                    1,
                                    1,
                                    0,
                                    0,
                                    term_size.cols,
                                    term_size.rows,
                                );
                                let mut out = io::stdout().lock();
                                let _ = out.write_all(&seq);
                                let _ = out.flush();
                            }
                        }
                        let _ = chrome.ack_next_screencast(sid);
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    chrome.shutdown();
    drop(raw_tty);
    Ok(())
}

fn first_page_target(msg: &Value) -> Option<&str> {
    msg.pointer("/result/targetInfos")?
        .as_array()?
        .iter()
        .find(|t| t.get("type").and_then(|v| v.as_str()) == Some("page"))
        .and_then(|t| t.get("targetId").and_then(|v| v.as_str()))
}

fn start_page_session(
    chrome: &mut ChromeProcess,
    sid: &str,
    css_w: u32,
    css_h: u32,
    scale: f64,
    url: &str,
) -> Result<(), String> {
    chrome.send("Page.enable", json!({}), Some(sid))?;
    chrome.send(
        "Emulation.setDeviceMetricsOverride",
        json!({
            "width": css_w,
            "height": css_h,
            "deviceScaleFactor": scale,
            "mobile": false,
        }),
        Some(sid),
    )?;
    chrome.send("Page.navigate", json!({ "url": url }), Some(sid))?;
    chrome.send(
        "Page.startScreencast",
        json!({
            "format": "png",
            "maxWidth": (css_w as f64 * scale).round() as u32,
            "maxHeight": (css_h as f64 * scale).round() as u32,
            "everyNthFrame": 1,
        }),
        Some(sid),
    )?;
    Ok(())
}
