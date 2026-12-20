use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::hints::{analyze_hint_alignment, ColorTargetSpec, HintAssertionConfig};
use crate::http::FixtureServer;
use crate::input::{encode_key, encode_mouse, encode_paste};
use crate::profile::TermProfile;
use crate::protocol::{ScenarioFile, Step, StepResult};
use crate::pty::{PtySession, PtySpawnOptions};
use crate::render::{diff_rgba, render_to_rgba, save_annotated_hints_png, save_png};
use crate::vterm::TermConfig;

const PAGE_Z_THRESHOLD: i32 = -1_073_741_824;

pub struct TraceReader {
    path: PathBuf,
    offset: u64,
}

impl TraceReader {
    pub fn new(path: PathBuf) -> Self {
        Self { path, offset: 0 }
    }

    pub fn read_new(&mut self) -> Vec<Value> {
        let Ok(mut file) = File::open(&self.path) else {
            return Vec::new();
        };
        if file.seek(SeekFrom::Start(self.offset)).is_err() {
            return Vec::new();
        }
        let mut reader = BufReader::new(file);
        let mut events = Vec::new();
        let mut line = String::new();
        while let Ok(n) = reader.read_line(&mut line) {
            if n == 0 {
                break;
            }
            self.offset += n as u64;
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
                    events.push(v);
                }
            }
            line.clear();
        }
        events
    }
}

pub struct StepExecutor {
    pub session: PtySession,
    pub server: Option<FixtureServer>,
    pub trace: TraceReader,
    pub trace_path: PathBuf,
    pub out_dir: PathBuf,
    pub profile: TermProfile,
    last_rgba: Option<(u32, u32, Vec<u8>)>,
    step_index: usize,
    recorded_steps: Vec<Step>,
    start_time: Instant,
    exited: bool,
}

impl StepExecutor {
    pub fn start(
        bin: &Path,
        chrome: Option<&str>,
        url: Option<&str>,
        fixture: Option<&str>,
        fixture_dir: Option<&Path>,
        profile: TermProfile,
        out_dir: PathBuf,
    ) -> Result<Self, String> {
        std::fs::create_dir_all(&out_dir).map_err(|e| format!("create out_dir: {e}"))?;

        let server = if fixture.is_some() || fixture_dir.is_some() {
            Some(FixtureServer::start_with_dir(
                fixture_dir.map(|p| p.to_path_buf()),
            ))
        } else {
            None
        };

        let target_url = match (url, fixture, &server) {
            (Some(u), _, _) => u.to_string(),
            (None, Some(fix), Some(srv)) => {
                let path = if fix.starts_with('/') {
                    fix.to_string()
                } else {
                    format!("/{fix}")
                };
                format!("{}{path}", srv.base_url)
            }
            (None, None, Some(srv)) => format!("{}/", srv.base_url),
            _ => "about:blank".to_string(),
        };

        let trace_path = out_dir.join("trace.jsonl");
        let chrome_stderr = out_dir.join("chrome_stderr.log");
        let chrome_stderr_str = chrome_stderr.to_string_lossy().to_string();
        let mut args: Vec<String> = Vec::new();
        if let Some(c) = chrome {
            args.push("--chrome".to_string());
            args.push(c.to_string());
        }
        args.push("--trace".to_string());
        args.push(trace_path.to_string_lossy().to_string());
        args.extend(profile.cli_args());
        args.push(target_url);

        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let term_cfg = TermConfig {
            local_fs: profile.local_fs,
            xtversion: profile.xtversion.clone(),
            clipboard_read: None,
            report_winsize_px: profile.report_winsize_px,
        };
        let extra_env = [("CHROMINAL_CHROME_STDERR", chrome_stderr_str.as_str())];
        let opts = PtySpawnOptions {
            extra_env: &extra_env,
            pty_bps: profile.pty_bps,
        };

        let session = PtySession::spawn_with_options(
            bin,
            &arg_refs,
            profile.cols,
            profile.rows,
            profile.cell_w,
            profile.cell_h,
            term_cfg,
            opts,
        );

        Ok(Self {
            session,
            server,
            trace: TraceReader::new(trace_path.clone()),
            trace_path,
            out_dir,
            profile,
            last_rgba: None,
            step_index: 0,
            recorded_steps: Vec::new(),
            start_time: Instant::now(),
            exited: false,
        })
    }

    pub fn execute(&mut self, step: Step) -> StepResult {
        let idx = self.step_index;
        self.step_index += 1;
        let op = step.op_name().to_string();
        let start = Instant::now();
        self.recorded_steps.push(step.clone());

        let mut res = StepResult {
            ok: true,
            step_index: idx,
            op,
            elapsed_ms: 0,
            error: None,
            snapshot: None,
            hint_report: None,
            pixel_diff: None,
            screenshot_path: None,
            trace_events: Vec::new(),
            beacons: Vec::new(),
        };

        let outcome = self.run_step(step, idx, &mut res);
        if let Err(err) = outcome {
            res.ok = false;
            res.error = Some(err);
        }

        res.trace_events = self.trace.read_new();
        if let Some(srv) = &self.server {
            res.beacons = srv.take_beacons();
        }
        res.elapsed_ms = start.elapsed().as_millis() as u64;
        res
    }

