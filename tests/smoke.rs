//! Autonomous PTY + virtual Kitty terminal smoke tests.
//!
//! Run fast fake-CDP tests:
//!   cargo test --test smoke
//!
//! Run full real-Chromium smoke tests (with optional screenshot dumps):
//!   CHROMINAL_SMOKE=1 SMOKE_DUMP_DIR=target/smoke cargo test --test smoke -- --test-threads=1

mod harness;

use std::time::Duration;

use harness::http::FixtureServer;
use harness::vterm::TermConfig;
use harness::{fake_chrome_bin, processes_matching, PtySession};

#[test]
fn fake_m1_renders_and_exits_cleanly() {
    let fake = fake_chrome_bin();
    let fake_str = fake.to_str().unwrap();
    let mut sess = PtySession::spawn(
        &["--chrome", fake_str, "https://example.test"],
        100,
        30,
        8,
        16,
        TermConfig::default(),
    );

    assert!(
        sess.wait_for_image(Duration::from_secs(10)),
        "expected chrominal to render a Kitty image frame"
    );
    sess.dump_if_configured("m1_fake");

    {
        let (lock, _) = &*sess.term;
        let vt = lock.lock().unwrap();
        assert!(vt.alt_screen, "expected alt screen to be active");
        assert!(!vt.placements.is_empty());
        let (_w, _h, rgba) = harness::render::render_to_rgba(&vt);
        let non_bg = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| **p != [20, 22, 28, 255])
            .count();
        assert!(
            non_bg > 1000,
            "rendered frame should contain visible pixels"
        );
    }

    sess.send_str(":q\r");
    let status = sess.wait_for_exit(Duration::from_secs(5));
    assert!(status.success(), "expected clean exit, got {status:?}");
}

#[test]
fn real_m1_renders_and_exits_cleanly() {
    if std::env::var("CHROMINAL_SMOKE").is_err() {
        return;
    }
    let server = FixtureServer::start();
    let url = format!("{}/", server.base_url);
    let mut sess = PtySession::spawn(&[&url], 100, 30, 8, 16, TermConfig::default());
    let marker = sess.profile_marker.clone();

    assert!(
        sess.wait_for_image(Duration::from_secs(20)),
        "expected real Chromium to render a Kitty image frame"
    );
    // Give Chromium a brief moment to paint the loaded HTML page.
    std::thread::sleep(Duration::from_millis(500));
    sess.dump_if_configured("m1_real");

    {
        let (lock, _) = &*sess.term;
        let vt = lock.lock().unwrap();
        let (_w, _h, rgba) = harness::render::render_to_rgba(&vt);
        let non_bg = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| **p != [20, 22, 28, 255])
            .count();
        assert!(
            non_bg > 5000,
            "real rendered frame should contain visible pixels"
        );
    }

    sess.send_str(":q\r");
    let status = sess.wait_for_exit(Duration::from_secs(10));
    assert!(status.success(), "expected clean exit, got {status:?}");

    std::thread::sleep(Duration::from_millis(300));
    let leftovers = processes_matching(&marker);
    assert!(
        leftovers.is_empty(),
        "orphan Chrome processes remained after exit: {leftovers:?}"
    );
}

#[test]
fn fake_m2_local_and_ssh_transfer() {
    let fake = fake_chrome_bin();
    let fake_str = fake.to_str().unwrap();

    // 1. Local filesystem (t=t,f=24)
    let mut local = PtySession::spawn(
        &["--chrome", fake_str, "https://example.test"],
        100,
        30,
        8,
        16,
        TermConfig {
            local_fs: true,
            ..TermConfig::default()
        },
    );
    assert!(local.wait_for_image(Duration::from_secs(10)));
    local.dump_if_configured("m2_local");
    {
        let (lock, _) = &*local.term;
        let vt = lock.lock().unwrap();
        assert!(
            vt.modes.contains(&1004),
            "focus mode 1004 should be enabled"
        );
        assert!(vt.kitty_stats.image_uploads >= 1);
    }
    local.send_str(":q\r");
    assert!(local.wait_for_exit(Duration::from_secs(5)).success());

    // 2. Remote / SSH (t=d,f=24,o=z)
    let mut ssh = PtySession::spawn(
        &["--chrome", fake_str, "https://example.test"],
        100,
        30,
        8,
        16,
        TermConfig {
            local_fs: false,
            ..TermConfig::default()
        },
    );
    assert!(ssh.wait_for_image(Duration::from_secs(10)));
    ssh.dump_if_configured("m2_ssh");
    ssh.send_str(":q\r");
    assert!(ssh.wait_for_exit(Duration::from_secs(5)).success());
}

