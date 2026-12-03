//! Oscilloscope window. The GUI thread snapshots the plot. A worker paints it.

use std::collections::HashMap;
use std::sync::{Condvar, LazyLock, Mutex, Once};
use std::thread;

use cs_engine::canvas::{self, Canvas, Color, ImageBuf};
use cs_engine::components;
use cs_engine::instruments;
use cs_engine::plot::PlotBuffer;
use cs_engine::theme::{ColorId, ColorTheme};
use serde_json::{Value, json};

use super::screen::{Frame, Host};
use crate::image_frame::{self, DYNAMIC_SLOT_BASE, Slot, View};

struct Payload {
    traces: PlotBuffer,
    volt_div: [f64; 4],
    volt_pos: [f64; 4],
    tracks: i32,
    hidden: [bool; 4],
    transparent: bool,
}

fn snapshot(canvas: &Canvas) -> Payload {
    Payload {
        traces: canvas.scope_traces().clone(),
        volt_div: canvas.scope_volt_div(),
        volt_pos: canvas.scope_volt_pos(),
        tracks: canvas.scope_tracks(),
        hidden: canvas.scope_hidden(),
        transparent: false,
    }
}

fn paint(job: &Frame<Payload>) -> Option<ImageBuf> {
    let (r, g, b, a) = ColorTheme::get_rgba(ColorId::ScopePaper, true);
    let payload = &job.payload;
    canvas::render_draw(job.pw, job.ph, Color { r, g, b, a }, |draw| {
        components::paint_scope_screen(
            draw,
            job.pw as f64,
            job.ph as f64,
            Some(&payload.traces),
            &payload.volt_div,
            &payload.volt_pos,
            payload.tracks,
            &payload.hidden,
            job.dpr,
        );
    })
}

static HOST: Host<Payload> = Host::new("scope-screen", Slot::Scope, paint);

/// Remember the window size and paint. A closed or tiny window is left unchanged.
pub fn render(canvas: &Canvas, w: f64, h: f64, dpr: f64) {
    HOST.render(w, h, dpr, || snapshot(canvas));
}

/// Queue one paint for the current window. Returns false when no window is open
/// or a flush is already waiting, so a burst of setters posts a single event.
pub fn schedule() -> bool {
    HOST.schedule()
}

pub fn cancel_flush() {
    HOST.cancel_flush();
}

/// Snapshot after the current Qt event. Setters in that event share this call.
pub fn flush(canvas: &Canvas) {
    HOST.flush(|| snapshot(canvas));
}

/// The scope item is gone. Drop a queued job and ignore the one already rendering.
#[unsafe(no_mangle)]
pub extern "C" fn cs_scope_screen_closed() {
    HOST.close();
}

struct OverlayJob {
    slot_id: i32,
    epoch: u64,
    w: f64,
    h: f64,
    dpr: f64,
    pw: u32,
    ph: u32,
    payload: Payload,
}

#[derive(Default)]
struct OverlayShared {
    pending: HashMap<i32, OverlayJob>,
    epochs: HashMap<i32, u64>,
}

struct OverlayHost {
    shared: Mutex<OverlayShared>,
    cv: Condvar,
    started: Once,
}

impl OverlayHost {
    fn new() -> Self {
        Self {
            shared: Mutex::new(OverlayShared::default()),
            cv: Condvar::new(),
            started: Once::new(),
        }
    }

    fn enqueue(&'static self, slot_id: i32, w: f64, h: f64, dpr: f64, payload: Payload) {
        if slot_id < DYNAMIC_SLOT_BASE || w < 2.0 || h < 2.0 {
            return;
        }
        let (pw, ph, dpr) = super::screen::device_size(w, h, dpr);
        {
            let mut shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            let epoch = *shared.epochs.get(&slot_id).unwrap_or(&0);
            shared.pending.insert(
                slot_id,
                OverlayJob {
                    slot_id,
                    epoch,
                    w,
                    h,
                    dpr,
                    pw: pw as u32,
                    ph: ph as u32,
                    payload,
                },
            );
        }
        self.cv.notify_one();
        self.started.call_once(|| {
            let _ = thread::Builder::new()
                .name("overlay-scope-screen".into())
                .spawn(move || self.worker_loop());
        });
    }

    fn close_slot(&self, slot_id: i32) {
        let mut shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        shared.pending.remove(&slot_id);
        let entry = shared.epochs.entry(slot_id).or_insert(0);
        *entry = entry.wrapping_add(1);
    }