    fn run_step(&mut self, step: Step, idx: usize, res: &mut StepResult) -> Result<(), String> {
        match step {
            Step::Key { key } => {
                let level = self.session.kitty_kbd_level();
                let bytes = encode_key(&key, level)?;
                self.session.send_bytes(&bytes);
                Ok(())
            }
            Step::Text { text } => {
                self.session.send_str(&text);
                Ok(())
            }
            Step::Mouse {
                action,
                button,
                x,
                y,
            } => {
                let bytes = encode_mouse(&action, button, x, y)?;
                self.session.send_bytes(&bytes);
                Ok(())
            }
            Step::Paste { text } => {
                let bytes = encode_paste(&text);
                self.session.send_bytes(&bytes);
                Ok(())
            }
            Step::Resize {
                cols,
                rows,
                cell_w,
                cell_h,
            } => {
                self.session.resize(cols, rows, cell_w, cell_h);
                Ok(())
            }
            Step::Sleep { ms } => {
                std::thread::sleep(Duration::from_millis(ms));
                Ok(())
            }
            Step::WaitImage { timeout_ms } => {
                if self
                    .session
                    .wait_for_image(Duration::from_millis(timeout_ms))
                {
                    Ok(())
                } else {
                    Err(format!("timed out after {timeout_ms}ms waiting for image"))
                }
            }
            Step::WaitNextImage { timeout_ms } => {
                if self
                    .session
                    .wait_for_next_image(Duration::from_millis(timeout_ms))
                {
                    Ok(())
                } else {
                    Err(format!(
                        "timed out after {timeout_ms}ms waiting for next image"
                    ))
                }
            }
            Step::WaitFrame {
                timeout_ms,
                after_seq,
            } => {
                let seq = after_seq.unwrap_or_else(|| self.session.sync_frame_seq());
                if self
                    .session
                    .wait_for_sync_frame(seq, Duration::from_millis(timeout_ms))
                {
                    Ok(())
                } else {
                    Err(format!(
                        "timed out after {timeout_ms}ms waiting for sync frame > {seq}"
                    ))
                }
            }
            Step::WaitIdle {
                quiet_ms,
                timeout_ms,
            } => {
                if self.session.wait_for_idle(
                    Duration::from_millis(quiet_ms),
                    Duration::from_millis(timeout_ms),
                ) {
                    Ok(())
                } else {
                    Err(format!(
                        "timed out after {timeout_ms}ms waiting for {quiet_ms}ms idle"
                    ))
                }
            }
            Step::WaitText { needle, timeout_ms } => {
                if self
                    .session
                    .wait_for_text(&needle, Duration::from_millis(timeout_ms))
                {
                    Ok(())
                } else {
                    Err(format!(
                        "timed out after {timeout_ms}ms waiting for text '{needle}'"
                    ))
                }
            }
            Step::WaitTextGone { needle, timeout_ms } => {
                if self
                    .session
                    .wait_for_text_gone(&needle, Duration::from_millis(timeout_ms))
                {
                    Ok(())
                } else {
                    Err(format!(
                        "timed out after {timeout_ms}ms waiting for text '{needle}' to disappear"
                    ))
                }
            }
            Step::Inspect { include_spans } => {
                let (lock, _) = &*self.session.term;
                let vt = lock.lock().unwrap();
                res.snapshot = Some(vt.snapshot(include_spans));
                Ok(())
            }
            Step::Screenshot { name } => {
                let fname = name.unwrap_or_else(|| format!("step_{idx:03}"));
                let path = self.out_dir.join(format!("{fname}.png"));
                let (lock, _) = &*self.session.term;
                let vt = lock.lock().unwrap();
                save_png(&vt, &path)?;
                self.last_rgba = Some(render_to_rgba(&vt));
                res.screenshot_path = Some(path.to_string_lossy().to_string());
                Ok(())
            }
            Step::AssertText {
                contains,
                not_contains,
                row,
            } => {
                let (lock, _) = &*self.session.term;
                let vt = lock.lock().unwrap();
                let snap = vt.snapshot(false);
                let haystack = if let Some(r) = row {
                    snap.lines.get(r).cloned().unwrap_or_default()
                } else {
                    snap.lines.join("\n")
                };
                if let Some(needle) = contains {
                    if !haystack.contains(&needle) {
                        return Err(format!("expected screen text to contain '{needle}'"));
                    }
                }
                if let Some(needle) = not_contains {
                    if haystack.contains(&needle) {
                        return Err(format!("expected screen text NOT to contain '{needle}'"));
                    }
                }
                Ok(())
            }
            Step::AssertPlacements {
                min,
                max,
                check_z_contract,
            } => {
                let (lock, _) = &*self.session.term;
                let vt = lock.lock().unwrap();
                let count = vt.placements.len();
                if let Some(m) = min {
                    if count < m {
                        return Err(format!("expected >= {m} placements, got {count}"));
                    }
                }
                if let Some(m) = max {
                    if count > m {
                        return Err(format!("expected <= {m} placements, got {count}"));
                    }
                }
                if check_z_contract {
                    for p in &vt.placements {
                        if p.z >= 0 {
                            return Err(format!(
                                "placement image_id={} violates z < 0 contract (z={})",
                                p.image_id, p.z
                            ));
                        }
                        if p.z >= PAGE_Z_THRESHOLD && p.z != -1 && p.z != -2 {
                            return Err(format!(
                                "unexpected mid-layer placement z={} for image_id={} (expected < {PAGE_Z_THRESHOLD}, -1, or -2)",
                                p.z, p.image_id
                            ));
                        }
                    }
                }
                Ok(())
            }
            Step::AssertHints {
                targets,
                config,
                annotate_name,
            } => self.run_assert_hints(&targets, &config, annotate_name, idx, res),
            Step::AssertPixelDiff {
                min_ratio,
                max_ratio,
                tolerance,
            } => {
                let (w, h, curr) = {
                    let (lock, _) = &*self.session.term;
                    let vt = lock.lock().unwrap();
                    render_to_rgba(&vt)
                };
                let prev = self.last_rgba.take();
                self.last_rgba = Some((w, h, curr.clone()));
                let Some((pw, ph, prev_buf)) = prev else {
                    return Err(
                        "no previous frame recorded; call screenshot or assert_pixel_diff first"
                            .to_string(),
                    );
                };
                let diff = if pw == w && ph == h {
                    diff_rgba(&prev_buf, &curr, w, h, tolerance)
                } else {
                    diff_rgba(&[], &curr, w, h, tolerance)
                };
                let ratio = diff.changed_ratio;
                res.pixel_diff = Some(diff);
                if let Some(min_r) = min_ratio {
                    if ratio < min_r {
                        return Err(format!(
                            "pixel diff ratio {ratio:.4} < min_ratio {min_r:.4}"
                        ));
                    }
                }
                if let Some(max_r) = max_ratio {
                    if ratio > max_r {
                        return Err(format!(
                            "pixel diff ratio {ratio:.4} > max_ratio {max_r:.4}"
                        ));
                    }
                }
                Ok(())
            }
            Step::AssertOsc52 { contains } => {
                let (lock, _) = &*self.session.term;
                let vt = lock.lock().unwrap();
                if vt.osc52_writes.iter().any(|w| w.contains(&contains)) {
                    Ok(())
                } else {
                    Err(format!(
                        "expected OSC 52 write containing '{contains}', got {:?}",
                        vt.osc52_writes
                    ))
                }
            }
            Step::Mark { label } => {
                eprintln!(
                    "[{:.0}ms] MARK: {label}",
                    self.start_time.elapsed().as_secs_f64() * 1000.0
                );
                Ok(())
            }
            Step::Exit {
                timeout_ms,
                expect_success,
            } => {
                let status = self
                    .session
                    .wait_for_exit(Duration::from_millis(timeout_ms));
                self.exited = true;
                if expect_success && !status.success() {
                    return Err(format!("expected clean exit, got {status:?}"));
                }
                Ok(())
            }
        }
    }

