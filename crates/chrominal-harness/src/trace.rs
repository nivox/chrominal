use std::collections::HashMap;
use std::path::Path;

use serde_json::Value;

use crate::vterm::VirtualTerm;

pub fn format_vt_summary(vt: &VirtualTerm) -> String {
    format!(
        "VirtualTerm: total_kitty_bytes={} uploads={} placements={} deletes={} active_placements={}",
        vt.kitty_stats.total_bytes,
        vt.kitty_stats.image_uploads,
        vt.kitty_stats.placements,
        vt.kitty_stats.deletes,
        vt.placements.len()
    )
}

pub fn analyze_trace(path: &Path, vt_summary: Option<&str>) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analyze_trace_summarizes_sample_events() {
        let dir = std::env::temp_dir().join(format!("chrominal-trace-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("trace.jsonl");
        let lines = [
            r#"{"t_ms":10.0,"ev":"caps","transfer":"LocalTempFile","local_fs":true,"force_whole":false,"probe_ms":2.5,"xtversion":"kitty(0.35.0)","raw_reply_preview":"OK"}"#,
            r#"{"t_ms":12.0,"ev":"term_size","cols":100,"rows":30,"width_px":800,"height_px":480,"cell_w":8,"cell_h":16}"#,
            r#"{"t_ms":100.0,"ev":"input_key","code":"Char('j')"}"#,
            r#"{"t_ms":120.0,"ev":"cdp_frame"}"#,
            r#"{"t_ms":125.0,"ev":"frame_render","mode":"scroll_delta","format":"png","png_len":2048,"b64_ms":0.5,"decode_ms":2.0,"layers_ms":1.0,"total_ms":3.5,"bytes_out":4096}"#,
            r#"{"t_ms":127.0,"ev":"writer_flush","wait_ms":0.2,"write_ms":1.8}"#,
        ];
        std::fs::write(&path, lines.join("\n")).unwrap();

        let report = analyze_trace(&path, Some("VirtualTerm: total_kitty_bytes=4096 uploads=1 placements=1 deletes=0 active_placements=1"));
        assert!(report.contains("Total events: 6"));
        assert!(report.contains("Caps: transfer=LocalTempFile local_fs=true"));
        assert!(report.contains("TermSize: 100x30 (800x480 px, cell 8x16)"));
        assert!(report.contains("Frame renders: 1"));
        assert!(report.contains("Char('j') @ 100.0ms -> cdp_frame=20.0ms render=25.0ms flush=27.0ms (write=1.80ms) fmt=png mode=scroll_delta bytes=4096"));
        assert!(report.contains("VirtualTerm: total_kitty_bytes=4096"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