#[test]
fn real_m2_scroll_fixture_renders() {
    if std::env::var("CHROMINAL_SMOKE").is_err() {
        return;
    }
    let server = FixtureServer::start();
    let url = format!("{}/scroll", server.base_url);
    let mut sess = PtySession::spawn(&[&url], 100, 30, 8, 16, TermConfig::default());
    let marker = sess.profile_marker.clone();

    assert!(sess.wait_for_image(Duration::from_secs(20)));
    std::thread::sleep(Duration::from_millis(500));
    sess.dump_if_configured("m2_real_scroll");

    sess.send_str(":q\r");
    assert!(sess.wait_for_exit(Duration::from_secs(10)).success());
    std::thread::sleep(Duration::from_millis(300));
    assert!(processes_matching(&marker).is_empty());
}

#[test]
fn fake_m3_ui_modes_prompt_clipboard() {
    let fake = fake_chrome_bin();
    let fake_str = fake.to_str().unwrap();
    let mut sess = PtySession::spawn(
        &["--chrome", fake_str, "https://example.test"],
        100,
        30,
        8,
        16,
        TermConfig::default(),
    );

    assert!(sess.wait_for_image(Duration::from_secs(10)));
    assert!(
        sess.wait_for_text("NORMAL", Duration::from_secs(5)),
        "expected NORMAL badge, got:\n{}",
        sess.text()
    );
    assert!(sess.text().contains("https://example.test"));
    sess.dump_if_configured("m3_normal");

    // Enter Insert mode via gi (focus input), then Esc back to Normal.
    sess.send_str("gi");
    assert!(sess.wait_for_text("INSERT", Duration::from_secs(5)));
    sess.send_bytes(&[0x1b]);
    assert!(sess.wait_for_text("NORMAL", Duration::from_secs(5)));

    // Enter Browser mode via b, then exit via Ctrl-].
    sess.send_str("b");
    assert!(sess.wait_for_text("BROWSER", Duration::from_secs(5)));
    sess.send_bytes(&[0x1d]);
    assert!(sess.wait_for_text("NORMAL", Duration::from_secs(5)));

    // Yank URL via yy -> OSC 52 write.
    sess.send_str("yy");
    assert!(sess.wait_for(
        |vt| vt
            .osc52_writes
            .iter()
            .any(|w| w.contains("https://example.test")),
        Duration::from_secs(5)
    ));

    // Toggle top bar via :topbar.
    sess.send_str(":topbar\r");
    std::thread::sleep(Duration::from_millis(150));
    assert!(!sess.text().contains("https://example.test"));

    sess.send_str(":q\r");
    assert!(sess.wait_for_exit(Duration::from_secs(5)).success());
}

#[test]
fn real_m3_bars_navigate_search_insert() {
    if std::env::var("CHROMINAL_SMOKE").is_err() {
        return;
    }
    let server = FixtureServer::start();
    let url = format!("{}/", server.base_url);
    let mut sess = PtySession::spawn(&[&url], 100, 30, 8, 16, TermConfig::default());
    let marker = sess.profile_marker.clone();

    assert!(sess.wait_for_image(Duration::from_secs(20)));
    assert!(sess.wait_for_text("NORMAL", Duration::from_secs(10)));
    assert!(
        sess.wait_for_text("Chrominal Home", Duration::from_secs(10)),
        "expected Chrominal Home, got:\n{}",
        sess.text()
    );
    sess.dump_if_configured("m3_real_bars");

    // Navigate to /second via :open
    sess.send_str(&format!(":open {}/second\r", server.base_url));
    assert!(sess.wait_for_text("Second Page", Duration::from_secs(10)));

    sess.send_str(":q\r");
    assert!(sess.wait_for_exit(Duration::from_secs(10)).success());
    std::thread::sleep(Duration::from_millis(300));
    assert!(processes_matching(&marker).is_empty());
}

