//! Canvas component property editing, package pin geometry, linker and monitors.

use std::path::{Path, PathBuf};

use crate::canvas::drag::Drag;
use crate::canvas::events::{Change, CursorKind};
use crate::canvas::scene::{Item, Part};
use crate::canvas::{Canvas, LinkMode, Rect};
use crate::components::{ComponentChange, ShapeKind};
use crate::{settings, subcircuit};

fn item_monitor_names(it: &Item) -> Vec<String> {
    match &it.kind {
        Part::Mcu(mcu) => {
            let list = mcu.mcu.device.trans_module_names();
            if list.is_empty() {
                vec!["USART".into(), "TWI".into(), "SPI".into()]
            } else {
                list
            }
        }
        Part::QemuDevice(qemu) => {
            let mut list: Vec<String> = qemu
                .qemu
                .usarts
                .iter()
                .enumerate()
                .map(|(i, _)| format!("USART{}", i + 1))
                .collect();
            list.extend(
                qemu.qemu
                    .spis
                    .iter()
                    .enumerate()
                    .map(|(i, _)| format!("SPI{}", i + 1)),
            );
            list.extend(
                qemu.qemu
                    .twis
                    .iter()
                    .enumerate()
                    .map(|(i, _)| format!("I2C{}", i + 1)),
            );
            if list.is_empty() {
                vec!["USART1".into()]
            } else {
                list
            }
        }
        Part::SerialPort(_) | Part::SerialTerm(_) | Part::Esp01(_) => {
            vec!["Serial Monitor".into()]
        }
        _ => Vec::new(),
    }
}

impl Canvas {
    pub fn open_properties(&mut self, uid: &str) -> Change {
        if self.scene.item_by_id(uid).is_none() {
            return Change::default();
        }
        self.prop_uid = Some(uid.to_string());
        self.prop_open = true;
        self.last_opened_prop_uid = Some(uid.to_string());
        if !self.open_prop_uids.iter().any(|id| id == uid) {
            self.open_prop_uids.push(uid.to_string());
        }
        Change {
            props: true,
            open_props: true,
            ..Change::default()
        }
    }

    pub fn open_selected_properties(&mut self) -> Change {
        let uid = self
            .scene
            .items()
            .iter()
            .find(|it| it.selected && !it.is_node())
            .map(|it| it.id.clone())
            .or_else(|| {
                self.scene
                    .items()
                    .iter()
                    .find(|it| it.selected)
                    .map(|it| it.id.clone())
            });
        match uid {
            Some(id) => self.open_properties(&id),
            None => Change::default(),
        }
    }

    pub fn close_property_dialog(&mut self, uid: &str) -> Change {
        if let Some(pos) = self.open_prop_uids.iter().position(|id| id == uid) {
            self.open_prop_uids.remove(pos);
        }
        if self.prop_uid.as_deref() == Some(uid) {
            self.prop_uid = self.open_prop_uids.last().cloned();
            self.prop_open = !self.open_prop_uids.is_empty();
        }
        if self.last_opened_prop_uid.as_deref() == Some(uid) {
            self.last_opened_prop_uid = None;
        }
        Change {
            props: true,
            ..Change::default()
        }
    }

    pub fn close_properties(&mut self) -> Change {
        if !self.prop_open && self.prop_uid.is_none() && self.open_prop_uids.is_empty() {
            return Change::default();
        }
        self.prop_open = false;
        self.prop_uid = None;
        self.open_prop_uids.clear();
        self.last_opened_prop_uid = None;
        Change {
            props: true,
            ..Change::default()
        }
    }

    pub fn set_prop_label_for(&mut self, uid: &str, text: String) -> Change {
        let uid_s = uid.to_string();
        self.apply_component_edit(ComponentChange::document(uid), |scene| {
            if let Some(it) = scene.item_by_id_mut(&uid_s) {
                it.label = text;
                true
            } else {
                false
            }
        })
    }

    pub fn set_prop_label(&mut self, text: String) -> Change {
        let Some(uid) = self.prop_uid.clone() else {
            return Change::default();
        };
        self.set_prop_label_for(&uid, text)
    }

