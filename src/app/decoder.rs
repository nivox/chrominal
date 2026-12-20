use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc, Condvar, Mutex,
};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;

use super::state::AppEvent;
use super::viewport::ms_f64;
use crate::engine::window::WindowTracker;
use crate::term::graphics;

pub(super) struct DecodeRequest {
    pub(super) gen: u64,
    pub(super) session_id: String,
    pub(super) data_b64: String,
    pub(super) scroll_y: Option<i32>,
    pub(super) force_whole: bool,
    pub(super) max_width_px: u32,
}

pub(super) enum DecodedPayload {
    WholePng {
        png_bytes: Vec<u8>,
    },
    Rgb {
        png_bytes: Option<Vec<u8>>,
        w: u32,
        h: u32,
        rgb: Vec<u8>,
    },
}

pub(super) struct DecodedFrame {
    pub(super) gen: u64,
    pub(super) session_id: String,
    pub(super) scroll_y: Option<i32>,
    pub(super) b64_len: usize,
    pub(super) encoded_len: usize,
    pub(super) b64_ms: f64,
    pub(super) decode_ms: f64,
    pub(super) is_jpeg: bool,
    pub(super) payload: DecodedPayload,
}

#[derive(Default)]
pub(super) struct DecodeSlot {
    pub(super) pending: Option<DecodeRequest>,
    pub(super) shutdown: bool,
}

pub(super) struct FrameDecoderThread {
    pub(super) slot: Arc<(Mutex<DecodeSlot>, Condvar)>,
    pub(super) in_flight: Arc<AtomicBool>,
    pub(super) handle: Option<JoinHandle<()>>,
}

impl FrameDecoderThread {
    pub(super) fn spawn(tx: mpsc::Sender<AppEvent>) -> Self {
        let slot = Arc::new((Mutex::new(DecodeSlot::default()), Condvar::new()));
        let in_flight = Arc::new(AtomicBool::new(false));
        let bg_slot = Arc::clone(&slot);
        let bg_flag = Arc::clone(&in_flight);
        let handle = thread::spawn(move || loop {
            let req = {
                let (lock, cvar) = &*bg_slot;
                let Ok(mut guard) = lock.lock() else {
                    break;
                };
                while guard.pending.is_none() && !guard.shutdown {
                    guard = match cvar.wait(guard) {
                        Ok(g) => g,
                        Err(_) => return,
                    };
                }
                if guard.shutdown {
                    break;
                }
                guard.pending.take()
            };
            let Some(req) = req else {
                continue;
            };
            if let Some(decoded) = decode_request(req) {
                let _ = tx.send(AppEvent::FrameDecoded(decoded));
            }
            let (lock, _) = &*bg_slot;
            if let Ok(guard) = lock.lock() {
                if guard.pending.is_none() {
                    bg_flag.store(false, Ordering::Release);
                }
            }
        });
        Self {
            slot,
            in_flight,
            handle: Some(handle),
        }
    }

    pub(super) fn submit(&self, req: DecodeRequest) {
        let (lock, cvar) = &*self.slot;
        if let Ok(mut guard) = lock.lock() {
            guard.pending = Some(req);
            self.in_flight.store(true, Ordering::Release);
            cvar.notify_all();
        }
    }

    pub(super) fn clear_pending(&self) {
        let (lock, _) = &*self.slot;
        if let Ok(mut guard) = lock.lock() {
            guard.pending = None;
        }
    }

    pub(super) fn is_busy(&self) -> bool {
        self.in_flight.load(Ordering::Acquire)
    }

    pub(super) fn shutdown(mut self) {
        let (lock, cvar) = &*self.slot;
        if let Ok(mut guard) = lock.lock() {
            guard.pending = None;
            guard.shutdown = true;
            cvar.notify_all();
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

pub(super) fn decode_request(req: DecodeRequest) -> Option<DecodedFrame> {
    let t0 = Instant::now();
    let raw_bytes = BASE64.decode(&req.data_b64).ok()?;
    let b64_ms = ms_f64(t0.elapsed());
    let b64_len = req.data_b64.len();
    let encoded_len = raw_bytes.len();
    let is_jpeg_magic = raw_bytes.starts_with(&[0xFF, 0xD8]);
    if req.force_whole && !is_jpeg_magic {
        return Some(DecodedFrame {
            gen: req.gen,
            session_id: req.session_id,
            scroll_y: req.scroll_y,
            b64_len,
            encoded_len,
            b64_ms,
            decode_ms: 0.0,
            is_jpeg: false,
            payload: DecodedPayload::WholePng {
                png_bytes: raw_bytes,
            },
        });
    }
    let t_dec0 = Instant::now();
    let (w, h, rgb, is_jpeg) = graphics::decode_image_rgb(&raw_bytes).ok()?;
    let decode_ms = ms_f64(t_dec0.elapsed());
    let (cw, cropped) = WindowTracker::crop_rgb_if_clamped(rgb, w, h, req.max_width_px);
    Some(DecodedFrame {
        gen: req.gen,
        session_id: req.session_id,
        scroll_y: req.scroll_y,
        b64_len,
        encoded_len,
        b64_ms,
        decode_ms,
        is_jpeg,
        payload: DecodedPayload::Rgb {
            png_bytes: if is_jpeg { None } else { Some(raw_bytes) },
            w: cw,
            h,
            rgb: cropped,
        },
    })
}
