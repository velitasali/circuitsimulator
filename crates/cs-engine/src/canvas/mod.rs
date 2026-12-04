//! Circuit canvas: scene + hit-test + viewport. No Qt.
//!
//! Input is item-coordinate mouse/wheel matching `CircuitCanvas`.
//! QML draws from the scene snapshot; this module owns selection, wires, and
//! the viewport transform.

pub(crate) mod board_layout;
pub(crate) mod clipboard;
pub(crate) mod dirty;
pub(crate) mod drag;
pub mod draw;
pub mod events;
pub mod export;
pub mod files;
mod geom;
pub(crate) mod history;
mod image_buf;
pub(crate) mod pin;
pub(crate) mod place;
pub(crate) mod props;
pub mod scene;
pub(crate) mod sim_sync;
pub(crate) mod tooltip;
pub mod vello_draw;
mod vello_gpu;
mod viewport;
mod wire;
pub(crate) mod wire_tool;

pub use crate::CircSettings;
use crate::components::{ResizeAnchor, ResizeCorner};
use crate::debug::DebugSession;
use crate::elements::Kind;
use crate::instruments::{self, SCOPE_CHANNELS, SCOPE_TIME_DIV_DEFAULT, WireScope};
use crate::theme::ColorTheme;
use crate::units;
pub use dirty::DirtySet;
pub use draw::{Align, Color, Draw, PaintCtx, Palette, TextStyle};
pub use events::{
    BUTTON_LEFT, BUTTON_MIDDLE, BUTTON_RIGHT, Change, CursorKind, KEY_0, KEY_A, KEY_BACKSPACE,
    KEY_C, KEY_DELETE, KEY_DOWN, KEY_EQUAL, KEY_ESCAPE, KEY_L, KEY_LEFT, KEY_MINUS, KEY_PLUS,
    KEY_R, KEY_RIGHT, KEY_SHIFT, KEY_UP, KEY_V, KEY_X, KEY_Y, KEY_Z, MOD_ALT, MOD_CTRL, MOD_META,
    MOD_SHIFT,
};
pub use export::{
    Pixmap, RegionRenderStatus, parse_hex, png_bytes, render_viewport, render_viewport_mut,
    render_viewport_regions_mut, render_viewport_regions_projected_mut, save_image, svg_string,
};
pub use files::{MemoryItemInfo, TunnelGroupInfo};
pub use geom::{Point, Rect, map_local, map_rect, map_scene, snap_to_grid4, to_grid};
pub use image_buf::ImageBuf;
pub use pin::{PIN_HIT_RADIUS, Pin, PinDirection, PinGeom};
pub use place::PlaceKind;
pub use scene::{
    CanvasOverflowInfo, Item, LabelAxisX, LabelAxisY, LabelDetent, LabelDetentAxes,
    LabelDetentSlot, Part, PropGroup, PropRow, Scene, resistor_hit_rect, resistor_selection_rect,
};
pub use vello_gpu::{VelloGpu, read_texture, read_texture_until, readback_stride, render_draw};
pub use viewport::{
    DEFAULT_SCENE_HEIGHT, DEFAULT_SCENE_WIDTH, MAX_ZOOM, MIN_ZOOM, Viewport, ZOOM_STEP,
};
pub use wire::{Wire, WireHit};

use crate::{package, subcircuit};
use drag::Drag;
use history::{History, Snapshot};
use sim_sync::SimSession;
use viewport::Viewport as Vp;

#[inline]
pub(crate) fn with_pin_id<R>(comp_id: &str, suffix: &str, f: impl FnOnce(&str) -> R) -> R {
    let len = comp_id.len() + 1 + suffix.len();
    if len <= 128 {
        let mut buf = [0u8; 128];
        buf[..comp_id.len()].copy_from_slice(comp_id.as_bytes());
        buf[comp_id.len()] = b'-';
        buf[comp_id.len() + 1..len].copy_from_slice(suffix.as_bytes());
        if let Ok(s) = std::str::from_utf8(&buf[..len]) {
            return f(s);
        }
    }
    f(&format!("{comp_id}-{suffix}"))
}

#[inline]
pub(crate) fn with_pin_id_idx<R>(
    comp_id: &str,
    prefix: &str,
    idx: impl std::fmt::Display,
    f: impl FnOnce(&str) -> R,
) -> R {
    use std::io::Write;
    let mut buf = [0u8; 128];
    let mut cursor = std::io::Cursor::new(&mut buf[..]);
    if write!(cursor, "{comp_id}-{prefix}{idx}").is_ok() {
        let len = cursor.position() as usize;
        if let Ok(s) = std::str::from_utf8(&buf[..len]) {
            return f(s);
        }
    }
    f(&format!("{comp_id}-{prefix}{idx}"))
}

/// Default slider position for the current flow animation speed (`1.0x`).
pub const DEFAULT_CURR_SPEED_SLIDER: i32 = 150;

/// C++ `CurrentWidget::setSliderValue`: `pow(slider/150, 4.5)`. Default
/// slider 150 yields speed 1.0.
pub fn curr_speed_from_slider(slider: i32) -> f64 {
    (f64::from(slider.clamp(1, 1000)) / f64::from(DEFAULT_CURR_SPEED_SLIDER)).powf(4.5)
}

/// C++ `Connector::updateStep` wrap of `m_step` into `[0, 8)`.
pub(crate) fn wrap_chevron_step(mut step: f64) -> f64 {
    if step.abs() > 8.0 {
        step %= 8.0;
    }
    if step < 0.0 {
        step += 8.0;
    }
    step
}

/// Active label alignment guides while dragging a label across or onto detents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActiveLabelGuides {
    pub index: usize,
    pub is_val: bool,
    pub x: Option<LabelAxisX>,
    pub y: Option<LabelAxisY>,
}

/// Active interactive linking session on the canvas.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkMode {
    /// "Link to Component": toggling targets in `source_uid`'s `Item::links`.
    Component(String),
    /// "Select Exposed Components": toggling `Item::main_comp` for a `SubPackage`.
    Exposed(String),
}

