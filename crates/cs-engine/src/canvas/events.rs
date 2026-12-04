//! Canvas event dispatch: mouse, keyboard, wheel, pinch-zoom, and cursor management.

use std::mem;

use crate::canvas::drag::{AxisDetentState, Drag, WireEditMode};
use crate::canvas::geom::to_grid as snap_point;
use crate::canvas::scene::{HitTarget, LabelAxisX, LabelAxisY, Part};
use crate::canvas::wire::WireHit;
use crate::canvas::{Canvas, Point, Rect};
use crate::components::{self, ComponentChange};

pub const BUTTON_LEFT: u32 = 1;
pub const BUTTON_RIGHT: u32 = 2;
pub const BUTTON_MIDDLE: u32 = 4;

/// Qt keyboard modifiers.
pub const MOD_SHIFT: u32 = 0x0200_0000;
pub const MOD_CTRL: u32 = 0x0400_0000;
pub const MOD_ALT: u32 = 0x0800_0000;

/// Qt key codes used by the canvas.
pub const KEY_ESCAPE: i32 = 0x0100_0000;
pub const KEY_BACKSPACE: i32 = 0x0100_0003;
pub const KEY_DELETE: i32 = 0x0100_0007;
pub const KEY_SHIFT: i32 = 0x0100_0020;
pub const KEY_CONTROL: i32 = 0x0100_0021;
pub const KEY_META: i32 = 0x0100_0022;
pub const KEY_PLUS: i32 = 0x2b;
pub const KEY_MINUS: i32 = 0x2d;
pub const KEY_0: i32 = 0x30;
pub const KEY_EQUAL: i32 = 0x3d;
pub const KEY_A: i32 = 0x41;
pub const KEY_C: i32 = 0x43;
pub const KEY_L: i32 = 0x4c;
pub const KEY_R: i32 = 0x52;
pub const KEY_V: i32 = 0x56;
pub const KEY_LEFT: i32 = 0x0100_0012;
pub const KEY_UP: i32 = 0x0100_0013;
pub const KEY_RIGHT: i32 = 0x0100_0014;
pub const KEY_DOWN: i32 = 0x0100_0015;
pub const KEY_X: i32 = 0x58;
pub const KEY_Y: i32 = 0x59;
pub const KEY_Z: i32 = 0x5a;

/// Qt `MetaModifier` (Command on macOS).
pub const MOD_META: u32 = 0x1000_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorKind {
    Arrow,
    OpenHand,
    ClosedHand,
    Cross,
    SplitH,
    SplitV,
    SizeAll,
    SizeFDiag,
    SizeBDiag,
    PointingHand,
}

impl CursorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Arrow => "arrow",
            Self::OpenHand => "openhand",
            Self::ClosedHand => "closedhand",
            Self::Cross => "cross",
            Self::SplitH => "splith",
            Self::SplitV => "splitv",
            Self::SizeAll => "sizeall",
            Self::SizeFDiag => "sizefdiag",
            Self::SizeBDiag => "sizebdiag",
            Self::PointingHand => "pointinghand",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Change {
    pub zoom: bool,
    pub center: bool,
    pub viewport: bool,
    pub band: bool,
    /// QML `CircuitCanvas.items` JSON / selection notify. Not pixel invalidation.
    pub items: bool,
    pub wires: bool,
    pub cursor: bool,
    pub sim: bool,
    pub anim: bool,
    pub history: bool,
    pub props: bool,
    /// Lightweight property-value refresh (e.g. during live resize drag):
    /// notifies QML `propsChanged` so docked/floating property editors update
    /// in place without rebuilding device/MCU/subcircuit lists.
    pub prop_values: bool,
    pub open_props: bool,
    pub plots: bool,
    pub settings: bool,
    pub open_scope: bool,
    pub open_la: bool,
    pub open_terminal: bool,
    pub open_serial_mon: Option<(String, String)>,
    pub hovered_pin: bool,
    pub pause_sim: bool,
}

impl Change {
    pub fn merge(&mut self, other: Change) {
        self.zoom |= other.zoom;
        self.center |= other.center;
        self.viewport |= other.viewport;
        self.band |= other.band;
        self.items |= other.items;
        self.wires |= other.wires;
        self.cursor |= other.cursor;
        self.sim |= other.sim;
        self.anim |= other.anim;
        self.history |= other.history;
        self.props |= other.props;
        self.prop_values |= other.prop_values;
        self.open_props |= other.open_props;
        self.plots |= other.plots;
        self.settings |= other.settings;
        self.open_scope |= other.open_scope;
        self.open_la |= other.open_la;
        self.open_terminal |= other.open_terminal;
        if other.open_serial_mon.is_some() {
            self.open_serial_mon = other.open_serial_mon;
        }
        self.hovered_pin |= other.hovered_pin;
        self.pause_sim |= other.pause_sim;
    }

    pub(crate) fn edit() -> Self {
        Self {
            items: true,
            wires: true,
            history: true,
            props: true,
            settings: true,
            ..Self::default()
        }
    }

    /// Map a component mutation onto canvas flags. `history` notifies QML
    /// `CircuitCanvas.modified` (`to_circ1` vs `saved_circ1` remains the bool).
    /// `items` is the QML items JSON model, not DirtySet raster.
    pub fn from_component(cc: &ComponentChange) -> Self {
        Self {
            items: cc.view.rebuilds_qml_item(),
            wires: cc.structural,
            history: cc.undo,
            props: cc.saved && cc.view.rebuilds_qml_item(),
            ..Self::default()
        }
    }

    pub(crate) fn without_qml_model(mut self) -> Self {
        self.items = false;
        self.wires = false;
        self
    }

    pub(crate) fn viewport_all() -> Self {
        Self {
            zoom: true,
            center: true,
            viewport: true,
            ..Self::default()
        }
    }
}

impl Canvas {
    pub fn cmd(mods: u32) -> bool {
        mods & (MOD_CTRL | MOD_META) != 0
    }