    pub fn shape_text(&self, uid: &str) -> Option<String> {
        self.scene.item_by_id(uid).and_then(|it| match &it.kind {
            Part::Shape(s) if s.shape_kind == ShapeKind::Text => Some(s.text.clone()),
            _ => None,
        })
    }

    pub fn set_shape_text(&mut self, uid: &str, text: String) -> Change {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let uid_s = uid.to_string();
        let changed = self.scene.item_by_id(uid).is_some_and(|it| match &it.kind {
            Part::Shape(s) if s.shape_kind == ShapeKind::Text => s.text != text,
            _ => false,
        });
        if !changed {
            return Change::default();
        }
        let mut c = self.apply_component_edit(ComponentChange::document(uid), |scene| {
            if let Some(it) = scene.item_by_id_mut(&uid_s)
                && let Part::Shape(s) = &mut it.kind
                && s.shape_kind == ShapeKind::Text
            {
                s.text = text;
                true
            } else {
                false
            }
        });
        c.props = true;
        c
    }

    pub fn set_prop_show_id_for(&mut self, uid: &str, show: bool) -> Change {
        let uid_s = uid.to_string();
        self.apply_component_edit(ComponentChange::document(uid), |scene| {
            if let Some(it) = scene.item_by_id_mut(&uid_s) {
                it.show_id = show;
                true
            } else {
                false
            }
        })
    }

    pub fn set_prop_show_id(&mut self, show: bool) -> Change {
        let Some(uid) = self.prop_uid.clone() else {
            return Change::default();
        };
        self.set_prop_show_id_for(&uid, show)
    }

    pub fn set_show_prop_for(&mut self, uid: &str, name: String, show: bool) -> Change {
        let uid_s = uid.to_string();
        self.apply_component_edit(ComponentChange::document(uid), |scene| {
            scene
                .item_by_id_mut(&uid_s)
                .map(|it| {
                    it.set_show_prop(&name, show);
                    true
                })
                .unwrap_or(false)
        })
    }

    pub fn set_show_prop(&mut self, name: String, show: bool) -> Change {
        let Some(uid) = self.prop_uid.clone() else {
            return Change::default();
        };
        self.set_show_prop_for(&uid, name, show)
    }

    pub fn set_prop_text_for(&mut self, uid: &str, name: String, text: String) -> Change {
        if let Some(rest) = name.strip_prefix("exposed:") {
            if let Some((inner_id, prop_name)) = rest.split_once(':') {
                let Some(update) = self.scene.item_by_id(uid).and_then(|it| match &it.kind {
                    Part::Subcircuit(subc) => subcircuit::apply_exposed_item_prop(
                        &subc.nested_src,
                        inner_id,
                        prop_name,
                        &text,
                    ),
                    _ => None,
                }) else {
                    return Change::default();
                };
                self.push_undo();
                if let Some(it) = self.scene.item_by_id_mut(uid) {
                    if let Part::Subcircuit(subc) = &mut it.kind {
                        subc.nested_src = update.updated_src;
                        for (k, v) in update.persisted_changes {
                            subc.exposed_overrides.insert((inner_id.to_string(), k), v);
                        }
                        if prop_name.eq_ignore_ascii_case("Program") {
                            subc.program = text.clone();
                        }
                        subc.refresh_board_children();
                    }
                }
                let mut c = self.finish_component_change(ComponentChange::structural(uid));
                c.props = true;
                return c;
            }
        }
        let circuit_dir = self
            .file_path
            .as_deref()
            .and_then(|cp| Path::new(cp).parent().map(Path::to_path_buf));
        let mut c = self.apply_property_result(uid, |it| {
            if let Part::Mcu(mcu) = &mut it.kind
                && name.replace('_', "").eq_ignore_ascii_case("Program")
                && mcu.mcu.firmware_dir.is_none()
            {
                mcu.mcu.firmware_dir = circuit_dir.clone();
            }
            let res = it.kind.set_prop_text(&name, &text).map_err(|_| ());
            if res.is_ok() {
                if let Part::Mcu(mcu) = &it.kind {
                    if name.replace('_', "").eq_ignore_ascii_case("MainComp") {
                        it.main_comp = mcu.is_main_comp;
                    }
                }
            }
            res
        });
        if name.replace('_', "").eq_ignore_ascii_case("ImageFile")
            && self.resolve_shape_image_for(uid)
        {
            c.items = true;
            c.props = true;
        }
        if matches!(
            name.replace('_', "").to_ascii_lowercase().as_str(),
            "background" | "packagefile"
        ) && self.resolve_package_background_for(uid)
        {
            c.items = true;
            c.props = true;
        }
        // If simulation is running and we edited a Dial/linker property, ensure linked targets sync.
        if self.sim_running {
            if let Some(it) = self.scene.item_by_id(uid) {
                if !it.links.is_empty() {
                    c.merge(self.refresh_sim_component(uid));
                }
            }
        }
        c
    }