#[test]
fn fake_m4_tabs_and_picker() {
    let fake = fake_chrome_bin();
    let fake_str = fake.to_str().unwrap();
    let mut sess = PtySession::spawn(
        &["--chrome", fake_str, "https://first.test"],
        110,
        34,
        8,
        16,
        TermConfig::default(),
    );

    assert!(sess.wait_for_image(Duration::from_secs(10)));
    assert!(sess.wait_for_text("[1/1]", Duration::from_secs(5)));

    // Open a second tab via :tabnew
    sess.send_str(":tabnew https://second.test\r");
    assert!(sess.wait_for_text("[2/2]", Duration::from_secs(5)));

    // Open Telescope tab picker via T (2-pane at 110x34).
    sess.send_str("T");
    assert!(sess.wait_for_text("Tabs (2/2)", Duration::from_secs(5)));
    assert!(sess.wait_for_text("Preview", Duration::from_secs(5)));
    sess.dump_if_configured("m4_picker_2pane");

    // Close picker via Esc.
    sess.send_bytes(&[0x1b]);
    assert!(sess.wait_for(
        |vt| !vt.to_text().contains("Tabs (2/2)"),
        Duration::from_secs(5)
    ));

    // Close current tab via x -> back to [1/1].
    sess.send_str("x");
    assert!(sess.wait_for_text("[1/1]", Duration::from_secs(5)));

    sess.send_str(":q\r");
    assert!(sess.wait_for_exit(Duration::from_secs(5)).success());
}

#[test]
fn real_m4_tabs_popup_picker() {
    if std::env::var("CHROMINAL_SMOKE").is_err() {
        return;
    }
    let server = FixtureServer::start();
    let url = format!("{}/", server.base_url);
    let mut sess = PtySession::spawn(&[&url], 110, 34, 8, 16, TermConfig::default());
    let marker = sess.profile_marker.clone();

    assert!(sess.wait_for_image(Duration::from_secs(20)));
    assert!(sess.wait_for_text("[1/1]", Duration::from_secs(10)));

    // Open a second tab to /second
    sess.send_str(&format!(":tabnew {}/second\r", server.base_url));
    assert!(sess.wait_for_text("[2/2]", Duration::from_secs(10)));
    std::thread::sleep(Duration::from_millis(500));

    // Open Telescope picker
    sess.send_str("T");
    assert!(sess.wait_for_text("Tabs (2/2)", Duration::from_secs(5)));
    assert!(sess.wait_for_text("Preview", Duration::from_secs(5)));
    sess.dump_if_configured("m4_real_picker");

    sess.send_bytes(&[0x1b]);
    assert!(sess.wait_for(
        |vt| !vt.to_text().contains("Tabs (2/2)"),
        Duration::from_secs(5)
    ));
    sess.send_str(":q\r");
    assert!(sess.wait_for_exit(Duration::from_secs(10)).success());
    std::thread::sleep(Duration::from_millis(300));
    assert!(processes_matching(&marker).is_empty());
}

