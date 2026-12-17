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

    sess.send_str("q");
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

    sess.send_str("q");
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
    local.send_str("q");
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
    ssh.send_str("q");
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

    sess.send_str("q");
    assert!(sess.wait_for_exit(Duration::from_secs(10)).success());
    std::thread::sleep(Duration::from_millis(300));
    assert!(processes_matching(&marker).is_empty());
}