    pub fn set_prop_text(&mut self, name: String, text: String) -> Change {
        let Some(uid) = self.prop_uid.clone() else {
            return Change::default();
        };
        self.set_prop_text_for(&uid, name, text)
    }

    pub fn set_prop_bool_for(&mut self, uid: &str, name: String, value: bool) -> Change {
        let text = if value { "true" } else { "false" };
        self.set_prop_text_for(uid, name, text.to_string())
    }

    pub fn set_prop_bool(&mut self, name: String, value: bool) -> Change {
        let Some(uid) = self.prop_uid.clone() else {
            return Change::default();
        };
        self.set_prop_bool_for(&uid, name, value)
    }

    pub fn toggle_item(&mut self, uid: &str) -> Change {
        let Some(idx) = self.scene.items().iter().position(|it| it.id == uid) else {
            return Change::default();
        };
        let center = self.scene.items()[idx].position();
        self.apply_component_edit(ComponentChange::document(uid), |scene| {
            scene.toggle_switch_at(idx, center).is_some()
        })
    }

    pub fn toggle_dip_switch(&mut self, uid: &str, switch_idx: usize) -> Change {
        let uid_s = uid.to_string();
        self.apply_component_edit(ComponentChange::document(uid), |scene| {
            scene.toggle_dip_switch(&uid_s, switch_idx)
        })
    }

    pub fn set_dip_switch(&mut self, uid: &str, switch_idx: usize, on: bool) -> Change {
        let uid_s = uid.to_string();
        self.apply_component_edit(ComponentChange::document(uid), |scene| {
            scene.set_dip_switch(&uid_s, switch_idx, on)
        })
    }

    pub fn set_push_state(&mut self, uid: &str, pressed: bool) -> Change {
        let uid_s = uid.to_string();
        self.apply_component_edit(ComponentChange::live(uid), |scene| {
            scene.set_push_state(&uid_s, pressed)
        })
    }

    pub fn set_keypad_pressed(
        &mut self,
        uid: &str,
        row: usize,
        col: usize,
        pressed: bool,
    ) -> Change {
        let uid_s = uid.to_string();
        self.apply_component_edit(ComponentChange::live(uid), |scene| {
            scene.set_keypad_pressed(&uid_s, row, col, pressed)
        })
    }

    pub fn set_touchpad_pos(&mut self, uid: &str, x: i32, y: i32) -> Change {
        let uid_s = uid.to_string();
        self.apply_component_edit(ComponentChange::live(uid), |scene| {
            scene.set_touchpad_pos(&uid_s, x, y)
        })
    }

    pub fn reset_touchpad(&mut self, uid: &str) -> Change {
        let uid_s = uid.to_string();
        self.apply_component_edit(ComponentChange::live(uid), |scene| {
            scene.reset_touchpad(&uid_s)
        })
    }

    pub fn set_joystick_pos(&mut self, uid: &str, x: f64, y: f64) -> Change {
        let uid_s = uid.to_string();
        self.apply_component_edit(ComponentChange::continuous(uid), |scene| {
            scene.set_joystick_pos(&uid_s, x, y)
        })
    }

    pub fn set_joystick_button(&mut self, uid: &str, down: bool) -> Change {
        let uid_s = uid.to_string();
        self.apply_component_edit(ComponentChange::continuous(uid), |scene| {
            scene.set_joystick_button(&uid_s, down)
        })
    }

