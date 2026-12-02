//! Per-item / per-wire dirty tracking for canvas rasterization.
//!
//! Analog voltage noise does not dirty a resistor: pin stems only change
//! colour on a logic-level crossing, and the body only changes when the
//! part itself is edited. Live parts (LEDs, meters, scopes, current
//! chevrons) mark only their own ids.

use rustc_hash::FxHashSet;

use super::Canvas;
use super::board_layout;
use super::drag::AxisDetentState;
use super::geom::{Point, Rect, map_local};
use super::pin::Pin;
use super::scene::wires::pin_belongs;
use super::scene::{Item, LabelAxisX, LabelAxisY, Part};
use super::wire::{Wire, WireHit};
use crate::components;
use crate::elements::{Kind, pins};

/// Pin stem / wire logic colour threshold. Matches `paint_pin` / `paint_wire`.
pub const PIN_LOGIC_HIGH_V: f64 = 2.5;

#[inline]
pub fn pin_logic_high(v: f64) -> bool {
    v > PIN_LOGIC_HIGH_V
}

#[derive(Clone, Debug, Default)]
pub struct DirtySet {
    pub items: FxHashSet<String>,
    pub wires: FxHashSet<String>,
    /// Geometry snapshots (old + new bounds) so a move/delete still erases
    /// pixels after the scene item has already moved or been removed.
    pub rects: Vec<Rect>,
    pub full: bool,
}

impl DirtySet {
    pub fn is_empty(&self) -> bool {
        !self.full && self.items.is_empty() && self.wires.is_empty() && self.rects.is_empty()
    }

    pub fn mark_item(&mut self, id: &str) {
        self.items.insert(id.to_string());
    }

    pub fn mark_wire(&mut self, id: &str) {
        self.wires.insert(id.to_string());
    }

    pub fn mark_rect(&mut self, r: Rect) {
        if r.is_empty() {
            return;
        }
        self.rects.push(r);
    }

    pub fn mark_full(&mut self) {
        self.full = true;
    }

    pub fn merge(&mut self, other: DirtySet) {
        if other.full || self.full {
            self.mark_full();
            return;
        }
        self.items.extend(other.items);
        self.wires.extend(other.wires);
        self.rects.extend(other.rects);
    }

    /// Scene-space rects that must be re-rastered. Empty when `full`.
    pub fn scene_rects(&self, canvas: &Canvas) -> Vec<Rect> {
        if self.full {
            return Vec::new();
        }
        let mut rects = Vec::with_capacity(self.items.len() + self.wires.len() + self.rects.len());
        rects.extend_from_slice(&self.rects);
        let zoom = canvas.viewport().zoom();
        for id in &self.items {
            if let Some(it) = canvas.scene().item_by_id(id) {
                rects.push(item_dirty_rect_at_zoom(it, zoom));
            }
        }
        for id in &self.wires {
            if let Some(w) = canvas.scene().wires().iter().find(|w| w.id == *id) {
                rects.push(wire_dirty_rect(w));
            }
        }
        rects
    }
}

/// Scene-space patch for `it` at 1× zoom (convenience wrapper for tests).
#[cfg(test)]
pub fn item_dirty_rect(it: &Item) -> Rect {
    item_dirty_rect_at_zoom(it, 1.0)
}