    fn worker_loop(&self) {
        loop {
            let job = {
                let mut shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    if let Some(&slot_id) = shared.pending.keys().next() {
                        if let Some(job) = shared.pending.remove(&slot_id) {
                            break job;
                        }
                    }
                    shared = self.cv.wait(shared).unwrap_or_else(|e| e.into_inner());
                }
            };
            let frame = Frame {
                epoch: job.epoch,
                w: job.w,
                h: job.h,
                dpr: job.dpr,
                pw: job.pw,
                ph: job.ph,
                payload: job.payload,
            };
            let image = paint_overlay(&frame);
            let still_valid = {
                let shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                let cur_epoch = *shared.epochs.get(&job.slot_id).unwrap_or(&0);
                cur_epoch == job.epoch && !shared.pending.contains_key(&job.slot_id)
            };
            if still_valid {
                if let Some(image) = image {
                    image_frame::publish_dynamic(
                        job.slot_id,
                        image,
                        View::at(job.w, job.h, job.dpr),
                    );
                }
            }
        }
    }
}

static OVERLAY_HOST: LazyLock<OverlayHost> = LazyLock::new(OverlayHost::new);

fn paint_overlay(job: &Frame<Payload>) -> Option<ImageBuf> {
    let payload = &job.payload;
    let clear = if payload.transparent {
        Color::rgba(0, 0, 0, 0)
    } else {
        let (r, g, b, a) = ColorTheme::get_rgba(ColorId::ScopePaper, true);
        Color { r, g, b, a }
    };
    canvas::render_draw(job.pw, job.ph, clear, |draw| {
        if payload.transparent {
            components::paint_pinned_scope_screen_with_div_px(
                draw,
                job.pw as f64,
                job.ph as f64,
                Some(&payload.traces),
                &payload.volt_div,
                &payload.volt_pos,
                payload.tracks,
                &payload.hidden,
                job.dpr,
                instruments::OVERLAY_SCOPE_DIV_PX,
            );
        } else {
            components::paint_scope_screen_with_div_px(
                draw,
                job.pw as f64,
                job.ph as f64,
                Some(&payload.traces),
                &payload.volt_div,
                &payload.volt_pos,
                payload.tracks,
                &payload.hidden,
                job.dpr,
                instruments::OVERLAY_SCOPE_DIV_PX,
            );
        }
    })
}

/// Render one virtual wire-scope tile into its dynamic `OverlayScopeScreen` slot.
pub fn render_overlay(
    canvas: &Canvas,
    slot_id: i32,
    scope_id: &str,
    w: f64,
    h: f64,
    dpr: f64,
    transparent: bool,
) {
    if slot_id < DYNAMIC_SLOT_BASE || w < 2.0 || h < 2.0 {
        return;
    }
    let traces = canvas
        .wire_scope_traces(scope_id)
        .cloned()
        .unwrap_or_else(instruments::empty_scope_traces);
    let v_divs = instruments::overlay_scope_v_divs(h);
    let (volt_div, volt_pos) = instruments::fit_scope_buffer(&traces, v_divs);
    let payload = Payload {
        traces,
        volt_div,
        volt_pos,
        tracks: 1,
        hidden: [false; 4],
        transparent,
    };
    OVERLAY_HOST.enqueue(slot_id, w, h, dpr, payload);
}

#[unsafe(no_mangle)]
pub extern "C" fn cs_overlay_scope_screen_closed(slot_id: i32) {
    OVERLAY_HOST.close_slot(slot_id);
}

/// Scope levels at logical time `x`. Each hit's `y` is in logical pixels.
pub fn signal_at(canvas: &Canvas, x: f64, w: f64, h: f64, dpr: f64) -> Value {
    if w < 2.0 || h < 2.0 {
        return Value::Null;
    }
    let (pw, ph, dpr) = super::screen::device_size(w, h, dpr);
    let fraction = (x / w).clamp(0.0, 1.0);
    let hits = components::scope_signal_at(
        pw,
        ph,
        fraction,
        instruments::SCOPE_DIV_PX * dpr,
        canvas.scope_traces(),
        &canvas.scope_volt_div(),
        &canvas.scope_volt_pos(),
        canvas.scope_tracks(),
        &canvas.scope_hidden(),
    );
    let hits = hits
        .iter()
        .map(|hit| {
            json!({
                "channel": hit.channel,
                "value": hit.value,
                "y": hit.y * h / ph,
            })
        })
        .collect::<Vec<_>>();
    json!({
        "fraction": fraction,
        "x": fraction * w,
        "hits": hits,
    })
}