    pub fn set_rotary_dial(&mut self, uid: &str, val: i32) -> Change {
        let uid_s = uid.to_string();
        self.apply_component_edit(ComponentChange::continuous(uid), |scene| {
            scene.set_rotary_dial(&uid_s, val)
        })
    }

    pub fn set_rotary_button(&mut self, uid: &str, closed: bool) -> Change {
        let uid_s = uid.to_string();
        self.apply_component_edit(ComponentChange::continuous(uid), |scene| {
            scene.set_rotary_button(&uid_s, closed)
        })
    }

    pub fn set_sr04_distance(&mut self, uid: &str, dist: f64) -> Change {
        let uid_s = uid.to_string();
        self.apply_component_edit(ComponentChange::continuous(uid), |scene| {
            scene.set_sr04_distance(&uid_s, dist)
        })
    }

    pub fn step_sensor_temp(&mut self, uid: &str, up: bool) -> Change {
        let uid_s = uid.to_string();
        self.apply_component_edit(ComponentChange::continuous(uid), |scene| {
            scene.step_sensor_temp(&uid_s, up)
        })
    }

    pub fn step_sensor_humi(&mut self, uid: &str, up: bool) -> Change {
        let uid_s = uid.to_string();
        self.apply_component_edit(ComponentChange::continuous(uid), |scene| {
            scene.step_sensor_humi(&uid_s, up)
        })
    }

    pub fn set_pot_wiper(&mut self, uid: &str, wiper: f64) -> Change {
        let uid_s = uid.to_string();
        let c = self.apply_component_edit(ComponentChange::continuous(uid), |scene| {
            scene.set_pot_wiper(&uid_s, wiper)
        });
        if let Some(item) = self.scene.item_by_id(uid) {
            self.last_wheel_item = Some((
                uid.to_string(),
                item.source_value(),
                item.val_label_text(),
                item.wiper(),
            ));
        }
        c
    }

    pub fn set_dial_val(&mut self, uid: &str, val: f64) -> Change {
        let uid_s = uid.to_string();
        let c = self.apply_component_edit(ComponentChange::continuous(uid), |scene| {
            scene.set_dial_val(&uid_s, val)
        });
        if let Some(item) = self.scene.item_by_id(uid) {
            self.last_wheel_item = Some((
                uid.to_string(),
                item.source_value(),
                item.val_label_text(),
                item.wiper(),
            ));
        }
        c
    }

    pub fn add_package_pin(
        &mut self,
        uid: &str,
        angle: i32,
        x: i32,
        y: i32,
        id: &str,
        label: &str,
    ) -> Change {
        let uid_s = uid.to_string();
        let id = id.to_string();
        let label = label.to_string();
        self.apply_component_edit(ComponentChange::structural(uid), |scene| {
            scene.add_package_pin(&uid_s, angle, x, y, &id, &label)
        })
    }

    pub fn remove_package_pin(&mut self, uid: &str, pin_id: &str) -> Change {
        let uid_s = uid.to_string();
        let pin_id = pin_id.to_string();
        self.apply_component_edit(ComponentChange::structural(uid), |scene| {
            scene.remove_package_pin(&uid_s, &pin_id)
        })
    }

    pub fn update_package_pin(
        &mut self,
        uid: &str,
        old_pin_id: &str,
        new_pin: crate::package::PkgPin,
    ) -> Change {
        let uid_s = uid.to_string();
        let old_pin_id = old_pin_id.to_string();
        self.apply_component_edit(ComponentChange::structural(uid), |scene| {
            scene.update_package_pin(&uid_s, &old_pin_id, new_pin)
        })
    }

    pub fn generate_package_pins(
        &mut self,
        uid: &str,
        left: usize,
        right: usize,
        top: usize,
        bottom: usize,
        prefix: &str,
        start_index: usize,
        clear_first: bool,
    ) -> Change {
        let uid_s = uid.to_string();
        let prefix = prefix.to_string();
        self.apply_component_edit(ComponentChange::structural(uid), |scene| {
            scene.generate_package_pins(
                &uid_s,
                left,
                right,
                top,
                bottom,
                &prefix,
                start_index,
                clear_first,
            )
        })
    }