    /// Select and drag the part under the cursor. Used for the body and for a
    /// pin stem that is not starting a new wire.
    fn begin_item_press(&mut self, idx: usize, scene: Point, shift: bool, on_body: bool) -> Change {
        let mut c = Change::default();
        let local = self.scene.items()[idx].map_scene(scene);
        let uid = self.scene.items()[idx].id.clone();
        if on_body && !shift && self.scene.items()[idx].kind.hit_interactive(local) {
            self.last_click_interacted = true;
        }
        if !matches!(self.scene.items()[idx].kind, Part::Push(_))
            && self.scene.items_mut()[idx].kind.interact_press(local)
        {
            self.last_click_interacted = true;
            self.dirty_item_now(&uid);
            self.drag = Drag::Interact { index: idx };
            self.merge_sim_raster(&mut c, &uid);
            return c;
        }
        if let Part::Push(_) = &self.scene.items()[idx].kind {
            if !shift {
                self.last_click_interacted = true;
                self.set_push_down(&uid, true);
                self.pressed_push_id = Some(uid.clone());
                self.merge_sim_raster(&mut c, &uid);
            }
        }
        if shift {
            c.items = self.toggle_selected(idx);
        } else if !self.scene.items()[idx].selected {
            c.items = self.select_only(idx);
        }
        let origin = snap_point(scene);
        self.pending = Some(self.snapshot());
        self.drag = Drag::Move {
            last_scene: origin,
            origin,
            index: idx,
            press_pos: scene,
        };
        c.items = true;
        c.wires = true;
        c
    }

