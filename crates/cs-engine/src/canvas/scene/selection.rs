//! Scene selection, hit-testing, transformations, bounding boxes, and canvas overflow.

use super::Scene;
use super::item::CanvasOverflowInfo;
use super::wires::{item_pin_at, pin_belongs};
use crate::canvas::geom::{Point, Rect};
use crate::canvas::pin::Pin;
use crate::canvas::wire::WireHit;

/// The topmost painted thing under a scene point.
///
/// Same order as `paint_scene`, walked from the top: parts from last to first
/// (value label, id label, body, pin stem), then wire strokes from last to
/// first. Current chevrons are decoration and are not targets.
#[derive(Clone, Debug)]
pub enum HitTarget {
    Label { index: usize, is_val: bool },
    Body { index: usize },
    Pin { index: usize, pin: Pin },
    Wire { index: usize, at: WireHit },
}

impl Scene {
    /// Topmost first, same as `QGraphicsScene::items`.
    pub fn hit(&self, scene: Point) -> Option<usize> {
        self.items
            .iter()
            .enumerate()
            .rev()
            .find(|(_, it)| it.contains(scene))
            .map(|(i, _)| i)
    }

    /// Topmost painted target. Non-board parts cover wires, wires cover board bodies,
    /// and interior package pins sit above their owning body so header pins remain
    /// hoverable, clickable, and wirable.
    pub fn hit_top(&self, scene: Point) -> Option<HitTarget> {
        // 1. Top layer: non-board parts (labels, interior package pins, body, exterior pins).
        for (index, it) in self.items.iter().enumerate().rev() {
            if it.is_board_layer() {
                continue;
            }
            if let Some(is_val) = it.hit_label(scene) {
                return Some(HitTarget::Label { index, is_val });
            }
            let pin = item_pin_at(it, scene);
            if let Some(p) = pin.as_ref().filter(|p| it.is_interior_pin(p)) {
                return Some(HitTarget::Pin {
                    index,
                    pin: p.clone(),
                });
            }
            if it.contains(scene) {
                return Some(HitTarget::Body { index });
            }
            if let Some(pin) = pin {
                return Some(HitTarget::Pin { index, pin });
            }
        }
        // 2. Board/Shield labels & interior pins take precedence over wire endpoints at the pin.
        for (index, it) in self.items.iter().enumerate().rev() {
            if !it.is_board_layer() {
                continue;
            }
            if let Some(is_val) = it.hit_label(scene) {
                return Some(HitTarget::Label { index, is_val });
            }
            if let Some(pin) = item_pin_at(it, scene).filter(|p| it.is_interior_pin(p)) {
                return Some(HitTarget::Pin { index, pin });
            }
        }
        // 3. Wires (drawn above board bodies).
        if let Some((index, at)) = self.hit_wire_detail(scene) {
            return Some(HitTarget::Wire { index, at });
        }
        // 4. Board/Shield bodies & exterior pins.
        for (index, it) in self.items.iter().enumerate().rev() {
            if !it.is_board_layer() {
                continue;
            }
            if it.contains(scene) {
                return Some(HitTarget::Body { index });
            }
            if let Some(pin) = item_pin_at(it, scene) {
                return Some(HitTarget::Pin { index, pin });
            }
        }
        None
    }

    pub fn rotate_item_label(&mut self, uid: &str, angle_deg: i32) -> bool {
        if let Some(it) = self.item_by_id_mut(uid) {
            it.label_rot = (it.label_rot + angle_deg * it.hflip * it.vflip).rem_euclid(360);
            return true;
        }
        false
    }

    pub fn rotate_item_val_label(&mut self, uid: &str, angle_deg: i32) -> bool {
        if let Some(it) = self.item_by_id_mut(uid) {
            it.val_rot = (it.val_rot + angle_deg * it.hflip * it.vflip).rem_euclid(360);
            return true;
        }
        false
    }