    pub fn set_package_dimensions(&mut self, uid: &str, width: i32, height: i32) -> Change {
        let uid_s = uid.to_string();
        self.apply_component_edit(ComponentChange::structural(uid), |scene| {
            scene.set_package_dimensions(&uid_s, width, height)
        })
    }

    pub fn set_package_footprint_dip(
        &mut self,
        uid: &str,
        name: &str,
        pin_count: usize,
        custom_width: Option<i32>,
    ) -> Change {
        let uid_s = uid.to_string();
        let name = name.to_string();
        self.apply_component_edit(ComponentChange::structural(uid), |scene| {
            scene.set_package_footprint_dip(&uid_s, &name, pin_count, custom_width)
        })
    }

    pub fn set_package_footprint_ls(
        &mut self,
        uid: &str,
        name: &str,
        inputs: &[&str],
        outputs: &[&str],
        top: &[&str],
        bottom: &[&str],
    ) -> Change {
        let uid_s = uid.to_string();
        let name = name.to_string();
        let inputs: Vec<String> = inputs.iter().map(|s| (*s).to_string()).collect();
        let outputs: Vec<String> = outputs.iter().map(|s| (*s).to_string()).collect();
        let top: Vec<String> = top.iter().map(|s| (*s).to_string()).collect();
        let bottom: Vec<String> = bottom.iter().map(|s| (*s).to_string()).collect();
        self.apply_component_edit(ComponentChange::structural(uid), |scene| {
            let inputs: Vec<&str> = inputs.iter().map(String::as_str).collect();
            let outputs: Vec<&str> = outputs.iter().map(String::as_str).collect();
            let top: Vec<&str> = top.iter().map(String::as_str).collect();
            let bottom: Vec<&str> = bottom.iter().map(String::as_str).collect();
            scene.set_package_footprint_ls(&uid_s, &name, &inputs, &outputs, &top, &bottom)
        })
    }

    pub fn load_package_xml(&mut self, uid: &str, xml: &str) -> Change {
        let uid_s = uid.to_string();
        let xml = xml.to_string();
        self.apply_component_edit(ComponentChange::structural(uid), |scene| {
            scene.load_package_xml(&uid_s, &xml)
        })
    }