/// Scene-space patch for `it`, including glow / horn overflow from
/// `visual_rect`, labels, AA pad, and zoom-invariant corner resize handles.
pub fn item_dirty_rect_at_zoom(it: &Item, zoom: f64) -> Rect {
    let mut r = it.total_bounding_rect();
    if it.show_id && !it.label.is_empty() {
        let (lx, ly) = it.label_pos();
        let tw = crate::canvas::export::text::text_width(&it.label, 9.0, false).max(16.0);
        let approx_h = 14.0;
        let rad = (it.label_rot as f64).to_radians();
        let (s, c) = (rad.sin(), rad.cos());
        let pts = [
            Point::new(lx, ly),
            Point::new(lx + tw * c, ly + tw * s),
            Point::new(lx + tw * c - approx_h * s, ly + tw * s + approx_h * c),
            Point::new(lx - approx_h * s, ly + approx_h * c),
        ];
        for pt in pts {
            let sp = map_local(it.position(), pt, it.rotation, it.hflip, it.vflip);
            r = r.united(Rect::new(sp.x - 4.0, sp.y - 4.0, 8.0, 8.0));
        }
    }
    if it.show_val {
        let val_text = it.val_label_text();
        if !val_text.is_empty() {
            let (vx, vy) = it.val_pos();
            let tw = crate::canvas::export::text::text_width(&val_text, 9.0, false).max(16.0);
            let approx_h = 14.0;
            let rad = (it.val_rot as f64).to_radians();
            let (s, c) = (rad.sin(), rad.cos());
            let pts = [
                Point::new(vx, vy),
                Point::new(vx + tw * c, vy + tw * s),
                Point::new(vx + tw * c - approx_h * s, vy + tw * s + approx_h * c),
                Point::new(vx - approx_h * s, vy + approx_h * c),
            ];
            for pt in pts {
                let sp = map_local(it.position(), pt, it.rotation, it.hflip, it.vflip);
                r = r.united(Rect::new(sp.x - 4.0, sp.y - 4.0, 8.0, 8.0));
            }
        }
    }
    let pad = if it.kind.resize_spec().is_some() {
        (15.0 / zoom.max(0.1)).clamp(12.0, 32.0)
    } else {
        8.0
    };
    r.adjust(-pad, -pad, pad, pad)
}

pub fn wire_dirty_rect(w: &Wire) -> Rect {
    let mut r = w.bounds().adjust(-4.0, -4.0, 4.0, 4.0);
    if let Some(mr) = w.meter_dirty_rect() {
        r = r.united(mr);
    }
    r
}

impl Canvas {
    pub(crate) fn dirty_item_now(&mut self, id: &str) {
        let zoom = self.viewport.zoom();
        if let Some(it) = self.scene.item_by_id(id) {
            self.dirty.mark_rect(item_dirty_rect_at_zoom(it, zoom));
        }
        self.dirty.mark_item(id);
    }

    pub(crate) fn dirty_wire_now(&mut self, id: &str) {
        if let Some(w) = self.scene.wires().iter().find(|w| w.id == *id) {
            self.dirty.mark_rect(wire_dirty_rect(w));
        }
        self.dirty.mark_wire(id);
    }

    pub(crate) fn dirty_wire_index(&mut self, idx: usize) {
        if let Some(w) = self.scene.wires().get(idx) {
            let id = w.id.clone();
            self.dirty_wire_now(&id);
        }
    }

    pub(crate) fn dirty_draft_wire_now(&mut self) {
        if let Some(w) = self.scene.wires().iter().rev().find(|w| w.drawing()) {
            let id = w.id.clone();
            self.dirty_wire_now(&id);
        }
    }

    pub(crate) fn dirty_pin_now(&mut self, pin_id: &str) {
        let item_id = self.scene.items().iter().find_map(|it| {
            if pin_belongs(pin_id, std::slice::from_ref(&it.id)) {
                Some(it.id.clone())
            } else {
                None
            }
        });
        if let Some(id) = item_id {
            self.dirty_item_now(&id);
        }
    }

    /// Selected items plus every wire that would translate with them.
    pub(crate) fn dirty_move_footprint(&mut self) {
        let selected: Vec<String> = self
            .scene
            .items()
            .iter()
            .filter(|it| it.selected)
            .map(|it| it.id.clone())
            .collect();
        for id in &selected {
            self.dirty_item_now(id);
        }
        let wire_ids: Vec<String> = self
            .scene
            .wires()
            .iter()
            .filter(|w| {
                if w.drawing() {
                    return false;
                }
                let start_moved = pin_belongs(&w.start_pin, &selected);
                let end_moved = w
                    .end_pin
                    .as_ref()
                    .is_some_and(|e| pin_belongs(e, &selected));
                start_moved || end_moved || w.selected
            })
            .map(|w| w.id.clone())
            .collect();
        for id in wire_ids {
            self.dirty_wire_now(&id);
        }
    }