    pub fn reset_item_label_pos(&mut self, uid: &str) -> bool {
        let Some(it) = self.item_by_id_mut(uid) else {
            return false;
        };
        let (dx, dy) = it.default_label_pos();
        if !it.custom_label_pos && (it.label_x - dx).abs() < 1e-6 && (it.label_y - dy).abs() < 1e-6
        {
            return false;
        }
        it.custom_label_pos = false;
        it.label_x = dx;
        it.label_y = dy;
        true
    }

    pub fn reset_item_val_label_pos(&mut self, uid: &str) -> bool {
        let Some(it) = self.item_by_id_mut(uid) else {
            return false;
        };
        let (dx, dy) = it.default_val_pos();
        if !it.custom_val_pos && (it.val_x - dx).abs() < 1e-6 && (it.val_y - dy).abs() < 1e-6 {
            return false;
        }
        it.custom_val_pos = false;
        it.val_x = dx;
        it.val_y = dy;
        true
    }

    pub fn selected_indices(&self) -> Vec<usize> {
        self.items
            .iter()
            .enumerate()
            .filter(|(_, it)| it.selected)
            .map(|(i, _)| i)
            .collect()
    }

    pub fn any_selected(&self) -> bool {
        self.items.iter().any(|it| it.selected) || self.wires.iter().any(|w| w.selected)
    }

    pub fn clear_selection(&mut self) -> bool {
        let mut changed = false;
        for it in &mut self.items {
            if it.selected {
                it.selected = false;
                changed = true;
            }
        }
        for w in &mut self.wires {
            if w.selected {
                w.selected = false;
                changed = true;
            }
        }
        changed
    }

    pub fn select_only(&mut self, index: usize) -> bool {
        let mut changed = self.clear_wire_selection();
        for (i, it) in self.items.iter_mut().enumerate() {
            let want = i == index;
            if it.selected != want {
                it.selected = want;
                changed = true;
            }
        }
        changed
    }

    pub fn select_only_wire(&mut self, index: usize) -> bool {
        let mut changed = false;
        for it in &mut self.items {
            if it.selected {
                it.selected = false;
                changed = true;
            }
        }
        for (i, w) in self.wires.iter_mut().enumerate() {
            let want = i == index && w.closed();
            if w.selected != want {
                w.selected = want;
                changed = true;
            }
        }
        changed
    }

    fn clear_wire_selection(&mut self) -> bool {
        let mut changed = false;
        for w in &mut self.wires {
            if w.selected {
                w.selected = false;
                changed = true;
            }
        }
        changed
    }

    pub fn toggle_selected(&mut self, index: usize) -> bool {
        if let Some(it) = self.items.get_mut(index) {
            it.selected = !it.selected;
            return true;
        }
        false
    }

    pub fn toggle_wire_selected(&mut self, index: usize) -> bool {
        if let Some(w) = self.wires.get_mut(index) {
            if w.closed() {
                w.selected = !w.selected;
                return true;
            }
        }
        false
    }

    /// C++ rubber band: `Qt::IntersectsItemShape` / `ReplaceSelection`.
    pub fn select_intersecting(&mut self, band: Rect) -> bool {
        let band = band.normalized();
        let mut changed = false;
        for it in &mut self.items {
            let hit = it.selection_rect().intersects(&band);
            if it.selected != hit {
                it.selected = hit;
                changed = true;
            }
        }
        for w in &mut self.wires {
            if w.drawing() {
                continue;
            }
            let hit = w.bounds().intersects(&band);
            if w.selected != hit {
                w.selected = hit;
                changed = true;
            }
        }
        changed
    }

    pub fn select_all(&mut self) -> bool {
        let mut changed = false;
        for it in &mut self.items {
            if !it.selected {
                it.selected = true;
                changed = true;
            }
        }
        for w in &mut self.wires {
            if w.closed() && !w.selected {
                w.selected = true;
                changed = true;
            }
        }
        changed
    }