    pub fn load_package_file_xml(&mut self, uid: &str, xml: &str, file_path: &str) -> Change {
        let uid_s = uid.to_string();
        let xml = xml.to_string();
        let rel = self.relative_to_circuit(file_path);
        let pkg_dir = Path::new(file_path)
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf);
        let mut c = self.apply_component_edit(ComponentChange::structural(uid), |scene| {
            scene.load_package_xml_from_path(&uid_s, &xml, &rel, pkg_dir.as_deref())
        });
        if self.scene.item_by_id(&uid_s).is_some_and(|it| {
            matches!(
                &it.kind,
                Part::SubPackage(sp) if sp.background_pixmap.is_none() && !sp.package.background.is_empty()
            )
        }) {
            self.resolve_package_background_for(&uid_s);
        }
        c.props = true;
        c
    }

    pub fn set_package_file(&mut self, uid: &str, file_path: &str) -> Change {
        let rel = self.relative_to_circuit(file_path);
        if self.scene.set_package_file(uid, &rel) {
            self.resolve_package_background_for(uid);
            self.dirty_item_now(uid);
            Change {
                items: true,
                props: true,
                ..Change::default()
            }
        } else {
            Change::default()
        }
    }

    pub fn suggest_package_path(&self, uid: &str) -> String {
        let target_uid = if !uid.is_empty() {
            uid.to_string()
        } else {
            self.scene
                .items()
                .iter()
                .find(|it| it.selected)
                .map(|it| it.id.clone())
                .unwrap_or_default()
        };
        let Some(pkg) = self.scene.package_ref(&target_uid) else {
            return String::new();
        };
        let base_dir = self
            .file_path
            .as_deref()
            .and_then(|p| Path::new(p).parent().map(Path::to_path_buf))
            .or_else(|| settings::get().last_project_dir.as_ref().map(PathBuf::from));
        let raw = pkg.package_file.trim();
        if !raw.is_empty() {
            let p = Path::new(raw);
            if p.is_absolute() {
                return p.to_string_lossy().into_owned();
            }
            if let Some(dir) = base_dir {
                return dir.join(p).to_string_lossy().into_owned();
            }
            return raw.to_string();
        }
        let name = pkg.name.trim();
        if !name.is_empty() && name != "Package" {
            let filename = if name.ends_with(".package") {
                name.to_string()
            } else {
                format!("{name}.package")
            };
            if let Some(dir) = base_dir {
                return dir.join(filename).to_string_lossy().into_owned();
            }
            return filename;
        }
        String::new()
    }

    pub fn export_package_xml(&self, uid: &str) -> Option<String> {
        self.scene.export_package_xml(uid)
    }

    pub fn get_package_pin(&self, uid: &str, pin_id: &str) -> Option<crate::package::PkgPin> {
        let pkg = self.scene.package_ref(uid)?;
        pkg.find_pin(pin_id).cloned()
    }

    pub fn selected_item_uarts(&self) -> Vec<String> {
        self.selected_item_monitors()
    }

    /// C++ `m_transModules` names (USART, TWI, SPI) or QEMU USART ports.
    pub fn selected_item_monitors(&self) -> Vec<String> {
        if let Some(it) = self.selected_or_nested_mcu() {
            return item_monitor_names(it);
        }
        let Some(it) = self.scene.items().iter().find(|it| it.selected) else {
            return Vec::new();
        };
        if let Some(uid) = self.selected_nested_mcu_uid() {
            return self.monitors_for(&uid);
        }
        item_monitor_names(it)
    }

    pub fn monitors_for(&self, uid: &str) -> Vec<String> {
        if let Some(it) = self.scene.item_by_id(uid) {
            return item_monitor_names(it);
        }
        for c in self.scene.hidden() {
            if c.id == uid || uid.strip_suffix(&c.id).is_some_and(|p| p.ends_with('/')) {
                if let crate::elements::Kind::Mcu(mcu) = &c.kind {
                    return mcu.device.trans_module_names();
                }
            }
        }
        if let Some(dev) = self
            .scene
            .collect_programmable_devices(&self.search(), None)
            .into_iter()
            .find(|d| d.uid == uid || d.id == uid)
        {
            if let Ok((desc, _)) = crate::mcu::load_desc_with(&dev.kind, &self.search()) {
                let mut names: Vec<String> = desc.usarts.iter().map(|u| u.name.clone()).collect();
                names.extend(desc.twis.iter().map(|t| t.name.clone()));
                names.extend(desc.spis.iter().map(|s| s.name.clone()));
                if !names.is_empty() {
                    return names;
                }
            }
            return vec!["USART".into(), "TWI".into(), "SPI".into()];
        }
        Vec::new()
    }

    pub fn link_mode(&self) -> Option<&LinkMode> {
        self.link_mode.as_ref()
    }

    pub fn linking_from(&self) -> Option<&str> {
        self.link_mode.as_ref().map(LinkMode::source_uid)
    }

    pub fn is_linking_exposed(&self) -> bool {
        matches!(self.link_mode, Some(LinkMode::Exposed(_)))
    }

    pub fn start_linking(&mut self, uid: &str) -> Change {
        if self.board_layout.is_some() {
            self.exit_board_layout();
        }
        let Some(item) = self.scene.item_by_id(uid) else {
            return Change::default();
        };
        let mode = if matches!(item.kind, Part::SubPackage(_)) {
            LinkMode::Exposed(uid.to_string())
        } else {
            LinkMode::Component(uid.to_string())
        };
        if self.scene.drawing() {
            self.cancel_wire();
        }
        self.drag = Drag::None;
        self.banding = false;
        self.pending = None;
        self.link_mode = Some(mode);
        self.dirty.mark_full();
        let mut c = Change {
            items: true,
            ..Change::default()
        };
        c.merge(self.set_cursor(CursorKind::Cross));
        c
    }

    pub fn stop_linking(&mut self) -> Change {
        if self.link_mode.take().is_none() {
            return Change::default();
        }
        self.dirty.mark_full();
        let mut c = Change {
            items: true,
            ..Change::default()
        };
        c.merge(self.update_hover(self.last_scene, 0));
        c
    }

    /// Toggle a link from `link_mode` to `target` (or exposed flag for `SubPackage`).
    /// Empty target or clicking the source component itself exits linking mode.
    pub fn complete_link(&mut self, target: &str) -> Change {
        let Some(mode) = self.link_mode.clone() else {
            return Change::default();
        };
        if target.is_empty() || target == mode.source_uid() {
            return self.stop_linking();
        }
        let Some(target_item) = self.scene.item_by_id(target) else {
            return self.stop_linking();
        };
        if target_item.is_node() {
            return Change::default();
        }
        match mode {
            LinkMode::Exposed(_) => {
                if matches!(target_item.kind, Part::SubPackage(_)) {
                    return Change::default();
                }
                self.push_undo();
                if let Some(it) = self.scene.item_by_id_mut(target) {
                    it.main_comp = !it.main_comp;
                    if let Part::Mcu(ref mut mcu) = it.kind {
                        mcu.is_main_comp = it.main_comp;
                    }
                }
                self.dirty.mark_full();
                let mut c = Change {
                    items: true,
                    history: true,
                    props: true,
                    ..Change::default()
                };
                c.merge(self.refresh_props());
                c
            }
            LinkMode::Component(from) => {
                self.push_undo();
                let new_links = if let Some(src) = self.scene.item_by_id_mut(&from) {
                    if let Some(pos) = src.links.iter().position(|id| id == target) {
                        src.links.remove(pos);
                    } else {
                        src.links.push(target.to_string());
                    }
                    Some(src.links.clone())
                } else {
                    None
                };
                self.dirty.mark_full();
                let mut c = Change {
                    items: true,
                    history: true,
                    ..Change::default()
                };
                if self.sim_running {
                    if let Some(links) = new_links {
                        if let Some(circuit) = self.running.as_mut() {
                            circuit.set_links(&from, links);
                            let r = circuit.re_solve();
                            c.merge(self.publish_solution(r));
                        }
                    }
                }
                c
            }
        }
    }

    pub(crate) fn refresh_props(&mut self) -> Change {
        let prev_len = self.open_prop_uids.len();
        self.open_prop_uids
            .retain(|id| self.scene.item_by_id(id).is_some());
        let open_props_changed = self.open_prop_uids.len() != prev_len;
        if let Some(uid) = &self.prop_uid {
            if self.scene.item_by_id(uid).is_none() {
                self.prop_uid = self.open_prop_uids.last().cloned();
                self.prop_open = !self.open_prop_uids.is_empty();
            }
        }
        if let Some(last) = &self.last_opened_prop_uid {
            if self.scene.item_by_id(last).is_none() {
                self.last_opened_prop_uid = None;
            }
        }
        Change {
            props: true,
            open_props: open_props_changed,
            ..Change::default()
        }
    }

    /// Rubber band in *item* coordinates. C++ `bandItemRect`.
    pub fn band_item_rect(&self) -> Rect {
        if !self.banding || self.band_rect.is_null() {
            return Rect::default();
        }
        self.viewport
            .map_rect_from_circuit(self.band_rect.normalized())
    }

    /// UID of the single selected non-node component (when no wires are
    /// selected), regardless of drag or viewport state.
    pub fn single_selected_item_uid(&self) -> Option<&str> {
        if self.scene.wires().iter().any(|w| w.selected) {
            return None;
        }
        let mut selected: Option<&str> = None;
        for item in self.scene.items() {
            if !item.selected {
                continue;
            }
            if item.is_node() || selected.is_some() {
                return None;
            }
            selected = Some(item.id.as_str());
        }
        selected
    }

    /// Returns `true` if the most recent mouse press/release actuated an
    /// interactive component control.
    pub fn last_click_interacted(&self) -> bool {
        self.last_click_interacted
    }

    /// Returns `true` when the canvas is idle (no active drag, rubber-band,
    /// wire drawing, linking, or board-layout editing), the last click did not
    /// actuate an interactive control, and a single non-node component is
    /// selected.
    pub fn can_auto_open_properties(&self) -> bool {
        !self.banding
            && !self.scene.drawing()
            && self.link_mode.is_none()
            && self.board_layout.is_none()
            && matches!(self.drag, Drag::None)
            && !self.last_click_interacted
            && self.single_selected_item_uid().is_some()
    }
}