    pub fn mouse_press(&mut self, button: u32, item_x: f64, item_y: f64, mods: u32) -> Change {
        let item = Point::new(item_x, item_y);
        let scene = self.viewport.map_to_circuit(item);
        self.last_item = item;
        self.last_scene = scene;
        self.cursor_moved = true;
        self.last_click_interacted = false;
        let target = self.scene.hit_top(scene);
        let shift = mods & MOD_SHIFT != 0;
        let ctrl = mods & MOD_CTRL != 0;
        let alt = mods & MOD_ALT != 0;
        let mut c = Change::default();

        if self.board_layout.is_some() {
            if button == BUTTON_MIDDLE {
                self.drag = Drag::Pan { last_item: item };
                if self.cursor != CursorKind::ClosedHand {
                    self.cursor = CursorKind::ClosedHand;
                    c.cursor = true;
                }
                return c;
            }
            if button == BUTTON_RIGHT {
                let prev_pin = self.hit_pin.take();
                let prev_label = self.hit_label_info.take();
                if let Some(index) = self.hit_board_layout_any(scene) {
                    if !self.scene.items()[index].selected {
                        c.items = self.select_only(index);
                    }
                }
                if self.hit_pin != prev_pin || self.hit_label_info != prev_label {
                    c.items = true;
                }
                return c;
            }
            if button != BUTTON_LEFT {
                return c;
            }
            if let Some(index) = self.hit_board_layout_item(scene) {
                if shift {
                    c.items = self.toggle_selected(index);
                } else if !self.scene.items()[index].selected {
                    c.items = self.select_only(index);
                }
                let origin = snap_point(scene);
                self.pending = Some(self.snapshot());
                self.drag = Drag::Move {
                    last_scene: origin,
                    origin,
                    index,
                    press_pos: scene,
                };
                c.merge(self.set_cursor(CursorKind::ClosedHand));
                c.items = true;
                return c;
            }
            if shift && !ctrl {
                self.drag = Drag::Pan { last_item: item };
                if self.cursor != CursorKind::ClosedHand {
                    self.cursor = CursorKind::ClosedHand;
                    c.cursor = true;
                }
                return c;
            }
            self.banding = true;
            self.band_rect = Rect::new(scene.x, scene.y, 0.0, 0.0);
            self.drag = Drag::Band { origin: scene };
            c.items = self.clear_selection();
            c.band = true;
            return c;
        }

        if self.link_mode.is_some() {
            if button == BUTTON_LEFT {
                match target {
                    Some(HitTarget::Body { index }) | Some(HitTarget::Label { index, .. }) => {
                        let uid = self.scene.items()[index].id.clone();
                        return self.complete_link(&uid);
                    }
                    Some(HitTarget::Pin { pin, .. }) => {
                        return self.complete_link(&pin.item_id);
                    }
                    _ => return self.stop_linking(),
                }
            }
            if button == BUTTON_RIGHT {
                return self.stop_linking();
            }
            if button == BUTTON_MIDDLE {
                self.drag = Drag::Pan { last_item: item };
                if self.cursor != CursorKind::ClosedHand {
                    self.cursor = CursorKind::ClosedHand;
                    c.cursor = true;
                }
            }
            return c;
        }

        if self.scene.drawing() {
            if button == BUTTON_LEFT {
                match &target {
                    Some(HitTarget::Pin { pin, .. }) => {
                        if !pin.unused {
                            let at = self.scene.pin_scene(&pin.id).unwrap_or(scene);
                            if self.close_wire(pin, at, shift) {
                                self.drag = Drag::None;
                                if self.commit_pending() {
                                    c.history = true;
                                }
                                c.wires = true;
                                c.items = true;
                                c.merge(self.refresh_sim());
                                c.merge(self.update_hover(scene, mods));
                            }
                        }
                        return c;
                    }
                    Some(HitTarget::Wire { index, .. }) => {
                        if self.splice_and_close(*index, scene, shift) {
                            self.drag = Drag::None;
                            if self.commit_pending() {
                                c.history = true;
                            }
                            c.wires = true;
                            c.items = true;
                            c.merge(self.refresh_sim());
                            c.merge(self.update_hover(scene, mods));
                            return c;
                        }
                    }
                    Some(_) => return c,
                    None => {}
                }
                // Empty click while drawing: corner is added on release.
                self.drag = Drag::Wire {
                    add_corner_on_release: true,
                };
                c.wires = true;
            }
            return c;
        }

        if button == BUTTON_MIDDLE {
            if let Some(HitTarget::Wire { index, at }) = target {
                let seg = match at {
                    WireHit::Segment(s) => s,
                    WireHit::Corner(v) => v.saturating_sub(1),
                };
                return self.begin_wire_edit(index, WireEditMode::Segment(seg), scene, c);
            }
            self.drag = Drag::Pan { last_item: item };
            if self.cursor != CursorKind::ClosedHand {
                self.cursor = CursorKind::ClosedHand;
                c.cursor = true;
            }
            return c;
        }

        if button == BUTTON_LEFT {
            if let Some((index, corner)) = self.hit_resize_handle(scene) {
                if self.hit_pin.take().is_some() || self.hit_label_info.take().is_some() {
                    c.items = true;
                }
                let (start_pos, start_rect, grab_offset_local, want_cursor) = {
                    let item = &self.scene.items()[index];
                    let spec = item.kind.resize_spec().expect("hit handle has spec");
                    let corner_local = corner.point_on(spec.rect);
                    let press_local = item.map_scene(scene);
                    (
                        item.position(),
                        spec.rect,
                        corner_local.sub(press_local),
                        Self::resize_cursor_for(item, corner),
                    )
                };
                self.pending = Some(self.snapshot());
                self.drag = Drag::Resize {
                    index,
                    corner,
                    start_pos,
                    start_rect,
                    grab_offset_local,
                    changed: false,
                };
                self.set_hovered_resize_handle(Some((index, corner)));
                c.merge(self.set_cursor(want_cursor));
                return c;
            }
        }

        if button == BUTTON_LEFT && shift && !ctrl && target.is_none() {
            self.drag = Drag::Pan { last_item: item };
            if self.cursor != CursorKind::ClosedHand {
                self.cursor = CursorKind::ClosedHand;
                c.cursor = true;
            }
            return c;
        }

        if button == BUTTON_RIGHT {
            let prev_pin = self.hit_pin.take();
            let prev_label = self.hit_label_info.take();
            match target {
                Some(HitTarget::Pin { pin, .. }) => {
                    self.hit_pin = Some((pin.id, pin.item_id));
                }
                Some(HitTarget::Label { index, is_val }) => {
                    let uid = self.scene.items()[index].id.clone();
                    self.hit_label_info = Some((uid, is_val));
                    if !self.scene.items()[index].selected {
                        c.items = self.select_only(index);
                        c.wires = true;
                    }
                }
                Some(HitTarget::Body { index }) => {
                    if !self.scene.items()[index].selected {
                        c.items = self.select_only(index);
                        c.wires = true;
                    }
                }
                Some(HitTarget::Wire { index, .. }) => {
                    c.wires = self.select_only_wire(index);
                    c.items = true;
                }
                None => {}
            }
            if self.hit_pin != prev_pin || self.hit_label_info != prev_label {
                c.items = true;
            }
            return c;
        }

        if self.hit_pin.take().is_some() || self.hit_label_info.take().is_some() {
            c.items = true;
        }

        if button != BUTTON_LEFT {
            return c;
        }

        match target {
            Some(HitTarget::Body { index }) if self.scene.items()[index].is_node() => {
                // The junction dot is the painted target. Alt-click on a free
                // pin starts a branch; otherwise the dot drags every wire on it.
                let it = &self.scene.items()[index];
                if alt {
                    let free_pin = it
                        .pins()
                        .into_iter()
                        .find(|p| !self.scene.pin_connected(&p.id));
                    if let Some(p) = free_pin {
                        let at = self.scene.pin_scene(&p.id).unwrap_or(scene);
                        let snap = self.snapshot();
                        if self.start_wire(&p, at) {
                            self.pending = Some(snap);
                            self.drag = Drag::Wire {
                                add_corner_on_release: false,
                            };
                            c.wires = true;
                            c.items = true;
                            c.merge(self.update_hover(scene, mods));
                            return c;
                        }
                    }
                }
                if shift {
                    c.items = self.toggle_selected(index);
                } else if !self.scene.items()[index].selected {
                    c.items = self.select_only(index);
                }
                let origin = snap_point(scene);
                self.pending = Some(self.snapshot());
                self.drag = Drag::Move {
                    last_scene: origin,
                    origin,
                    index,
                    press_pos: scene,
                };
                c.merge(self.set_cursor(CursorKind::ClosedHand));
                c.items = true;
                c.wires = true;
            }
            Some(HitTarget::Pin { index, pin })
                if !pin.unused && !self.scene.pin_connected(&pin.id) =>
            {
                let at = self.scene.pin_scene(&pin.id).unwrap_or(scene);
                let snap = self.snapshot();
                if self.start_wire(&pin, at) {
                    self.pending = Some(snap);
                    self.drag = Drag::Wire {
                        add_corner_on_release: false,
                    };
                    c.wires = true;
                    c.items = true;
                    c.merge(self.update_hover(scene, mods));
                    return c;
                }
                return self.begin_item_press(index, scene, shift, false);
            }
            Some(HitTarget::Pin { index, .. }) => {
                return self.begin_item_press(index, scene, shift, false);
            }
            Some(HitTarget::Body { index }) => {
                return self.begin_item_press(index, scene, shift, true);
            }
            Some(HitTarget::Label { index, is_val }) => {
                let item = &self.scene.items()[index];
                let (lx, ly) = if is_val {
                    item.val_pos()
                } else {
                    item.label_pos()
                };
                let start_pos = Point::new(lx, ly);
                let start_custom = if is_val {
                    item.custom_val_pos
                } else {
                    item.custom_label_pos
                };
                let axes = item.label_detent_axes(is_val);
                let init_x = [
                    (LabelAxisX::Center, axes.x_center),
                    (LabelAxisX::LeftMargin, axes.x_left_margin),
                    (LabelAxisX::RightMargin, axes.x_right_margin),
                ]
                .into_iter()
                .find(|(_, v)| (start_pos.x - *v).abs() <= 1.0)
                .map(|(k, _)| k);
                let init_y = [
                    (LabelAxisY::Center, axes.y_center),
                    (LabelAxisY::TopMargin, axes.y_top_margin),
                    (LabelAxisY::BottomMargin, axes.y_bottom_margin),
                ]
                .into_iter()
                .find(|(_, v)| (start_pos.y - *v).abs() <= 1.0)
                .map(|(k, _)| k);
                self.pending = Some(self.snapshot());
                self.drag = Drag::MoveLabel {
                    index,
                    is_val,
                    origin: scene,
                    start_pos,
                    start_custom,
                    last_scene: scene,
                    x_detent: AxisDetentState {
                        locked: init_x,
                        suppressed: None,
                        last_raw: Some(start_pos.x),
                    },
                    y_detent: AxisDetentState {
                        locked: init_y,
                        suppressed: None,
                        last_raw: Some(start_pos.y),
                    },
                };
                c.merge(self.set_cursor(CursorKind::ClosedHand));
                c.items = true;
            }
            Some(HitTarget::Wire { index, at }) => {
                if alt {
                    self.pending = Some(self.snapshot());
                    if self.splice_and_start(index, scene) {
                        self.drag = Drag::Wire {
                            add_corner_on_release: false,
                        };
                        c.wires = true;
                        c.items = true;
                        c.merge(self.update_hover(scene, mods));
                        return c;
                    }
                    self.pending = None;
                }
                if shift {
                    c.wires = self.toggle_wire_selected(index);
                    return c;
                } else if !self.scene.wires()[index].selected {
                    c.wires = self.select_only_wire(index);
                    c.items = true;
                }
                let group = self.scene.wires()[index].selected && self.scene.selected_count() > 1;
                let mode = if group {
                    WireEditMode::Group
                } else {
                    match at {
                        WireHit::Segment(s) => WireEditMode::Segment(s),
                        WireHit::Corner(v) => WireEditMode::Corner(v),
                    }
                };
                return self.begin_wire_edit(index, mode, scene, c);
            }
            None => {
                self.banding = true;
                self.band_rect = Rect::new(scene.x, scene.y, 0.0, 0.0);
                self.drag = Drag::Band { origin: scene };
                c.items = self.clear_selection();
                c.wires = c.items;
                c.band = true;
            }
        }
        c
    }

