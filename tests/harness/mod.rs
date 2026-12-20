#![allow(dead_code)]

pub use chrominal_harness::http;
pub use chrominal_harness::pty::processes_matching;
pub use chrominal_harness::render;
pub use chrominal_harness::vterm;

use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Once;

use vterm::TermConfig;

pub const CHROMINAL_BIN: &str = env!("CARGO_BIN_EXE_chrominal");

static BUILD_FAKE_CHROME: Once = Once::new();

pub fn fake_chrome_bin() -> PathBuf {
    BUILD_FAKE_CHROME.call_once(|| {
        let status = Command::new("cargo")
            .args([
                "build",
                "--offline",
                "--quiet",
                "-p",
                "chrominal-harness",
                "--bin",
                "fake-chrome",
            ])
            .status()
            .expect("build fake-chrome binary");
        assert!(status.success(), "failed to build fake-chrome binary");
    });
    let bin = Path::new(CHROMINAL_BIN);
    bin.parent().unwrap().join("fake-chrome")
}

pub struct PtySession(chrominal_harness::pty::PtySession);

impl PtySession {
    pub fn spawn(
        args: &[&str],
        cols: u16,
        rows: u16,
        cell_w: u16,
        cell_h: u16,
        config: TermConfig,
    ) -> Self {
        Self(chrominal_harness::pty::PtySession::spawn(
            Path::new(CHROMINAL_BIN),
            args,
            cols,
            rows,
            cell_w,
            cell_h,
            config,
        ))
    }

    pub fn spawn_sharing_profile(
        other: &PtySession,
        args: &[&str],
        cols: u16,
        rows: u16,
        cell_w: u16,
        cell_h: u16,
        config: TermConfig,
    ) -> Self {
        Self(chrominal_harness::pty::PtySession::spawn_sharing_profile(
            Path::new(CHROMINAL_BIN),
            &other.0,
            args,
            cols,
            rows,
            cell_w,
            cell_h,
            config,
        ))
    }
}

impl Deref for PtySession {
    type Target = chrominal_harness::pty::PtySession;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for PtySession {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
