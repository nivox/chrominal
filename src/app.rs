use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::base64;
use crate::cli::CliArgs;
use crate::engine::cdp::{self, FrameDecoder};
use crate::engine::chrome::{self, ChromeProcess, WindowTracker};
use crate::profile;
use crate::term::graphics::{self, TempFrameDir};
use crate::term::layers::Layers;
use crate::term::size::TermSize;
use crate::term::tty::{self, RawTty, WriterThread};

enum AppEvent {
    InputBytes(Vec<u8>),
    Cdp(Value),
    CdpClosed,
    WriterIdle,
}

pub fn run(args: CliArgs) -> Result<(), String> {
    tty::install_signal_handlers();
    let chrome_bin = chrome::discover_chrome(args.chrome.as_deref())?;
    let profile_dir = profile::default_profile_dir()?;
    let _profile_guard = profile::prepare_profile(&profile_dir)?;

    let mut raw_tty = RawTty::enter()?;
    let (caps, mut temp_dir) = graphics::probe_terminal_caps()?;
    let mut term_size = TermSize::query()?;
    raw_tty
        .enter_alt_screen()
        .map_err(|e| format!("failed to enter alt screen: {e}"))?;

    let (mut chrome, mut cdp_reader) = ChromeProcess::spawn(&chrome_bin, &profile_dir, args.scale)?;

    let (tx, rx) = mpsc::channel::<AppEvent>();

    // Thread 2: CDP reader
    let cdp_tx = tx.clone();
    thread::spawn(move || {
        let mut decoder = FrameDecoder::default();
        let mut buf = [0u8; 65536];
        loop {
            match cdp::read_next_chunk(&mut cdp_reader, &mut buf) {
                Ok(0) | Err(_) => {
                    let _ = cdp_tx.send(AppEvent::CdpClosed);
                    break;
                }
                Ok(n) => {
                    for val in decoder.push(&buf[..n]).into_iter().flatten() {
                        if cdp_tx.send(AppEvent::Cdp(val)).is_err() {
                            return;
                        }
                    }
                }
            }
        }
    });

    // Thread 3: Input reader
    let input_tx = tx.clone();
    thread::spawn(move || {
        let mut buf = [0u8; 256];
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
                if input_tx
                    .send(AppEvent::InputBytes(buf[..n as usize].to_vec()))
                    .is_err()
                {
                    return;
                }
            }
        }
    });

    // Thread 4: Background PTY writer
    let writer_tx = tx;
    let writer = WriterThread::spawn(Some(Box::new(move || {
        let _ = writer_tx.send(AppEvent::WriterIdle);
    })));

    let force_whole = args.whole_frame || caps.force_whole_frame;
    let mut layers = Layers::new();
    let mut window_tracker = WindowTracker::new(cfg!(target_os = "macos"));
    let get_targets_id = chrome.send("Target.getTargets", json!({}), None)?;
    let mut attach_id: Option<u64> = None;
    let mut session_id: Option<String> = None;
    let mut last_activity = Instant::now();
    let mut last_ack = Instant::now() - Duration::from_secs(1);
    let mut last_resize_poll = Instant::now();
    let mut focused = true;

    loop {
        if tty::exit_requested() {
            break;
        }

        // Collect first event, then drain all queued events for burst coalescing.
        let mut batch = Vec::new();
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(ev) => {
                batch.push(ev);
                while let Ok(more) = rx.try_recv() {
                    batch.push(more);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }

        let mut newest_frame: Option<String> = None;
        let mut quit = false;

        for ev in batch {
            match ev {
                AppEvent::InputBytes(bytes) => {
                    last_activity = Instant::now();
                    if bytes.windows(3).any(|w| w == b"\x1b[I") {
                        focused = true;
                    }
                    if bytes.windows(3).any(|w| w == b"\x1b[O") {
                        focused = false;
                    }
                    if bytes.contains(&b'q') || bytes.contains(&3) {
                        quit = true;
                    }
                }
                AppEvent::CdpClosed => {
                    if chrome.watchdog_triggered() {
                        writer.shutdown();
                        return Err("Chrome startup timed out".to_string());
                    }
                    quit = true;
                }
                AppEvent::WriterIdle => {}
                AppEvent::Cdp(msg) => {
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
                                attach_id = Some(chrome.send(
                                    "Target.createTarget",
                                    json!({ "url": args.url }),
                                    None,
                                )?);
                            }
                        } else if Some(id) == attach_id {
                            if let Some(sid) =
                                msg.pointer("/result/sessionId").and_then(|v| v.as_str())
                            {
                                session_id = Some(sid.to_string());
                                start_page_session(
                                    &mut chrome,
                                    sid,
                                    term_size,
                                    args.scale,
                                    &args.url,
                                    &mut window_tracker,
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
                    } else if msg.get("method").and_then(|v| v.as_str())
                        == Some("Page.screencastFrame")
                    {
                        if let Some(frame_id) =
                            msg.pointer("/params/sessionId").and_then(|v| v.as_i64())
                        {
                            chrome.ack_queue.push_back(frame_id);
                        }
                        if let Some(data_b64) = msg.pointer("/params/data").and_then(|v| v.as_str())
                        {
                            newest_frame = Some(data_b64.to_string());
                        }
                    }
                }
            }
        }

        if quit {
            break;
        }

        // Render only the newest coalesced screencast frame.
        if let Some(data_b64) = newest_frame {
            render_frame(
                &data_b64,
                term_size,
                force_whole,
                &mut layers,
                &mut temp_dir,
                &writer,
            );
        } else {
            let mut out = Vec::new();
            if layers.maybe_idle_flatten(0, &mut temp_dir, &mut out) && !out.is_empty() {
                writer.submit(out);
            }
        }

        // Adaptive ack pacing: immediate when active, 100 ms idle, 500 ms unfocused.
        if let Some(sid) = session_id.as_deref() {
            let ack_interval = if !focused {
                Duration::from_millis(500)
            } else if last_activity.elapsed() <= Duration::from_millis(500) {
                Duration::ZERO
            } else {
                Duration::from_millis(100)
            };
            if !chrome.ack_queue.is_empty() && last_ack.elapsed() >= ack_interval {
                let _ = chrome.ack_next_screencast(sid);
                last_ack = Instant::now();
            }
        }

        // Resize polling (SIGWINCH or 100 ms poll).
        if tty::take_resized() || last_resize_poll.elapsed() >= Duration::from_millis(100) {
            last_resize_poll = Instant::now();
            if let Ok(new_size) = TermSize::query() {
                if new_size != term_size {
                    term_size = new_size;
                    let mut out = Vec::new();
                    layers.reset(&mut out);
                    if !out.is_empty() {
                        writer.submit(out);
                    }
                    if let Some(sid) = session_id.as_deref() {
                        let _ = resize_viewport(
                            &mut chrome,
                            sid,
                            term_size,
                            args.scale,
                            &mut window_tracker,
                        );
                    }
                }
            }
        }
    }

    chrome.shutdown();
    writer.shutdown();
    drop(raw_tty);
    Ok(())
}

