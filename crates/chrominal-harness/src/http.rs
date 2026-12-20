use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::thread;

use serde_json::Value;

pub struct FixtureServer {
    pub base_url: String,
    stop: Arc<AtomicBool>,
    beacons: Arc<Mutex<Vec<Value>>>,
}

impl FixtureServer {
    pub fn start() -> Self {
        Self::start_with_dir(None)
    }

    pub fn start_with_dir(root: Option<PathBuf>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fixture HTTP server");
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let beacons: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let beacons_bg = Arc::clone(&beacons);

        thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let root_dir = root.clone();
                        let beacons_tx = Arc::clone(&beacons_bg);
                        thread::spawn(move || {
                            let _ = stream.set_nonblocking(false);
                            let _ = stream
                                .set_read_timeout(Some(std::time::Duration::from_millis(500)));
                            let req = read_http_request(&mut stream);
                            if req.is_empty() {
                                return;
                            }
                            let req_str = String::from_utf8_lossy(&req);
                            let mut parts = req_str.lines().next().unwrap_or("").split_whitespace();
                            let method = parts.next().unwrap_or("GET");
                            let raw_path = parts.next().unwrap_or("/");
                            let path = raw_path.split('?').next().unwrap_or(raw_path);

                            let (status, content_type, body) =
                                if method == "POST" && path == "/__beacon" {
                                    if let Some(body_idx) = req_str.find("\r\n\r\n") {
                                        let body_str = &req_str[body_idx + 4..];
                                        if let Ok(val) = serde_json::from_str::<Value>(body_str) {
                                            if let Ok(mut guard) = beacons_tx.lock() {
                                                guard.push(val);
                                            }
                                        }
                                    }
                                    ("200 OK", "application/json", b"{\"ok\":true}".to_vec())
                                } else if let Some(dir) = &root_dir {
                                    if let Some((ct, bytes)) = serve_static_file(dir, path) {
                                        ("200 OK", ct, bytes)
                                    } else {
                                        (
                                            "200 OK",
                                            "text/html; charset=utf-8",
                                            page_for(path).into_bytes(),
                                        )
                                    }
                                } else {
                                    (
                                        "200 OK",
                                        "text/html; charset=utf-8",
                                        page_for(path).into_bytes(),
                                    )
                                };

                            let resp = format!(
                                "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            let _ = stream.write_all(resp.as_bytes());
                            let _ = stream.write_all(&body);
                            let _ = stream.flush();
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            base_url: format!("http://{addr}"),
            stop,
            beacons,
        }
    }

    pub fn take_beacons(&self) -> Vec<Value> {
        let mut guard = self.beacons.lock().unwrap();
        std::mem::take(&mut *guard)
    }
}

fn read_http_request(stream: &mut std::net::TcpStream) -> Vec<u8> {
    let mut buf = Vec::with_capacity(2048);
    let mut tmp = [0u8; 2048];
    let mut expected_total: Option<usize> = None;
    loop {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if expected_total.is_none() {
                    if let Some(hdr_end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&buf[..hdr_end]);
                        let content_len = headers
                            .lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                            .unwrap_or(0);
                        expected_total = Some(hdr_end + 4 + content_len);
                    }
                }
                if let Some(total) = expected_total {
                    if buf.len() >= total {
                        break;
                    }
                }
            }
            Err(_) => break,
        }
    }
    buf
}

fn serve_static_file(root: &Path, path: &str) -> Option<(&'static str, Vec<u8>)> {
    let rel = path.trim_start_matches('/');
    let rel = if rel.is_empty() { "index.html" } else { rel };
    let root_canon = root.canonicalize().ok()?;
    let candidate = root_canon.join(rel).canonicalize().ok()?;
    if !candidate.starts_with(&root_canon) || !candidate.is_file() {
        return None;
    }
    let bytes = std::fs::read(&candidate).ok()?;
    let ct = match candidate
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
    };
    Some((ct, bytes))
}