#[test]
fn fake_m5_hints_and_pointer() {
    let fake = fake_chrome_bin();
    let fake_str = fake.to_str().unwrap();
    let mut sess = PtySession::spawn(
        &["--chrome", fake_str, "https://example.test"],
        100,
        30,
        8,
        16,
        TermConfig::default(),
    );

    assert!(sess.wait_for_image(Duration::from_secs(10)));
    assert!(sess.wait_for_text("NORMAL", Duration::from_secs(5)));

    // Enter Hints mode via d.
    sess.send_str("d");
    assert!(sess.wait_for_text("HINTS", Duration::from_secs(5)));
    sess.dump_if_configured("m5_fake_hints");

    // Cancel Hints via Esc.
    sess.send_bytes(&[0x1b]);
    assert!(sess.wait_for_text("NORMAL", Duration::from_secs(5)));

    // Enter Pointer mode via M, move cursor, verify z = -1 sprite placement.
    sess.send_str("M");
    assert!(sess.wait_for_text("POINTER", Duration::from_secs(5)));
    sess.send_str("lljj");
    assert!(sess.wait_for(
        |vt| vt
            .placements
            .iter()
            .any(|p| p.z == -1 && p.image_id == 950_000),
        Duration::from_secs(5)
    ));
    sess.dump_if_configured("m5_fake_pointer");

    // Toggle Visual and V-Line selection inside Pointer mode.
    sess.send_str("v");
    assert!(sess.wait_for_text("POINTER · VISUAL", Duration::from_secs(5)));
    sess.send_str("V");
    assert!(sess.wait_for_text("POINTER · V-LINE", Duration::from_secs(5)));
    sess.send_bytes(&[0x1b]);
    assert!(sess.wait_for_text("POINTER ", Duration::from_secs(5)));

    sess.send_bytes(&[0x1b]);
    assert!(sess.wait_for_text("NORMAL", Duration::from_secs(5)));
    sess.send_str(":q\r");
    assert!(sess.wait_for_exit(Duration::from_secs(5)).success());
}

#[test]
fn real_m5_hints_and_pointer() {
    if std::env::var("CHROMINAL_SMOKE").is_err() {
        return;
    }
    let server = FixtureServer::start();
    let url = format!("{}/", server.base_url);
    let mut sess = PtySession::spawn(&[&url], 100, 30, 8, 16, TermConfig::default());
    let marker = sess.profile_marker.clone();

    assert!(sess.wait_for_image(Duration::from_secs(20)));
    assert!(
        sess.wait_for_text("Chrominal Home", Duration::from_secs(10)),
        "expected Chrominal Home, got:\n{}",
        sess.text()
    );
    std::thread::sleep(Duration::from_millis(400));

    // Trigger Vimium hints on real page via d.
    sess.send_str("d");
    assert!(sess.wait_for_text("HINTS", Duration::from_secs(5)));
    sess.dump_if_configured("m5_real_hints");

    sess.send_bytes(&[0x1b]);
    assert!(sess.wait_for_text("NORMAL", Duration::from_secs(5)));

    // Enter Pointer cursor mode and move cursor.
    sess.send_str("M");
    assert!(sess.wait_for_text("POINTER", Duration::from_secs(5)));
    sess.send_str("LLJJ");
    assert!(sess.wait_for(
        |vt| vt
            .placements
            .iter()
            .any(|p| p.z == -1 && p.image_id == 950_000),
        Duration::from_secs(5)
    ));
    sess.dump_if_configured("m5_real_pointer");

    sess.send_bytes(&[0x1b]);
    assert!(sess.wait_for_text("NORMAL", Duration::from_secs(5)));
    sess.send_str(":q\r");
    assert!(sess.wait_for_exit(Duration::from_secs(10)).success());
    std::thread::sleep(Duration::from_millis(300));
    assert!(processes_matching(&marker).is_empty());
}

#[test]
fn fake_m6_dialog_zoom_wezterm() {
    let fake = fake_chrome_bin();
    let fake_str = fake.to_str().unwrap();
    let mut sess = PtySession::spawn(
        &["--chrome", fake_str, "https://dialog.test"],
        100,
        30,
        8,
        16,
        TermConfig {
            xtversion: "WezTerm 20240203".to_string(),
            ..TermConfig::default()
        },
    );

    assert!(sess.wait_for_text("Fake JS alert message", Duration::from_secs(10)));
    sess.dump_if_configured("m6_fake_dialog");

    // Accept JS dialog with Enter.
    sess.send_str("\r");
    assert!(sess.wait_for(
        |vt| !vt.to_text().contains("Fake JS alert message"),
        Duration::from_secs(5)
    ));

    // Zoom in (+), verify 110% in top bar, then reset (0).
    sess.send_str("+");
    assert!(sess.wait_for_text("110%", Duration::from_secs(5)));
    sess.send_str("0");
    assert!(sess.wait_for(|vt| !vt.to_text().contains("110%"), Duration::from_secs(5)));

    // Open :help quick guide and dismiss with Esc.
    sess.send_str(":help\r");
    assert!(sess.wait_for_text("Chrominal Quick Guide", Duration::from_secs(5)));
    sess.dump_if_configured("m6_fake_help");
    sess.send_bytes(&[0x1b]);
    assert!(sess.wait_for(
        |vt| !vt.to_text().contains("Chrominal Quick Guide"),
        Duration::from_secs(5)
    ));

    // Open :shortcuts picker and dismiss with Esc.
    sess.send_str(":shortcuts\r");
    assert!(sess.wait_for_text("Shortcuts & Actions", Duration::from_secs(5)));
    sess.dump_if_configured("m6_fake_shortcuts");
    sess.send_bytes(&[0x1b]);
    assert!(sess.wait_for(
        |vt| !vt.to_text().contains("Shortcuts & Actions"),
        Duration::from_secs(5)
    ));

    sess.send_str(":q\r");
    assert!(sess.wait_for_exit(Duration::from_secs(5)).success());
}