    pub fn mouse_move(&mut self, item_x: f64, item_y: f64, _buttons: u32, mods: u32) -> Change {
        let item = Point::new(item_x, item_y);
        let scene = self.viewport.map_to_circuit(item);
        self.last_item = item;
        self.last_scene = scene;
        self.cursor_moved = true;
        let mut c = Change::default();

        match self.drag {
            Drag::Pan { last_item } => {
                let delta = item.sub(last_item);
                let z = self.viewport.zoom();
                if z != 0.0 {
                    let cur = self.viewport.center();
                    let ch = self.set_center(cur.x - delta.x / z, cur.y - delta.y / z);
                    c.merge(ch);
                }
                self.drag = Drag::Pan { last_item: item };
            }
            Drag::Band { origin } => {
                self.band_rect =
                    Rect::new(origin.x, origin.y, scene.x - origin.x, scene.y - origin.y);
                c.items = self.select_intersecting(self.band_rect);
                c.wires = c.items;
                c.band = true;
            }
            Drag::Move {
                last_scene,
                origin,
                index,
                press_pos,
            } => {
                let now = snap_point(scene);
                let dx = now.x - last_scene.x;
                let dy = now.y - last_scene.y;
                if self.move_selected(dx, dy) {
                    if let Some(uid) = self.pressed_push_id.take() {
                        self.set_push_down(&uid, false);
                        self.merge_sim_raster(&mut c, &uid);
                    }
                    self.drag = Drag::Move {
                        last_scene: now,
                        origin,
                        index,
                        press_pos,
                    };
                }
            }
            Drag::MoveLabel {
                index,
                is_val,
                origin,
                start_pos,
                start_custom,
                last_scene: _,
                mut x_detent,
                mut y_detent,
            } => {
                let _ = self.nudge_item_label(
                    index,
                    is_val,
                    origin,
                    start_pos,
                    scene,
                    &mut x_detent,
                    &mut y_detent,
                );
                self.drag = Drag::MoveLabel {
                    index,
                    is_val,
                    origin,
                    start_pos,
                    start_custom,
                    last_scene: scene,
                    x_detent,
                    y_detent,
                };
            }
            Drag::Wire { .. } => {
                let shift = mods & MOD_SHIFT != 0;
                if self.route_draft(scene, shift) {
                    c.wires = true;
                }
                c.merge(self.update_hover(scene, mods));
            }
            Drag::WireEdit {
                last_scene,
                origin,
                wire,
                mut mode,
            } => {
                let now = snap_point(scene);
                let dx = now.x - last_scene.x;
                let dy = now.y - last_scene.y;
                if dx != 0.0 || dy != 0.0 {
                    let delta = Point::new(dx, dy);
                    let free = mods & MOD_SHIFT != 0;
                    match mode {
                        WireEditMode::Group => {
                            self.move_selected(dx, dy);
                        }
                        WireEditMode::Segment(seg) => {
                            if let Some(outcome) =
                                self.drag_wire_segment_at(wire, seg, delta, last_scene, free)
                            {
                                mode = match outcome {
                                    WireHit::Segment(new_seg) => WireEditMode::Segment(new_seg),
                                    WireHit::Corner(new_v) => WireEditMode::Corner(new_v),
                                };
                                c.wires = true;
                            }
                        }
                        WireEditMode::Corner(v) => {
                            if let Some(new_v) = self.drag_wire_corner(wire, v, delta, free) {
                                mode = WireEditMode::Corner(new_v);
                                c.wires = true;
                            }
                        }
                    }
                    self.drag = Drag::WireEdit {
                        last_scene: now,
                        origin,
                        wire,
                        mode,
                    };
                }
            }
            Drag::Interact { index } => {
                if let Some(item) = self.scene.items_mut().get_mut(index) {
                    let local = item.map_scene(scene);
                    let uid = item.id.clone();
                    if item.kind.interact_move(local) {
                        self.dirty_item_now(&uid);
                        self.merge_sim_raster(&mut c, &uid);
                    }
                }
            }
            Drag::Resize { .. } => {
                if self.apply_resize_drag(scene, mods) {
                    c.prop_values = true;
                }
            }
            Drag::None => {
                c.merge(self.update_hover(scene, mods));
            }
        }
        c
    }

