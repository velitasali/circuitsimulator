//! Canvas selection clipboard, cut/copy/paste, and geometric transformations.

use crate::canvas::board_layout;
use crate::canvas::events::Change;
use crate::canvas::geom::to_grid as snap_point;
use crate::canvas::{Canvas, Point};
use crate::components::ComponentChange;

impl Canvas {
    pub fn copy_selection(&mut self) -> bool {
        let Some(src) = self.scene.selection_to_circ1() else {
            return false;
        };
        let origin = {
            let r = self.scene.selected_rect();
            if r.is_null() {
                self.last_scene()
            } else {
                r.center()
            }
        };
        self.clipboard = Some((src, snap_point(origin)));
        true
    }

    pub fn paste_at_cursor(&mut self) -> Change {
        self.paste_at(self.last_scene())
    }

    pub fn paste_at(&mut self, at: Point) -> Change {
        if self.board_layout.is_some() {
            return Change::default();
        }
        let Some((src, origin)) = self.clipboard.clone() else {
            return Change::default();
        };
        let delta = snap_point(at).sub(origin);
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
        self.push_undo();
        match self.scene.paste_circ1_with(&src, delta, &self.search()) {
            Ok(true) => {
                for id in &prev_items {
                    self.dirty_item_now(id);
                }
                for id in &prev_wires {
                    self.dirty_wire_now(id);
                }
                self.dirty_selected_now();
                let mut c = Change::edit();
                c.merge(self.refresh_sim());
                c
            }
            _ => {
                self.history.undo.pop();
                Change::default()
            }
        }
    }

    pub fn cut_selection(&mut self) -> Change {
        if self.board_layout.is_some() || !self.scene.any_selected() {
            return Change::default();
        }
        self.copy_selection();
        self.push_undo();
        let mut c = Change::edit();
        c.items = self.drop_selected_visuals();
        if let Some(mode) = &self.link_mode {
            if self.scene.item_by_id(mode.source_uid()).is_none() {
                self.link_mode = None;
            }
        }
        c.wires = true;
        if self.prune_wire_scopes() {
            c.plots = true;
        }
        c.merge(self.refresh_sim());
        c.merge(self.refresh_props());
        c
    }

    pub fn delete_selected(&mut self) -> Change {
        if self.board_layout.is_some() || !self.scene.any_selected() {
            return Change::default();
        }
        self.push_undo();
        let mut c = Change::edit();
        c.items = self.drop_selected_visuals();
        if let Some(mode) = &self.link_mode {
            if self.scene.item_by_id(mode.source_uid()).is_none() {
                self.link_mode = None;
            }
        }
        c.wires = true;
        if self.prune_wire_scopes() {
            c.plots = true;
        }
        c.merge(self.refresh_sim());
        c.merge(self.refresh_props());
        c
    }

    pub fn select_all(&mut self) -> Change {
        if let Some(pkg_uid) = self.board_layout.as_ref().map(|s| s.pkg_uid.clone()) {
            self.dirty_selected_now();
            let mut changed = false;
            for it in self.scene.items_mut() {
                let want = it.id != pkg_uid && board_layout::is_boardable_part(&it.kind);
                if it.selected != want {
                    it.selected = want;
                    changed = true;
                }
            }
            if changed {
                self.dirty_selected_now();
            }
            return Change {
                items: changed,
                wires: false,
                history: false,
                ..Change::default()
            };
        }
        self.dirty_selected_now();
        let changed = self.scene.select_all();
        if changed {
            self.dirty_selected_now();
        }
        Change {
            items: changed,
            wires: changed,
            history: false,
            ..Change::default()
        }
    }

    pub fn rotate_cw(&mut self) -> Change {
        self.rotate_selected(90.0)
    }

    pub fn rotate_ccw(&mut self) -> Change {
        self.rotate_selected(-90.0)
    }

    pub fn rotate_selected(&mut self, degrees: f64) -> Change {
        if !self.scene.items().iter().any(|it| it.selected) {
            return Change::default();
        }
        self.push_undo();
        if let Some(pkg_uid) = self.board_layout.as_ref().map(|s| s.pkg_uid.clone()) {
            self.dirty_selected_now();
            let mut changed = false;
            for it in self.scene.items_mut() {
                if it.selected && it.id != pkg_uid && board_layout::is_boardable_part(&it.kind) {
                    it.rotation += degrees * it.hflip as f64 * it.vflip as f64;
                    changed = true;
                }
            }
            if !changed {
                self.history.undo.pop();
                return Change::default();
            }
            self.dirty_selected_now();
            return Change::edit();
        }
        self.dirty_move_footprint();
        if !self.scene.rotate_selected(degrees) {
            self.history.undo.pop();
            return Change::default();
        }
        self.dirty_move_footprint();
        Change::edit()
    }

