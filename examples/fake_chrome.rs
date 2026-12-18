use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::io::FromRawFd;

use serde_json::{json, Value};

fn main() {
    // Speak NUL-terminated CDP on fd 3 (read) and fd 4 (write).
    let mut reader = unsafe { File::from_raw_fd(3) };
    let mut writer = unsafe { File::from_raw_fd(4) };

    let mut buf = Vec::new();
    let mut tmp = [0u8; 8192];
    let mut width = 800u32;
    let mut height = 480u32;
    let mut frame_seq = 1i64;
    let mut next_tab_num = 2u32;
    let mut targets: Vec<(String, String, String)> = vec![(
        "T1".to_string(),
        "Fake Page".to_string(),
        "about:blank".to_string(),
    )];
    let mut screencasts: HashSet<String> = HashSet::new();
    let mut session_dims: HashMap<String, (u32, u32)> = HashMap::new();
    let mut session_urls: HashMap<String, String> = HashMap::new();

    loop {
        let n = match reader.read(&mut tmp) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        buf.extend_from_slice(&tmp[..n]);
        while let Some(pos) = buf.iter().position(|&b| b == 0) {
            let raw: Vec<u8> = buf.drain(..=pos).collect();
            let payload = &raw[..raw.len() - 1];
            if payload.is_empty() {
                continue;
            }
            let Ok(msg) = serde_json::from_slice::<Value>(payload) else {
                continue;
            };
            let id = msg.get("id").and_then(|v| v.as_u64());
            let method = msg.get("method").and_then(|v| v.as_str()).unwrap_or("");
            let sid = msg.get("sessionId").and_then(|v| v.as_str());

            match method {
                "Browser.close" => {
                    if let Some(id) = id {
                        send(&mut writer, &json!({"id": id, "result": {}}));
                    }
                    return;
                }
                "Browser.getVersion" => {
                    if let Some(id) = id {
                        send(
                            &mut writer,
                            &json!({
                                "id": id,
                                "result": {
                                    "product": "Chrome/157.0.0.0",
                                    "userAgent": "Mozilla/5.0 HeadlessChrome/157.0.0.0"
                                }
                            }),
                        );
                    }
                }
                "Target.getTargets" => {
                    if let Some(id) = id {
                        let infos: Vec<Value> = targets
                            .iter()
                            .map(|(tid, title, url)| {
                                json!({
                                    "targetId": tid,
                                    "type": "page",
                                    "title": title,
                                    "url": url,
                                })
                            })
                            .collect();
                        send(
                            &mut writer,
                            &json!({
                                "id": id,
                                "result": { "targetInfos": infos }
                            }),
                        );
                    }
                }
                "Target.attachToTarget" => {
                    let tid = msg
                        .pointer("/params/targetId")
                        .and_then(|v| v.as_str())
                        .unwrap_or("T1");
                    let new_sid = format!("S_{tid}");
                    if let Some(id) = id {
                        send(
                            &mut writer,
                            &json!({ "id": id, "result": { "sessionId": new_sid } }),
                        );
                    }
                }
                "Target.createTarget" => {
                    let url = msg
                        .pointer("/params/url")
                        .and_then(|v| v.as_str())
                        .unwrap_or("about:blank")
                        .to_string();
                    let new_window = msg
                        .pointer("/params/newWindow")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let tid = format!("T{next_tab_num}");
                    next_tab_num += 1;
                    let title = format!("Tab {tid}");
                    targets.push((tid.clone(), title.clone(), url.clone()));
                    if let Some(id) = id {
                        send(
                            &mut writer,
                            &json!({ "id": id, "result": { "targetId": tid } }),
                        );
                    }
                    let mut target_info = json!({
                        "targetId": tid,
                        "type": "page",
                        "title": title,
                        "url": url,
                    });
                    if !new_window {
                        target_info["openerId"] = Value::String("T1".to_string());
                    }
                    send(
                        &mut writer,
                        &json!({
                            "method": "Target.targetCreated",
                            "params": { "targetInfo": target_info }
                        }),
                    );
                }
                "Target.closeTarget" => {
                    let tid = msg
                        .pointer("/params/targetId")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    targets.retain(|(t, _, _)| t != tid);
                    if let Some(id) = id {
                        send(
                            &mut writer,
                            &json!({ "id": id, "result": { "success": true } }),
                        );
                    }
                    send(
                        &mut writer,
                        &json!({
                            "method": "Target.targetDestroyed",
                            "params": { "targetId": tid }
                        }),
                    );
                }
                "Page.stopScreencast" => {
                    if let Some(s) = sid {
                        screencasts.remove(s);
                    }
                    if let Some(id) = id {
                        send(&mut writer, &reply(id, sid, json!({})));
                    }
                }
                "Emulation.setDeviceMetricsOverride" => {
                    if let Some(w) = msg.pointer("/params/width").and_then(|v| v.as_u64()) {
                        width = w.max(16) as u32;
                    }
                    if let Some(h) = msg.pointer("/params/height").and_then(|v| v.as_u64()) {
                        height = h.max(16) as u32;
                    }
                    if let Some(s) = sid {
                        session_dims.insert(s.to_string(), (width, height));
                    }
                    if let Some(id) = id {
                        send(&mut writer, &reply(id, sid, json!({})));
                    }
                }
                "Page.navigate" => {
                    let nav_url = msg
                        .pointer("/params/url")
                        .and_then(|v| v.as_str())
                        .unwrap_or("about:blank")
                        .to_string();
                    let active_sid = sid.unwrap_or("S_T1");
                    session_urls.insert(active_sid.to_string(), nav_url.clone());
                    if let Some(tid) = active_sid.strip_prefix("S_") {
                        if let Some(t) = targets.iter_mut().find(|(t, _, _)| t == tid) {
                            t.2 = nav_url.clone();
                        }
                    }
                    if let Some(id) = id {
                        send(&mut writer, &reply(id, sid, json!({ "frameId": "F1" })));
                    }
                    if nav_url.contains("dialog.test") {
                        send(
                            &mut writer,
                            &json!({
                                "method": "Page.javascriptDialogOpening",
                                "sessionId": active_sid,
                                "params": {
                                    "type": "alert",
                                    "message": "Fake JS alert message",
                                    "defaultPrompt": ""
                                }
                            }),
                        );
                    }
                    if screencasts.contains(active_sid) {
                        let (w, h) = session_dims
                            .get(active_sid)
                            .copied()
                            .unwrap_or((width, height));
                        emit_frame(&mut writer, active_sid, frame_seq, w, h);
                        frame_seq += 1;
                    }
                }
                "Page.startScreencast" => {
                    let active_sid = sid.unwrap_or("S_T1").to_string();
                    screencasts.insert(active_sid.clone());
                    if let Some(id) = id {
                        send(&mut writer, &reply(id, sid, json!({})));
                    }
                    let (w, h) = session_dims
                        .get(&active_sid)
                        .copied()
                        .unwrap_or((width, height));
                    emit_frame(&mut writer, &active_sid, frame_seq, w, h);
                    frame_seq += 1;
                }
                "Page.screencastFrameAck" => {
                    if let Some(id) = id {
                        send(&mut writer, &reply(id, sid, json!({})));
                    }
                }
                "Runtime.evaluate" => {
                    let expr = msg
                        .pointer("/params/expression")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let result = if expr.contains("__chrominal_hints") {
                        json!({
                            "result": {
                                "type": "string",
                                "value": r#"{"items":[{"x":120,"y":120,"left":80,"top":100,"editable":false,"href":"https://second.test"},{"x":260,"y":120,"left":220,"top":100,"editable":true,"href":""}],"scrollX":0,"scrollY":0}"#
                            }
                        })
                    } else if expr.contains("__chrominal_inputs") {
                        json!({
                            "result": {
                                "type": "string",
                                "value": r#"{"items":[{"x":260,"y":120,"left":220,"top":100,"editable":true,"href":""}],"scrollX":0,"scrollY":0}"#
                            }
                        })
                    } else if expr == "document.title" {
                        json!({ "result": { "type": "string", "value": "Fake Page" } })
                    } else {
                        json!({ "result": { "type": "number", "value": 0 } })
                    };
                    if let Some(id) = id {
                        send(&mut writer, &reply(id, sid, result));
                    }
                }
                _ => {
                    if let Some(id) = id {
                        send(&mut writer, &reply(id, sid, json!({})));
                    }
                }
            }
        }
    }
}