    pub fn mouse_release(&mut self, button: u32, item_x: f64, item_y: f64, mods: u32) -> Change {
        let item = Point::new(item_x, item_y);
        self.last_item = item;
        self.last_scene = self.viewport.map_to_circuit(item);
        self.cursor_moved = true;
        let mut c = Change::default();
        match self.drag {
            Drag::Pan { .. } => {
                c.merge(self.update_hover(self.last_scene, mods));
            }
            Drag::Band { .. } => {
                self.banding = false;
                self.band_rect = Rect::default();
                c.band = true;
                self.drag = Drag::None;
            }
            Drag::Wire {
                add_corner_on_release,
            } => {
                // C++ `incActLine` on empty-canvas left-release while a wire is being drawn.
                if self.scene.drawing() {
                    if button == BUTTON_LEFT && add_corner_on_release {
                        self.inc_draft_corner();
                        c.wires = true;
                    }
                    self.drag = Drag::Wire {
                        add_corner_on_release: false,
                    };
                    return c;
                }
                self.drag = Drag::None;
            }
            Drag::WireEdit {
                last_scene,
                origin,
                wire,
                mode,
            } => {
                match mode {
                    WireEditMode::Group => self.finish_selected_wires(),
                    _ => {
                        self.finish_wire_drag(wire);
                    }
                }
                c.wires = true;
                c.items = true;
                if last_scene == origin {
                    self.pending = None;
                } else if self.commit_pending() {
                    c.history = true;
                }
                self.drag = Drag::None;
                c.merge(self.update_hover(self.last_scene, mods));
            }
            Drag::Interact { index } => {
                self.last_click_interacted = true;
                if let Some(item) = self.scene.items_mut().get_mut(index) {
                    let local = item.map_scene(self.last_scene);
                    let uid = item.id.clone();
                    if item.kind.interact_release(local) {
                        self.dirty_item_now(&uid);
                        self.merge_sim_raster(&mut c, &uid);
                    }
                }
                self.drag = Drag::None;
                c.merge(self.set_cursor(CursorKind::Arrow));
                c.merge(self.update_hover(self.last_scene, mods));
            }
            Drag::Move {
                last_scene,
                origin,
                index,
                press_pos,
            } => {
                if let Some(uid) = self.pressed_push_id.take() {
                    self.last_click_interacted = true;
                    self.set_push_down(&uid, false);
                    self.merge_sim_raster(&mut c, &uid);
                }
                if self.board_layout.is_some() {
                    if last_scene != origin {
                        if self.commit_pending() {
                            c.history = true;
                        }
                        self.dirty.mark_full();
                        c.items = true;
                    } else {
                        self.pending = None;
                    }
                    self.drag = Drag::None;
                    c.merge(self.set_cursor(CursorKind::Arrow));
                    c.merge(self.update_hover(self.last_scene, mods));
                    return c;
                }
                if last_scene == origin {
                    if let Some(id) = self.toggle_switch_at(index, press_pos) {
                        self.last_click_interacted = true;
                        let ui_only =
                            self.scene
                                .item_by_id(&id)
                                .is_some_and(|item| match &item.kind {
                                    Part::SerialPort(_) => {
                                        let title = format!("{id}-Serial");
                                        let mon_id = format!("{id}:Serial");
                                        c.open_serial_mon = Some((mon_id, title));
                                        true
                                    }
                                    Part::SerialTerm(_) => {
                                        c.open_terminal = true;
                                        true
                                    }
                                    _ => false,
                                });
                        if ui_only {
                            self.pending = None;
                        } else {
                            if self.commit_pending() {
                                c.history = true;
                            }
                            c.items = true;
                            if self.prop_uid.as_deref() == Some(&id)
                                || self.open_prop_uids.iter().any(|uid| uid == &id)
                            {
                                c.props = true;
                            }
                            c.merge(self.refresh_sim_component(&id));
                        }
                    } else {
                        self.pending = None;
                    }
                } else {
                    self.sync_wires_for_selected();
                    self.finish_selected_wires();
                    if self.commit_pending() {
                        c.history = true;
                    }
                    c.wires = true;
                    c.items = true;
                }
                self.drag = Drag::None;
                c.merge(self.set_cursor(CursorKind::Arrow));
                c.merge(self.update_hover(self.last_scene, mods));
            }
            Drag::MoveLabel {
                index,
                is_val,
                start_pos,
                start_custom,
                x_detent,
                y_detent,
                ..
            } => {
                let mut changed = false;
                if let Some(item) = self.scene.items().get(index) {
                    let uid = item.id.clone();
                    let (cur_x, cur_y) = if is_val {
                        item.val_pos()
                    } else {
                        item.label_pos()
                    };
                    let cur_custom = if is_val {
                        item.custom_val_pos
                    } else {
                        item.custom_label_pos
                    };
                    changed = cur_custom != start_custom
                        || (cur_x - start_pos.x).abs() > 1e-6
                        || (cur_y - start_pos.y).abs() > 1e-6;
                    if x_detent.locked.is_some() || y_detent.locked.is_some() {
                        self.dirty_item_now(&uid);
                    }
                }
                if changed {
                    if self.commit_pending() {
                        c.history = true;
                    }
                    c.items = true;
                } else {
                    self.pending = None;
                }
                self.drag = Drag::None;
                c.merge(self.set_cursor(CursorKind::Arrow));
                c.merge(self.update_hover(self.last_scene, mods));
            }
            Drag::Resize { index, changed, .. } => {
                c.merge(self.finish_resize_drag(index, changed));
                self.drag = Drag::None;
                c.merge(self.update_hover(self.last_scene, mods));
            }
            Drag::None => {
                self.drag = Drag::None;
            }
        }
        if let Some(uid) = self.pressed_push_id.take() {
            self.set_push_down(&uid, false);
            self.merge_sim_raster(&mut c, &uid);
        }
        if !matches!(self.drag, Drag::Wire { .. }) {
            self.drag = Drag::None;
        }
        c
    }

