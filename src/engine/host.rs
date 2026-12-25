use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use clap::Parser;
use serde_json::{json, Value};

use super::cdp::{self, FrameDecoder};
use super::chrome::ChromeProcess;
pub use super::client::{ChromeClient, ChromeHostConfig};
use super::mux::{ClientId, HostMux, MuxAction};
use crate::profile;
use crate::term::tty;

enum HostEvent {
    ClientConnected {
        client_id: ClientId,
        writer: UnixStream,
    },
    ClientMsg {
        client_id: ClientId,
        msg: Value,
    },
    ClientDisconnected {
        client_id: ClientId,
    },
    ChromeMsg(Value),
    ChromeRawSessionEvent {
        session_id: String,
        raw_with_nul: Vec<u8>,
    },
    ChromeClosed,
}

#[derive(Parser, Debug)]
#[command(name = "chrominal-host")]
struct HostArgs {
    #[arg(long = "profile")]
    profile_dir: PathBuf,
    #[arg(long = "chrome")]
    chrome_bin: PathBuf,
    #[arg(long, default_value_t = 1.0)]
    scale: f64,
    #[arg(long)]
    no_autoplay: bool,
    #[arg(long = "chrome-arg", allow_hyphen_values = true)]
    chrome_args: Vec<String>,
    #[arg(long)]
    keep_history: bool,
}

fn parse_host_args(args: &[String]) -> Result<HostArgs, String> {
    HostArgs::try_parse_from(
        std::iter::once("chrominal-host").chain(args.iter().map(String::as_str)),
    )
    .map_err(|e| e.to_string())
}

fn bind_host_socket(sock_path: &Path) -> Result<UnixListener, String> {
    let _ = fs::remove_file(sock_path);
    let listener = UnixListener::bind(sock_path)
        .map_err(|e| format!("failed to bind {}: {e}", sock_path.display()))?;
    fs::set_permissions(sock_path, fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("failed to chmod {}: {e}", sock_path.display()))?;
    Ok(listener)
}