#[test]
fn real_m6_dialog_zoom_sighup() {
    if std::env::var("CHROMINAL_SMOKE").is_err() {
        return;
    }
    let server = FixtureServer::start();
    let url = format!("{}/", server.base_url);
    let mut sess = PtySession::spawn(&[&url], 100, 30, 8, 16, TermConfig::default());
    let marker = sess.profile_marker.clone();

    assert!(sess.wait_for_image(Duration::from_secs(20)));
    assert!(
        sess.wait_for_text("Chrominal Home", Duration::from_secs(10)),
        "expected Chrominal Home, got:\n{}",
        sess.text()
    );

    // Zoom in and dump screenshot.
    sess.send_str("+");
    assert!(sess.wait_for_text("110%", Duration::from_secs(5)));
    std::thread::sleep(Duration::from_millis(400));
    sess.dump_if_configured("m6_real_zoom");

    // Clean exit via SIGHUP (simulating dropped SSH session).
    sess.send_signal(libc::SIGHUP);
    assert!(sess.wait_for_exit(Duration::from_secs(10)).success());
    std::thread::sleep(Duration::from_millis(300));
    assert!(processes_matching(&marker).is_empty());
}

#[test]
fn fake_default_page_opens_start_html() {
    let fake = fake_chrome_bin();
    let fake_str = fake.to_str().unwrap();
    let mut sess = PtySession::spawn(
        &["--chrome", fake_str],
        180,
        30,
        8,
        16,
        TermConfig::default(),
    );

    assert!(sess.wait_for_image(Duration::from_secs(10)));
    assert!(
        sess.wait_for_text("start.html", Duration::from_secs(5)),
        "expected start.html in top bar, got:\n{}",
        sess.text()
    );

    sess.send_str(":q\r");
    assert!(sess.wait_for_exit(Duration::from_secs(5)).success());
}

#[test]
fn fake_cli_normalizes_bare_domain() {
    let fake = fake_chrome_bin();
    let fake_str = fake.to_str().unwrap();
    let mut sess = PtySession::spawn(
        &["--chrome", fake_str, "example.com"],
        100,
        30,
        8,
        16,
        TermConfig::default(),
    );

    assert!(sess.wait_for_image(Duration::from_secs(10)));
    assert!(
        sess.wait_for_text("https://example.com", Duration::from_secs(5)),
        "expected normalized https://example.com in top bar, got:\n{}",
        sess.text()
    );

    sess.send_str(":q\r");
    assert!(sess.wait_for_exit(Duration::from_secs(5)).success());
}