    pub fn mouse_cancel(&mut self) -> Change {
        let mut c = Change::default();
        if let Some(uid) = self.pressed_push_id.take() {
            self.set_push_down(&uid, false);
            self.merge_sim_raster(&mut c, &uid);
        }
        match self.drag {
            Drag::Pan { .. } => {
                c.merge(self.set_cursor(CursorKind::Arrow));
            }
            Drag::Band { .. } => {
                self.banding = false;
                self.band_rect = Rect::default();
                c.band = true;
            }
            Drag::Wire { .. } => {
                self.pending = None;
                if self.cancel_wire() {
                    c.wires = true;
                    c.items = true;
                }
            }
            Drag::WireEdit { wire, mode, .. } => {
                match mode {
                    WireEditMode::Group => self.finish_selected_wires(),
                    _ => {
                        self.finish_wire_drag(wire);
                    }
                }
                c.wires = true;
            }
            Drag::MoveLabel {
                index,
                x_detent,
                y_detent,
                ..
            } => {
                if x_detent.locked.is_some() || y_detent.locked.is_some() {
                    if let Some(item) = self.scene.items().get(index) {
                        let uid = item.id.clone();
                        self.dirty_item_now(&uid);
                    }
                }
            }
            Drag::Interact { index } => {
                if let Some(item) = self.scene.items_mut().get_mut(index) {
                    let uid = item.id.clone();
                    if item.kind.interact_cancel() {
                        self.dirty_item_now(&uid);
                        self.merge_sim_raster(&mut c, &uid);
                    }
                }
            }
            Drag::Resize { index, changed, .. } => {
                c.merge(self.finish_resize_drag(index, changed));
            }
            _ => {}
        }
        self.drag = Drag::None;
        self.set_hovered_resize_handle(None);
        if self.hovered_pin.take().is_some() {
            c.hovered_pin = true;
        }
        c.merge(self.set_cursor(CursorKind::Arrow));
        c
    }

    /// C++ `wheelEvent`: Ctrl/Cmd zooms (`2^(angleDelta.y/700)`); else pan by
    /// pixelDelta, or `angleDelta/120*24` when pixelDelta is null.
    pub fn wheel(
        &mut self,
        pixel_dx: f64,
        pixel_dy: f64,
        angle_dx: f64,
        angle_dy: f64,
        item_x: f64,
        item_y: f64,
        mods: u32,
    ) -> Change {
        if item_x != 0.0 || item_y != 0.0 {
            self.last_item = Point::new(item_x, item_y);
            self.cursor_moved = true;
        }
        if Self::cmd(mods) {
            let factor = 2f64.powf(angle_dy / 700.0);
            return self.zoom_by(factor, self.last_item);
        }
        let scene = self.viewport.map_to_circuit(self.last_item);
        let delta = if angle_dy.abs() > 0.0 || angle_dx.abs() > 0.0 {
            if angle_dy.abs() >= angle_dx.abs() {
                angle_dy
            } else {
                angle_dx
            }
        } else if pixel_dy.abs() >= pixel_dx.abs() {
            pixel_dy
        } else {
            pixel_dx
        };
        if let Some(id) = self.wheel_component_at(scene, delta) {
            let (val, text, wiper) = if let Some(item) = self.scene.item_by_id(&id) {
                (item.source_value(), item.val_label_text(), item.wiper())
            } else {
                (0.0, String::new(), 0.0)
            };
            self.last_wheel_item = Some((id.clone(), val, text, wiper));
            return self.finish_component_change(ComponentChange::continuous(&id));
        }
        let (dx, dy) = if pixel_dx == 0.0 && pixel_dy == 0.0 {
            (angle_dx / 120.0 * 24.0, angle_dy / 120.0 * 24.0)
        } else {
            (pixel_dx, pixel_dy)
        };
        let z = self.viewport.zoom();
        if z == 0.0 {
            return Change::default();
        }
        let cur = self.viewport.center();
        self.set_center(cur.x - dx / z, cur.y - dy / z)
    }

    pub fn pinch_zoom(&mut self, factor: f64, item_x: f64, item_y: f64) -> Change {
        if item_x != 0.0 || item_y != 0.0 {
            self.last_item = Point::new(item_x, item_y);
            self.cursor_moved = true;
        }
        self.zoom_by(factor, self.last_item)
    }

    pub fn owns_key_shortcut(&self, key: i32, mods: u32, text: &str) -> bool {
        if self.board_layout.is_some() || self.link_mode.is_some() {
            return false;
        }
        let Some(ch) = shortcut_char(key, mods, text) else {
            return false;
        };
        self.scene
            .items()
            .iter()
            .any(|it| it.kind.owns_key_shortcut(ch))
    }

    /// Whether the canvas is in a neutral state where a bare single-key
    /// component insertion shortcut may fire (no modal mode, wire drawing, or
    /// active drag, and no interactive component on the canvas owns the key).
    pub fn can_insert_by_key(&self, key: i32, mods: u32, text: &str) -> bool {
        self.board_layout.is_none()
            && self.link_mode.is_none()
            && !self.scene.drawing()
            && matches!(self.drag, Drag::None)
            && !self.owns_key_shortcut(key, mods, text)
    }

    pub fn key_press(&mut self, key: i32, mods: u32) -> Change {
        self.key_press_with_text(key, mods, "", false)
    }