pub fn run_host_cli(args: &[String]) -> Result<(), String> {
    let cfg = parse_host_args(args)?;
    tty::install_signal_handlers();

    let _profile_guard = profile::prepare_profile(&cfg.profile_dir)?;
    let sock_path = profile::socket_path(&cfg.profile_dir);
    let listener = bind_host_socket(&sock_path)?;

    let (mut chrome, cdp_reader) = ChromeProcess::spawn(
        &cfg.chrome_bin,
        &cfg.profile_dir,
        cfg.scale,
        cfg.no_autoplay,
        &cfg.chrome_args,
    )?;

    let (tx, rx) = mpsc::channel::<HostEvent>();
    spawn_chrome_reader(cdp_reader, tx.clone());
    spawn_accept_loop(listener, tx);

    let mut mux = HostMux::new();
    let init_id = mux.alloc_chrome_id();
    let _ = chrome.send_raw(&json!({
        "id": init_id,
        "method": "Target.setDiscoverTargets",
        "params": { "discover": true },
    }));

    let mut writers: HashMap<ClientId, UnixStream> = HashMap::new();
    let started_at = Instant::now();

    loop {
        if tty::exit_requested() {
            break;
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(ev) => {
                if handle_host_event(ev, &mut mux, &mut chrome, &mut writers) {
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if !mux.has_ever_had_client && started_at.elapsed() >= Duration::from_secs(10) {
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }

        if mux.has_ever_had_client && writers.is_empty() {
            let _start_lock = profile::acquire_start_lock(&cfg.profile_dir);
            let mut reconnected = false;
            while let Ok(ev) = rx.try_recv() {
                if handle_host_event(ev, &mut mux, &mut chrome, &mut writers) {
                    reconnected = false;
                    break;
                }
                if !writers.is_empty() {
                    reconnected = true;
                }
            }
            if reconnected {
                continue;
            }
            chrome.shutdown();
            if !cfg.keep_history {
                profile::cleanup_chrome_history(&cfg.profile_dir);
            }
            let _ = fs::remove_file(&sock_path);
            return Ok(());
        }
    }

    chrome.shutdown();
    if !cfg.keep_history {
        profile::cleanup_chrome_history(&cfg.profile_dir);
    }
    let _ = fs::remove_file(&sock_path);
    Ok(())
}

fn handle_host_event(
    ev: HostEvent,
    mux: &mut HostMux,
    chrome: &mut ChromeProcess,
    writers: &mut HashMap<ClientId, UnixStream>,
) -> bool {
    match ev {
        HostEvent::ClientConnected { client_id, writer } => {
            mux.on_client_connected(client_id);
            writers.insert(client_id, writer);
            false
        }
        HostEvent::ClientMsg { client_id, msg } => {
            let actions = mux.on_client_msg(client_id, msg);
            dispatch_actions(actions, chrome, writers);
            false
        }
        HostEvent::ClientDisconnected { client_id } => {
            writers.remove(&client_id);
            let actions = mux.on_client_disconnected(client_id);
            dispatch_actions(actions, chrome, writers);
            false
        }
        HostEvent::ChromeMsg(msg) => {
            chrome.disarm_watchdog();
            let actions = mux.on_chrome_msg(msg);
            dispatch_actions(actions, chrome, writers);
            false
        }
        HostEvent::ChromeRawSessionEvent {
            session_id,
            raw_with_nul,
        } => {
            chrome.disarm_watchdog();
            if let Some(&client_id) = mux.session_owner.get(&session_id) {
                if let Some(writer) = writers.get_mut(&client_id) {
                    let _ = cdp::write_raw_frame(writer, &raw_with_nul);
                }
            }
            false
        }
        HostEvent::ChromeClosed => true,
    }
}

fn dispatch_actions(
    actions: Vec<MuxAction>,
    chrome: &mut ChromeProcess,
    writers: &mut HashMap<ClientId, UnixStream>,
) {
    for action in actions {
        match action {
            MuxAction::ToChrome(msg) => {
                let _ = chrome.send_raw(&msg);
            }
            MuxAction::ToClient(client_id, msg) => {
                if let Some(writer) = writers.get_mut(&client_id) {
                    let _ = cdp::write_frame(writer, &msg);
                }
            }
        }
    }
}

fn extract_quoted_field(slice: &[u8], needle: &[u8]) -> Option<String> {
    let pos = memchr::memmem::find(slice, needle)?;
    let start = pos + needle.len();
    let rel_end = memchr::memchr(b'"', &slice[start..])?;
    let sid = std::str::from_utf8(&slice[start..start + rel_end]).ok()?;
    (!sid.is_empty()).then(|| sid.to_string())
}

fn extract_screencast_session_id(raw: &[u8]) -> Option<String> {
    let head_len = raw.len().min(128);
    let head = &raw[..head_len];
    memchr::memmem::find(head, b"\"method\":\"Page.screencastFrame\"")?;
    let needle = b"\"sessionId\":\"";
    // Chrome puts top-level sessionId near the start or end of the JSON object;
    // check the tail first so we never scan megabytes of base64 image data.
    let tail_start = raw.len().saturating_sub(512);
    [&raw[tail_start..], head]
        .into_iter()
        .find_map(|slice| extract_quoted_field(slice, needle))
}

fn spawn_chrome_reader(mut reader: fs::File, tx: mpsc::Sender<HostEvent>) {
    thread::spawn(move || {
        let mut decoder = FrameDecoder::default();
        let mut buf = [0u8; 65536];
        loop {
            match cdp::read_next_chunk(&mut reader, &mut buf) {
                Ok(0) | Err(_) => {
                    let _ = tx.send(HostEvent::ChromeClosed);
                    break;
                }
                Ok(n) => {
                    for mut raw in decoder.push_raw(&buf[..n]) {
                        if let Some(session_id) = extract_screencast_session_id(&raw) {
                            raw.push(0);
                            if tx
                                .send(HostEvent::ChromeRawSessionEvent {
                                    session_id,
                                    raw_with_nul: raw,
                                })
                                .is_err()
                            {
                                return;
                            }
                            continue;
                        }
                        if let Ok(val) = serde_json::from_slice::<Value>(&raw) {
                            if tx.send(HostEvent::ChromeMsg(val)).is_err() {
                                return;
                            }
                        }
                    }
                }
            }
        }
    });
}

fn spawn_accept_loop(listener: UnixListener, tx: mpsc::Sender<HostEvent>) {
    thread::spawn(move || {
        let mut next_client_id: ClientId = 1;
        for stream in listener.incoming() {
            let Ok(stream) = stream else {
                break;
            };
            let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
            let Ok(reader) = stream.try_clone() else {
                continue;
            };
            let client_id = next_client_id;
            next_client_id += 1;
            if tx
                .send(HostEvent::ClientConnected {
                    client_id,
                    writer: stream,
                })
                .is_err()
            {
                break;
            }
            spawn_client_reader(client_id, reader, tx.clone());
        }
    });
}

fn spawn_client_reader(client_id: ClientId, mut reader: UnixStream, tx: mpsc::Sender<HostEvent>) {
    thread::spawn(move || {
        let mut decoder = FrameDecoder::default();
        let mut buf = [0u8; 16384];
        loop {
            match cdp::read_next_chunk(&mut reader, &mut buf) {
                Ok(0) | Err(_) => {
                    let _ = tx.send(HostEvent::ClientDisconnected { client_id });
                    break;
                }
                Ok(n) => {
                    for val in decoder.push(&buf[..n]).into_iter().flatten() {
                        if tx
                            .send(HostEvent::ClientMsg {
                                client_id,
                                msg: val,
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                }
            }
        }
    });
}