    pub(crate) fn draft_wire_ids(&self) -> Option<(String, String)> {
        self.scene
            .wires()
            .iter()
            .rev()
            .find(|w| w.drawing())
            .map(|w| (w.id.clone(), w.start_pin.clone()))
    }

    pub(crate) fn dirty_closed_wire(&mut self, draft: Option<(String, String)>, end_pin: &str) {
        if let Some((id, start)) = draft {
            self.dirty_wire_now(&id);
            self.dirty_pin_now(&start);
        }
        if !end_pin.is_empty() {
            self.dirty_pin_now(end_pin);
        }
    }

    pub(crate) fn dirty_selected_now(&mut self) {
        let item_ids: Vec<String> = self
            .scene
            .items()
            .iter()
            .filter(|it| it.selected)
            .map(|it| it.id.clone())
            .collect();
        for id in item_ids {
            self.dirty_item_now(&id);
        }
        let wire_ids: Vec<String> = self
            .scene
            .wires()
            .iter()
            .filter(|w| w.selected)
            .map(|w| w.id.clone())
            .collect();
        for id in wire_ids {
            self.dirty_wire_now(&id);
        }
    }

    pub(crate) fn move_selected(&mut self, dx: f64, dy: f64) -> bool {
        if dx == 0.0 && dy == 0.0 {
            return false;
        }
        if let Some(pkg_uid) = self.board_layout.as_ref().map(|s| s.pkg_uid.clone()) {
            self.dirty_selected_now();
            let mut changed = false;
            for it in self.scene.items_mut() {
                if it.selected && it.id != pkg_uid && board_layout::is_boardable_part(&it.kind) {
                    it.x += dx;
                    it.y += dy;
                    changed = true;
                }
            }
            if changed {
                self.dirty_selected_now();
            }
            return changed;
        }
        self.dirty_move_footprint();
        let changed = self.scene.move_selected(dx, dy);
        if changed {
            self.dirty_move_footprint();
        }
        changed
    }

    pub(crate) fn start_wire(&mut self, pin: &Pin, at: Point) -> bool {
        if !self.scene.start_wire(pin, at) {
            return false;
        }
        self.dirty_draft_wire_now();
        self.dirty_pin_now(&pin.id);
        true
    }

    pub(crate) fn close_wire(&mut self, pin: &Pin, at: Point, shift: bool) -> bool {
        let draft = self.draft_wire_ids();
        self.dirty_draft_wire_now();
        if !self.scene.close_wire_with_shift(pin, at, shift) {
            return false;
        }
        self.dirty_closed_wire(draft, &pin.id);
        true
    }

    pub(crate) fn cancel_wire(&mut self) -> bool {
        let draft = self.draft_wire_ids();
        self.dirty_draft_wire_now();
        if !self.scene.cancel_wire() {
            return false;
        }
        if let Some((_, start)) = draft {
            self.dirty_pin_now(&start);
        }
        true
    }

    pub(crate) fn route_draft(&mut self, cursor: Point, shift: bool) -> bool {
        self.dirty_draft_wire_now();
        if !self.scene.route_draft(cursor, shift) {
            return false;
        }
        self.dirty_draft_wire_now();
        true
    }

    pub(crate) fn inc_draft_corner(&mut self) -> bool {
        self.dirty_draft_wire_now();
        if !self.scene.inc_draft_corner() {
            return false;
        }
        self.dirty_draft_wire_now();
        true
    }

    pub(crate) fn splice_and_close(&mut self, wire_idx: usize, at: Point, shift: bool) -> bool {
        let draft = self.draft_wire_ids();
        self.dirty_draft_wire_now();
        self.dirty_wire_index(wire_idx);
        if !self.scene.splice_and_close_with_shift(wire_idx, at, shift) {
            return false;
        }
        self.dirty_closed_wire(draft, "");
        self.dirty_after_splice(wire_idx);
        true
    }