    pub fn key_press_with_text(
        &mut self,
        key: i32,
        mods: u32,
        text: &str,
        auto_repeat: bool,
    ) -> Change {
        let cmd = Self::cmd(mods);
        let shift = mods & MOD_SHIFT != 0;
        if cmd && key == KEY_A {
            return self.select_all();
        }
        if cmd && key == KEY_Z {
            return if shift { self.redo() } else { self.undo() };
        }
        if cmd && key == KEY_Y {
            return self.redo();
        }
        if cmd && key == KEY_C {
            self.copy_selection();
            return Change {
                history: true,
                ..Change::default()
            };
        }
        if cmd && key == KEY_X {
            return self.cut_selection();
        }
        if cmd && key == KEY_V {
            return self.paste_at_cursor();
        }
        if !cmd
            && (key == KEY_LEFT
                || key == KEY_DOWN
                || key == KEY_MINUS
                || key == KEY_RIGHT
                || key == KEY_UP
                || key == KEY_PLUS
                || key == KEY_EQUAL)
        {
            let increase = key == KEY_RIGHT || key == KEY_UP || key == KEY_PLUS || key == KEY_EQUAL;
            if let Some(idx) = self
                .scene
                .items()
                .iter()
                .position(|it| it.selected && matches!(it.kind, Part::Potentiometer(_)))
            {
                let id = self.scene.items()[idx].id.clone();
                let uid_s = id.clone();
                let c = self.apply_component_edit(ComponentChange::continuous(&id), |scene| {
                    let Some(it) = scene.item_by_id_mut(&uid_s) else {
                        return false;
                    };
                    let Part::Potentiometer(pot) = &mut it.kind else {
                        return false;
                    };
                    let step = (pot.dial.step / 100.0).clamp(0.01, 1.0);
                    let delta = if increase { step } else { -step };
                    pot.wiper = ((pot.wiper + delta) * 100.0).round() / 100.0;
                    pot.wiper = pot.wiper.clamp(0.0, 1.0);
                    true
                });
                if let Some(item) = self.scene.item_by_id(&id) {
                    self.last_wheel_item =
                        Some((id, item.source_value(), item.val_label_text(), item.wiper()));
                }
                return c;
            }
        }
        if !auto_repeat
            && matches!(key, KEY_SHIFT | KEY_CONTROL | KEY_META)
            && matches!(self.drag, Drag::Resize { .. })
        {
            return Change {
                prop_values: self.apply_resize_drag(self.last_scene, mods),
                ..Change::default()
            };
        }
        if key == KEY_SHIFT && !auto_repeat && self.scene.drawing() {
            if self.route_draft(self.last_scene, true) {
                return Change {
                    wires: true,
                    ..Change::default()
                };
            }
            return Change::default();
        }
        if key == KEY_ESCAPE {
            if matches!(self.drag, Drag::Resize { .. }) {
                return self.revert_resize_drag();
            }
            if self.board_layout.is_some() {
                return self.exit_board_layout();
            }
            if self.link_mode.is_some() {
                return self.stop_linking();
            }
            if self.scene.drawing() {
                self.pending = None;
                let cancelled = self.cancel_wire();
                let mut c = Change {
                    wires: cancelled,
                    items: true,
                    ..Change::default()
                };
                self.drag = Drag::None;
                c.merge(self.update_hover(self.last_scene, 0));
                return c;
            }
            return Change {
                items: self.clear_selection(),
                wires: true,
                ..Change::default()
            };
        }
        if key == KEY_DELETE || key == KEY_BACKSPACE {
            return self.delete_selected();
        }
        if !auto_repeat && self.board_layout.is_none() && self.link_mode.is_none() {
            if let Some(ch) = shortcut_char(key, mods, text) {
                return self.dispatch_component_key_press(key, ch);
            }
        }
        Change::default()
    }

    pub fn key_release(&mut self, key: i32, mods: u32, text: &str, auto_repeat: bool) -> Change {
        if auto_repeat {
            return Change::default();
        }
        if matches!(key, KEY_SHIFT | KEY_CONTROL | KEY_META)
            && matches!(self.drag, Drag::Resize { .. })
        {
            return Change {
                prop_values: self.apply_resize_drag(self.last_scene, mods),
                ..Change::default()
            };
        }
        if key == KEY_SHIFT && self.scene.drawing() {
            if self.route_draft(self.last_scene, false) {
                return Change {
                    wires: true,
                    ..Change::default()
                };
            }
            return Change::default();
        }
        let resolved = shortcut_char(key, mods, text);
        let mut chars_to_release: Vec<char> = Vec::new();
        let mut i = 0;
        while i < self.held_shortcut_keys.len() {
            let (held_code, held_ch) = self.held_shortcut_keys[i];
            let matches = held_code == key
                || resolved.is_some_and(|c| components::key_char_matches(held_ch, c));
            if matches {
                self.held_shortcut_keys.remove(i);
                if !chars_to_release.contains(&held_ch) {
                    chars_to_release.push(held_ch);
                }
            } else {
                i += 1;
            }
        }
        if let Some(ch) = resolved {
            if !chars_to_release
                .iter()
                .any(|&c| components::key_char_matches(c, ch))
            {
                chars_to_release.push(ch);
            }
        }
        let mut c = Change::default();
        for ch in chars_to_release {
            c.merge(self.dispatch_component_key_release(ch));
        }
        c
    }

    pub fn release_all_keys(&mut self) -> Change {
        let held = mem::take(&mut self.held_shortcut_keys);
        let mut c = Change::default();
        for (_, ch) in held {
            c.merge(self.dispatch_component_key_release(ch));
        }
        c
    }

    fn dispatch_component_key_press(&mut self, key: i32, ch: char) -> Change {
        let any_owns = self
            .scene
            .items()
            .iter()
            .any(|it| it.kind.owns_key_shortcut(ch));
        if !any_owns {
            return Change::default();
        }
        if !self
            .held_shortcut_keys
            .iter()
            .any(|&(k, c_h)| k == key && c_h == ch)
        {
            self.held_shortcut_keys.push((key, ch));
        }
        let before = self.snapshot();
        let mut specs: Vec<ComponentChange> = Vec::new();
        for it in self.scene.items_mut() {
            if let Some(spec) = it.kind.interact_key_press(ch) {
                specs.push(spec.with_uid(&it.id));
            }
        }
        if specs.is_empty() {
            return Change::default();
        }
        let needs_undo = specs.iter().any(|s| s.undo);
        if needs_undo && before.circ1 != self.scene.to_circ1() {
            self.history.undo.push(before);
            let cap = self.max_undo();
            while self.history.undo.len() > cap {
                self.history.undo.remove(0);
            }
            self.history.redo.clear();
        }
        let mut c = Change::default();
        for spec in specs {
            c.merge(self.finish_component_change(spec));
        }
        c
    }

    fn dispatch_component_key_release(&mut self, ch: char) -> Change {
        let mut specs: Vec<ComponentChange> = Vec::new();
        for it in self.scene.items_mut() {
            if let Some(spec) = it.kind.interact_key_release(ch) {
                specs.push(spec.with_uid(&it.id));
            }
        }
        let mut c = Change::default();
        for spec in specs {
            c.merge(self.finish_component_change(spec));
        }
        c
    }