    pub fn flip_h(&mut self) -> Change {
        if !self.scene.items().iter().any(|it| it.selected) {
            return Change::default();
        }
        self.push_undo();
        if let Some(pkg_uid) = self.board_layout.as_ref().map(|s| s.pkg_uid.clone()) {
            self.dirty_selected_now();
            let mut changed = false;
            for it in self.scene.items_mut() {
                if it.selected && it.id != pkg_uid && board_layout::is_boardable_part(&it.kind) {
                    it.hflip = -it.hflip;
                    changed = true;
                }
            }
            if !changed {
                self.history.undo.pop();
                return Change::default();
            }
            self.dirty_selected_now();
            return Change::edit();
        }
        self.dirty_move_footprint();
        if !self.scene.flip_h_selected() {
            self.history.undo.pop();
            return Change::default();
        }
        self.dirty_move_footprint();
        Change::edit()
    }

    pub fn flip_v(&mut self) -> Change {
        if !self.scene.items().iter().any(|it| it.selected) {
            return Change::default();
        }
        self.push_undo();
        if let Some(pkg_uid) = self.board_layout.as_ref().map(|s| s.pkg_uid.clone()) {
            self.dirty_selected_now();
            let mut changed = false;
            for it in self.scene.items_mut() {
                if it.selected && it.id != pkg_uid && board_layout::is_boardable_part(&it.kind) {
                    it.vflip = -it.vflip;
                    changed = true;
                }
            }
            if !changed {
                self.history.undo.pop();
                return Change::default();
            }
            self.dirty_selected_now();
            return Change::edit();
        }
        self.dirty_move_footprint();
        if !self.scene.flip_v_selected() {
            self.history.undo.pop();
            return Change::default();
        }
        self.dirty_move_footprint();
        Change::edit()
    }

    pub fn set_item_label_pos(&mut self, uid: &str, lx: f64, ly: f64) -> Change {
        if self.scene.item_by_id(uid).is_none() {
            return Change::default();
        }
        self.dirty_item_now(uid);
        if let Some(it) = self.scene.item_by_id_mut(uid) {
            it.label_x = lx;
            it.label_y = ly;
            it.custom_label_pos = true;
        }
        self.dirty_item_now(uid);
        Change {
            items: true,
            history: true,
            ..Change::default()
        }
    }

    pub fn set_item_val_label_pos(&mut self, uid: &str, vx: f64, vy: f64) -> Change {
        if self.scene.item_by_id(uid).is_none() {
            return Change::default();
        }
        self.dirty_item_now(uid);
        if let Some(it) = self.scene.item_by_id_mut(uid) {
            it.val_x = vx;
            it.val_y = vy;
            it.custom_val_pos = true;
        }
        self.dirty_item_now(uid);
        Change {
            items: true,
            history: true,
            ..Change::default()
        }
    }

    pub fn rotate_item_label(&mut self, uid: &str, angle_deg: i32) -> Change {
        let uid_s = uid.to_string();
        self.apply_component_edit(ComponentChange::document(uid), |scene| {
            scene.rotate_item_label(&uid_s, angle_deg)
        })
    }

    pub fn rotate_item_val_label(&mut self, uid: &str, angle_deg: i32) -> Change {
        let uid_s = uid.to_string();
        self.apply_component_edit(ComponentChange::document(uid), |scene| {
            scene.rotate_item_val_label(&uid_s, angle_deg)
        })
    }

    pub fn reset_item_label_pos(&mut self, uid: &str) -> Change {
        let uid_s = uid.to_string();
        self.apply_component_edit(ComponentChange::document(uid), |scene| {
            scene.reset_item_label_pos(&uid_s)
        })
    }

    pub fn reset_item_val_label_pos(&mut self, uid: &str) -> Change {
        let uid_s = uid.to_string();
        self.apply_component_edit(ComponentChange::document(uid), |scene| {
            scene.reset_item_val_label_pos(&uid_s)
        })
    }
}
