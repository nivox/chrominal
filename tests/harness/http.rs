use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::thread;

pub struct FixtureServer {
    pub base_url: String,
    stop: Arc<AtomicBool>,
}

impl FixtureServer {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fixture HTTP server");
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        thread::spawn(move || {
                            let _ = stream.set_nonblocking(false);
                            let _ = stream
                                .set_read_timeout(Some(std::time::Duration::from_millis(500)));
                            let mut req = [0u8; 2048];
                            let n = stream.read(&mut req).unwrap_or(0);
                            if n == 0 {
                                return;
                            }
                            let req_str = String::from_utf8_lossy(&req[..n]);
                            let path = req_str
                                .lines()
                                .next()
                                .and_then(|l| l.split_whitespace().nth(1))
                                .unwrap_or("/");
                            let body = page_for(path);
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = stream.write_all(resp.as_bytes());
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
        }
    }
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