    pub fn delete_selected(&mut self) -> bool {
        let drop_items: Vec<String> = self
            .items
            .iter()
            .filter(|it| it.selected)
            .map(|it| it.id.clone())
            .collect();
        let before_items = self.items.len();
        let before_wires = self.wires.len();
        self.items.retain(|it| !it.selected);
        if !drop_items.is_empty() {
            for it in &mut self.items {
                it.links.retain(|target| !drop_items.contains(target));
            }
        }
        self.wires.retain(|w| {
            if w.drawing() {
                return true;
            }
            if w.selected {
                return false;
            }
            let start_gone = drop_items.iter().any(|id| {
                w.start_pin.starts_with(id)
                    && w.start_pin.as_bytes().get(id.len()).copied() == Some(b'-')
            });
            let end_gone = w.end_pin.as_ref().is_some_and(|e| {
                drop_items.iter().any(|id| {
                    e.starts_with(id) && e.as_bytes().get(id.len()).copied() == Some(b'-')
                })
            });
            !start_gone && !end_gone
        });
        let cleaned = self.cleanup_nodes();
        self.items.len() != before_items || self.wires.len() != before_wires || cleaned
    }

    pub fn move_selected(&mut self, dx: f64, dy: f64) -> bool {
        if dx == 0.0 && dy == 0.0 {
            return false;
        }
        let mut moved_ids = Vec::new();
        let mut changed = false;
        for it in &mut self.items {
            if it.selected {
                it.x += dx;
                it.y += dy;
                moved_ids.push(it.id.clone());
                changed = true;
            }
        }
        let mut moved_wires = Vec::new();
        for (i, w) in self.wires.iter().enumerate() {
            if w.drawing() {
                continue;
            }
            let start_moved = pin_belongs(&w.start_pin, &moved_ids);
            let end_moved = w
                .end_pin
                .as_ref()
                .is_some_and(|e| pin_belongs(e, &moved_ids));
            if start_moved || end_moved || w.selected {
                moved_wires.push((i, start_moved, end_moved, w.selected));
            }
        }
        for (i, start_moved, end_moved, wire_sel) in moved_wires {
            if start_moved && end_moved {
                self.wires[i].translate(dx, dy);
                changed = true;
                continue;
            }
            let start_id = self.wires[i].start_pin.clone();
            let end_id = self.wires[i].end_pin.clone();
            if wire_sel {
                let anchor_start = if start_moved {
                    None
                } else {
                    self.pin_scene(&start_id)
                };
                let anchor_end = if end_moved {
                    None
                } else {
                    end_id.as_ref().and_then(|e| self.pin_scene(e))
                };
                self.wires[i].translate_with_anchors(dx, dy, anchor_start, anchor_end);
                changed = true;
                continue;
            }
            if start_moved {
                if let Some(at) = self.pin_scene(&start_id) {
                    self.wires[i].set_start(at);
                    changed = true;
                }
            }
            if end_moved {
                if let Some(end) = end_id {
                    if let Some(at) = self.pin_scene(&end) {
                        self.wires[i].set_end(at);
                        changed = true;
                    }
                }
            }
        }
        changed
    }

    pub fn scene_rect(&self) -> Rect {
        let w = self.settings.width as f64;
        let h = self.settings.height as f64;
        Rect::new(-w * 0.5, -h * 0.5, w, h)
    }