fn reply(id: u64, sid: Option<&str>, result: Value) -> Value {
    let mut v = json!({ "id": id, "result": result });
    if let Some(s) = sid {
        v["sessionId"] = Value::String(s.to_string());
    }
    v
}

fn send(writer: &mut File, msg: &Value) {
    if let Ok(mut bytes) = serde_json::to_vec(msg) {
        bytes.push(0);
        let _ = writer.write_all(&bytes);
        let _ = writer.flush();
    }
}

fn emit_frame(writer: &mut File, sid: &str, seq: i64, w: u32, h: u32) {
    let png_bytes = make_test_png(w, h, seq as u32);
    let b64 = b64_encode(&png_bytes);
    send(
        writer,
        &json!({
            "method": "Page.screencastFrame",
            "sessionId": sid,
            "params": {
                "data": b64,
                "sessionId": seq,
                "metadata": {
                    "offsetTop": 0,
                    "pageScaleFactor": 1,
                    "deviceWidth": w,
                    "deviceHeight": h,
                    "scrollOffsetX": 0,
                    "scrollOffsetY": 0
                }
            }
        }),
    );
}

fn make_test_png(w: u32, h: u32, seed: u32) -> Vec<u8> {
    let mut rgb = vec![0u8; (w * h * 3) as usize];
    for y in 0..h {
        let band = (y / 32 + seed) % 4;
        let (r, g, b): (u8, u8, u8) = match band {
            0 => (42, 110, 180),
            1 => (235, 240, 248),
            2 => (70, 150, 95),
            _ => (240, 210, 110),
        };
        for x in 0..w {
            let idx = ((y * w + x) * 3) as usize;
            let checker = if (x / 32 + y / 32) % 2 == 0 { 0 } else { 14 };
            rgb[idx] = r.saturating_sub(checker);
            rgb[idx + 1] = g.saturating_sub(checker);
            rgb[idx + 2] = b.saturating_sub(checker);
        }
    }
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().unwrap();
    writer.write_image_data(&rgb).unwrap();
    drop(writer);
    out
}

fn b64_encode(input: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let (chunks, rem) = input.as_chunks::<3>();
    for c in chunks {
        let n = ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | (c[2] as u32);
        out.push(T[((n >> 18) & 63) as usize] as char);
        out.push(T[((n >> 12) & 63) as usize] as char);
        out.push(T[((n >> 6) & 63) as usize] as char);
        out.push(T[(n & 63) as usize] as char);
    }
    if rem.len() == 1 {
        let n = (rem[0] as u32) << 16;
        out.push(T[((n >> 18) & 63) as usize] as char);
        out.push(T[((n >> 12) & 63) as usize] as char);
        out.push_str("==");
    } else if rem.len() == 2 {
        let n = ((rem[0] as u32) << 16) | ((rem[1] as u32) << 8);
        out.push(T[((n >> 18) & 63) as usize] as char);
        out.push(T[((n >> 12) & 63) as usize] as char);
        out.push(T[((n >> 6) & 63) as usize] as char);
        out.push('=');
    }
    out
}