#[test]
fn fake_multi_instance_shared_profile() {
    let fake = fake_chrome_bin();
    let fake_str = fake.to_str().unwrap();

    let mut sess1 = PtySession::spawn(
        &["--chrome", fake_str, "example.test"],
        100,
        30,
        8,
        16,
        TermConfig::default(),
    );
    let marker = sess1.profile_marker.clone();
    assert!(sess1.wait_for_image(Duration::from_secs(10)));
    assert!(
        sess1.wait_for_text("https://example.test", Duration::from_secs(5)),
        "expected instance 1 URL, got:\n{}",
        sess1.text()
    );

    let mut sess2 = PtySession::spawn_sharing_profile(
        &sess1,
        &["--chrome", fake_str, "second.test"],
        100,
        30,
        8,
        16,
        TermConfig::default(),
    );
    assert!(sess2.wait_for_image(Duration::from_secs(10)));
    assert!(
        sess2.wait_for_text("https://second.test", Duration::from_secs(5)),
        "expected instance 2 URL, got:\n{}",
        sess2.text()
    );

    // Closing instance 1 must leave instance 2 alive and functional.
    sess1.send_str(":q\r");
    assert!(sess1.wait_for_exit(Duration::from_secs(5)).success());

    sess2.send_str(":open third.test\r");
    assert!(
        sess2.wait_for_text("https://third.test", Duration::from_secs(5)),
        "expected instance 2 to stay alive and navigate, got:\n{}",
        sess2.text()
    );

    sess2.send_str(":q\r");
    assert!(sess2.wait_for_exit(Duration::from_secs(5)).success());

    std::thread::sleep(Duration::from_millis(300));
    let leftovers = processes_matching(&marker);
    assert!(
        leftovers.is_empty(),
        "orphan host/fake-chrome processes remained after all windows closed: {leftovers:?}"
    );
}

#[test]
fn real_multi_instance_shared_profile() {
    if std::env::var("CHROMINAL_SMOKE").is_err() {
        return;
    }
    let server = FixtureServer::start();
    let url1 = format!("{}/", server.base_url);
    let url2 = format!("{}/second", server.base_url);

    let mut sess1 = PtySession::spawn(&[&url1], 100, 30, 8, 16, TermConfig::default());
    let marker = sess1.profile_marker.clone();
    assert!(sess1.wait_for_image(Duration::from_secs(20)));
    assert!(
        sess1.wait_for_text("Chrominal Home", Duration::from_secs(10)),
        "expected instance 1 Chrominal Home, got:\n{}",
        sess1.text()
    );

    let mut sess2 =
        PtySession::spawn_sharing_profile(&sess1, &[&url2], 100, 30, 8, 16, TermConfig::default());
    assert!(sess2.wait_for_image(Duration::from_secs(20)));
    assert!(
        sess2.wait_for_text("Second Page", Duration::from_secs(10)),
        "expected instance 2 Second Page, got:\n{}",
        sess2.text()
    );

    // Close instance 1; instance 2 must keep working.
    sess1.send_str(":q\r");
    assert!(sess1.wait_for_exit(Duration::from_secs(10)).success());

    sess2.send_str(&format!(":open {}/\r", server.base_url));
    assert!(
        sess2.wait_for_text("Chrominal Home", Duration::from_secs(10)),
        "expected instance 2 to navigate after instance 1 closed, got:\n{}",
        sess2.text()
    );

    sess2.send_str(":q\r");
    assert!(sess2.wait_for_exit(Duration::from_secs(10)).success());

    let deadline = std::time::Instant::now() + Duration::from_secs(4);
    let mut leftovers = processes_matching(&marker);
    while !leftovers.is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        leftovers = processes_matching(&marker);
    }
    assert!(
        leftovers.is_empty(),
        "orphan Chrome/host processes remained after all windows closed: {leftovers:?}"
    );
}