    pub fn canvas_overflow_info(&self) -> CanvasOverflowInfo {
        let sr = self.scene_rect();
        let ibr = self.items_bounding_rect();
        let cur_w = self.settings.width;
        let cur_h = self.settings.height;

        if ibr.is_null() || (self.items.is_empty() && self.wires.is_empty()) {
            return CanvasOverflowInfo {
                has_overflow: false,
                overflowing_count: 0,
                required_width: cur_w,
                required_height: cur_h,
                current_width: cur_w,
                current_height: cur_h,
                items_bounds: Rect::default(),
            };
        }

        let mut overflowing_count = 0;
        for it in &self.items {
            let r = it.full_rect();
            if r.left() < sr.left() - 1e-4
                || r.right() > sr.right() + 1e-4
                || r.top() < sr.top() - 1e-4
                || r.bottom() > sr.bottom() + 1e-4
            {
                overflowing_count += 1;
            }
        }
        for w in &self.wires {
            if !w.closed() {
                continue;
            }
            let wb = w.bounds();
            if wb.left() < sr.left() - 1e-4
                || wb.right() > sr.right() + 1e-4
                || wb.top() < sr.top() - 1e-4
                || wb.bottom() > sr.bottom() + 1e-4
            {
                overflowing_count += 1;
            }
        }

        let has_overflow = ibr.left() < sr.left() - 1e-4
            || ibr.right() > sr.right() + 1e-4
            || ibr.top() < sr.top() - 1e-4
            || ibr.bottom() > sr.bottom() + 1e-4;

        let (required_width, required_height) = self.auto_fit_dimensions(ibr, 200.0);

        CanvasOverflowInfo {
            has_overflow,
            overflowing_count,
            required_width,
            required_height,
            current_width: cur_w,
            current_height: cur_h,
            items_bounds: ibr,
        }
    }

    /// Compute the grid-snapped `(dx, dy)` translation that centers `ibr` on the
    /// scene origin `(0, 0)`. Returns `0.0` on an axis whose center is already
    /// within half a grid step (`4.0 px`) of zero so repeated calls are idempotent.
    pub fn center_delta(ibr: Rect) -> (f64, f64) {
        if ibr.is_null() {
            return (0.0, 0.0);
        }
        let center = ibr.center();
        let snap = |v: f64| {
            if v.abs() <= 4.0 {
                0.0
            } else {
                (-v / 8.0).round() * 8.0
            }
        };
        (snap(center.x), snap(center.y))
    }

    /// Compute the target `(width, height)` needed to fit `ibr` with `margin`
    /// after centering it around the scene origin, preserving at least the
    /// current canvas dimensions and clamping to `[100, 10_000]`.
    pub fn auto_fit_dimensions(&self, ibr: Rect, margin: f64) -> (i32, i32) {
        let cur_w = self.settings.width;
        let cur_h = self.settings.height;
        if ibr.is_null() {
            return (cur_w, cur_h);
        }
        let (dx, dy) = Self::center_delta(ibr);
        let max_abs_x = (ibr.left() + dx).abs().max((ibr.right() + dx).abs());
        let max_abs_y = (ibr.top() + dy).abs().max((ibr.bottom() + dy).abs());
        let m = margin.max(40.0);

        let req_w_raw = ((max_abs_x + m) * 2.0).ceil() as i32;
        let req_h_raw = ((max_abs_y + m) * 2.0).ceil() as i32;

        let required_width = (((req_w_raw + 99) / 100) * 100)
            .max(cur_w)
            .clamp(100, 10_000);
        let required_height = (((req_h_raw + 99) / 100) * 100)
            .max(cur_h)
            .clamp(100, 10_000);
        (required_width, required_height)
    }

    pub fn select_overflowing(&mut self) -> bool {
        let sr = self.scene_rect();
        let mut changed = false;
        for it in &mut self.items {
            let r = it.full_rect();
            let overflows = r.left() < sr.left() - 1e-4
                || r.right() > sr.right() + 1e-4
                || r.top() < sr.top() - 1e-4
                || r.bottom() > sr.bottom() + 1e-4;
            if it.selected != overflows {
                it.selected = overflows;
                changed = true;
            }
        }
        for w in &mut self.wires {
            let wb = w.bounds();
            let overflows = w.closed()
                && (wb.left() < sr.left() - 1e-4
                    || wb.right() > sr.right() + 1e-4
                    || wb.top() < sr.top() - 1e-4
                    || wb.bottom() > sr.bottom() + 1e-4);
            if w.selected != overflows {
                w.selected = overflows;
                changed = true;
            }
        }
        changed
    }