    pub fn mouse_double_click(
        &mut self,
        button: u32,
        item_x: f64,
        item_y: f64,
        _mods: u32,
    ) -> Change {
        let item = Point::new(item_x, item_y);
        let scene = self.viewport.map_to_circuit(item);
        self.last_item = item;
        self.last_scene = scene;
        self.cursor_moved = true;
        if button != BUTTON_LEFT {
            return Change::default();
        }
        let idx = match self.scene.hit_top(scene) {
            Some(HitTarget::Body { index }) => {
                let it = &self.scene.items()[index];
                if it.kind.hit_interactive(it.map_scene(scene)) {
                    return Change::default();
                }
                Some(index)
            }
            Some(HitTarget::Label { index, .. } | HitTarget::Pin { index, .. }) => Some(index),
            _ => None,
        };
        if let Some(idx) = idx {
            let it = &self.scene.items()[idx];
            if matches!(it.kind, Part::Oscope(_)) {
                return Change {
                    open_scope: true,
                    ..Change::default()
                };
            } else if matches!(it.kind, Part::LogicAnalyzer(_)) {
                return Change {
                    open_la: true,
                    ..Change::default()
                };
            }
            let id = it.id.clone();
            return self.open_properties(&id);
        }
        Change::default()
    }

    pub(crate) fn set_cursor(&mut self, want: CursorKind) -> Change {
        if self.cursor == want {
            return Change::default();
        }
        self.cursor = want;
        Change {
            cursor: true,
            ..Change::default()
        }
    }

    pub(crate) fn update_hover(&mut self, scene: Point, mods: u32) -> Change {
        if self.board_layout.is_some() {
            let mut c = Change::default();
            self.set_hovered_resize_handle(None);
            if self.hovered_pin.take().is_some() {
                c.hovered_pin = true;
            }
            let want = if self.hit_board_layout_item(scene).is_some() {
                CursorKind::OpenHand
            } else {
                CursorKind::Arrow
            };
            c.merge(self.set_cursor(want));
            return c;
        }
        let mut c = Change::default();
        if self.link_mode.is_none() && !self.scene.drawing() {
            if let Some((index, corner)) = self.hit_resize_handle(scene) {
                self.set_hovered_resize_handle(Some((index, corner)));
                if self.hovered_pin.take().is_some() {
                    c.hovered_pin = true;
                }
                let want = Self::resize_cursor_for(&self.scene.items()[index], corner);
                c.merge(self.set_cursor(want));
                return c;
            }
        }
        self.set_hovered_resize_handle(None);
        let alt = mods & MOD_ALT != 0;
        let target = self.scene.hit_top(scene);
        let node_index = match &target {
            Some(HitTarget::Body { index }) if self.scene.items()[*index].is_node() => Some(*index),
            _ => None,
        };
        // The junction dot is the painted target. Its free pin is only a branch
        // affordance while Alt is held, and it belongs to this node.
        let node_pin = node_index.and_then(|index| {
            self.scene.items()[index]
                .pins()
                .into_iter()
                .find(|p| !self.scene.pin_connected(&p.id))
        });
        let id = match &target {
            Some(HitTarget::Pin { pin, .. }) => Some(pin.id.clone()),
            _ if alt => node_pin.as_ref().map(|p| p.id.clone()),
            _ => None,
        };
        if self.hovered_pin != id {
            self.hovered_pin = id;
            c.hovered_pin = true;
        }
        let want = if let Some(mode) = &self.link_mode {
            let hovered_uid = match &target {
                Some(HitTarget::Body { index }) | Some(HitTarget::Label { index, .. }) => {
                    self.scene.items().get(*index).map(|it| it.id.as_str())
                }
                Some(HitTarget::Pin { pin, .. }) => Some(pin.item_id.as_str()),
                _ => None,
            };
            let is_valid_target = hovered_uid.is_some_and(|uid| {
                uid != mode.source_uid()
                    && self.scene.item_by_id(uid).is_some_and(|it| {
                        !it.is_node()
                            && !(matches!(mode, crate::canvas::LinkMode::Exposed(_))
                                && matches!(it.kind, Part::SubPackage(_)))
                    })
            });
            if is_valid_target {
                CursorKind::PointingHand
            } else {
                CursorKind::Cross
            }
        } else if self.scene.drawing() {
            CursorKind::Cross
        } else {
            match target {
                Some(HitTarget::Body { .. }) if node_index.is_some() => {
                    if alt && node_pin.as_ref().is_some_and(|p| !p.unused) {
                        CursorKind::Cross
                    } else {
                        CursorKind::OpenHand
                    }
                }
                Some(HitTarget::Label { .. }) => CursorKind::OpenHand,
                Some(HitTarget::Body { index }) => {
                    let it = &self.scene.items()[index];
                    if it.kind.hit_interactive(it.map_scene(scene)) {
                        CursorKind::PointingHand
                    } else {
                        CursorKind::Arrow
                    }
                }
                Some(HitTarget::Pin { pin, .. }) => {
                    if !pin.unused && !self.scene.pin_connected(&pin.id) {
                        CursorKind::Cross
                    } else {
                        CursorKind::Arrow
                    }
                }
                Some(HitTarget::Wire { index, at }) => {
                    if alt {
                        CursorKind::Cross
                    } else {
                        match at {
                            WireHit::Corner(_) => CursorKind::SizeAll,
                            WireHit::Segment(seg) => {
                                let w = &self.scene.wires()[index];
                                if w.segment_is_horizontal(seg) {
                                    CursorKind::SplitV
                                } else if w.segment_is_vertical(seg) {
                                    CursorKind::SplitH
                                } else {
                                    CursorKind::SizeAll
                                }
                            }
                        }
                    }
                }
                None => CursorKind::Arrow,
            }
        };
        c.merge(self.set_cursor(want));
        c
    }
}

fn shortcut_char(key: i32, mods: u32, text: &str) -> Option<char> {
    if mods & (MOD_CTRL | MOD_ALT | MOD_META) != 0 {
        return None;
    }
    if let Some(ch) = text.chars().find(|c| !c.is_control()) {
        return Some(ch);
    }
    u32::try_from(key)
        .ok()
        .and_then(char::from_u32)
        .filter(|c| !c.is_control())
}