#[test]
fn real_reader_viewport_sync() {
    if std::env::var("CHROMINAL_SMOKE").is_err() {
        return;
    }
    let server = FixtureServer::start();
    let url = format!("{}/article", server.base_url);
    let mut sess = PtySession::spawn(&[&url], 100, 30, 8, 16, TermConfig::default());

    assert!(sess.wait_for_image(Duration::from_secs(20)));
    assert!(sess.wait_for_text("NORMAL", Duration::from_secs(10)));

    // Scroll down on main page (~5 half-pages)
    for _ in 0..5 {
        sess.send_bytes(&[0x04]); // Ctrl-D
        std::thread::sleep(Duration::from_millis(120));
    }
    std::thread::sleep(Duration::from_millis(400));

    // Normal -> HTML Reader (gR)
    sess.send_str("gR");
    assert!(sess.wait_for_text("Reader overlay", Duration::from_secs(10)));
    std::thread::sleep(Duration::from_millis(400));

    // HTML Reader -> Text Reader (Tab)
    sess.send_bytes(b"\t");
    assert!(sess.wait_for_text("READER", Duration::from_secs(10)));
    std::thread::sleep(Duration::from_millis(300));
    let txt1 = sess.text();
    assert!(
        !txt1.contains("ALPHA_1_OMEGA"),
        "expected Text Reader to sync past section 1, got:\n{txt1}"
    );

    // Scroll further down in Text Reader
    for _ in 0..10 {
        sess.send_str("j");
        std::thread::sleep(Duration::from_millis(30));
    }
    std::thread::sleep(Duration::from_millis(200));
    let txt2 = sess.text();

    // Text Reader -> HTML Reader (Tab)
    sess.send_bytes(b"\t");
    assert!(sess.wait_for_text("Reader overlay", Duration::from_secs(10)));
    std::thread::sleep(Duration::from_millis(400));

    // HTML Reader -> Text Reader (Tab) again — must stay at the scrolled position!
    sess.send_bytes(b"\t");
    assert!(sess.wait_for_text("READER", Duration::from_secs(10)));
    std::thread::sleep(Duration::from_millis(300));
    let txt3 = sess.text();
    assert_eq!(
        txt2.lines().nth(1),
        txt3.lines().nth(1),
        "expected Text->Reader->Text roundtrip to preserve top visible line:\nbefore:\n{txt2}\nafter:\n{txt3}"
    );

    // Exit Text Reader -> Normal (q)
    sess.send_str("q");
    std::thread::sleep(Duration::from_millis(300));

    sess.send_str(":q\r");
    let _ = sess.wait_for_exit(Duration::from_secs(10));
}