    pub(crate) fn splice_and_start(&mut self, wire_idx: usize, at: Point) -> bool {
        self.dirty_wire_index(wire_idx);
        if !self.scene.splice_and_start(wire_idx, at) {
            return false;
        }
        self.dirty_after_splice(wire_idx);
        self.dirty_draft_wire_now();
        true
    }

    fn dirty_after_splice(&mut self, wire_idx: usize) {
        self.dirty_wire_index(wire_idx);
        if let Some(w) = self.scene.wires().last() {
            let id = w.id.clone();
            self.dirty_wire_now(&id);
        }
        if let Some(it) = self.scene.items().iter().rev().find(|it| it.is_node()) {
            let id = it.id.clone();
            self.dirty_item_now(&id);
        }
    }

    pub(crate) fn select_only(&mut self, index: usize) -> bool {
        self.dirty_selected_now();
        let changed = self.scene.select_only(index);
        if changed {
            self.dirty_selected_now();
        }
        changed
    }

    pub(crate) fn select_only_wire(&mut self, index: usize) -> bool {
        self.dirty_selected_now();
        let changed = self.scene.select_only_wire(index);
        if changed {
            self.dirty_selected_now();
        }
        changed
    }

    pub(crate) fn toggle_selected(&mut self, index: usize) -> bool {
        let Some(id) = self.scene.items().get(index).map(|it| it.id.clone()) else {
            return false;
        };
        self.dirty_item_now(&id);
        let changed = self.scene.toggle_selected(index);
        self.dirty_item_now(&id);
        changed
    }

    pub(crate) fn toggle_wire_selected(&mut self, index: usize) -> bool {
        self.dirty_wire_index(index);
        let changed = self.scene.toggle_wire_selected(index);
        if changed {
            self.dirty_wire_index(index);
        }
        changed
    }

    pub(crate) fn clear_selection(&mut self) -> bool {
        if !self.scene.any_selected() {
            return false;
        }
        self.dirty_selected_now();
        self.scene.clear_selection()
    }

    pub(crate) fn select_intersecting(&mut self, band: Rect) -> bool {
        if let Some(pkg_uid) = self.board_layout.as_ref().map(|s| s.pkg_uid.clone()) {
            let norm = band.normalized();
            self.dirty_selected_now();
            let mut changed = false;
            for it in self.scene.items_mut() {
                let want = it.id != pkg_uid
                    && board_layout::is_boardable_part(&it.kind)
                    && it.hit_rect().intersects(&norm);
                if it.selected != want {
                    it.selected = want;
                    changed = true;
                }
            }
            self.dirty_selected_now();
            return changed;
        }
        self.dirty_selected_now();
        let changed = self.scene.select_intersecting(band);
        self.dirty_selected_now();
        changed
    }

    pub(crate) fn drag_wire_segment_at(
        &mut self,
        idx: usize,
        seg: usize,
        delta: Point,
        grab_pos: Point,
        free: bool,
    ) -> Option<WireHit> {
        self.dirty_wire_index(idx);
        let outcome = self
            .scene
            .drag_wire_segment_at(idx, seg, delta, grab_pos, free)?;
        self.dirty_wire_index(idx);
        Some(outcome)
    }

    pub(crate) fn drag_wire_corner(
        &mut self,
        idx: usize,
        vertex: usize,
        delta: Point,
        free: bool,
    ) -> Option<usize> {
        self.dirty_wire_index(idx);
        let new_v = self.scene.drag_wire_corner(idx, vertex, delta, free)?;
        self.dirty_wire_index(idx);
        Some(new_v)
    }

    pub(crate) fn finish_wire_drag(&mut self, idx: usize) -> bool {
        self.dirty_wire_index(idx);
        let changed = self.scene.finish_wire_drag(idx);
        self.dirty_wire_index(idx);
        changed
    }