impl Drop for FixtureServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn page_for(path: &str) -> String {
    match path {
        "/second" => r#"<!doctype html>
<html><head><title>Second Page</title></head>
<body style="margin:0;background:#1e3a5f;color:#fff;font-family:sans-serif;padding:32px;">
<h1>Second Fixture Page</h1>
<p>Navigation target reached.</p>
<a href="/">Back Home</a>
</body></html>"#
            .to_string(),
        "/hn" => {
            let mut rows = String::new();
            for i in 1..=100 {
                rows.push_str(&format!(
                    r#"<tr><td style="color:#828282;text-align:right;padding:3px 6px;">{i}.</td><td style="padding:3px 4px;"><a href="/second" style="color:#000;text-decoration:none;">Show HN: Terminal browser story item #{i} with realistic title length</a> <span style="color:#828282;font-size:11px;">(example{i}.org)</span></td></tr>
<tr><td></td><td style="color:#828282;font-size:11px;padding:0 4px 8px;">{} points by user{i} 2 hours ago | <a href="/second" style="color:#828282;">{} comments</a></td></tr>"#,
                    10 + (i * 7) % 300,
                    (i * 13) % 180
                ));
            }
            format!(
                r#"<!doctype html>
<html><head><title>Hacker News Fixture</title></head>
<body style="margin:0;background:#fff;font-family:Verdana,Geneva,sans-serif;font-size:13px;">
<div style="width:85%;margin:8px auto;background:#f6f6ef;">
  <div style="background:#ff6600;padding:4px 8px;font-weight:bold;color:#000;">Hacker News Fixture &nbsp; new | past | comments | ask | show | jobs | submit</div>
  <table style="border-collapse:collapse;width:100%;">{rows}</table>
</div>
</body></html>"#
            )
        }
        "/article" => {
            let mut body = String::from("<article><h1>Long Sync Article</h1>");
            for i in 1..=30 {
                body.push_str(&format!(
                    "<h2>Section {i} Heading</h2>\
                     <p>Paragraph number {i} contains unique marker ALPHA_{i}_OMEGA and enough words to wrap across multiple lines in a narrow terminal reader column.</p>"
                ));
            }
            body.push_str("</article>");
            format!(
                r#"<!doctype html>
<html><head><title>Long Sync Article</title></head>
<body style="margin:0;padding:24px;font-family:sans-serif;font-size:18px;line-height:1.6;">
{body}
</body></html>"#
            )
        }
        "/scroll" => {
            let mut blocks = String::new();
            for i in 0..40 {
                let bg = if i % 2 == 0 { "#e2e8f0" } else { "#cbd5e1" };
                blocks.push_str(&format!(
                    r#"<div style="height:80px;background:{bg};padding:16px;border-bottom:2px solid #475569;font-size:24px;">Row {i}</div>"#
                ));
            }
            format!(
                r#"<!doctype html>
<html><head><title>Scroll Fixture</title></head>
<body style="margin:0;font-family:sans-serif;">
<div style="position:fixed;top:0;left:0;width:160px;height:100vh;background:#0f172a;color:#38bdf8;padding:16px;">Sidebar</div>
<div style="margin-left:180px;">{blocks}</div>
</body></html>"#
            )
        }
        _ => r#"<!doctype html>
<html><head><title>Chrominal Home</title></head>
<body style="margin:0;background:#f8fafc;color:#0f172a;font-family:sans-serif;padding:32px;">
<div style="background:#2563eb;color:white;padding:24px;border-radius:8px;">
  <h1 style="margin:0;">Chrominal Smoke Fixture</h1>
  <p>Autonomous rendering verification page.</p>
</div>
<p style="margin-top:24px;">
  <a id="next-link" href="/second" style="display:inline-block;padding:12px 20px;background:#16a34a;color:white;text-decoration:none;border-radius:6px;">Go to Second Page</a>
  <a id="scroll-link" href="/scroll" style="display:inline-block;margin-left:12px;padding:12px 20px;background:#9333ea;color:white;text-decoration:none;border-radius:6px;">Scroll Page</a>
</p>
<p><input id="text-input" type="text" placeholder="Type here..." style="padding:8px;font-size:16px;width:280px;"></p>
<p><button id="popup-btn" onclick="window.open('/second', '_blank')">Open Popup</button></p>
<p><button id="alert-btn" onclick="alert('Hello from JS alert')">Show Alert</button></p>
</body></html>"#
            .to_string(),
    }
}