fn render_frame(
    data_b64: &str,
    term_size: TermSize,
    force_whole: bool,
    layers: &mut Layers,
    temp_dir: &mut Option<TempFrameDir>,
    writer: &WriterThread,
) {
    let Ok(png_bytes) = base64::decode(data_b64) else {
        return;
    };
    if force_whole {
        let seq = graphics::encode_whole_png_frame(
            &png_bytes,
            1,
            1,
            0,
            0,
            term_size.cols,
            term_size.rows,
        );
        writer.submit(seq);
        return;
    }
    let Ok((w, h, rgba)) = graphics::decode_png_rgba(&png_bytes) else {
        return;
    };
    let rgb = graphics::rgba_to_rgb(&rgba);
    let (cw, cropped) = WindowTracker::crop_rgb_if_clamped(&rgb, w, h, term_size.width_px as u32);
    let (cell_w, cell_h) = term_size.cell_px();
    let mut out = Vec::new();
    layers.update(
        &cropped, cw, h, cell_w, cell_h, 0, false, temp_dir, &mut out,
    );
    if !out.is_empty() {
        writer.submit(out);
    }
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
    term_size: TermSize,
    scale: f64,
    url: &str,
    wt: &mut WindowTracker,
) -> Result<(), String> {
    chrome.send("Page.enable", json!({}), Some(sid))?;
    resize_viewport(chrome, sid, term_size, scale, wt)?;
    chrome.send("Page.navigate", json!({ "url": url }), Some(sid))?;
    Ok(())
}

fn resize_viewport(
    chrome: &mut ChromeProcess,
    sid: &str,
    term_size: TermSize,
    scale: f64,
    wt: &mut WindowTracker,
) -> Result<(), String> {
    let css_w = ((term_size.width_px as f64) / scale).round().max(1.0) as u32;
    let css_h = ((term_size.height_px as f64) / scale).round().max(1.0) as u32;
    let _ = wt.desired_window_bounds((css_w, css_h));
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