    fn run_assert_hints(
        &self,
        targets: &[ColorTargetSpec],
        config: &HintAssertionConfig,
        annotate_name: Option<String>,
        idx: usize,
        res: &mut StepResult,
    ) -> Result<(), String> {
        let (lock, _) = &*self.session.term;
        let vt = lock.lock().unwrap();
        let report = analyze_hint_alignment(&vt, targets, config);
        if annotate_name.is_some() || !report.passed {
            let fname = annotate_name.unwrap_or_else(|| format!("hints_{idx:03}"));
            let path = self.out_dir.join(format!("{fname}.png"));
            let _ = save_annotated_hints_png(&vt, &report, &path);
            res.screenshot_path = Some(path.to_string_lossy().to_string());
        }
        let passed = report.passed;
        let err_msg = report.failures.join("; ");
        res.hint_report = Some(report);
        if passed {
            Ok(())
        } else {
            Err(err_msg)
        }
    }

    pub fn trace_summary(&self) -> String {
        let vt_summary = {
            let (lock, _) = &*self.session.term;
            let vt = lock.lock().unwrap();
            crate::trace::format_vt_summary(&vt)
        };
        crate::trace::analyze_trace(&self.trace_path, Some(&vt_summary))
    }

    pub fn save_recording(&self, path: &Path, name: &str) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let scenario = ScenarioFile {
            name: name.to_string(),
            description: Some("Recorded from interactive session".to_string()),
            url: None,
            fixture: None,
            fixture_dir: None,
            chrome: None,
            default_profile: Some(self.profile.name.clone()),
            matrix: Vec::new(),
            steps: self.recorded_steps.clone(),
        };
        let json = serde_json::to_string_pretty(&scenario).map_err(|e| e.to_string())?;
        std::fs::write(path, json).map_err(|e| e.to_string())
    }
}
