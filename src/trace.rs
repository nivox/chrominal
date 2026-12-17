use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex, OnceLock,
};
use std::time::Instant;

use serde_json::{Map, Value};

static ENABLED: AtomicBool = AtomicBool::new(false);
static WRITER: OnceLock<(Instant, Mutex<BufWriter<File>>)> = OnceLock::new();

pub fn init(path: Option<&str>) {
    let Some(p) = path.filter(|s| !s.is_empty()) else {
        return;
    };
    if let Ok(file) = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(p)
    {
        if WRITER
            .set((Instant::now(), Mutex::new(BufWriter::new(file))))
            .is_ok()
        {
            ENABLED.store(true, Ordering::Release);
        }
    }
}

#[inline]
pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn log(ev: &str, fields: Value) {
    if !is_enabled() {
        return;
    }
    let Some((start, lock)) = WRITER.get() else {
        return;
    };
    let t_ms = (start.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;
    let mut obj = Map::new();
    obj.insert("t_ms".to_string(), Value::from(t_ms));
    obj.insert("ev".to_string(), Value::from(ev));
    if let Value::Object(map) = fields {
        for (k, v) in map {
            obj.insert(k, v);
        }
    }
    if let Ok(line) = serde_json::to_string(&Value::Object(obj)) {
        if let Ok(mut w) = lock.lock() {
            let _ = writeln!(w, "{line}");
            let _ = w.flush();
        }
    }
}

pub fn flush() {
    if !is_enabled() {
        return;
    }
    if let Some((_, lock)) = WRITER.get() {
        if let Ok(mut w) = lock.lock() {
            let _ = w.flush();
        }
    }
}