impl LinkMode {
    pub fn source_uid(&self) -> &str {
        match self {
            Self::Component(id) | Self::Exposed(id) => id,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Canvas {
    pub(crate) viewport: Vp,
    pub(crate) scene: Scene,
    pub(crate) drag: Drag,
    pub(crate) banding: bool,
    pub(crate) band_rect: Rect,
    pub(crate) cursor: CursorKind,
    pub(crate) cursor_moved: bool,
    pub(crate) last_item: Point,
    pub(crate) last_scene: Point,
    pub(crate) show_grid: bool,
    pub(crate) show_scroll: bool,
    pub(crate) show_component_rect: bool,
    pub(crate) hovered_pin: Option<String>,
    pub(crate) hovered_resize_handle: Option<(usize, ResizeCorner)>,
    pub(crate) sim_running: bool,
    pub(crate) sim_paused: bool,
    pub(crate) pin_volts: std::collections::HashMap<String, f64>,
    pub(crate) wire_currents: std::collections::HashMap<String, f64>,
    pub(crate) pin_directions: std::collections::HashMap<String, PinDirection>,
    pub(crate) pin_pullups: std::collections::HashSet<String>,
    pub(crate) sim_error: Option<String>,
    pub(crate) sim_warning: Option<String>,
    pub(crate) sim_warning_ticks: i32,
    pub(crate) anim_tick: u32,
    pub(crate) sim_tick: u32,
    pub(crate) file_path: Option<String>,
    pub(crate) project_dir: Option<std::path::PathBuf>,
    pub(crate) running: Option<crate::Circuit>,
    pub(crate) readings: std::collections::HashMap<String, crate::instruments::ReadingView>,
    pub(crate) scope_traces: crate::plot::PlotBuffer,
    pub(crate) la_traces: crate::plot::PlotBuffer,
    /// Last rendered 10-division on-canvas trace per scope/logic-analyzer item
    /// so each schematic symbol is dirtied independently when its own buffer changes.
    pub(crate) plot_item_traces: std::collections::HashMap<String, crate::plot::PlotBuffer>,
    pub(crate) scope_time_div: f64,
    pub(crate) scope_time_pos: f64,
    pub(crate) scope_volt_div: [f64; 4],
    pub(crate) scope_volt_pos: [f64; 4],
    pub(crate) scope_tracks: i32,
    pub(crate) scope_hidden: [bool; 4],
    pub(crate) scope_trigger: i32,
    pub(crate) scope_trig_level: f64,
    pub(crate) scope_trig_rising: bool,
    pub(crate) scope_filter: f64,
    pub(crate) la_time_div: f64,
    pub(crate) la_time_pos: f64,
    pub(crate) la_trigger: i32,
    pub(crate) la_threshold_r: f64,
    pub(crate) la_threshold_f: f64,
    /// Logical size of the expanded scope. Zero keeps a 10-division trace.
    pub(crate) scope_view_w: f64,
    pub(crate) scope_view_h: f64,
    /// Logical size of the expanded logic analyzer. Zero keeps 10 time columns.
    pub(crate) la_view_w: f64,
    pub(crate) la_view_h: f64,
    pub(crate) history: History,
    pub(crate) pending: Option<Snapshot>,
    pub(crate) clipboard: Option<(String, Point)>,
    pub(crate) prop_uid: Option<String>,
    pub(crate) prop_open: bool,
    pub(crate) open_prop_uids: Vec<String>,
    pub(crate) last_opened_prop_uid: Option<String>,
    pub(crate) saved_circ1: String,
    /// Override for tests; empty means `catalog::standard()` at lookup time.
    pub(crate) catalog: crate::catalog::Catalog,
    pub(crate) audio_sink: Option<std::sync::Arc<std::sync::Mutex<dyn crate::audio::AudioSink>>>,
    pub(crate) hit_label_info: Option<(String, bool)>,
    pub(crate) hit_pin: Option<(String, String)>,
    pub(crate) last_wheel_item: Option<(String, f64, String, f64)>,
    /// C++ `Linker::m_selecComp`: active component-linking or exposed-selection mode.
    pub(crate) link_mode: Option<LinkMode>,
    /// Active "Edit Board Layout" session for a `SubPackage`.
    pub(crate) board_layout: Option<board_layout::BoardLayoutSession>,
    pub(crate) probe_last_high: std::collections::HashMap<String, bool>,
    pub(crate) overload_states:
        std::collections::HashMap<String, crate::overload::ItemOverloadState>,
    pub(crate) overload_log: Vec<crate::overload::OverloadLogEntry>,
    pub(crate) overload_escalated: bool,
    pub(crate) pressed_push_id: Option<String>,
    /// True when the most recent mouse press/release actuated an interactive
    /// component control (switch, push button, keypad key, knob, etc.).
    pub(crate) last_click_interacted: bool,
    pub(crate) held_shortcut_keys: Vec<(i32, char)>,
    pub(crate) dirty: dirty::DirtySet,
    /// Last quantized analog glow (LED / lamp / RGB) so intensity noise
    /// without a visible step does not dirty the item.
    pub(crate) analog_visual: std::collections::HashMap<String, i32>,
    /// C++ `CurrentWidget::speed()`: `(slider/150)^4.5`. Multiplies wire
    /// current each frame to advance chevron phase.
    pub(crate) curr_speed: f64,
    /// C++ `Connector::m_step` per wire, wrapped to `[0, 8)`.
    pub(crate) wire_chevron_step: std::collections::HashMap<String, f64>,
    /// Last rendered wire meter text per wire ID so steady values do not dirty wires.
    pub(crate) wire_meter_texts: std::collections::HashMap<String, String>,
    /// Virtual oscilloscope runtime state for the bottom-left overlay (specs live on `Scene`).
    pub(crate) wire_scope_traces: std::collections::HashMap<String, crate::plot::PlotBuffer>,
    pub(crate) wire_scope_view_w: f64,
    pub(crate) hovered_wire_scope_id: Option<String>,
    pub(crate) active_device_id: Option<String>,
    pub(crate) sim_session: Option<SimSession>,
}

impl Default for Canvas {
    fn default() -> Self {
        Self::new()
    }
}

impl Canvas {
    pub fn new() -> Self {
        Self::empty()
    }

    pub fn with_demo_divider() -> Self {
        let mut c = Self::empty();
        c.scene.add_demo_divider();
        c.saved_circ1 = c.scene.to_circ1();
        c
    }

    pub fn empty() -> Self {
        let scene = Scene::new();
        let saved_circ1 = scene.to_circ1();
        Self {
            viewport: Vp::default(),
            scene,
            drag: Drag::None,
            banding: false,
            band_rect: Rect::default(),
            cursor: CursorKind::Arrow,
            cursor_moved: false,
            last_item: Point::zero(),
            last_scene: Point::zero(),
            show_grid: true,
            show_scroll: false,
            show_component_rect: false,
            hovered_pin: None,
            hovered_resize_handle: None,
            sim_running: false,
            sim_paused: false,
            pin_volts: std::collections::HashMap::new(),
            wire_currents: std::collections::HashMap::new(),
            pin_directions: std::collections::HashMap::new(),
            pin_pullups: std::collections::HashSet::new(),
            sim_error: None,
            sim_warning: None,
            sim_warning_ticks: 0,
            anim_tick: 0,
            sim_tick: 0,
            file_path: None,
            project_dir: None,
            running: None,
            readings: std::collections::HashMap::new(),
            scope_traces: crate::instruments::empty_scope_traces(),
            la_traces: crate::instruments::empty_la_traces(),
            plot_item_traces: std::collections::HashMap::new(),
            scope_time_div: crate::SCOPE_TIME_DIV_DEFAULT,
            scope_time_pos: 0.0,
            scope_volt_div: [1.0; 4],
            scope_volt_pos: [0.0; 4],
            scope_tracks: 1,
            scope_hidden: [false; 4],
            scope_trigger: -1,
            scope_trig_level: 0.0,
            scope_trig_rising: true,
            scope_filter: 0.1,
            la_time_div: crate::SCOPE_TIME_DIV_DEFAULT,
            la_time_pos: 0.0,
            la_trigger: 0,
            la_threshold_r: crate::LA_THRESHOLD_DEFAULT,
            la_threshold_f: crate::LA_THRESHOLD_DEFAULT,
            scope_view_w: 0.0,
            scope_view_h: 0.0,
            la_view_w: 0.0,
            la_view_h: 0.0,
            history: History::new(),
            pending: None,
            clipboard: None,
            prop_uid: None,
            prop_open: false,
            open_prop_uids: Vec::new(),
            last_opened_prop_uid: None,
            saved_circ1,
            catalog: crate::catalog::Catalog::new(),
            audio_sink: None,
            hit_label_info: None,
            hit_pin: None,
            last_wheel_item: None,
            link_mode: None,
            board_layout: None,
            probe_last_high: std::collections::HashMap::new(),
            overload_states: std::collections::HashMap::new(),
            overload_log: Vec::new(),
            overload_escalated: false,
            pressed_push_id: None,
            last_click_interacted: false,
            held_shortcut_keys: Vec::new(),
            dirty: dirty::DirtySet::default(),
            analog_visual: std::collections::HashMap::new(),
            curr_speed: 1.0,
            wire_chevron_step: std::collections::HashMap::new(),
            wire_meter_texts: std::collections::HashMap::new(),
            wire_scope_traces: std::collections::HashMap::new(),
            wire_scope_view_w: 320.0,
            hovered_wire_scope_id: None,
            active_device_id: None,
            sim_session: None,
        }
    }

    pub fn active_device_id(&self) -> Option<&str> {
        self.active_device_id.as_deref()
    }

    pub fn set_active_device_id(&mut self, id: Option<String>) {
        if self.active_device_id != id {
            self.active_device_id = id;
            let sim_target = self.active_sim_mcu_id();
            if let Some(c) = self.running.as_mut() {
                c.debug_target_mcu = sim_target;
            }
            if let Some(sess) = self.sim_session.as_mut()
                && DebugSession::is_active_global()
            {
                sess.debug_used = true;
                sess.debug_target_uid = self.active_device_id.clone();
            }
            self.dirty.mark_full();
        }
    }

    pub(crate) fn resolve_sim_mcu_id(&self, uid: &str) -> String {
        if let Some((subc_id, inner_id)) = uid.split_once('/') {
            if let Some(it) = self.scene.item_by_id(subc_id)
                && let Part::Subcircuit(subc) = &it.kind
            {
                return subc.child_sim_id(subc_id, inner_id);
            }
        }
        uid.to_string()
    }

    pub(crate) fn active_sim_mcu_id(&self) -> Option<String> {
        if let Some(aid) = self.active_device_id.as_deref() {
            if !aid.is_empty() {
                return Some(self.resolve_sim_mcu_id(aid));
            }
        }
        let devices = self.collect_programmable_devices(None);
        let active_dev = devices
            .iter()
            .find(|d| d.is_active)
            .or_else(|| devices.first())?;
        Some(self.resolve_sim_mcu_id(&active_dev.uid))
    }

    pub fn active_top_level_item_id(&self) -> Option<String> {
        if let Some(aid) = self.active_device_id.as_deref() {
            if let Some(it) = self.scene.item_by_id(aid)
                && matches!(it.kind, Part::Mcu(_) | Part::QemuDevice(_))
            {
                return Some(aid.to_string());
            }
            if let Some((top_id, _)) = aid.split_once('/') {
                let it = self.scene.item_by_id(top_id)?;
                if let Part::Subcircuit(_) = &it.kind {
                    let mut out = Vec::new();
                    self.scene
                        .collect_item_programmable_devices(it, &self.search(), &mut out);
                    if out.iter().any(|d| d.id == aid || d.uid == aid) {
                        return Some(top_id.to_string());
                    }
                }
            }
            return None;
        }
        let devices = self.collect_programmable_devices(None);
        let active_dev = devices.into_iter().find(|d| d.is_active)?;
        if let Some((top_id, _)) = active_dev.id.split_once('/') {
            Some(top_id.to_string())
        } else {
            Some(active_dev.id)
        }
    }

    pub fn is_item_active(&self, item_id: &str) -> bool {
        self.active_top_level_item_id().as_deref() == Some(item_id)
    }

    pub fn take_dirty(&mut self) -> dirty::DirtySet {
        std::mem::take(&mut self.dirty)
    }

    pub fn peek_dirty(&self) -> &dirty::DirtySet {
        &self.dirty
    }

    pub fn mark_item_dirty(&mut self, id: &str) {
        self.dirty.mark_item(id);
    }

    pub fn mark_wire_dirty(&mut self, id: &str) {
        self.dirty.mark_wire(id);
    }

    pub fn mark_full_dirty(&mut self) {
        self.dirty.mark_full();
    }

    pub fn restore_dirty(&mut self, dirty: dirty::DirtySet) {
        self.dirty.merge(dirty);
    }

    pub fn take_last_wheel_item(&mut self) -> Option<(String, f64, String, f64)> {
        self.last_wheel_item.take()
    }

    pub fn set_audio_sink(
        &mut self,
        sink: std::sync::Arc<std::sync::Mutex<dyn crate::audio::AudioSink>>,
    ) {
        if let Ok(mut s) = sink.lock() {
            s.resume();
        }
        self.audio_sink = Some(sink.clone());
        if let Some(circuit) = self.running.as_mut() {
            circuit.set_audio_sink(sink);
        }
    }

    pub fn viewport(&self) -> &Vp {
        &self.viewport
    }

    pub fn viewport_mut(&mut self) -> &mut Vp {
        &mut self.viewport
    }

    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    pub fn scene_mut(&mut self) -> &mut Scene {
        &mut self.scene
    }

    pub fn circ_settings(&self) -> &crate::CircSettings {
        self.scene.settings()
    }

    pub fn circ_time(&self) -> u64 {
        self.running.as_ref().map(|c| c.circ_time).unwrap_or(0)
    }

    pub fn mcu_info(&self) -> (String, String, bool) {
        if let Some(aid) = self.active_device_id.as_deref()
            && let Some(it) = self.scene.item_by_id(aid)
            && let Some((device, name)) = mcu_info_for_item(it)
        {
            return (device, name, true);
        }

        let devices = self.collect_programmable_devices(self.active_device_id.as_deref());
        let Some(dev) = devices.iter().find(|d| d.is_active).or(devices.first()) else {
            return (String::new(), String::new(), false);
        };

        if let Some(it) = self.scene.item_by_id(&dev.id)
            && let Some((device, name)) = mcu_info_for_item(it)
        {
            return (device, name, true);
        }

        let clean = package::clean_chip_label(&dev.kind);
        let device = if !clean.is_empty() {
            clean.to_string()
        } else {
            dev.kind.clone()
        };
        let name = if dev.label.is_empty() {
            dev.id.clone()
        } else {
            dev.label.clone()
        };
        (device, name, true)
    }

    pub fn set_circ_settings(&mut self, s: crate::CircSettings) -> Change {
        let cur = self.scene.settings();
        let visual_changed = s.width != cur.width
            || s.height != cur.height
            || s.animate_logic != cur.animate_logic
            || s.animate_curr != cur.animate_curr
            || s.ansi != cur.ansi;
        let size_changed = s.width != cur.width || s.height != cur.height;
        *self.scene.settings_mut() = s;
        let mut c = Change {
            settings: true,
            ..Change::default()
        };
        if visual_changed {
            self.dirty.mark_full();
        }
        if size_changed {
            let w = self.scene.settings().width as f64;
            let h = self.scene.settings().height as f64;
            if self.viewport.set_scene_size(w, h) {
                c.viewport = true;
            }
        }
        if let Some(circuit) = self.running.as_mut() {
            let new_dt = self.scene.settings().analog_dt();
            if (circuit.dt - new_dt).abs() > 1e-15 {
                circuit.dt = new_dt;
                let _ = circuit.re_solve();
            }
            circuit.max_nl_steps = self.scene.settings().nl_steps;
            circuit.ps_per_sec = self.scene.settings().ps_per_sec();
        }
        c
    }

    pub fn begin_circ_settings_edit(&mut self) {
        if self.pending.is_none() {
            self.pending = Some(self.snapshot());
        }
    }

    pub fn commit_circ_settings_edit(&mut self) -> Change {
        let mut c = Change::default();
        if self.commit_pending() {
            c.history = true;
            c.settings = true;
        }
        c
    }

    pub fn update_circ_settings(&mut self, f: impl FnOnce(&mut crate::CircSettings)) -> Change {
        let mut s = self.scene.settings().clone();
        f(&mut s);
        if *self.scene.settings() == s {
            return Change::default();
        }
        if self.pending.is_none() {
            self.push_undo();
        }
        let mut c = self.set_circ_settings(s);
        if self.pending.is_none() {
            c.history = true;
        }
        c
    }

    pub fn show_grid(&self) -> bool {
        self.show_grid
    }

    pub fn set_show_grid(&mut self, show: bool) -> bool {
        if self.show_grid == show {
            return false;
        }
        self.show_grid = show;
        self.dirty.mark_full();
        true
    }

    pub fn show_scroll(&self) -> bool {
        self.show_scroll
    }

    pub fn set_show_scroll(&mut self, show: bool) -> bool {
        if self.show_scroll == show {
            return false;
        }
        self.show_scroll = show;
        true
    }

    pub fn show_component_rect(&self) -> bool {
        self.show_component_rect
    }

    pub fn set_show_component_rect(&mut self, show: bool) -> bool {
        if self.show_component_rect == show {
            return false;
        }
        self.show_component_rect = show;
        self.dirty.mark_full();
        true
    }

    pub fn banding(&self) -> bool {
        self.banding
    }

    pub fn cursor(&self) -> CursorKind {
        self.cursor
    }

    pub fn last_scene(&self) -> Point {
        if self.cursor_moved {
            self.last_scene
        } else {
            self.viewport.center()
        }
    }

    pub fn cursor_moved(&self) -> bool {
        self.cursor_moved
    }

    fn sync_last_scene(&mut self) {
        if self.cursor_moved {
            self.last_scene = self.viewport.map_to_circuit(self.last_item);
        } else {
            self.last_scene = self.viewport.center();
        }
    }

    pub fn last_item(&self) -> Point {
        self.last_item
    }

    pub fn hovered_pin(&self) -> Option<&str> {
        self.hovered_pin.as_deref()
    }

    pub fn sim_running(&self) -> bool {
        self.sim_running
    }

    pub fn set_sim_running(&mut self, running: bool) {
        self.sim_running = running;
    }

    pub fn sim_paused(&self) -> bool {
        self.sim_paused
    }

    pub fn set_sim_paused(&mut self, paused: bool) {
        self.sim_paused = paused;
    }

    pub fn sim_error(&self) -> Option<&str> {
        self.sim_error.as_deref()
    }

    pub fn sim_warning(&self) -> Option<&str> {
        self.sim_warning.as_deref()
    }

    pub fn pin_voltage(&self, pin: &str) -> Option<f64> {
        self.pin_volts.get(pin).copied()
    }

    #[inline]
    pub fn item_pin_voltage(&self, item_id: &str, suffix: &str) -> Option<f64> {
        with_pin_id(item_id, suffix, |pin_id| {
            self.pin_volts.get(pin_id).copied()
        })
    }

    pub fn set_pin_voltage(&mut self, pin: impl Into<String>, v: f64) {
        self.pin_volts.insert(pin.into(), v);
    }

    pub fn clear_pin_voltages(&mut self) {
        self.pin_volts.clear();
    }

    pub fn pin_volts(&self) -> &std::collections::HashMap<String, f64> {
        &self.pin_volts
    }

    pub fn pin_directions(&self) -> &std::collections::HashMap<String, PinDirection> {
        &self.pin_directions
    }

    pub fn pin_pullups(&self) -> &std::collections::HashSet<String> {
        &self.pin_pullups
    }

    pub fn pin_direction(&self, pin_id: &str) -> Option<PinDirection> {
        self.pin_directions.get(pin_id).copied()
    }

    pub fn is_pin_pullup(&self, pin_id: &str) -> bool {
        self.pin_pullups.contains(pin_id)
    }

    pub fn running_circuit(&self) -> Option<&crate::Circuit> {
        self.running.as_ref()
    }

    pub fn running_circuit_mut(&mut self) -> Option<&mut crate::Circuit> {
        self.running.as_mut()
    }

    pub fn mcu_set_pin_mode(&mut self, pin_id: &str, mode: crate::digital::PinMode) -> bool {
        if let Some(c) = &mut self.running {
            c.mcu_set_pin_mode(pin_id, mode)
        } else {
            false
        }
    }

    pub fn mcu_set_pin_pullup(&mut self, pin_id: &str, pullup: bool) -> bool {
        if let Some(c) = &mut self.running {
            c.mcu_set_pin_pullup(pin_id, pullup)
        } else {
            false
        }
    }

    pub fn wire_current(&self, id: &str) -> f64 {
        self.wire_currents.get(id).copied().unwrap_or(0.0)
    }

    /// Formatted `(voltage, current)` readout strings for a wire-attached meter.
    pub fn wire_meter_values(&self, w: &Wire) -> Option<(String, String)> {
        if !w.show_meter || w.drawing() || w.is_bus {
            return None;
        }
        if !self.sim_running {
            return Some(("-- V".to_string(), "-- A".to_string()));
        }
        let v = self.pin_volts.get(&w.start_pin).copied().unwrap_or(0.0);
        let i = self.wire_currents.get(&w.id).copied().unwrap_or(0.0);
        Some((units::format_si(v, "V"), units::format_si(i, "A")))
    }

    /// Combined newline-separated readout string used for change detection.
    pub fn wire_meter_text(&self, w: &Wire) -> Option<String> {
        let (v, i) = self.wire_meter_values(w)?;
        Some(format!("{v}\n{i}"))
    }

    pub fn selected_wire_id(&self) -> Option<&str> {
        self.scene
            .wires()
            .iter()
            .find(|w| w.selected && w.closed() && !w.is_bus)
            .map(|w| w.id.as_str())
    }

    pub fn selected_wire_has_meter(&self) -> bool {
        self.scene
            .wires()
            .iter()
            .find(|w| w.selected && w.closed() && !w.is_bus)
            .is_some_and(|w| w.show_meter)
    }

    pub fn toggle_wire_meter(&mut self, wire_id: &str) -> Change {
        let Some(idx) = self
            .scene
            .wires()
            .iter()
            .position(|w| w.id == wire_id && w.closed() && !w.is_bus)
        else {
            return Change::default();
        };
        let old_rect = dirty::wire_dirty_rect(&self.scene.wires()[idx]);
        self.push_undo();
        let next = !self.scene.wires()[idx].show_meter;
        self.scene.wires_mut()[idx].show_meter = next;
        let new_rect = dirty::wire_dirty_rect(&self.scene.wires()[idx]);
        if next {
            if let Some(txt) = self.wire_meter_text(&self.scene.wires()[idx]) {
                self.wire_meter_texts.insert(wire_id.to_string(), txt);
            }
        } else {
            self.wire_meter_texts.remove(wire_id);
        }
        self.dirty.mark_rect(old_rect);
        self.dirty.mark_rect(new_rect);
        self.dirty.mark_wire(wire_id);
        Change {
            wires: true,
            history: true,
            ..Change::default()
        }
    }

    pub fn toggle_selected_wire_meter(&mut self) -> Change {
        let Some(id) = self.selected_wire_id().map(str::to_string) else {
            return Change::default();
        };
        self.toggle_wire_meter(&id)
    }

    pub fn wire_scopes(&self) -> &[WireScope] {
        &self.scene.wire_scopes
    }

    pub fn wire_scope_traces(&self, scope_id: &str) -> Option<&crate::plot::PlotBuffer> {
        self.wire_scope_traces.get(scope_id)
    }

    pub(crate) fn wire_scope_specs(&self) -> Vec<(String, Vec<String>)> {
        self.scene
            .wire_scopes
            .iter()
            .map(|ws| {
                let pins = ws
                    .wire_ids
                    .iter()
                    .filter_map(|wid| {
                        self.scene
                            .wires()
                            .iter()
                            .find(|w| w.id == *wid && w.closed())
                            .map(|w| w.start_pin.clone())
                    })
                    .collect();
                (ws.id.clone(), pins)
            })
            .collect()
    }

    pub(crate) fn sync_running_wire_scopes(&mut self) {
        let specs = self.wire_scope_specs();
        if let Some(circuit) = self.running.as_mut() {
            circuit.set_wire_scopes(specs);
        }
    }

    fn next_available_wire_scope_id(&self) -> String {
        for num in 1usize.. {
            let candidate = format!("WireScope-{num}");
            if !self.scene.wire_scopes.iter().any(|ws| ws.id == candidate) {
                return candidate;
            }
        }
        unreachable!()
    }

    fn next_available_wire_scope_name(&self) -> String {
        for num in 1usize.. {
            let candidate = format!("Scope {num}");
            if !self.scene.wire_scopes.iter().any(|ws| ws.name == candidate) {
                return candidate;
            }
        }
        unreachable!()
    }

    /// Create a new virtual oscilloscope display for `wire_id` and return its ID.
    pub fn add_wire_to_new_scope(&mut self, wire_id: &str) -> (Option<String>, Change) {
        let valid = self
            .scene
            .wires()
            .iter()
            .any(|w| w.id == wire_id && w.closed() && !w.is_bus);
        if !valid {
            return (None, Change::default());
        }
        self.push_undo();
        let id = self.next_available_wire_scope_id();
        let name = self.next_available_wire_scope_name();
        self.scene.wire_scopes.push(WireScope {
            id: id.clone(),
            name,
            wire_ids: vec![wire_id.to_string()],
            time_div: SCOPE_TIME_DIV_DEFAULT,
            time_pos: 0.0,
        });
        self.sync_running_wire_scopes();
        let mut c = self.publish_instrument_views();
        c.plots = true;
        c.history = true;
        (Some(id), c)
    }

    /// Rename an existing virtual oscilloscope. Trims whitespace and collapses
    /// line breaks so the name stays single-line; ignores empty or unchanged names.
    pub fn rename_wire_scope(&mut self, scope_id: &str, new_name: &str) -> Change {
        let cleaned = new_name.replace(['\r', '\n'], " ").trim().to_string();
        if cleaned.is_empty() {
            return Change::default();
        }
        let Some(pos) = self
            .scene
            .wire_scopes
            .iter()
            .position(|ws| ws.id == scope_id)
        else {
            return Change::default();
        };
        if self.scene.wire_scopes[pos].name == cleaned {
            return Change::default();
        }
        self.push_undo();
        self.scene.wire_scopes[pos].name = cleaned;
        Change {
            plots: true,
            history: true,
            ..Change::default()
        }
    }

    fn mark_hovered_scope_wires_dirty(&mut self, scope_id: &str) -> bool {
        if self.hovered_wire_scope_id.as_deref() != Some(scope_id) {
            return false;
        }
        let Some(ws) = self.scene.wire_scopes.iter().find(|ws| ws.id == scope_id) else {
            return false;
        };
        let affected: Vec<String> = ws.wire_ids.clone();
        for wid in &affected {
            if let Some(w) = self.scene.wires().iter().find(|w| w.id == *wid) {
                self.dirty
                    .mark_rect(w.bounds().adjust(-8.0, -8.0, 8.0, 8.0));
            }
            self.dirty.mark_wire(wid);
        }
        !affected.is_empty()
    }

    /// Add `wire_id` to an existing virtual scope `scope_id` if not already
    /// present and under channel capacity (4). Returns `true` when added.
    pub fn add_wire_to_scope(&mut self, wire_id: &str, scope_id: &str) -> (bool, Change) {
        let valid = self
            .scene
            .wires()
            .iter()
            .any(|w| w.id == wire_id && w.closed() && !w.is_bus);
        if !valid {
            return (false, Change::default());
        }
        let Some(pos) = self
            .scene
            .wire_scopes
            .iter()
            .position(|ws| ws.id == scope_id)
        else {
            return (false, Change::default());
        };
        if self.scene.wire_scopes[pos]
            .wire_ids
            .iter()
            .any(|id| id == wire_id)
            || self.scene.wire_scopes[pos].wire_ids.len() >= SCOPE_CHANNELS
        {
            return (false, Change::default());
        }
        self.push_undo();
        self.scene.wire_scopes[pos]
            .wire_ids
            .push(wire_id.to_string());
        let mut c = Change::default();
        if self.mark_hovered_scope_wires_dirty(scope_id) {
            c.wires = true;
        }
        self.sync_running_wire_scopes();
        c.merge(self.publish_instrument_views());
        c.plots = true;
        c.history = true;
        (true, c)
    }

    /// Remove `wire_id` from a single virtual scope `scope_id`, dropping the
    /// scope if it becomes empty.
    pub fn remove_wire_from_scope(&mut self, wire_id: &str, scope_id: &str) -> Change {
        let Some(pos) = self
            .scene
            .wire_scopes
            .iter()
            .position(|ws| ws.id == scope_id)
        else {
            return Change::default();
        };
        let Some(ch_idx) = self.scene.wire_scopes[pos]
            .wire_ids
            .iter()
            .position(|id| id == wire_id)
        else {
            return Change::default();
        };
        let mut c = Change::default();
        if self.mark_hovered_scope_wires_dirty(scope_id) {
            c.wires = true;
        }
        self.push_undo();
        self.scene.wire_scopes[pos].wire_ids.remove(ch_idx);
        if self.scene.wire_scopes[pos].wire_ids.is_empty() {
            let removed = self.scene.wire_scopes.remove(pos);
            self.wire_scope_traces.remove(&removed.id);
            if self.hovered_wire_scope_id.as_deref() == Some(removed.id.as_str()) {
                self.hovered_wire_scope_id = None;
            }
        }
        self.sync_running_wire_scopes();
        c.merge(self.publish_instrument_views());
        c.plots = true;
        c.history = true;
        c
    }

    /// Toggle `wire_id` in an existing virtual scope `scope_id`. Adds the wire
    /// if absent and under channel capacity (4), or removes it if already present
    /// (dropping the scope if it becomes empty).
    pub fn toggle_wire_in_scope(&mut self, wire_id: &str, scope_id: &str) -> Change {
        let in_scope = self
            .scene
            .wire_scopes
            .iter()
            .find(|ws| ws.id == scope_id)
            .is_some_and(|ws| ws.wire_ids.iter().any(|id| id == wire_id));
        if in_scope {
            self.remove_wire_from_scope(wire_id, scope_id)
        } else {
            self.add_wire_to_scope(wire_id, scope_id).1
        }
    }

    /// Remove `wire_id` from every virtual scope it is attached to, dropping
    /// any scope that becomes empty.
    pub fn remove_wire_from_scopes(&mut self, wire_id: &str) -> Change {
        let mut c = Change::default();
        if !self
            .scene
            .wire_scopes
            .iter()
            .any(|ws| ws.wire_ids.iter().any(|id| id == wire_id))
        {
            return c;
        }
        if let Some(hid) = self.hovered_wire_scope_id.clone()
            && self
                .scene
                .wire_scopes
                .iter()
                .find(|ws| ws.id == hid)
                .is_some_and(|ws| ws.wire_ids.iter().any(|id| id == wire_id))
            && self.mark_hovered_scope_wires_dirty(&hid)
        {
            c.wires = true;
        }
        self.push_undo();
        let mut removed_ids = Vec::new();
        for ws in &mut self.scene.wire_scopes {
            ws.wire_ids.retain(|id| id != wire_id);
        }
        self.scene.wire_scopes.retain(|ws| {
            if ws.wire_ids.is_empty() {
                removed_ids.push(ws.id.clone());
                false
            } else {
                true
            }
        });
        for id in &removed_ids {
            self.wire_scope_traces.remove(id);
            if self.hovered_wire_scope_id.as_deref() == Some(id.as_str()) {
                self.hovered_wire_scope_id = None;
            }
        }
        self.sync_running_wire_scopes();
        c.merge(self.publish_instrument_views());
        c.plots = true;
        c.history = true;
        c
    }

    pub fn remove_wire_scope(&mut self, scope_id: &str) -> Change {
        let mut c = Change::default();
        if !self.scene.wire_scopes.iter().any(|ws| ws.id == scope_id) {
            return c;
        }
        if self.hovered_wire_scope_id.as_deref() == Some(scope_id) {
            c.merge(self.set_hovered_wire_scope(None));
        }
        self.push_undo();
        self.scene.wire_scopes.retain(|ws| ws.id != scope_id);
        self.wire_scope_traces.remove(scope_id);
        self.sync_running_wire_scopes();
        c.plots = true;
        c.history = true;
        c
    }

    pub fn set_wire_scope_time_div(&mut self, scope_id: &str, time_div: f64) -> Change {
        if !time_div.is_finite() {
            return Change::default();
        }
        let clamped = time_div.clamp(1e-9, 100.0);
        let Some(ws) = self
            .scene
            .wire_scopes
            .iter_mut()
            .find(|ws| ws.id == scope_id)
        else {
            return Change::default();
        };
        if (ws.time_div - clamped).abs() <= clamped * 1e-9 {
            return Change::default();
        }
        ws.time_div = clamped;
        let mut c = self.refresh_wire_scope_traces();
        c.plots = true;
        c.history = true;
        c
    }

    pub fn set_wire_scope_time_pos(&mut self, scope_id: &str, time_pos: f64) -> Change {
        if !time_pos.is_finite() {
            return Change::default();
        }
        let clamped = time_pos.clamp(-1e6, 1e6);
        let Some(ws) = self
            .scene
            .wire_scopes
            .iter_mut()
            .find(|ws| ws.id == scope_id)
        else {
            return Change::default();
        };
        if (ws.time_pos - clamped).abs() <= 1e-12 {
            return Change::default();
        }
        ws.time_pos = clamped;
        let mut c = self.refresh_wire_scope_traces();
        c.plots = true;
        c.history = true;
        c
    }

    pub fn zoom_wire_scope_at(
        &mut self,
        scope_id: &str,
        new_time_div: f64,
        anchor_fraction: f64,
    ) -> (f64, Change) {
        if !new_time_div.is_finite() {
            return (0.0, Change::default());
        }
        let clamped = new_time_div.clamp(1e-9, 100.0);
        let h_divs = instruments::overlay_scope_h_divs(self.wire_scope_view_w);
        let Some(ws) = self
            .scene
            .wire_scopes
            .iter_mut()
            .find(|ws| ws.id == scope_id)
        else {
            return (0.0, Change::default());
        };
        let old_td = ws.time_div;
        let new_pos = instruments::zoomed_time_pos_untriggered(
            old_td,
            clamped,
            ws.time_pos,
            anchor_fraction,
            h_divs,
        )
        .clamp(-1e6, 1e6);
        ws.time_div = clamped;
        ws.time_pos = new_pos;
        let mut c = self.refresh_wire_scope_traces();
        c.plots = true;
        c.history = true;
        (new_pos, c)
    }

    pub fn set_wire_scope_view_w(&mut self, w: f64) {
        if w.is_finite() && w >= 2.0 && (self.wire_scope_view_w - w).abs() > 1.0 {
            self.wire_scope_view_w = w;
            let _ = self.refresh_wire_scope_traces();
        }
    }

    /// Auto-fitted `(volt_div, volt_pos)` computed from the currently visible
    /// trace window of `scope_id`.
    pub fn overlay_scope_auto_volt_div(&self, scope_id: &str, view_h: f64) -> (f64, f64) {
        let v_divs = instruments::overlay_scope_v_divs(view_h);
        let Some(traces) = self.wire_scope_traces.get(scope_id) else {
            return (1.0, 0.0);
        };
        let (vd, vp) = instruments::fit_scope_buffer(traces, v_divs);
        (vd[0], vp[0])
    }

    pub fn set_hovered_wire_scope(&mut self, scope_id: Option<&str>) -> Change {
        let next = scope_id.filter(|s| !s.is_empty()).map(str::to_string);
        if self.hovered_wire_scope_id == next {
            return Change::default();
        }
        let mut affected: Vec<String> = Vec::new();
        if let Some(prev_id) = &self.hovered_wire_scope_id {
            if let Some(ws) = self.scene.wire_scopes.iter().find(|ws| ws.id == *prev_id) {
                affected.extend(ws.wire_ids.iter().cloned());
            }
        }
        self.hovered_wire_scope_id = next;
        if let Some(cur_id) = &self.hovered_wire_scope_id {
            if let Some(ws) = self.scene.wire_scopes.iter().find(|ws| ws.id == *cur_id) {
                affected.extend(ws.wire_ids.iter().cloned());
            }
        }
        for wid in &affected {
            if let Some(w) = self.scene.wires().iter().find(|w| w.id == *wid) {
                self.dirty
                    .mark_rect(w.bounds().adjust(-8.0, -8.0, 8.0, 8.0));
            }
            self.dirty.mark_wire(wid);
        }
        Change {
            wires: !affected.is_empty(),
            ..Change::default()
        }
    }

    /// Highlight color for `wire_id` if it belongs to the currently hovered
    /// oscilloscope card in the overlay.
    pub fn hovered_wire_scope_color(&self, wire_id: &str) -> Option<draw::Color> {
        let sid = self.hovered_wire_scope_id.as_deref()?;
        let ws = self.scene.wire_scopes.iter().find(|ws| ws.id == sid)?;
        let ch_idx = ws.wire_ids.iter().position(|id| id == wire_id)?;
        let colors = ColorTheme::scope_color_strs(true);
        let hex = colors.get(ch_idx).copied().unwrap_or(colors[0]);
        Some(draw::parse_hex(hex))
    }

    /// Remove references to wires that no longer exist in the scene.
    pub(crate) fn prune_wire_scopes(&mut self) -> bool {
        if self.scene.wire_scopes.is_empty() {
            return false;
        }
        let mut changed = false;
        let wires = &self.scene.wires;
        for ws in &mut self.scene.wire_scopes {
            let before = ws.wire_ids.len();
            ws.wire_ids
                .retain(|wid| wires.iter().any(|w| w.id == *wid && w.closed()));
            if ws.wire_ids.len() != before {
                changed = true;
            }
        }
        let before_scopes = self.scene.wire_scopes.len();
        self.scene.wire_scopes.retain(|ws| !ws.wire_ids.is_empty());
        if self.scene.wire_scopes.len() != before_scopes {
            changed = true;
        }
        if let Some(hid) = &self.hovered_wire_scope_id {
            if !self.scene.wire_scopes.iter().any(|ws| ws.id == *hid) {
                self.hovered_wire_scope_id = None;
            }
        }
        if changed {
            let active_ids: Vec<String> = self
                .scene
                .wire_scopes
                .iter()
                .map(|ws| ws.id.clone())
                .collect();
            self.wire_scope_traces
                .retain(|id, _| active_ids.iter().any(|a| a == id));
            self.sync_running_wire_scopes();
        }
        changed
    }

    pub(crate) fn reset_wire_scope_runtime(&mut self) {
        self.hovered_wire_scope_id = None;
        self.wire_scope_traces.clear();
    }

    pub fn pin_current(&self, pin: &str) -> Option<f64> {
        self.running
            .as_ref()
            .and_then(|c| c.current_out_of_pin(pin))
    }

    #[inline]
    pub fn item_pin_current(&self, item_id: &str, suffix: &str) -> Option<f64> {
        with_pin_id(item_id, suffix, |pin_id| self.pin_current(pin_id))
    }

    /// Forward current (A) through LED die `die_idx` of an LED component.
    pub fn led_die_current(&self, item_id: &str, die_idx: usize) -> Option<f64> {
        let comp = self.running.as_ref()?.comp(item_id)?;
        match &comp.kind {
            Kind::Led { state } => (die_idx == 0).then(|| state.current.max(0.0)),
            Kind::LedBar { leds, .. }
            | Kind::SevenSegment { leds, .. }
            | Kind::LedMatrix { leds, .. } => leds.get(die_idx).map(|led| led.current.max(0.0)),
            Kind::RgbLed { leds, .. } => leds.get(die_idx).map(|led| led.current.max(0.0)),
            _ => None,
        }
    }

    /// Peak forward current (A) across all LED dice of an LED component.
    pub fn led_max_die_current(&self, item_id: &str) -> Option<f64> {
        let comp = self.running.as_ref()?.comp(item_id)?;
        match &comp.kind {
            Kind::Led { state } => Some(state.current.max(0.0)),
            Kind::LedBar { leds, .. }
            | Kind::SevenSegment { leds, .. }
            | Kind::LedMatrix { leds, .. } => {
                leds.iter().map(|led| led.current.max(0.0)).reduce(f64::max)
            }
            Kind::RgbLed { leds, .. } => {
                leds.iter().map(|led| led.current.max(0.0)).reduce(f64::max)
            }
            _ => None,
        }
    }

    pub fn anim_tick(&self) -> u32 {
        self.anim_tick
    }

    /// C++ `CurrentWidget::setSliderValue`: `speed = (slider/150)^4.5`.
    pub fn set_curr_speed_slider(&mut self, slider: i32) {
        self.curr_speed = curr_speed_from_slider(slider);
    }

    pub fn curr_speed(&self) -> f64 {
        self.curr_speed
    }

    /// C++ `Connector::m_step` for this wire, in `[0, 8)`.
    pub fn chevron_step(&self, id: &str) -> f64 {
        self.wire_chevron_step.get(id).copied().unwrap_or(0.0)
    }

    pub fn file_path(&self) -> Option<&str> {
        self.file_path.as_deref()
    }

    pub fn file_name(&self) -> String {
        self.file_path
            .as_ref()
            .and_then(|p| std::path::Path::new(p).file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string()
    }

    pub fn is_modified(&self) -> bool {
        self.scene.to_circ1() != self.saved_circ1
    }

    pub fn mark_saved(&mut self) {
        self.saved_circ1 = self.scene.to_circ1();
    }

    /// Force `is_modified()` to return `true` (e.g. when the backing file was
    /// deleted on disk and the user chooses to keep the circuit open).
    pub fn mark_modified(&mut self) {
        self.saved_circ1.clear();
    }

    pub fn is_idle(&self) -> bool {
        matches!(self.drag, Drag::None) && !self.scene.drawing()
    }

    pub fn can_paste(&self) -> bool {
        self.clipboard.is_some()
    }

    pub fn has_selection(&self) -> bool {
        self.scene.any_selected()
    }

    pub fn has_item_selection(&self) -> bool {
        self.scene.items().iter().any(|it| it.selected)
    }

    pub fn has_wire_selection(&self) -> bool {
        self.scene.wires().iter().any(|w| w.selected)
    }

    pub fn prop_open(&self) -> bool {
        self.prop_open || !self.open_prop_uids.is_empty()
    }

    pub fn prop_uid(&self) -> Option<&str> {
        self.prop_uid
            .as_deref()
            .or_else(|| self.open_prop_uids.last().map(|s| s.as_str()))
    }

    pub fn open_prop_uids(&self) -> &[String] {
        &self.open_prop_uids
    }

    pub fn last_opened_prop_uid(&self) -> Option<&str> {
        self.last_opened_prop_uid
            .as_deref()
            .or_else(|| self.prop_uid())
    }

    pub fn prop_item(&self) -> Option<&Item> {
        self.prop_uid().and_then(|id| self.scene.item_by_id(id))
    }

    pub fn hit_label_uid(&self) -> Option<&str> {
        self.hit_label_info.as_ref().map(|(id, _)| id.as_str())
    }

    pub fn hit_label_is_val(&self) -> bool {
        self.hit_label_info
            .as_ref()
            .map(|(_, v)| *v)
            .unwrap_or(false)
    }

    pub fn has_label_hit(&self) -> bool {
        self.hit_label_info.is_some()
    }

    pub fn hit_label_has_custom_pos(&self) -> bool {
        let Some((uid, is_val)) = &self.hit_label_info else {
            return false;
        };
        let Some(it) = self.scene.item_by_id(uid) else {
            return false;
        };
        if *is_val {
            it.custom_val_pos
        } else {
            it.custom_label_pos
        }
    }

    pub fn active_label_guides(&self) -> Option<ActiveLabelGuides> {
        match self.drag {
            Drag::MoveLabel {
                index,
                is_val,
                origin,
                last_scene,
                x_detent,
                y_detent,
                ..
            } if last_scene != origin
                && (x_detent.locked.is_some() || y_detent.locked.is_some()) =>
            {
                Some(ActiveLabelGuides {
                    index,
                    is_val,
                    x: x_detent.locked,
                    y: y_detent.locked,
                })
            }
            _ => None,
        }
    }

    pub fn active_label_detent(&self) -> Option<(usize, bool, LabelDetent)> {
        let g = self.active_label_guides()?;
        let kind = match (g.x, g.y) {
            (Some(LabelAxisX::Center), Some(LabelAxisY::TopMargin)) => LabelDetent::Top,
            (Some(LabelAxisX::Center), Some(LabelAxisY::BottomMargin)) => LabelDetent::Bottom,
            (Some(LabelAxisX::LeftMargin), Some(LabelAxisY::Center)) => LabelDetent::Left,
            (Some(LabelAxisX::RightMargin), Some(LabelAxisY::Center)) => LabelDetent::Right,
            _ => return None,
        };
        Some((g.index, g.is_val, kind))
    }

    /// Index of the singly-selected resizable component when resize handles are
    /// active (normal editing mode, not board layout, linking, or wire drawing).
    pub fn selected_resizable_index(&self) -> Option<usize> {
        if self.board_layout.is_some() || self.link_mode.is_some() || self.scene.drawing() {
            return None;
        }
        if self.scene.selected_count() != 1 {
            return None;
        }
        self.scene
            .items()
            .iter()
            .enumerate()
            .find(|(_, it)| it.selected && it.kind.resize_spec().is_some())
            .map(|(i, _)| i)
    }

    /// Highlighted corner handle (either actively dragged or hovered).
    pub fn active_resize_handle(&self) -> Option<(usize, ResizeCorner)> {
        match self.drag {
            Drag::Resize { index, corner, .. } => Some((index, corner)),
            _ => self.hovered_resize_handle,
        }
    }

    pub(crate) fn set_hovered_resize_handle(&mut self, next: Option<(usize, ResizeCorner)>) {
        if self.hovered_resize_handle == next {
            return;
        }
        let prev_id = self
            .hovered_resize_handle
            .and_then(|(idx, _)| self.scene.items().get(idx))
            .map(|it| it.id.clone());
        self.hovered_resize_handle = next;
        let next_id = next
            .and_then(|(idx, _)| self.scene.items().get(idx))
            .map(|it| it.id.clone());
        if let Some(id) = prev_id.as_deref() {
            self.dirty_item_now(id);
        }
        if let Some(id) = next_id.as_deref() {
            if prev_id.as_deref() != Some(id) {
                self.dirty_item_now(id);
            }
        }
    }

    pub(crate) fn hit_resize_handle(&self, scene: Point) -> Option<(usize, ResizeCorner)> {
        const HANDLE_HIT_SCREEN_RADIUS: f64 = 7.0;
        let index = self.selected_resizable_index()?;
        let item = self.scene.items().get(index)?;
        let spec = item.kind.resize_spec()?;
        let zoom = self.viewport.zoom().max(0.1);
        let hit_r = (HANDLE_HIT_SCREEN_RADIUS / zoom).clamp(3.0, 24.0);
        let mut best: Option<(ResizeCorner, f64)> = None;
        for &corner in spec.corners {
            let corner_scene = item.map_local(spec.handle_local_pos(corner, zoom));
            let dx = (scene.x - corner_scene.x).abs();
            let dy = (scene.y - corner_scene.y).abs();
            if dx <= hit_r && dy <= hit_r {
                let dist = dx.hypot(dy);
                if best.is_none_or(|(_, d)| dist < d) {
                    best = Some((corner, dist));
                }
            }
        }
        best.map(|(corner, _)| (index, corner))
    }

    pub(crate) fn resize_cursor_for(item: &Item, corner: ResizeCorner) -> CursorKind {
        let (sx, sy) = corner.signs();
        let v = map_local(
            Point::zero(),
            Point::new(sx, sy),
            item.rotation,
            item.hflip,
            item.vflip,
        );
        if v.x * v.y >= 0.0 {
            CursorKind::SizeFDiag
        } else {
            CursorKind::SizeBDiag
        }
    }

    pub(crate) fn apply_resize_drag(&mut self, scene: Point, mods: u32) -> bool {
        let Drag::Resize {
            index,
            corner,
            start_pos,
            start_rect,
            grab_offset_local,
            changed,
        } = self.drag
        else {
            return false;
        };
        let Some(item) = self.scene.items().get(index) else {
            return false;
        };
        let Some(spec) = item.kind.resize_spec() else {
            return false;
        };
        let uid = item.id.clone();
        let rot = item.rotation;
        let hflip = item.hflip;
        let vflip = item.vflip;

        let shift = mods & MOD_SHIFT != 0;
        let grid_snap = Self::cmd(mods);
        let lock_aspect = spec.lock_aspect_default ^ shift;

        let raw_corner_local =
            map_scene(start_pos, scene, rot, hflip, vflip).add(grab_offset_local);
        let target_local = if grid_snap {
            let corner_scene = map_local(start_pos, raw_corner_local, rot, hflip, vflip);
            let snapped_scene = Point::new(
                (corner_scene.x / 8.0).round() * 8.0,
                (corner_scene.y / 8.0).round() * 8.0,
            );
            map_scene(start_pos, snapped_scene, rot, hflip, vflip)
        } else {
            raw_corner_local
        };

        let (sx, sy) = corner.signs();
        let anchor_local = corner.opposite().point_on(start_rect);
        let (raw_w, raw_h) = match spec.anchor {
            ResizeAnchor::OppositeCorner => (
                (target_local.x - anchor_local.x) * sx,
                (target_local.y - anchor_local.y) * sy,
            ),
            ResizeAnchor::FixedOrigin { sym_x, sym_y } => (
                if sym_x {
                    2.0 * target_local.x * sx
                } else {
                    (target_local.x - anchor_local.x) * sx
                },
                if sym_y {
                    2.0 * target_local.y * sy
                } else {
                    (target_local.y - anchor_local.y) * sy
                },
            ),
        };

        let (min_w, min_h) = spec.min_size;
        let (max_w, max_h) = spec.max_size;
        let (fw, fh) = spec.fixed_inset;
        let inner_w0 = start_rect.w - fw;
        let inner_h0 = start_rect.h - fh;
        let (new_w, new_h) = if lock_aspect && inner_w0 > 1e-6 && inner_h0 > 1e-6 {
            let aspect = inner_w0 / inner_h0;
            let raw_iw = raw_w - fw;
            let raw_ih = raw_h - fh;
            let min_iw = (min_w - fw).max(1.0);
            let min_ih = (min_h - fh).max(1.0);
            let max_iw = (max_w - fw).max(min_iw);
            let max_ih = (max_h - fh).max(min_ih);
            let k = (raw_iw * inner_w0 + raw_ih * inner_h0)
                / (inner_w0 * inner_w0 + inner_h0 * inner_h0);
            let k_min = (min_iw / inner_w0).max(min_ih / inner_h0);
            let k_max = (max_iw / inner_w0).min(max_ih / inner_h0);
            let k = k.clamp(k_min, k_max);
            let (iw, ih) = if grid_snap {
                if inner_w0 >= inner_h0 {
                    let w_lo = min_iw.max(min_ih * aspect);
                    let w_hi = max_iw.min(max_ih * aspect);
                    let w = (((inner_w0 * k) / 8.0).round() * 8.0).clamp(w_lo, w_hi);
                    let h = (w / aspect).round().clamp(min_ih, max_ih);
                    (w.round().clamp(min_iw, max_iw), h)
                } else {
                    let h_lo = min_ih.max(min_iw / aspect);
                    let h_hi = max_ih.min(max_iw / aspect);
                    let h = (((inner_h0 * k) / 8.0).round() * 8.0).clamp(h_lo, h_hi);
                    let w = (h * aspect).round().clamp(min_iw, max_iw);
                    (w, h.round().clamp(min_ih, max_ih))
                }
            } else {
                (
                    (inner_w0 * k).round().clamp(min_iw, max_iw),
                    (inner_h0 * k).round().clamp(min_ih, max_ih),
                )
            };
            ((fw + iw).clamp(min_w, max_w), (fh + ih).clamp(min_h, max_h))
        } else {
            (
                raw_w.round().clamp(min_w, max_w),
                raw_h.round().clamp(min_h, max_h),
            )
        };

        let cur_x = item.x;
        let cur_y = item.y;
        let before_dirty = dirty::item_dirty_rect_at_zoom(item, self.viewport.zoom());
        let item = &mut self.scene.items_mut()[index];
        let resized = item.kind.apply_resize(new_w, new_h);
        let (new_x, new_y) = match spec.anchor {
            ResizeAnchor::OppositeCorner => {
                if let Some(updated) = item.kind.resize_spec() {
                    let old_anchor_scene = map_local(start_pos, anchor_local, rot, hflip, vflip);
                    let new_anchor_local = corner.opposite().point_on(updated.rect);
                    let new_anchor_scene =
                        map_local(start_pos, new_anchor_local, rot, hflip, vflip);
                    (
                        start_pos.x + (old_anchor_scene.x - new_anchor_scene.x),
                        start_pos.y + (old_anchor_scene.y - new_anchor_scene.y),
                    )
                } else {
                    (start_pos.x, start_pos.y)
                }
            }
            ResizeAnchor::FixedOrigin { .. } => (start_pos.x, start_pos.y),
        };
        let moved = (cur_x - new_x).abs() > 1e-6 || (cur_y - new_y).abs() > 1e-6;
        item.x = new_x;
        item.y = new_y;

        let did_change = resized || moved;
        if did_change {
            self.dirty.mark_rect(before_dirty);
            self.dirty_item_now(&uid);
            if !changed {
                self.drag = Drag::Resize {
                    index,
                    corner,
                    start_pos,
                    start_rect,
                    grab_offset_local,
                    changed: true,
                };
            }
        }
        did_change
    }

    pub(crate) fn finish_resize_drag(&mut self, index: usize, changed: bool) -> Change {
        let mut c = Change::default();
        if changed {
            let item_info = self.scene.items().get(index).map(|it| {
                (
                    it.id.clone(),
                    it.kind.resize_spec().is_some_and(|s| s.structural),
                )
            });
            if self.commit_pending() {
                c.history = true;
            }
            c.items = true;
            c.prop_values = true;
            if let Some((uid, structural)) = item_info {
                if self.prop_uid.as_deref() == Some(&uid)
                    || self.open_prop_uids.iter().any(|id| id == &uid)
                {
                    c.props = true;
                }
                if structural {
                    c.merge(self.refresh_sim_component(&uid));
                }
            }
        } else {
            self.pending = None;
        }
        c
    }

    pub(crate) fn revert_resize_drag(&mut self) -> Change {
        let mut c = Change::default();
        if let Drag::Resize {
            index,
            start_pos,
            start_rect,
            changed,
            ..
        } = self.drag
        {
            if changed {
                if let Some(uid) = self.scene.items().get(index).map(|it| it.id.clone()) {
                    self.dirty_item_now(&uid);
                    let item = &mut self.scene.items_mut()[index];
                    item.x = start_pos.x;
                    item.y = start_pos.y;
                    item.kind.apply_resize(start_rect.w, start_rect.h);
                    self.dirty_item_now(&uid);
                    c.items = true;
                    c.prop_values = true;
                    if self.prop_uid.as_deref() == Some(&uid)
                        || self.open_prop_uids.iter().any(|id| id == &uid)
                    {
                        c.props = true;
                    }
                }
            }
            self.pending = None;
            self.drag = Drag::None;
            c.merge(self.update_hover(self.last_scene, 0));
        }
        c
    }

    pub fn has_pin_hit(&self) -> bool {
        self.hit_pin.is_some()
    }

    pub fn hit_pin_id(&self) -> Option<&str> {
        self.hit_pin.as_ref().map(|(pin_id, _)| pin_id.as_str())
    }

    pub fn hit_pin_item_id(&self) -> Option<&str> {
        self.hit_pin.as_ref().map(|(_, item_id)| item_id.as_str())
    }

    pub fn hit_pin_local_id(&self) -> Option<&str> {
        let (pin_id, item_id) = self.hit_pin.as_ref()?;
        Some(
            pin_id
                .strip_prefix(item_id.as_str())
                .and_then(|rest| rest.strip_prefix('-'))
                .unwrap_or(pin_id.as_str()),
        )
    }

    pub fn is_hit_pin_inverted(&self) -> bool {
        self.hit_pin_id()
            .map(|id| self.scene.is_pin_inverted(id))
            .unwrap_or(false)
    }

    pub fn is_pin_inverted(&self, pin_id: &str) -> bool {
        self.scene.is_pin_inverted(pin_id)
    }

    pub fn toggle_pin_inverted(&mut self, pin_id: &str) -> Change {
        let is_inv = self.scene.toggle_pin_inverted(pin_id);
        if let Some(c) = &mut self.running {
            c.set_pin_inverted(pin_id, is_inv);
        }
        self.dirty_pin_now(pin_id);
        Change {
            items: true,
            wires: true,
            ..Change::default()
        }
    }

    pub fn set_pin_inverted(&mut self, pin_id: &str, inverted: bool) -> Change {
        self.scene.set_pin_inverted(pin_id, inverted);
        if let Some(c) = &mut self.running {
            c.set_pin_inverted(pin_id, inverted);
        }
        self.dirty_pin_now(pin_id);
        Change {
            items: true,
            wires: true,
            ..Change::default()
        }
    }

    pub fn set_view_size(&mut self, w: f64, h: f64) -> Change {
        let before = self.viewport.center();
        if !self.viewport.set_view_size(w, h) {
            return Change::default();
        }
        self.sync_last_scene();
        let mut c = Change {
            viewport: true,
            ..Change::default()
        };
        if self.viewport.center() != before {
            c.center = true;
        }
        c.merge(self.update_hover(self.last_scene, 0));
        c
    }

    pub fn set_fit_rect(&mut self, x: f64, y: f64, w: f64, h: f64) {
        let rect = if w > 0.0 && h > 0.0 {
            Some(Rect::new(x, y, w, h))
        } else {
            None
        };
        self.viewport.set_fit_rect(rect);
    }

    pub fn set_zoom(&mut self, z: f64) -> Change {
        let before = self.viewport.center();
        if !self.viewport.set_zoom(z) {
            return Change::default();
        }
        self.sync_last_scene();
        let mut c = Change {
            zoom: true,
            viewport: true,
            ..Change::default()
        };
        if self.viewport.center() != before {
            c.center = true;
        }
        c.merge(self.update_hover(self.last_scene, 0));
        c
    }

    pub fn set_center(&mut self, x: f64, y: f64) -> Change {
        if !self.viewport.set_center(Point::new(x, y)) {
            return Change::default();
        }
        self.sync_last_scene();
        let mut c = Change {
            center: true,
            viewport: true,
            ..Change::default()
        };
        if self.hovered_pin.take().is_some() {
            c.hovered_pin = true;
        }
        c
    }

    pub fn zoom_by(&mut self, factor: f64, anchor_item: Point) -> Change {
        if !self.viewport.zoom_by(factor, anchor_item) {
            return Change::default();
        }
        self.sync_last_scene();
        self.hovered_resize_handle = None;
        let mut c = Change::viewport_all();
        if self.hovered_pin.take().is_some() {
            c.hovered_pin = true;
        }
        c
    }

    pub fn zoom_in(&mut self) -> Change {
        if !self.viewport.zoom_in() {
            return Change::default();
        }
        self.sync_last_scene();
        self.hovered_resize_handle = None;
        let mut c = Change::viewport_all();
        c.merge(self.update_hover(self.last_scene, 0));
        c
    }

    pub fn zoom_out(&mut self) -> Change {
        if !self.viewport.zoom_out() {
            return Change::default();
        }
        self.sync_last_scene();
        self.hovered_resize_handle = None;
        let mut c = Change::viewport_all();
        c.merge(self.update_hover(self.last_scene, 0));
        c
    }

    pub fn zoom_one(&mut self) -> Change {
        let before = self.viewport.center();
        if !self.viewport.zoom_one() {
            return Change::default();
        }
        self.sync_last_scene();
        let mut c = Change {
            zoom: true,
            viewport: true,
            ..Change::default()
        };
        if self.viewport.center() != before {
            c.center = true;
        }
        c.merge(self.update_hover(self.last_scene, 0));
        c
    }

    pub fn zoom_to_fit(&mut self) -> Change {
        let mut r = self.scene.items_bounding_rect();
        if r.is_null() {
            return Change::default();
        }
        r = r.adjust(-20.0, -20.0, 20.0, 20.0);
        if !self.viewport.zoom_to_rect(r) {
            return Change::default();
        }
        self.sync_last_scene();
        self.hovered_resize_handle = None;
        let mut c = Change::viewport_all();
        c.merge(self.update_hover(self.last_scene, 0));
        c
    }

    pub fn zoom_selected(&mut self) -> Change {
        let mut r = self.scene.selected_rect();
        if r.is_null() {
            return Change::default();
        }
        r = r.adjust(-20.0, -20.0, 20.0, 20.0);
        if !self.viewport.zoom_to_rect(r) {
            return Change::default();
        }
        self.sync_last_scene();
        self.hovered_resize_handle = None;
        let mut c = Change::viewport_all();
        c.merge(self.update_hover(self.last_scene, 0));
        c
    }

    pub fn focus_component(&mut self, id: &str) -> Change {
        let Some(idx) = self.scene.items().iter().position(|it| it.id == id) else {
            return Change::default();
        };
        let rect = self.scene.items()[idx].full_rect();
        let center = rect.center();
        let items_changed = self.select_only(idx);
        let center_changed = self.viewport.center_on(center);
        self.sync_last_scene();
        let mut c = Change {
            items: items_changed,
            center: center_changed,
            viewport: center_changed,
            ..Change::default()
        };
        c.merge(self.update_hover(self.last_scene, 0));
        c
    }

    pub fn canvas_overflow_info(&self) -> CanvasOverflowInfo {
        self.scene.canvas_overflow_info()
    }

    pub fn auto_fit_canvas(&mut self, margin: f64) -> Change {
        let ibr = self.scene.items_bounding_rect();
        if ibr.is_null() || (self.scene.items().is_empty() && self.scene.wires().is_empty()) {
            return Change::default();
        }
        let (dx, dy) = Scene::center_delta(ibr);
        let cur_w = self.scene.settings().width;
        let cur_h = self.scene.settings().height;
        let (new_w, new_h) = self.scene.auto_fit_dimensions(ibr, margin);

        let moved = dx != 0.0 || dy != 0.0;
        let resized = new_w != cur_w || new_h != cur_h;
        if !moved && !resized {
            return Change::default();
        }

        self.push_undo();
        let mut c = Change {
            history: true,
            ..Change::default()
        };
        if moved {
            self.scene.translate_all(dx, dy);
            self.dirty.mark_full();
            c.items = true;
            c.wires = true;
        }
        if resized {
            let mut s = self.scene.settings().clone();
            s.width = new_w;
            s.height = new_h;
            c.merge(self.set_circ_settings(s));
        }
        if moved {
            self.sync_last_scene();
            c.merge(self.update_hover(self.last_scene, 0));
        }
        c
    }

    pub fn center_circuit(&mut self) -> Change {
        let ibr = self.scene.items_bounding_rect();
        if ibr.is_null() || (self.scene.items().is_empty() && self.scene.wires().is_empty()) {
            return Change::default();
        }
        let (dx, dy) = Scene::center_delta(ibr);
        if dx == 0.0 && dy == 0.0 {
            return Change::default();
        }
        self.push_undo();
        let (actual_dx, actual_dy) = self.scene.center_all();
        if actual_dx == 0.0 && actual_dy == 0.0 {
            self.history.undo.pop();
            return Change::default();
        }
        self.dirty.mark_full();
        let mut c = Change {
            items: true,
            wires: true,
            history: true,
            ..Change::default()
        };
        self.sync_last_scene();
        c.merge(self.update_hover(self.last_scene, 0));
        c
    }

    pub fn select_overflowing_items(&mut self) -> Change {
        let prev_items: Vec<String> = self
            .scene
            .items()
            .iter()
            .filter(|it| it.selected)
            .map(|it| it.id.clone())
            .collect();
        let prev_wires: Vec<String> = self
            .scene
            .wires()
            .iter()
            .filter(|w| w.selected)
            .map(|w| w.id.clone())
            .collect();
        let changed = self.scene.select_overflowing();
        if !changed {
            return Change::default();
        }
        for id in &prev_items {
            self.dirty_item_now(id);
        }
        for id in &prev_wires {
            self.dirty_wire_now(id);
        }
        self.dirty_selected_now();
        self.sync_last_scene();
        let mut c = Change {
            items: true,
            wires: true,
            ..Change::default()
        };
        c.merge(self.update_hover(self.last_scene, 0));
        c
    }
}

fn mcu_info_for_item(it: &Item) -> Option<(String, String)> {
    if !matches!(&it.kind, Part::Mcu(_) | Part::QemuDevice(_)) {
        return None;
    }
    let clean = package::clean_chip_label(it.pkg_name());
    let device = if !clean.is_empty() {
        clean.to_string()
    } else if let Part::QemuDevice(qemu) = &it.kind
        && !qemu.qemu.device.is_empty()
    {
        qemu.qemu.device.clone()
    } else {
        let from_id = subcircuit::device_from_id(&it.id);
        if !from_id.is_empty() {
            from_id
        } else {
            it.kind.type_name().to_string()
        }
    };
    let name = if it.label.is_empty() {
        it.id.clone()
    } else {
        it.label.clone()
    };
    Some((device, name))
}

#[cfg(test)]
mod tests;