#[test]
fn real_shift_enter_opens_new_tab_in_all_views() {
    if std::env::var("CHROMINAL_SMOKE").is_err() {
        return;
    }
    let server = FixtureServer::start();
    let url = format!("{}/", server.base_url);
    let mut sess = PtySession::spawn(&[&url], 100, 30, 8, 16, TermConfig::default());

    assert!(sess.wait_for_image(Duration::from_secs(20)));
    assert!(sess.wait_for_text("Chrominal Home", Duration::from_secs(10)));
    std::thread::sleep(Duration::from_millis(400));

    // 1. Standard view — Caret mode + Kitty Shift-Enter (CSI 13;2u)
    sess.send_str("c");
    assert!(sess.wait_for_text("JUMP", Duration::from_secs(5)));
    sess.send_str("second");
    assert!(sess.wait_for_text("CARET", Duration::from_secs(5)));
    std::thread::sleep(Duration::from_millis(150));
    sess.send_bytes(b"\x1b[13;2u");
    assert!(
        sess.wait_for_text("[2/2]", Duration::from_secs(10)),
        "Caret Shift-Enter should open new tab, got:\n{}",
        sess.text()
    );
    assert!(sess.wait_for_text("Second Page", Duration::from_secs(10)));
    sess.send_str("x");
    assert!(sess.wait_for_text("[1/1]", Duration::from_secs(5)));
    assert!(sess.wait_for_text("Chrominal Home", Duration::from_secs(5)));
    std::thread::sleep(Duration::from_millis(200));

    // 2. Standard view — Pointer mode + modifyOtherKeys Shift-Enter (CSI 27;2;13~)
    sess.send_str("m");
    assert!(sess.wait_for_text("JUMP", Duration::from_secs(5)));
    sess.send_str("second");
    assert!(sess.wait_for_text("POINTER", Duration::from_secs(5)));
    std::thread::sleep(Duration::from_millis(150));
    sess.send_bytes(b"\x1b[27;2;13~");
    assert!(
        sess.wait_for_text("[2/2]", Duration::from_secs(10)),
        "Pointer Shift-Enter should open new tab, got:\n{}",
        sess.text()
    );
    assert!(sess.wait_for_text("Second Page", Duration::from_secs(10)));
    sess.send_str("x");
    assert!(sess.wait_for_text("[1/1]", Duration::from_secs(5)));
    assert!(sess.wait_for_text("Chrominal Home", Duration::from_secs(5)));
    std::thread::sleep(Duration::from_millis(200));

    // 3. HTML Reader overlay — Caret mode + Shift-Enter
    sess.send_str("gR");
    assert!(sess.wait_for_text("Reader overlay", Duration::from_secs(10)));
    std::thread::sleep(Duration::from_millis(300));
    sess.send_str("c");
    assert!(sess.wait_for_text("JUMP", Duration::from_secs(5)));
    sess.send_str("second");
    assert!(sess.wait_for_text("CARET", Duration::from_secs(5)));
    std::thread::sleep(Duration::from_millis(150));
    sess.send_bytes(b"\x1b[13;2u");
    assert!(
        sess.wait_for_text("[2/2]", Duration::from_secs(10)),
        "HTML Reader Caret Shift-Enter should open new tab, got:\n{}",
        sess.text()
    );
    assert!(sess.wait_for_text("Second Page", Duration::from_secs(10)));
    sess.send_str("x");
    assert!(sess.wait_for_text("[1/1]", Duration::from_secs(5)));
    std::thread::sleep(Duration::from_millis(200));

    // 4. HTML Reader overlay — Pointer mode + Shift-Enter
    sess.send_str("m");
    assert!(sess.wait_for_text("JUMP", Duration::from_secs(5)));
    sess.send_str("second");
    assert!(sess.wait_for_text("POINTER", Duration::from_secs(5)));
    std::thread::sleep(Duration::from_millis(150));
    sess.send_bytes(b"\x1b[13;2u");
    assert!(
        sess.wait_for_text("[2/2]", Duration::from_secs(10)),
        "HTML Reader Pointer Shift-Enter should open new tab, got:\n{}",
        sess.text()
    );
    assert!(sess.wait_for_text("Second Page", Duration::from_secs(10)));
    sess.send_str("x");
    assert!(sess.wait_for_text("[1/1]", Duration::from_secs(5)));
    // Exit HTML Reader overlay back to standard view
    sess.send_bytes(&[0x1b]);
    std::thread::sleep(Duration::from_millis(200));

    // 5. Text Reader — Caret mode + Shift-Enter moves directly to the new tab
    sess.send_str("gr");
    assert!(sess.wait_for_text("READER", Duration::from_secs(10)));
    std::thread::sleep(Duration::from_millis(200));
    sess.send_str("c");
    assert!(sess.wait_for_text("READER · JUMP", Duration::from_secs(5)));
    sess.send_str("second");
    assert!(sess.wait_for_text("READER · CARET", Duration::from_secs(5)));
    sess.send_bytes(b"\x1b[13;2u");
    assert!(
        sess.wait_for_text("[2/2]", Duration::from_secs(10)),
        "Text Reader Caret Shift-Enter should open new tab and move there, got:\n{}",
        sess.text()
    );
    assert!(sess.wait_for_text("Second Page", Duration::from_secs(10)));

    // 6. Tab switcher (T) works directly from Text Reader
    sess.send_str("gr");
    assert!(sess.wait_for_text("READER", Duration::from_secs(10)));
    std::thread::sleep(Duration::from_millis(200));
    sess.send_str("T");
    assert!(
        sess.wait_for_text("Tabs (", Duration::from_secs(5)),
        "expected Tab picker from Text Reader, got:\n{}",
        sess.text()
    );
    // Cancel picker returns to Text Reader
    sess.send_bytes(&[0x1b]);
    assert!(sess.wait_for_text("READER", Duration::from_secs(5)));
    // Re-open Tab picker and switch to the other tab
    sess.send_str("T");
    assert!(sess.wait_for_text("Tabs (", Duration::from_secs(5)));
    sess.send_bytes(b"\x1b[B");
    sess.send_str("\r");
    assert!(
        sess.wait_for_text("Chrominal Home", Duration::from_secs(10)),
        "expected switching tabs from Text Reader to land on Chrominal Home, got:\n{}",
        sess.text()
    );

    sess.send_str(":q\r");
    let _ = sess.wait_for_exit(Duration::from_secs(10));
}