    pub(crate) fn sync_wires_for_selected(&mut self) {
        if self.board_layout.is_some() {
            return;
        }
        let moved_ids: Vec<String> = self
            .scene
            .items()
            .iter()
            .filter(|it| it.selected)
            .map(|it| it.id.clone())
            .collect();
        if moved_ids.is_empty() {
            return;
        }
        self.dirty_move_footprint();
        self.scene.sync_wires_for(&moved_ids);
        self.dirty_move_footprint();
    }

    pub(crate) fn set_push_down(&mut self, uid: &str, down: bool) {
        self.scene.set_push_state(uid, down);
        self.dirty_item_now(uid);
    }

    pub(crate) fn toggle_switch_at(&mut self, index: usize, press_pos: Point) -> Option<String> {
        let id = self.scene.toggle_switch_at(index, press_pos)?;
        self.dirty_item_now(&id);
        Some(id)
    }

    pub(crate) fn wheel_component_at(&mut self, scene: Point, delta: f64) -> Option<String> {
        let id = self.scene.wheel_at(scene, delta)?;
        self.dirty_item_now(&id);
        Some(id)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn nudge_item_label(
        &mut self,
        index: usize,
        is_val: bool,
        origin: Point,
        start_pos: Point,
        scene: Point,
        x_detent: &mut AxisDetentState<LabelAxisX>,
        y_detent: &mut AxisDetentState<LabelAxisY>,
    ) -> bool {
        fn update_axis<T: Copy + Eq>(
            raw: f64,
            all_targets: &[(T, f64)],
            eligible: &[(T, f64)],
            state: &mut AxisDetentState<T>,
            capture_r: f64,
            release_r: f64,
            rearm_r: f64,
        ) -> f64 {
            let prev = state.last_raw;
            let crossed = |target: f64| -> bool {
                prev.is_some_and(|p| (p < target && raw >= target) || (p > target && raw <= target))
            };
            let can_capture = |target: f64, dist: f64| -> bool {
                dist <= capture_r || (crossed(target) && dist <= release_r)
            };

            if let Some(sup) = state.suppressed {
                if let Some(&(_, sup_val)) = all_targets.iter().find(|(k, _)| *k == sup) {
                    let dist = (raw - sup_val).abs();
                    let moving_toward = prev.is_some_and(|p| dist < (p - sup_val).abs());
                    if dist >= rearm_r
                        || !eligible.iter().any(|(k, _)| *k == sup)
                        || crossed(sup_val)
                        || (moving_toward && dist <= capture_r * 0.5)
                    {
                        state.suppressed = None;
                    }
                } else {
                    state.suppressed = None;
                }
            }

            let nearest_other = eligible
                .iter()
                .filter(|(k, _)| Some(*k) != state.locked && Some(*k) != state.suppressed)
                .map(|&(k, v)| (k, v, (raw - v).abs()))
                .min_by(|a, b| a.2.total_cmp(&b.2));

            if let Some(locked) = state.locked {
                if let Some(&(_, locked_val)) = eligible.iter().find(|(k, _)| *k == locked) {
                    let locked_dist = (raw - locked_val).abs();
                    if let Some((other_k, other_v, other_dist)) = nearest_other {
                        if can_capture(other_v, other_dist) && other_dist < locked_dist {
                            state.locked = Some(other_k);
                            state.suppressed = None;
                        } else if locked_dist > release_r {
                            state.locked = None;
                            state.suppressed = if locked_dist >= rearm_r {
                                None
                            } else {
                                Some(locked)
                            };
                            if can_capture(other_v, other_dist) {
                                state.locked = Some(other_k);
                            }
                        }
                    } else if locked_dist > release_r {
                        state.locked = None;
                        state.suppressed = if locked_dist >= rearm_r {
                            None
                        } else {
                            Some(locked)
                        };
                    }
                } else {
                    state.locked = None;
                    state.suppressed = None;
                    if let Some((other_k, other_v, other_dist)) = nearest_other {
                        if can_capture(other_v, other_dist) {
                            state.locked = Some(other_k);
                        }
                    }
                }
            } else if let Some((other_k, other_v, other_dist)) = nearest_other {
                if can_capture(other_v, other_dist) {
                    state.locked = Some(other_k);
                }
            }

            state.last_raw = Some(raw);

            if let Some(locked) = state.locked {
                if let Some(&(_, val)) = eligible.iter().find(|(k, _)| *k == locked) {
                    return val;
                }
            }
            raw.round()
        }

        let Some(item) = self.scene.items().get(index) else {
            return false;
        };
        let id = item.id.clone();
        self.dirty_item_now(&id);
        let zoom = self.viewport.zoom().max(0.1);
        let capture_r = (6.0 / zoom).clamp(3.0, 5.0);
        let release_r = (10.0 / zoom).clamp(5.0, 8.5);
        let rearm_r = (14.0 / zoom).clamp(7.0, 12.0);

        let Some(item) = self.scene.items_mut().get_mut(index) else {
            return false;
        };
        let local_origin = item.map_scene(origin);
        let local_now = item.map_scene(scene);
        let raw = Point::new(
            start_pos.x + (local_now.x - local_origin.x),
            start_pos.y + (local_now.y - local_origin.y),
        );
        let axes = item.label_detent_axes(is_val);
        let raw_cx = raw.x + axes.box_center_offset.x;
        let raw_cy = raw.y + axes.box_center_offset.y;

        const MARGIN_BAND_PAD: f64 = 16.0;
        let near_y_band = raw_cy >= axes.clearance.top() - MARGIN_BAND_PAD
            && raw_cy <= axes.clearance.bottom() + MARGIN_BAND_PAD;
        let near_x_band = raw_cx >= axes.clearance.left() - MARGIN_BAND_PAD
            && raw_cx <= axes.clearance.right() + MARGIN_BAND_PAD;

        let all_x = [
            (LabelAxisX::Center, axes.x_center),
            (LabelAxisX::LeftMargin, axes.x_left_margin),
            (LabelAxisX::RightMargin, axes.x_right_margin),
        ];
        let eligible_x: &[(LabelAxisX, f64)] = if near_y_band { &all_x } else { &all_x[..1] };

        let all_y = [
            (LabelAxisY::Center, axes.y_center),
            (LabelAxisY::TopMargin, axes.y_top_margin),
            (LabelAxisY::BottomMargin, axes.y_bottom_margin),
        ];
        let eligible_y: &[(LabelAxisY, f64)] = if near_x_band { &all_y } else { &all_y[..1] };

        let final_x = update_axis(
            raw.x, &all_x, eligible_x, x_detent, capture_r, release_r, rearm_r,
        );
        let final_y = update_axis(
            raw.y, &all_y, eligible_y, y_detent, capture_r, release_r, rearm_r,
        );

        let at_default = if !is_val {
            x_detent.locked == Some(LabelAxisX::Center)
                && y_detent.locked == Some(LabelAxisY::TopMargin)
        } else {
            x_detent.locked == Some(LabelAxisX::Center)
                && y_detent.locked == Some(LabelAxisY::BottomMargin)
        };

        if !is_val {
            item.label_x = final_x;
            item.label_y = final_y;
            item.custom_label_pos = !at_default;
        } else {
            item.val_x = final_x;
            item.val_y = final_y;
            item.custom_val_pos = !at_default;
        }
        self.dirty_item_now(&id);
        true
    }

    pub(crate) fn drop_selected_visuals(&mut self) -> bool {
        if !self.scene.any_selected() {
            return false;
        }
        self.dirty_move_footprint();
        self.dirty_selected_now();
        self.scene.delete_selected()
    }
}

/// Quantized glow used to decide whether an analog-painted part changed.
pub fn analog_visual_bucket(it: &Item, circuit: &crate::Circuit) -> Option<i32> {
    analog_visual_bucket_for_part(&it.kind, &it.id, circuit)
}

/// Quantized glow for a `Part` identified by `item_id` in `circuit` (top-level or board child).
pub fn analog_visual_bucket_for_part(
    part: &Part,
    item_id: &str,
    circuit: &crate::Circuit,
) -> Option<i32> {
    fn glow_bucket(ratio: f64) -> i32 {
        (ratio.clamp(0.0, 2.0).sqrt() * 24.0).round() as i32
    }
    fn pin_i(circuit: &crate::Circuit, item_id: &str, suffix: &str) -> f64 {
        super::with_pin_id(item_id, suffix, |pin_id| {
            circuit.current_out_of_pin(pin_id).unwrap_or(0.0)
        })
    }
    fn pin_v(circuit: &crate::Circuit, item_id: &str, suffix: &str) -> f64 {
        super::with_pin_id(item_id, suffix, |pin_id| {
            circuit.pin_voltage(pin_id).unwrap_or(0.0)
        })
    }
    match part {
        Part::Led(p) => {
            let die_cur = circuit
                .comp(item_id)
                .and_then(|c| match &c.kind {
                    Kind::Led { state } => Some(state.current.max(0.0)),
                    _ => None,
                })
                .or_else(|| {
                    super::with_pin_id(item_id, pins::PIN_LEFT, |pid| {
                        circuit.current_out_of_pin(pid).map(|i| (-i).max(0.0))
                    })
                });
            let va = pin_v(circuit, item_id, pins::PIN_LEFT);
            let vc = if p.grounded {
                0.0
            } else {
                pin_v(circuit, item_id, pins::PIN_RIGHT)
            };
            let ratio = components::led_die_ratio(
                die_cur,
                (va - vc).max(0.0),
                p.threshold,
                p.resistance,
                p.max_current.max(0.001),
            );
            Some(glow_bucket(ratio))
        }
        Part::LedBar(p) => {
            let n = p.segments.max(1);
            let leds = circuit.comp(item_id).and_then(|c| match &c.kind {
                Kind::LedBar { leds, .. } => Some(leds.as_slice()),
                _ => None,
            });
            let mut hash: u32 = 2166136261;
            for i in 0..n {
                let va = super::with_pin_id_idx(item_id, pins::PIN_LEFT, i, |pid| {
                    circuit.pin_voltage(pid)
                })
                .unwrap_or(0.0);
                let vc = if p.grounded {
                    0.0
                } else {
                    super::with_pin_id_idx(item_id, pins::PIN_RIGHT, i, |pid| {
                        circuit.pin_voltage(pid)
                    })
                    .unwrap_or(0.0)
                };
                let die_cur = leds
                    .and_then(|ls| ls.get(i).map(|l| l.current))
                    .or_else(|| {
                        super::with_pin_id_idx(item_id, pins::PIN_LEFT, i, |pid| {
                            circuit.current_out_of_pin(pid).map(|cur| (-cur).max(0.0))
                        })
                    });
                let ratio = components::led_die_ratio(
                    die_cur,
                    (va - vc).max(0.0),
                    p.threshold,
                    p.resistance,
                    p.max_current,
                );
                hash ^= glow_bucket(ratio) as u32;
                hash = hash.wrapping_mul(16777619);
            }
            Some(hash as i32)
        }
        Part::SevenSegment(p) => {
            let n = p.num_displays.clamp(1, 8);
            let threshold = if p.threshold > 0.1 { p.threshold } else { 1.4 };
            let seg_pins = [
                "pin_a", "pin_b", "pin_c", "pin_d", "pin_e", "pin_f", "pin_g", "pin_dot",
            ];
            let leds = circuit.comp(item_id).and_then(|c| match &c.kind {
                Kind::SevenSegment { leds, .. } => Some(leds.as_slice()),
                _ => None,
            });
            let mut hash: u32 = 2166136261;
            for idx in 0..n {
                let com_ch = (b'a' + idx as u8) as char;
                let v_com = super::with_pin_id_idx(item_id, "pin_common", com_ch, |pid| {
                    circuit.pin_voltage(pid)
                })
                .unwrap_or(0.0);
                for (seg_idx, suffix) in seg_pins.iter().enumerate() {
                    let v_seg = pin_v(circuit, item_id, suffix);
                    let v_diff = if p.common_anode {
                        (v_com - v_seg).max(0.0)
                    } else {
                        (v_seg - v_com).max(0.0)
                    };
                    let die_cur = leds.and_then(|ls| ls.get(idx * 8 + seg_idx).map(|l| l.current));
                    let ratio = components::led_die_ratio(
                        die_cur,
                        v_diff,
                        threshold,
                        p.resistance,
                        p.max_current,
                    );
                    hash ^= glow_bucket(ratio) as u32;
                    hash = hash.wrapping_mul(16777619);
                }
            }
            Some(hash as i32)
        }
        Part::RgbLed(p) => {
            let ir = pin_i(circuit, item_id, crate::elements::pins::PIN_RGB_R).abs()
                / p.i_max_r.max(0.001);
            let ig = pin_i(circuit, item_id, crate::elements::pins::PIN_RGB_G).abs()
                / p.i_max_g.max(0.001);
            let ib = pin_i(circuit, item_id, crate::elements::pins::PIN_RGB_B).abs()
                / p.i_max_b.max(0.001);
            Some((glow_bucket(ir) << 16) | (glow_bucket(ig) << 8) | glow_bucket(ib))
        }
        Part::Lamp(p) => {
            let current = pin_i(circuit, item_id, crate::elements::pins::PIN_LEFT).abs();
            let vl = pin_v(circuit, item_id, crate::elements::pins::PIN_LEFT);
            let vr = pin_v(circuit, item_id, crate::elements::pins::PIN_RIGHT);
            let v_diff = (vl - vr).abs();
            let max_i = if p.voltage > 1e-6 {
                p.power / p.voltage
            } else {
                1.0
            };
            let nom_i = max_i.max(0.001);
            let mut ratio = if current > 0.0 {
                current / nom_i
            } else if v_diff > 0.05 {
                (v_diff / p.r_cold.max(1e-3)) / nom_i
            } else {
                0.0
            };
            if ratio <= 0.01 && current <= 0.001 && v_diff > 0.5 {
                ratio = (v_diff / p.voltage.max(1.0)).clamp(0.1, 1.0);
            }
            Some(glow_bucket(ratio))
        }
        Part::LedMatrix(p) => {
            let rows = p.rows.max(1);
            let cols = p.cols.max(1);
            let leds = circuit.comp(item_id).and_then(|c| match &c.kind {
                Kind::LedMatrix { leds, .. } => Some(leds.as_slice()),
                _ => None,
            });
            let row_v: Vec<f64> = (0..rows)
                .map(|r| {
                    super::with_pin_id_idx(item_id, pins::PIN_RIGHT, r, |pid| {
                        circuit.pin_voltage(pid)
                    })
                    .unwrap_or(0.0)
                })
                .collect();
            let col_v: Vec<f64> = (0..cols)
                .map(|c| {
                    super::with_pin_id_idx(item_id, pins::PIN_RGB_C, c, |pid| {
                        circuit.pin_voltage(pid)
                    })
                    .unwrap_or(0.0)
                })
                .collect();
            let mut hash: u32 = 2166136261;
            for (row, &vr) in row_v.iter().enumerate() {
                for (col, &vc) in col_v.iter().enumerate() {
                    let die_cur = leds.and_then(|ls| ls.get(row * cols + col).map(|l| l.current));
                    let ratio = components::led_die_ratio(
                        die_cur,
                        (vr - vc).max(0.0),
                        p.threshold,
                        p.resistance,
                        p.max_current,
                    );
                    hash ^= glow_bucket(ratio) as u32;
                    hash = hash.wrapping_mul(16777619);
                }
            }
            Some(hash as i32)
        }
        _ => None,
    }
}