    pub fn translate_all(&mut self, dx: f64, dy: f64) -> bool {
        if dx == 0.0 && dy == 0.0 {
            return false;
        }
        for it in &mut self.items {
            it.x += dx;
            it.y += dy;
        }
        for w in &mut self.wires {
            w.translate(dx, dy);
        }
        true
    }

    pub fn center_all(&mut self) -> (f64, f64) {
        let ibr = self.items_bounding_rect();
        if ibr.is_null() || (self.items.is_empty() && self.wires.is_empty()) {
            return (0.0, 0.0);
        }
        let (dx, dy) = Self::center_delta(ibr);
        if dx == 0.0 && dy == 0.0 {
            return (0.0, 0.0);
        }
        self.translate_all(dx, dy);
        (dx, dy)
    }

    pub fn items_bounding_rect(&self) -> Rect {
        let mut r = Rect::default();
        for it in &self.items {
            r = r.united(it.full_rect());
        }
        for w in &self.wires {
            if w.closed() {
                r = r.united(w.bounds());
            }
        }
        r
    }

    pub fn selected_rect(&self) -> Rect {
        let mut r = Rect::default();
        for it in &self.items {
            if it.selected {
                r = r.united(it.full_rect());
            }
        }
        for w in &self.wires {
            if w.selected {
                r = r.united(w.bounds());
            }
        }
        r
    }

    /// C++ `rotateAngle`: add `degrees * hflip * vflip` to selected items.
    pub fn rotate_selected(&mut self, degrees: f64) -> bool {
        let mut ids = Vec::new();
        for it in &mut self.items {
            if it.selected {
                it.rotation += degrees * it.hflip as f64 * it.vflip as f64;
                ids.push(it.id.clone());
            }
        }
        if ids.is_empty() {
            return false;
        }
        self.sync_wires_for(&ids);
        true
    }

    pub fn flip_h_selected(&mut self) -> bool {
        let mut ids = Vec::new();
        for it in &mut self.items {
            if it.selected {
                it.hflip = -it.hflip;
                ids.push(it.id.clone());
            }
        }
        if ids.is_empty() {
            return false;
        }
        self.sync_wires_for(&ids);
        true
    }

    pub fn flip_v_selected(&mut self) -> bool {
        let mut ids = Vec::new();
        for it in &mut self.items {
            if it.selected {
                it.vflip = -it.vflip;
                ids.push(it.id.clone());
            }
        }
        if ids.is_empty() {
            return false;
        }
        self.sync_wires_for(&ids);
        true
    }

    pub fn sync_wires_for(&mut self, item_ids: &[String]) {
        let mut updates = Vec::new();
        for (i, w) in self.wires.iter().enumerate() {
            if w.drawing() {
                continue;
            }
            let start = pin_belongs(&w.start_pin, item_ids);
            let end = w.end_pin.as_ref().is_some_and(|e| pin_belongs(e, item_ids));
            if start || end {
                updates.push((i, start, end, w.start_pin.clone(), w.end_pin.clone()));
            }
        }
        for (i, start, end, start_id, end_id) in updates {
            if start {
                if let Some(at) = self.pin_scene(&start_id) {
                    self.wires[i].set_start(at);
                }
            }
            if end {
                if let Some(end) = end_id {
                    if let Some(at) = self.pin_scene(&end) {
                        self.wires[i].set_end(at);
                    }
                }
            }
        }
    }

    pub fn drop_wires_to_missing_pins(&mut self) {
        let pins: std::collections::HashSet<String> = self
            .items
            .iter()
            .flat_map(|it| it.pins().into_iter().map(|p| p.id))
            .collect();
        self.wires.retain(|w| {
            if w.drawing() {
                return true;
            }
            pins.contains(&w.start_pin) && w.end_pin.as_ref().is_some_and(|e| pins.contains(e))
        });
        self.cleanup_nodes();
    }
}
