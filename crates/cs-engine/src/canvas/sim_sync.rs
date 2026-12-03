//! Simulation synchronization, runtime stepping loop, MCU cosimulation, and instruments.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::Circuit;
use crate::canvas::dirty;
use crate::canvas::events::Change;
use crate::canvas::scene::{Part, ProgrammableDevice};
use crate::canvas::{Canvas, Point, with_pin_id, with_pin_id_idx};
use crate::components::drawable;
use crate::components::{ShapeKind, Subcircuit};
use crate::debug::{BreakReason, DebugSession, DebugState};
use crate::elements::Kind;
use crate::elements::pins::{
    PIN_IN0, PIN_IN1, PIN_IN2, PIN_IN3, PIN_IN4, PIN_IN5, PIN_INPIN, PIN_LEFT, PIN_RGB_B,
    PIN_RGB_G, PIN_RGB_R, PIN_RIGHT,
};
use crate::instruments;
use crate::logging;
use crate::overload::{self, ItemOverloadState};
use crate::package;
use crate::subcircuit;
use crate::units;

/// Runtime metrics and context accumulated during a single simulation session
/// so a concise summary can be logged when simulation stops.
#[derive(Clone, Debug)]
pub(crate) struct SimSession {
    pub started_at: Instant,
    pub paused_at: Option<Instant>,
    pub paused_duration: Duration,
    pub accumulated_sim_ps: u64,
    pub debug_used: bool,
    pub debug_target_uid: Option<String>,
    pub non_convergence_warnings: u32,
    pub solve_errors: u32,
    pub overloaded_items: BTreeMap<String, bool>,
}

impl SimSession {
    pub(crate) fn start(debug_used: bool, debug_target_uid: Option<String>) -> Self {
        Self {
            started_at: Instant::now(),
            paused_at: None,
            paused_duration: Duration::ZERO,
            accumulated_sim_ps: 0,
            debug_used,
            debug_target_uid,
            non_convergence_warnings: 0,
            solve_errors: 0,
            overloaded_items: BTreeMap::new(),
        }
    }

    pub(crate) fn record_pause(&mut self) {
        if self.paused_at.is_none() {
            self.paused_at = Some(Instant::now());
        }
    }

    pub(crate) fn record_resume(&mut self) {
        if let Some(paused_at) = self.paused_at.take() {
            self.paused_duration = self.paused_duration.saturating_add(paused_at.elapsed());
        }
    }
}

impl Canvas {
    pub fn power_on(&mut self) -> Change {
        if self.board_layout.is_some() {
            self.exit_board_layout();
        }
        let debug_active = DebugSession::is_active_global();
        if debug_active && !DebugSession::global().has_symbols() {
            let uid = self.active_device_id.as_deref().unwrap_or("");
            if let Some(firm) = self.firmware_path_for(uid) {
                load_companion_elf(&firm);
            }
        }
        let debug_target_uid = if debug_active {
            let devices = self.collect_programmable_devices(self.active_device_id.as_deref());
            self.active_debug_target_uid(&devices)
        } else {
            None
        };
        self.sim_session = Some(SimSession::start(debug_active, debug_target_uid));
        self.sim_running = true;
        self.sim_paused = false;
        let mut circuit = self.scene.to_circuit();
        circuit.slope_steps = crate::settings::get().slope_steps;
        circuit.debug_target_mcu = self.active_sim_mcu_id();
        circuit.scope_filter = self.scope_filter;
        circuit.la_threshold_r = self.la_threshold_r;
        circuit.la_threshold_f = self.la_threshold_f;
        circuit.la_trigger = self.la_trigger;
        circuit.set_wire_scopes(self.wire_scope_specs());
        logging::log_sim(format!(
            "Simulation started: {} components, {} wires",
            self.scene.items().len(),
            self.scene.wires().len()
        ));
        if circuit.has_audio_out() {
            if let Some(sink) = &self.audio_sink {
                if let Ok(mut s) = sink.lock() {
                    s.resume();
                }
                circuit.set_audio_sink(sink.clone());
            } else if let Ok(pb) = crate::audio::Playback::try_start() {
                let sink = std::sync::Arc::new(std::sync::Mutex::new(pb));
                self.audio_sink = Some(sink.clone());
                circuit.set_audio_sink(sink);
            }
        }
        let r = circuit.solve();
        self.running = Some(circuit);
        self.dirty.mark_full();
        let mut c = Change {
            sim: true,
            items: true,
            wires: true,
            ..Change::default()
        };
        c.merge(self.publish_solution(r));
        c
    }

    /// SIGSTOP live QEMU children (circuit pause).
    pub fn pause_qemu(&mut self) {
        logging::log_sim("Simulation paused");
        if let Some(c) = self.running.as_mut() {
            c.pause_qemu();
        }
    }

    /// SIGCONT live QEMU children (circuit resume).
    pub fn resume_qemu(&mut self) {
        logging::log_sim("Simulation resumed");
        if let Some(c) = self.running.as_mut() {
            c.resume_qemu();
        }
    }

    /// Pause simulation.
    pub fn pause_sim(&mut self) -> Change {
        if !self.sim_running || self.sim_paused {
            return Change::default();
        }
        self.sim_paused = true;
        if let Some(sess) = self.sim_session.as_mut() {
            sess.record_pause();
        }
        if DebugSession::is_active_global() && !DebugSession::is_paused_global() {
            DebugSession::global().pause();
        }
        self.pause_qemu();
        self.auto_export_la_vcd();
        Change {
            sim: true,
            ..Change::default()
        }
    }

    /// Resume paused simulation.
    pub fn resume_sim(&mut self) -> Change {
        if !self.sim_running || !self.sim_paused {
            return Change::default();
        }
        self.sim_paused = false;
        if let Some(sess) = self.sim_session.as_mut() {
            sess.record_resume();
        }
        if DebugSession::is_active_global() && DebugSession::is_paused_global() {
            DebugSession::global().resume();
        }
        self.resume_qemu();
        Change {
            sim: true,
            ..Change::default()
        }
    }

    /// Resume the simulation tick loop for a debugger step without calling
    /// `DebugSession::resume()` (which would race with fast remote GDB steps
    /// that already completed and re-paused the session).
    pub fn resume_sim_for_step(&mut self) -> Change {
        if !self.sim_running || !self.sim_paused {
            return Change::default();
        }
        self.sim_paused = false;
        if let Some(sess) = self.sim_session.as_mut() {
            sess.record_resume();
        }
        self.resume_qemu();
        Change {
            sim: true,
            ..Change::default()
        }
    }

    /// Toggle pause state of the running simulation.
    pub fn toggle_pause(&mut self) -> Change {
        if self.sim_paused {
            self.resume_sim()
        } else {
            self.pause_sim()
        }
    }

    pub fn power_off(&mut self) -> Change {
        if !self.sim_running && self.pin_volts.is_empty() && self.sim_error.is_none() {
            self.publish_mcu_snap();
            return Change::default();
        }
        logging::log_sim(self.format_stop_summary());
        DebugSession::global().stop();
        if let Some(c) = self.running.as_ref() {
            self.scene.capture_mcus_from(c);
            self.scene.capture_memories_from(c);
        }
        if let Some(sink) = &self.audio_sink {
            if let Ok(mut s) = sink.lock() {
                s.stop();
            }
        }
        for it in self.scene.items_mut() {
            reset_part_visual_state(&mut it.kind);
        }
        self.sim_running = false;
        self.sim_paused = false;
        self.sim_session = None;
        self.running = None;
        self.pin_volts.clear();
        self.wire_currents.clear();
        self.pin_directions.clear();
        self.pin_pullups.clear();
        self.publish_instrument_views();
        self.scope_traces = crate::instruments::empty_scope_traces();
        self.la_traces = crate::instruments::empty_la_traces();
        self.plot_item_traces.clear();
        self.wire_scope_traces.clear();
        self.sim_error = None;
        self.sim_warning = None;
        self.sim_warning_ticks = 0;
        self.anim_tick = 0;
        self.wire_chevron_step.clear();
        self.wire_meter_texts.clear();
        self.overload_states.clear();
        self.overload_escalated = false;
        self.analog_visual.clear();
        self.publish_mcu_snap();
        self.dirty.mark_full();
        Change {
            sim: true,
            items: true,
            wires: true,
            anim: true,
            plots: true,
            ..Change::default()
        }
    }

    pub fn tick(&mut self) -> Change {
        if !self.sim_running {
            return Change::default();
        }
        let fps = crate::settings::get().fps;
        self.tick_with_fps(fps)
    }

    pub(crate) fn tick_with_fps(&mut self, fps: u64) -> Change {
        if !self.sim_running {
            return Change::default();
        }
        if DebugSession::is_active_global() {
            let needs_uid = self
                .sim_session
                .as_ref()
                .is_some_and(|s| s.debug_target_uid.is_none());
            let uid = if needs_uid {
                let devices = self.collect_programmable_devices(self.active_device_id.as_deref());
                self.active_debug_target_uid(&devices)
            } else {
                None
            };
            if let Some(sess) = self.sim_session.as_mut() {
                sess.debug_used = true;
                if sess.debug_target_uid.is_none() {
                    sess.debug_target_uid = uid;
                }
            }
        }
        let mut c = Change::default();
        if self.sim_warning_ticks > 0 {
            self.sim_warning_ticks -= 1;
            if self.sim_warning_ticks == 0 {
                self.sim_warning = None;
                c.sim = true;
            }
        }
        self.sim_tick = self.sim_tick.wrapping_add(1);
        self.anim_tick = self.anim_tick.wrapping_add(1);
        if self.advance_chevron_steps() {
            c.anim = true;
        }
        if self.sim_tick % 3 == 0 && !self.overload_states.is_empty() {
            c.anim = true;
            let ids: Vec<String> = self.overload_states.keys().cloned().collect();
            for id in &ids {
                self.dirty.mark_item(id);
            }
            for it in self.scene.items() {
                if let Part::Subcircuit(subc) = &it.kind {
                    if subc.board_children.iter().any(|ch| {
                        self.overload_states
                            .contains_key(&subc.child_sim_id(&it.id, &ch.inner_id))
                    }) {
                        self.dirty.mark_item(&it.id);
                    }
                }
            }
        }
        let fps = fps.clamp(1, 100);
        let ps_per_sec = self.scene.settings().ps_per_sec();
        let ps_target = (ps_per_sec / fps).max(1);
        let frame_budget_ms = (1000 / fps * 3 / 4).max(1);
        let stepped = self.running.as_mut().map(|circuit| {
            circuit.ps_per_sec = ps_per_sec;
            let new_dt = self.scene.settings().analog_dt();
            if (circuit.dt - new_dt).abs() > 1e-15 {
                circuit.dt = new_dt;
                let _ = circuit.re_solve();
            }
            circuit.max_nl_steps = self.scene.settings().nl_steps;
            circuit.run_ps_budgeted(
                ps_target,
                Some(std::time::Duration::from_millis(frame_budget_ms)),
            )
        });
        if let Some(r) = stepped {
            c.merge(self.publish_solution(r));
        } else {
            c.merge(self.publish_instrument_views());
        }
        c.pause_sim |= self.check_probe_pause();
        if DebugSession::is_active_global() && DebugSession::is_paused_global() {
            c.pause_sim = true;
        }
        c
    }

    /// C++ `Connector::updateStep`: `m_step += clamp(speed * current, -4, 4)`.
    /// Returns true if any current-carrying wire advanced (and was dirtied).
    fn advance_chevron_steps(&mut self) -> bool {
        if !self.scene.settings().animate_curr {
            return false;
        }
        let speed = self.curr_speed;
        let moving: Vec<(String, f64)> = self
            .scene
            .wires()
            .iter()
            .filter(|w| !w.drawing() && !w.is_bus)
            .map(|w| (w.id.clone(), self.wire_current(&w.id)))
            .filter(|(_, current)| current.abs() > 1e-12)
            .collect();
        if moving.is_empty() {
            return false;
        }
        for (id, current) in moving {
            let delta = (speed * current).clamp(-4.0, 4.0);
            let step = self.wire_chevron_step.entry(id.clone()).or_insert(0.0);
            *step = crate::canvas::wrap_chevron_step(*step + delta);
            self.dirty.mark_wire(&id);
        }
        true
    }

    pub(crate) fn check_probe_pause(&mut self) -> bool {
        let mut pause = false;
        let mut updates: Vec<(String, bool)> = Vec::new();
        for it in self.scene.items() {
            let Part::Probe(ref probe) = it.kind else {
                continue;
            };
            if !probe.pause_at_change {
                continue;
            }
            let threshold = probe.threshold;
            let connected_and_volt = with_pin_id(&it.id, PIN_INPIN, |pin_id| {
                if self.scene.pin_connected(pin_id) {
                    Some(self.pin_volts.get(pin_id).copied().unwrap_or(0.0))
                } else {
                    None
                }
            });
            let Some(volt) = connected_and_volt else {
                continue;
            };
            let high = volt > threshold;
            if let Some(prev) = self.probe_last_high.get(&it.id) {
                if *prev != high {
                    pause = true;
                }
            }
            updates.push((it.id.clone(), high));
        }
        for (id, high) in updates {
            self.probe_last_high.insert(id, high);
        }
        pause
    }

    pub fn refresh_sim_component(&mut self, id: &str) -> Change {
        if !self.sim_running {
            return Change::default();
        }
        if let Some(circuit) = self.running.as_mut() {
            if let Some(item) = self.scene.item_by_id(id) {
                if let Part::Subcircuit(subc) = &item.kind {
                    if let Some(ci) = subc.last_interacted_child {
                        if let Some(ch) = subc.board_children.get(ci) {
                            let sim_id = subc.child_sim_id(id, &ch.inner_id);
                            if let Some(kind) = ch.part.to_element_kind() {
                                if circuit.update_component_kind(&sim_id, &kind) {
                                    let r = circuit.re_solve();
                                    return self.publish_solution(r);
                                }
                            }
                        }
                    } else if !subc.board_children.is_empty() {
                        let mut any = false;
                        for ch in &subc.board_children {
                            let sim_id = subc.child_sim_id(id, &ch.inner_id);
                            if let Some(kind) = ch.part.to_element_kind() {
                                any |= circuit.update_component_kind(&sim_id, &kind);
                            }
                        }
                        if any {
                            let r = circuit.re_solve();
                            return self.publish_solution(r);
                        }
                    }
                }
                if let Some(kind) = item.to_element_kind() {
                    if matches!(kind, crate::elements::Kind::AudioOut { .. })
                        && circuit.has_audio_out()
                        && self.audio_sink.is_none()
                    {
                        return self.refresh_sim();
                    }
                    if circuit.update_component_kind(id, &kind) {
                        let r = circuit.re_solve();
                        return self.publish_solution(r);
                    }
                }
            }
        }
        self.refresh_sim()
    }

    pub(crate) fn refresh_sim(&mut self) -> Change {
        if !self.sim_running {
            return Change::default();
        }
        let mut circuit = self.scene.to_circuit();
        circuit.slope_steps = crate::settings::get().slope_steps;
        circuit.debug_target_mcu = self.active_sim_mcu_id();
        circuit.scope_filter = self.scope_filter;
        circuit.la_threshold_r = self.la_threshold_r;
        circuit.la_threshold_f = self.la_threshold_f;
        circuit.la_trigger = self.la_trigger;
        circuit.set_wire_scopes(self.wire_scope_specs());
        if circuit.has_audio_out() {
            if let Some(sink) = &self.audio_sink {
                if let Ok(mut s) = sink.lock() {
                    s.resume();
                }
                circuit.set_audio_sink(sink.clone());
            } else if let Ok(pb) = crate::audio::Playback::try_start() {
                let sink = std::sync::Arc::new(std::sync::Mutex::new(pb));
                self.audio_sink = Some(sink.clone());
                circuit.set_audio_sink(sink);
            }
        } else if let Some(sink) = &self.audio_sink {
            if let Ok(mut s) = sink.lock() {
                s.stop();
            }
        }
        if let Some(prev) = self.running.as_ref()
            && let Some(sess) = self.sim_session.as_mut()
        {
            sess.accumulated_sim_ps = sess
                .accumulated_sim_ps
                .saturating_add(prev.circ_time.saturating_sub(1));
        }
        let r = circuit.solve();
        self.running = Some(circuit);
        self.publish_solution(r)
    }

    pub(crate) fn publish_solution(&mut self, r: crate::Result<()>) -> Change {
        match r {
            Ok(()) => {
                let mut new_volts = std::collections::HashMap::new();
                let mut new_currents = std::collections::HashMap::new();
                let mut new_directions = std::collections::HashMap::new();
                let mut new_pullups = std::collections::HashSet::new();
                let mut motor_anim = false;
                if let Some(circuit) = self.running.as_ref() {
                    for it in self.scene.items_mut() {
                        for p in it.pins() {
                            if let Some(v) = circuit.pin_voltage(&p.id) {
                                new_volts.insert(p.id.clone(), v);
                            }
                            if let Some(dir) = circuit.pin_direction(&p.id) {
                                new_directions.insert(p.id.clone(), dir);
                            }
                            if circuit.pin_has_pullup(&p.id) {
                                new_pullups.insert(p.id.clone());
                            }
                        }
                        if let Part::Subcircuit(ref subc) = it.kind {
                            collect_board_child_volts(subc, &it.id, circuit, &mut new_volts);
                        }
                        let (part_dirty, part_anim) =
                            sync_part_from_circuit(&mut it.kind, &it.id, circuit);
                        if part_dirty {
                            self.dirty.mark_item(&it.id);
                        }
                        if part_anim {
                            motor_anim = true;
                        }
                    }
                    new_currents = compute_wire_currents(&self.scene, circuit);
                }
                let animate_logic = self.scene.settings().animate_logic;
                let animate_curr = self.scene.settings().animate_curr;
                if motor_anim {
                    for it in self.scene.items() {
                        if matches!(&it.kind, Part::DcMotor(_)) {
                            self.dirty.mark_item(&it.id);
                        }
                    }
                }
                for it in self.scene.items() {
                    let mut item_dirty = false;
                    for p in it.pins() {
                        let old_high = self
                            .pin_volts
                            .get(&p.id)
                            .map(|v| crate::canvas::dirty::pin_logic_high(*v));
                        let new_high = new_volts
                            .get(&p.id)
                            .map(|v| crate::canvas::dirty::pin_logic_high(*v));
                        if old_high != new_high {
                            item_dirty = true;
                        }
                        let old_dir = self.pin_directions.get(&p.id).copied();
                        let new_dir = new_directions.get(&p.id).copied();
                        if old_dir != new_dir {
                            item_dirty = true;
                        }
                        let old_pu = self.pin_pullups.contains(&p.id);
                        let new_pu = new_pullups.contains(&p.id);
                        if old_pu != new_pu {
                            item_dirty = true;
                        }
                    }
                    if let Some(circuit) = self.running.as_ref() {
                        if let Some(bucket) =
                            crate::canvas::dirty::analog_visual_bucket(it, circuit)
                        {
                            if self.analog_visual.get(&it.id) != Some(&bucket) {
                                item_dirty = true;
                                self.analog_visual.insert(it.id.clone(), bucket);
                            }
                        }
                        if let Part::Subcircuit(subc) = &it.kind {
                            if board_children_dirty(
                                subc,
                                &it.id,
                                circuit,
                                &self.pin_volts,
                                &new_volts,
                                &mut self.analog_visual,
                            ) {
                                item_dirty = true;
                            }
                        }
                    }
                    if item_dirty {
                        self.dirty.mark_item(&it.id);
                    }
                }
                for w in self.scene.wires() {
                    if animate_logic {
                        let old_high = self
                            .pin_volts
                            .get(&w.start_pin)
                            .map(|v| crate::canvas::dirty::pin_logic_high(*v));
                        let new_high = new_volts
                            .get(&w.start_pin)
                            .map(|v| crate::canvas::dirty::pin_logic_high(*v));
                        if old_high != new_high {
                            self.dirty.mark_wire(&w.id);
                        }
                    }
                    if animate_curr {
                        let old_on =
                            self.wire_currents.get(&w.id).copied().unwrap_or(0.0).abs() > 1e-12;
                        let new_on = new_currents.get(&w.id).copied().unwrap_or(0.0).abs() > 1e-12;
                        if old_on != new_on {
                            self.dirty.mark_wire(&w.id);
                        }
                    }
                }
                self.pin_volts = new_volts;
                self.wire_currents = new_currents;
                self.pin_directions = new_directions;
                self.pin_pullups = new_pullups;
                let mut new_meter_texts = std::collections::HashMap::new();
                for w in self.scene.wires() {
                    if let Some(txt) = self.wire_meter_text(w) {
                        if self.wire_meter_texts.get(&w.id) != Some(&txt) {
                            self.dirty.mark_wire(&w.id);
                        }
                        new_meter_texts.insert(w.id.clone(), txt);
                    } else if self.wire_meter_texts.contains_key(&w.id) {
                        self.dirty.mark_wire(&w.id);
                    }
                }
                self.wire_meter_texts = new_meter_texts;
                let error_changed = self.sim_error.is_some();
                self.sim_error = None;
                let mut c = Change {
                    sim: error_changed,
                    items: false,
                    anim: motor_anim,
                    ..Change::default()
                };
                c.merge(self.publish_instrument_views());
                let _overloads_changed = self.evaluate_overloads();
                if !self.overload_states.is_empty() {
                    c.anim = true;
                }
                c
            }
            Err(crate::Error::NotConverged) => {
                if let Some(sess) = self.sim_session.as_mut() {
                    sess.non_convergence_warnings = sess.non_convergence_warnings.saturating_add(1);
                }
                let warn_str = "NonLinear Not Converging".to_string();
                let warn_changed = self.sim_warning.as_deref() != Some(&warn_str);
                if warn_changed {
                    logging::log_sim("Warning: NonLinear Not Converging");
                }
                self.sim_warning = Some(warn_str);
                self.sim_warning_ticks = 10;
                let error_changed = self.sim_error.is_some();
                self.sim_error = None;
                Change {
                    sim: warn_changed || error_changed,
                    items: false,
                    wires: false,
                    plots: false,
                    ..Change::default()
                }
            }
            Err(e) => {
                if let Some(sess) = self.sim_session.as_mut() {
                    sess.solve_errors = sess.solve_errors.saturating_add(1);
                }
                let had_data = !self.pin_volts.is_empty()
                    || !self.wire_currents.is_empty()
                    || !self.pin_directions.is_empty()
                    || !self.pin_pullups.is_empty()
                    || !self.readings.is_empty();
                self.pin_volts.clear();
                self.wire_currents.clear();
                self.pin_directions.clear();
                self.pin_pullups.clear();
                self.readings.clear();
                self.overload_states.clear();
                self.overload_escalated = false;
                self.analog_visual.clear();
                self.sim_warning = None;
                self.sim_warning_ticks = 0;
                let err_str = e.to_string();
                let error_changed = self.sim_error.as_deref() != Some(&err_str);
                if error_changed {
                    logging::log_sim(format!("ERROR: {err_str}"));
                }
                self.sim_error = Some(err_str);
                if had_data {
                    self.dirty.mark_full();
                }
                Change {
                    sim: error_changed,
                    items: false,
                    wires: false,
                    plots: had_data,
                    ..Change::default()
                }
            }
        }
    }

    pub(crate) fn evaluate_overloads(&mut self) -> bool {
        let mut any_changed = false;
        let mut new_states = std::collections::HashMap::new();
        let mut to_log = Vec::new();

        for it in self.scene.items() {
            let prev_state = self
                .overload_states
                .get(&it.id)
                .cloned()
                .unwrap_or_default();
            let new_state = eval_part_overload(self, &it.kind, &it.id, &prev_state);

            let was_active = prev_state.warning || prev_state.crashed;
            let is_active = new_state.warning || new_state.crashed;
            let got_worse = new_state.crashed && !prev_state.crashed;

            if is_active && (!was_active || got_worse) {
                let text = format!("{}: {}", it.id, new_state.reason);
                to_log.push((it.id.clone(), text, new_state.crashed));
            }

            if new_state != prev_state {
                any_changed = true;
                self.dirty.mark_item(&it.id);
            }
            if is_active {
                new_states.insert(it.id.clone(), new_state);
            }

            if let Part::Subcircuit(subc) = &it.kind {
                for ch in &subc.board_children {
                    let sim_id = subc.child_sim_id(&it.id, &ch.inner_id);
                    let prev_ch = self
                        .overload_states
                        .get(&sim_id)
                        .cloned()
                        .unwrap_or_default();
                    let new_ch = eval_part_overload(self, &ch.part, &sim_id, &prev_ch);
                    let ch_was = prev_ch.warning || prev_ch.crashed;
                    let ch_is = new_ch.warning || new_ch.crashed;
                    let ch_worse = new_ch.crashed && !prev_ch.crashed;
                    if ch_is && (!ch_was || ch_worse) {
                        let text = format!("{}/{}: {}", it.id, ch.inner_id, new_ch.reason);
                        to_log.push((sim_id.clone(), text, new_ch.crashed));
                    }
                    if new_ch != prev_ch {
                        any_changed = true;
                        self.dirty.mark_item(&it.id);
                    }
                    if ch_is {
                        new_states.insert(sim_id, new_ch);
                    }
                }
            }
        }

        for (comp_uid, text, crashed) in to_log {
            self.log_overload(&comp_uid, text, crashed);
            self.overload_escalated = true;
        }

        self.overload_states = new_states;
        any_changed
    }

    pub fn log_overload(&mut self, comp_uid: &str, text: String, crashed: bool) {
        if let Some(sess) = self.sim_session.as_mut() {
            sess.overloaded_items
                .entry(comp_uid.to_string())
                .and_modify(|c| *c |= crashed)
                .or_insert(crashed);
        }
        if let Some(pos) = self
            .overload_log
            .iter()
            .position(|e| e.comp_uid == comp_uid)
        {
            self.overload_log.remove(pos);
        }
        self.overload_log.insert(
            0,
            crate::overload::OverloadLogEntry {
                comp_uid: comp_uid.to_string(),
                text,
                crashed,
            },
        );
    }

    pub fn clear_overload_log(&mut self) -> Change {
        self.overload_log.clear();
        Change {
            items: true,
            ..Change::default()
        }
    }

    pub fn select_and_center_item(&mut self, uid: &str) -> Change {
        if let Some(idx) = self.scene.items().iter().position(|it| it.id == uid) {
            let x = self.scene.items()[idx].x;
            let y = self.scene.items()[idx].y;
            self.select_only(idx);
            let mut c = self.set_center(x, y);
            c.items = true;
            return c;
        }
        Change::default()
    }

    pub fn item_overload_state(&self, id: &str) -> Option<&crate::overload::ItemOverloadState> {
        self.overload_states.get(id)
    }

    pub fn overload_states(
        &self,
    ) -> &std::collections::HashMap<String, crate::overload::ItemOverloadState> {
        &self.overload_states
    }

    pub fn overload_log(&self) -> &[crate::overload::OverloadLogEntry] {
        &self.overload_log
    }

    pub fn take_overload_escalated(&mut self) -> bool {
        let esc = self.overload_escalated;
        self.overload_escalated = false;
        esc
    }

    pub fn current_mcu_snap(&self) -> crate::mcu::McuSnap {
        if let Some(c) = &self.running {
            c.mcu_snap()
        } else {
            self.scene.mcu_snap()
        }
    }

    pub(crate) fn publish_mcu_snap(&self) {
        crate::mcu::publish_monitor(self.current_mcu_snap());
    }

    pub(crate) fn apply_mcu_poke(&mut self, poke: crate::mcu::McuPoke) {
        if let Some(c) = self.running.as_mut() {
            c.apply_mcu_poke(poke);
        } else {
            self.scene.poke_mcu(poke);
        }
    }

    /// Drain monitor pokes and publish RAM / PC / STATUS for `McuMonitor`.
    pub fn sync_mcu(&mut self) -> Change {
        for p in crate::mcu::take_pokes() {
            self.apply_mcu_poke(p);
        }
        let session = DebugSession::global();
        if session.is_remote_attached() {
            session.request_remote_mem_refresh();
        }
        if !session.has_symbols() {
            let uid = self.active_device_id.as_deref().unwrap_or("");
            if let Some(firm) = self.firmware_path_for(uid) {
                load_companion_elf(&firm);
            }
        }
        self.publish_mcu_snap();
        Change::default()
    }

    pub fn poke_mcu_ram(&mut self, addr: u16, value: u8) -> Change {
        self.apply_mcu_poke(crate::mcu::McuPoke::Ram { addr, value });
        self.publish_mcu_snap();
        Change::default()
    }

    pub fn poke_mcu_flash(&mut self, addr: u32, value: u16) -> Change {
        self.apply_mcu_poke(crate::mcu::McuPoke::Flash { addr, value });
        self.publish_mcu_snap();
        Change::default()
    }

    pub fn poke_mcu_eeprom(&mut self, addr: u16, value: u8) -> Change {
        self.apply_mcu_poke(crate::mcu::McuPoke::Eeprom { addr, value });
        self.publish_mcu_snap();
        Change::default()
    }

    pub(crate) fn publish_instrument_views(&mut self) -> Change {
        self.publish_instrument_views_inner(false)
    }

    fn publish_instrument_views_inner(&mut self, force_plots: bool) -> Change {
        let prev_readings = std::mem::take(&mut self.readings);
        self.apply_probe_hover();
        let mut plots_changed = false;
        for it in self.scene.items() {
            match &it.kind {
                Part::Probe(p) => {
                    let v = self.item_pin_voltage(&it.id, PIN_INPIN).unwrap_or(0.0);
                    self.readings.insert(
                        it.id.clone(),
                        crate::instruments::probe_reading(v, p.threshold),
                    );
                }
                Part::Voltmeter(p) => {
                    let default_stats = crate::instruments::MeterStats::default();
                    let stats = self
                        .running
                        .as_ref()
                        .and_then(|c| c.instruments.meters.get(&it.id))
                        .unwrap_or(&default_stats);
                    self.readings.insert(
                        it.id.clone(),
                        crate::instruments::meter_reading(stats, p.rms, "V"),
                    );
                }
                Part::Ammeter(p) => {
                    let default_stats = crate::instruments::MeterStats::default();
                    let stats = self
                        .running
                        .as_ref()
                        .and_then(|c| c.instruments.meters.get(&it.id))
                        .unwrap_or(&default_stats);
                    self.readings.insert(
                        it.id.clone(),
                        crate::instruments::meter_reading(stats, p.rms, "A"),
                    );
                }
                Part::FreqMeter(_) => {
                    let default_freq = crate::instruments::FreqMeterState::default();
                    let st = self
                        .running
                        .as_ref()
                        .and_then(|c| c.instruments.freq.get(&it.id))
                        .unwrap_or(&default_freq);
                    self.readings
                        .insert(it.id.clone(), crate::instruments::freq_reading(st));
                }
                Part::SR04(p) => {
                    let meters = if !p.use_slider && self.sim_running {
                        self.item_pin_voltage(&it.id, "inpin")
                            .unwrap_or(0.0)
                            .clamp(0.02, 4.0)
                    } else {
                        p.distance
                    };
                    self.readings.insert(
                        it.id.clone(),
                        crate::instruments::ReadingView {
                            text: format!("{:.1} cm", meters * 100.0),
                            max_text: String::new(),
                            avg_text: String::new(),
                            extra: String::new(),
                            high: false,
                            low: false,
                            hz_text: String::new(),
                        },
                    );
                }
                Part::Hd44780(_) => {
                    let (hex, lines) = self
                        .running
                        .as_ref()
                        .and_then(|c| {
                            c.components()
                                .iter()
                                .find(|comp| comp.id == it.id)
                                .and_then(|comp| {
                                    if let crate::elements::Kind::Hd44780(h) = &comp.kind {
                                        let lines = if h.disp_on {
                                            h.lines().join("\n")
                                        } else {
                                            String::new()
                                        };
                                        Some((h.hex_bitmap(), lines))
                                    } else {
                                        None
                                    }
                                })
                        })
                        .unwrap_or_default();
                    self.readings.insert(
                        it.id.clone(),
                        crate::instruments::ReadingView {
                            text: hex,
                            max_text: String::new(),
                            avg_text: String::new(),
                            extra: lines,
                            high: false,
                            low: false,
                            hz_text: String::new(),
                        },
                    );
                }
                Part::Ssd1306(_) => {
                    let text = self
                        .running
                        .as_ref()
                        .and_then(|c| {
                            c.components()
                                .iter()
                                .find(|comp| comp.id == it.id)
                                .and_then(|comp| {
                                    if let crate::elements::Kind::Ssd1306(s) = &comp.kind {
                                        Some(s.hex_bitmap())
                                    } else {
                                        None
                                    }
                                })
                        })
                        .unwrap_or_default();
                    self.readings.insert(
                        it.id.clone(),
                        crate::instruments::ReadingView {
                            text,
                            max_text: String::new(),
                            avg_text: String::new(),
                            extra: String::new(),
                            high: false,
                            low: false,
                            hz_text: String::new(),
                        },
                    );
                }
                Part::Aip31068(_) => {
                    let (hex, lines) = self
                        .running
                        .as_ref()
                        .and_then(|c| {
                            c.components()
                                .iter()
                                .find(|comp| comp.id == it.id)
                                .and_then(|comp| {
                                    if let crate::elements::Kind::Aip31068(a) = &comp.kind {
                                        let lines = if a.hd44780.disp_on {
                                            a.lines().join("\n")
                                        } else {
                                            String::new()
                                        };
                                        Some((a.hex_bitmap(), lines))
                                    } else {
                                        None
                                    }
                                })
                        })
                        .unwrap_or_default();
                    self.readings.insert(
                        it.id.clone(),
                        crate::instruments::ReadingView {
                            text: hex,
                            max_text: String::new(),
                            avg_text: String::new(),
                            extra: lines,
                            high: false,
                            low: false,
                            hz_text: String::new(),
                        },
                    );
                }
                Part::Sh1107(_) => {
                    let text = self
                        .running
                        .as_ref()
                        .and_then(|c| {
                            c.components()
                                .iter()
                                .find(|comp| comp.id == it.id)
                                .and_then(|comp| {
                                    if let crate::elements::Kind::Sh1107(s) = &comp.kind {
                                        Some(s.hex_bitmap())
                                    } else {
                                        None
                                    }
                                })
                        })
                        .unwrap_or_default();
                    self.readings.insert(
                        it.id.clone(),
                        crate::instruments::ReadingView {
                            text,
                            max_text: String::new(),
                            avg_text: String::new(),
                            extra: String::new(),
                            high: false,
                            low: false,
                            hz_text: String::new(),
                        },
                    );
                }
                Part::Pcd8544(_) => {
                    let (text, extra) = self
                        .running
                        .as_ref()
                        .and_then(|c| {
                            c.components()
                                .iter()
                                .find(|comp| comp.id == it.id)
                                .and_then(|comp| {
                                    if let crate::elements::Kind::Pcd8544(p) = &comp.kind {
                                        Some((p.hex_bitmap(), format!("{},{}", p.contrast, p.bias)))
                                    } else {
                                        None
                                    }
                                })
                        })
                        .unwrap_or_default();
                    self.readings.insert(
                        it.id.clone(),
                        crate::instruments::ReadingView {
                            text,
                            max_text: String::new(),
                            avg_text: String::new(),
                            extra,
                            high: false,
                            low: false,
                            hz_text: String::new(),
                        },
                    );
                }
                Part::Max72xx(_) => {
                    let text = self
                        .running
                        .as_ref()
                        .and_then(|c| {
                            c.components()
                                .iter()
                                .find(|comp| comp.id == it.id)
                                .and_then(|comp| {
                                    if let crate::elements::Kind::Max72xx { fb, .. } = &comp.kind {
                                        Some(fb.hex())
                                    } else {
                                        None
                                    }
                                })
                        })
                        .unwrap_or_default();
                    self.readings.insert(
                        it.id.clone(),
                        crate::instruments::ReadingView {
                            text,
                            max_text: String::new(),
                            avg_text: String::new(),
                            extra: String::new(),
                            high: false,
                            low: false,
                            hz_text: String::new(),
                        },
                    );
                }
                Part::Ws2812(_) => {
                    let text = self
                        .running
                        .as_ref()
                        .and_then(|c| {
                            c.components()
                                .iter()
                                .find(|comp| comp.id == it.id)
                                .and_then(|comp| {
                                    if let crate::elements::Kind::Ws2812 { fb, .. } = &comp.kind {
                                        Some(fb.hex())
                                    } else {
                                        None
                                    }
                                })
                        })
                        .unwrap_or_default();
                    self.readings.insert(
                        it.id.clone(),
                        crate::instruments::ReadingView {
                            text,
                            max_text: String::new(),
                            avg_text: String::new(),
                            extra: String::new(),
                            high: false,
                            low: false,
                            hz_text: String::new(),
                        },
                    );
                }
                Part::Ks0108(_) => {
                    let text = self
                        .running
                        .as_ref()
                        .and_then(|c| {
                            c.components()
                                .iter()
                                .find(|comp| comp.id == it.id)
                                .and_then(|comp| {
                                    if let crate::elements::Kind::Ks0108(k) = &comp.kind {
                                        Some(k.hex_bitmap())
                                    } else {
                                        None
                                    }
                                })
                        })
                        .unwrap_or_default();
                    self.readings.insert(
                        it.id.clone(),
                        crate::instruments::ReadingView {
                            text,
                            max_text: String::new(),
                            avg_text: String::new(),
                            extra: String::new(),
                            high: false,
                            low: false,
                            hz_text: String::new(),
                        },
                    );
                }
                Part::Oscope(_) => {
                    let freqs = self
                        .running
                        .as_ref()
                        .and_then(|c| c.instruments.scopes.get(&it.id))
                        .map(|s| s.channel_freqs().join(";"))
                        .unwrap_or_else(|| "0 Hz;0 Hz;0 Hz;0 Hz".to_string());
                    self.readings.insert(
                        it.id.clone(),
                        crate::instruments::ReadingView {
                            text: freqs,
                            max_text: String::new(),
                            avg_text: String::new(),
                            extra: String::new(),
                            high: false,
                            low: false,
                            hz_text: String::new(),
                        },
                    );
                }
                Part::LogicAnalyzer(_) => {
                    let freqs = self
                        .running
                        .as_ref()
                        .and_then(|c| c.instruments.las.get(&it.id))
                        .map(|s| s.channel_freqs().join(";"))
                        .unwrap_or_else(|| "0 Hz;0 Hz;0 Hz;0 Hz;0 Hz;0 Hz;0 Hz;0 Hz".to_string());
                    self.readings.insert(
                        it.id.clone(),
                        crate::instruments::ReadingView {
                            text: freqs,
                            max_text: String::new(),
                            avg_text: String::new(),
                            extra: String::new(),
                            high: false,
                            low: false,
                            hz_text: String::new(),
                        },
                    );
                }
                Part::LedBar(p) => {
                    let mut bitmask_str = String::with_capacity(p.segments);
                    let th = if p.threshold > 0.1 { p.threshold } else { 1.4 };
                    for i in 0..p.segments {
                        let vl = with_pin_id_idx(&it.id, PIN_LEFT, i, |pin_l| {
                            self.pin_volts.get(pin_l).copied().unwrap_or(0.0)
                        });
                        let vr = if p.grounded {
                            0.0
                        } else {
                            with_pin_id_idx(&it.id, PIN_RIGHT, i, |pin_r| {
                                self.pin_volts.get(pin_r).copied().unwrap_or(0.0)
                            })
                        };
                        let on = (vl - vr) >= th;
                        bitmask_str.push(if on { '1' } else { '0' });
                    }
                    self.readings.insert(
                        it.id.clone(),
                        crate::instruments::ReadingView {
                            text: bitmask_str,
                            max_text: String::new(),
                            avg_text: String::new(),
                            extra: String::new(),
                            high: false,
                            low: false,
                            hz_text: String::new(),
                        },
                    );
                }
                Part::SevenSegment(p) => {
                    let n = p.num_displays.clamp(1, 8);
                    let mut bitmask_str = String::with_capacity(n * 8);
                    let th = if p.threshold > 0.1 { p.threshold } else { 1.4 };
                    let seg_suffixes = [
                        "pin_a", "pin_b", "pin_c", "pin_d", "pin_e", "pin_f", "pin_g", "pin_dot",
                    ];
                    for d in 0..n {
                        let com_ch = (b'a' + d as u8) as char;
                        let v_com = with_pin_id_idx(&it.id, "pin_common", com_ch, |com_id| {
                            self.pin_volts.get(com_id).copied().unwrap_or(0.0)
                        });
                        for s in &seg_suffixes {
                            let v_seg = self.item_pin_voltage(&it.id, s).unwrap_or(0.0);
                            let on = if p.common_anode {
                                (v_com - v_seg) >= th
                            } else {
                                (v_seg - v_com) >= th
                            };
                            bitmask_str.push(if on { '1' } else { '0' });
                        }
                    }
                    self.readings.insert(
                        it.id.clone(),
                        crate::instruments::ReadingView {
                            text: bitmask_str,
                            max_text: String::new(),
                            avg_text: String::new(),
                            extra: String::new(),
                            high: false,
                            low: false,
                            hz_text: String::new(),
                        },
                    );
                }
                Part::SevenSegmentBCD(_) => {
                    static BCD_SEGS: [u8; 16] = [
                        0b00111111, 0b00000110, 0b01011011, 0b01001111, 0b01100110, 0b01101101,
                        0b01111101, 0b00000111, 0b01111111, 0b01101111, 0b01110111, 0b01111100,
                        0b00111001, 0b01011110, 0b01111001, 0b01110001,
                    ];
                    let b0 = self.item_pin_voltage(&it.id, PIN_IN0).unwrap_or(0.0) >= 2.0;
                    let b1 = self.item_pin_voltage(&it.id, PIN_IN1).unwrap_or(0.0) >= 2.0;
                    let b2 = self.item_pin_voltage(&it.id, PIN_IN2).unwrap_or(0.0) >= 2.0;
                    let b3 = self.item_pin_voltage(&it.id, PIN_IN3).unwrap_or(0.0) >= 2.0;
                    let en_v = self.item_pin_voltage(&it.id, PIN_IN4);
                    let en_active = en_v.map_or(true, |v| v < 1.5);
                    let dp = self.item_pin_voltage(&it.id, PIN_IN5).unwrap_or(0.0) >= 2.0;

                    let mut digit = if en_active {
                        let idx = (b0 as usize)
                            | ((b1 as usize) << 1)
                            | ((b2 as usize) << 2)
                            | ((b3 as usize) << 3);
                        BCD_SEGS[idx.min(15)]
                    } else {
                        0
                    };
                    if en_active && dp {
                        digit |= 0x80;
                    }

                    let mut bitmask_str = String::with_capacity(8);
                    for bit in 0..8 {
                        bitmask_str.push(if (digit & (1 << bit)) != 0 { '1' } else { '0' });
                    }
                    self.readings.insert(
                        it.id.clone(),
                        crate::instruments::ReadingView {
                            text: bitmask_str,
                            max_text: String::new(),
                            avg_text: String::new(),
                            extra: String::new(),
                            high: false,
                            low: false,
                            hz_text: String::new(),
                        },
                    );
                }
                _ => {}
            }
        }
        let blanked_ids: Vec<String> = self
            .running
            .as_mut()
            .map(|c| std::mem::take(&mut c.instruments.blanked_ids))
            .unwrap_or_default();
        let update_plots = force_plots
            || !blanked_ids.is_empty()
            || !self.sim_running
            || self.sim_paused
            || self.sim_tick % 3 == 0;
        let mut dirty_plot_ids: Vec<String> = Vec::new();
        for id in &blanked_ids {
            dirty_plot_ids.push(id.clone());
            plots_changed = true;
        }
        if update_plots {
            if let Some(circuit) = self.running.as_ref() {
                if !circuit.instruments.scopes.is_empty() {
                    let new_scope = circuit
                        .instruments
                        .first_scope()
                        .map(|s| {
                            scope_window_buffer(
                                s,
                                self.scope_time_div,
                                self.scope_time_pos,
                                self.scope_trigger,
                                self.scope_trig_level,
                                self.scope_trig_rising,
                                self.scope_view_w,
                            )
                        })
                        .unwrap_or_else(crate::instruments::empty_scope_traces);
                    if self.scope_traces != new_scope {
                        self.scope_traces = new_scope;
                        plots_changed = true;
                    }
                } else if !self.scope_traces.channels.is_empty() && self.scope_traces.n > 0 {
                    self.scope_traces = crate::instruments::empty_scope_traces();
                    plots_changed = true;
                }

                if !circuit.instruments.las.is_empty() {
                    let la_thr = 0.5 * (self.la_threshold_r + self.la_threshold_f);
                    let new_la = circuit
                        .instruments
                        .first_la()
                        .map(|s| {
                            la_window_buffer(
                                s,
                                self.la_time_div,
                                self.la_time_pos,
                                self.la_trigger,
                                la_thr,
                                self.la_view_w,
                                self.la_view_h,
                            )
                        })
                        .unwrap_or_else(crate::instruments::empty_la_traces);
                    if self.la_traces != new_la {
                        self.la_traces = new_la;
                        plots_changed = true;
                    }
                } else if !self.la_traces.channels.is_empty() && self.la_traces.n > 0 {
                    self.la_traces = crate::instruments::empty_la_traces();
                    plots_changed = true;
                }

                // Compare each schematic scope/LA symbol's own size-matched extract
                // independently so a changing second scope or blanked channel always
                // marks its own item dirty even when the first scope is flat.
                let scope_time_div = self.scope_time_div;
                let scope_time_pos = self.scope_time_pos;
                let scope_trigger = self.scope_trigger;
                let scope_trig_level = self.scope_trig_level;
                let scope_trig_rising = self.scope_trig_rising;
                let la_time_div = self.la_time_div;
                let la_time_pos = self.la_time_pos;
                let la_trigger = self.la_trigger;
                let la_thr = 0.5 * (self.la_threshold_r + self.la_threshold_f);
                let mut active_plot_ids = Vec::new();
                for it in self.scene.items() {
                    let next_buf = match &it.kind {
                        Part::Oscope(osc) => {
                            let h_divs = drawable::oscope_canvas_h_divs(osc.basic_x, osc.basic_y);
                            let n = instruments::canvas_scope_display_columns(h_divs);
                            circuit
                                .instruments
                                .scopes
                                .get(&it.id)
                                .map(|sampler| {
                                    sampler.traces_with_count_edge(
                                        scope_time_div,
                                        scope_time_pos,
                                        scope_trigger,
                                        scope_trig_level,
                                        scope_trig_rising,
                                        &instruments::SCOPE_COLORS,
                                        None,
                                        n,
                                        h_divs,
                                    )
                                })
                                .unwrap_or_else(instruments::empty_scope_traces)
                        }
                        Part::LogicAnalyzer(la) => {
                            let h_divs = drawable::la_canvas_h_divs(la.basic_x, la.basic_y);
                            let n = instruments::canvas_la_display_columns(h_divs);
                            circuit
                                .instruments
                                .las
                                .get(&it.id)
                                .map(|sampler| {
                                    sampler.traces_with_count(
                                        la_time_div,
                                        la_time_pos,
                                        la_trigger,
                                        la_thr,
                                        &instruments::LA_COLORS,
                                        Some(la_thr),
                                        n,
                                        h_divs,
                                    )
                                })
                                .unwrap_or_else(instruments::empty_la_traces)
                        }
                        _ => continue,
                    };
                    active_plot_ids.push(it.id.clone());
                    if self.plot_item_traces.get(&it.id) != Some(&next_buf) {
                        self.plot_item_traces.insert(it.id.clone(), next_buf);
                        dirty_plot_ids.push(it.id.clone());
                    }
                }
                self.plot_item_traces
                    .retain(|id, _| active_plot_ids.iter().any(|a| a == id));

                // Extract traces for each virtual wire scope shown in the overlay.
                if self.extract_wire_scope_traces() {
                    plots_changed = true;
                }
            }
        }
        let changed_ids: Vec<String> = self
            .readings
            .iter()
            .filter(|(id, reading)| prev_readings.get(*id) != Some(*reading))
            .map(|(id, _)| id.clone())
            .chain(
                prev_readings
                    .keys()
                    .filter(|id| !self.readings.contains_key(*id))
                    .cloned(),
            )
            .collect();
        for id in changed_ids {
            self.dirty.mark_item(&id);
        }
        for id in dirty_plot_ids {
            self.dirty.mark_item(&id);
        }
        Change {
            plots: plots_changed,
            ..Change::default()
        }
    }

    fn dirty_plot_items(&mut self) {
        let plot_ids: Vec<String> = self
            .scene
            .items()
            .iter()
            .filter(|it| matches!(&it.kind, Part::Oscope(_) | Part::LogicAnalyzer(_)))
            .map(|it| it.id.clone())
            .collect();
        for id in plot_ids {
            self.dirty.mark_item(&id);
        }
    }

    /// C++ Probe::updateStep: an unconnected tip reads the pin or wire under it.
    pub(crate) fn apply_probe_hover(&mut self) {
        let probes: Vec<(String, String, f64, f64)> = self
            .scene
            .items()
            .iter()
            .filter_map(|it| {
                if !matches!(&it.kind, Part::Probe(_)) {
                    return None;
                }
                let pin = with_pin_id(&it.id, PIN_INPIN, |pin_id| {
                    if self.scene.pin_connected(pin_id) {
                        return None;
                    }
                    it.pins().into_iter().find(|p| p.id == pin_id)
                })?;
                let tip = it.pin_scene_pos(&pin);
                Some((it.id.clone(), pin.id, tip.x, tip.y))
            })
            .collect();
        for (id, pin_id, x, y) in probes {
            let tip = Point::new(x, y);
            let v = self.hover_voltage_at(tip, &pin_id).unwrap_or(0.0);
            self.pin_volts.insert(pin_id, v);
            let _ = id;
        }
    }

    pub(crate) fn hover_voltage_at(&self, tip: Point, except_pin: &str) -> Option<f64> {
        if let Some(p) = self.scene.hit_pin(tip) {
            if p.id != except_pin {
                return self.pin_volts.get(&p.id).copied();
            }
        }
        if let Some(widx) = self.scene.hit_wire(tip) {
            let start = &self.scene.wires()[widx].start_pin;
            return self.pin_volts.get(start).copied();
        }
        Some(0.0)
    }

    pub fn readings(&self) -> &std::collections::HashMap<String, crate::instruments::ReadingView> {
        &self.readings
    }

    pub fn set_reading(&mut self, id: impl Into<String>, reading: crate::instruments::ReadingView) {
        self.readings.insert(id.into(), reading);
    }

    pub fn scope_traces(&self) -> &crate::plot::PlotBuffer {
        &self.scope_traces
    }

    /// Live samples for the on-canvas oscope screen, using the same square-cell
    /// horizontal division span as the expanded oscilloscope window. `None` when
    /// this item has no sampler (idle / not in the running circuit).
    pub fn live_scope_traces(&self, item_id: &str) -> Option<crate::plot::PlotBuffer> {
        let circuit = self.running.as_ref()?;
        let sampler = circuit.instruments.scopes.get(item_id)?;
        let (basic_x, basic_y) = self
            .scene
            .item_by_id(item_id)
            .and_then(|it| match &it.kind {
                Part::Oscope(osc) => Some((osc.basic_x, osc.basic_y)),
                _ => None,
            })
            .unwrap_or((135, 135));
        let h_divs = drawable::oscope_canvas_h_divs(basic_x, basic_y);
        let n = instruments::canvas_scope_display_columns(h_divs);
        Some(sampler.traces_with_count_edge(
            self.scope_time_div,
            self.scope_time_pos,
            self.scope_trigger,
            self.scope_trig_level,
            self.scope_trig_rising,
            &instruments::SCOPE_COLORS,
            None,
            n,
            h_divs,
        ))
    }

    /// Live samples for the on-canvas logic analyzer screen, using square
    /// time-column divisions matching the expanded logic-analyzer window. `None`
    /// when this item has no sampler (idle / not in the running circuit).
    pub fn live_la_traces(&self, item_id: &str) -> Option<crate::plot::PlotBuffer> {
        let circuit = self.running.as_ref()?;
        let sampler = circuit.instruments.las.get(item_id)?;
        let (basic_x, basic_y) = self
            .scene
            .item_by_id(item_id)
            .and_then(|it| match &it.kind {
                Part::LogicAnalyzer(la) => Some((la.basic_x, la.basic_y)),
                _ => None,
            })
            .unwrap_or((135, 135));
        let h_divs = drawable::la_canvas_h_divs(basic_x, basic_y);
        let n = instruments::canvas_la_display_columns(h_divs);
        let la_thr = 0.5 * (self.la_threshold_r + self.la_threshold_f);
        Some(sampler.traces_with_count(
            self.la_time_div,
            self.la_time_pos,
            self.la_trigger,
            la_thr,
            &instruments::LA_COLORS,
            Some(la_thr),
            n,
            h_divs,
        ))
    }

    pub fn la_traces(&self) -> &crate::plot::PlotBuffer {
        &self.la_traces
    }

    /// Serialize captured data for a specific logic analyzer item to VCD format.
    pub fn export_la_vcd_for(&self, item_id: &str) -> Result<String, String> {
        let circuit = self
            .running
            .as_ref()
            .ok_or_else(|| "Simulation is not running.".to_string())?;
        let sampler = circuit
            .instruments
            .las
            .get(item_id)
            .ok_or_else(|| format!("No logic analyzer capture found for '{item_id}'."))?;
        let (tunnels, time_step) = self
            .scene
            .item_by_id(item_id)
            .and_then(|it| match &it.kind {
                Part::LogicAnalyzer(la) => Some((la.ch_tunnels(), la.time_step)),
                _ => None,
            })
            .unwrap_or_else(|| (Vec::new(), 1000));
        let names: Vec<&str> = tunnels.iter().map(String::as_str).collect();
        Ok(sampler.export_vcd(&names, time_step, self.la_threshold_r, self.la_threshold_f))
    }

    /// Serialize the active logic analyzer capture to VCD format.
    pub fn export_la_vcd(&self) -> Result<String, String> {
        let circuit = self
            .running
            .as_ref()
            .ok_or_else(|| "Simulation is not running.".to_string())?;
        if let Some(it) = self.scene.items().iter().find(|it| {
            matches!(&it.kind, Part::LogicAnalyzer(_))
                && circuit.instruments.las.contains_key(&it.id)
        }) {
            return self.export_la_vcd_for(&it.id);
        }
        if let Some((id, _)) = circuit.instruments.las.iter().next() {
            return self.export_la_vcd_for(id);
        }
        Err("No logic analyzer capture available.".to_string())
    }

    /// Write VCD files automatically for every `LogicAnalyzer` with `auto_export == true`.
    /// Target path is `<circuit_dir>/<circuit_stem>_<la_id>.vcd`; unsaved circuits skip cleanly.
    pub fn auto_export_la_vcd(&self) -> Vec<PathBuf> {
        let Some(circuit) = self.running.as_ref() else {
            return Vec::new();
        };
        let mut written = Vec::new();
        let circuit_path = self.file_path().filter(|p| !p.trim().is_empty());

        for it in self.scene.items() {
            let Part::LogicAnalyzer(la) = &it.kind else {
                continue;
            };
            if !la.auto_export {
                continue;
            }
            let Some(sampler) = circuit.instruments.las.get(&it.id) else {
                continue;
            };
            if sampler.is_empty() {
                continue;
            }
            let Some(cp) = circuit_path else {
                crate::logging::log_sim(format!(
                    "AutoExport skipped for {}: save circuit first",
                    it.id
                ));
                continue;
            };
            let base = Path::new(cp);
            let stem = base
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("circuit");
            let safe_id: String = it
                .id
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            let file_name = format!("{stem}_{safe_id}.vcd");
            let dest = match base.parent() {
                Some(dir) if !dir.as_os_str().is_empty() => dir.join(file_name),
                _ => PathBuf::from(file_name),
            };
            let tunnels = la.ch_tunnels();
            let names: Vec<&str> = tunnels.iter().map(String::as_str).collect();
            let vcd = sampler.export_vcd(
                &names,
                la.time_step,
                self.la_threshold_r,
                self.la_threshold_f,
            );
            match fs::write(&dest, vcd) {
                Ok(()) => {
                    crate::logging::log_sim(format!("Auto-exported VCD: {}", dest.display()));
                    written.push(dest);
                }
                Err(e) => {
                    crate::logging::log_sim(format!(
                        "Failed to auto-export VCD for {} ({}): {e}",
                        it.id,
                        dest.display()
                    ));
                }
            }
        }
        written
    }

    /// Remember the expanded scope size and rebuild its trace when the time
    /// span changes. The schematic symbol keeps its own 10-division extraction.
    pub fn set_scope_view(&mut self, w: f64, h: f64) {
        if !w.is_finite() || !h.is_finite() {
            return;
        }
        let prev = crate::instruments::scope_h_divs(self.scope_view_w);
        self.scope_view_w = w;
        self.scope_view_h = h;
        let next = crate::instruments::scope_h_divs(self.scope_view_w);
        if (prev - next).abs() < 1e-3 && self.scope_traces.n > 0 {
            return;
        }
        let time_div = self.scope_time_div;
        let time_pos = self.scope_time_pos;
        let trigger = self.scope_trigger;
        let level = self.scope_trig_level;
        let rising = self.scope_trig_rising;
        let view_w = self.scope_view_w;
        let Some(sampler_buf) = self.running.as_ref().and_then(|c| {
            c.instruments
                .first_scope()
                .map(|s| scope_window_buffer(s, time_div, time_pos, trigger, level, rising, view_w))
        }) else {
            return;
        };
        self.scope_traces = sampler_buf;
    }

    /// Remember the expanded logic-analyzer size and rebuild when the number
    /// of time columns changes. Row height follows the window, so both axes count.
    pub fn set_la_view(&mut self, w: f64, h: f64) {
        if !w.is_finite() || !h.is_finite() {
            return;
        }
        let prev = crate::instruments::la_h_divs(self.la_view_w, self.la_view_h);
        self.la_view_w = w;
        self.la_view_h = h;
        let next = crate::instruments::la_h_divs(self.la_view_w, self.la_view_h);
        if (prev - next).abs() < 1e-3 && self.la_traces.n > 0 {
            return;
        }
        let time_div = self.la_time_div;
        let time_pos = self.la_time_pos;
        let trigger = self.la_trigger;
        let la_thr = 0.5 * (self.la_threshold_r + self.la_threshold_f);
        let view_w = self.la_view_w;
        let view_h = self.la_view_h;
        let Some(sampler_buf) = self.running.as_ref().and_then(|c| {
            c.instruments
                .first_la()
                .map(|s| la_window_buffer(s, time_div, time_pos, trigger, la_thr, view_w, view_h))
        }) else {
            return;
        };
        self.la_traces = sampler_buf;
    }

    pub fn set_scope_time_div(&mut self, v: f64) -> Change {
        self.scope_time_div = v.max(1e-12);
        let c = self.publish_instrument_views_inner(true);
        self.dirty_plot_items();
        c
    }

    pub fn set_scope_time_pos(&mut self, v: f64) -> Change {
        self.scope_time_pos = v;
        let c = self.publish_instrument_views_inner(true);
        self.dirty_plot_items();
        c
    }

    /// Change scope `time_div` while adjusting `time_pos` so the timestamp at
    /// horizontal screen fraction `anchor_fraction` (`0.0`..=`1.0`) stays fixed.
    pub fn zoom_scope_at(&mut self, new_time_div: f64, anchor_fraction: f64) -> Change {
        if !new_time_div.is_finite() {
            return Change::default();
        }
        let old_time_div = self.scope_time_div;
        let clamped_new = new_time_div.max(1e-12);
        let h_divs = instruments::scope_h_divs(self.scope_view_w);
        let new_pos = match self
            .running
            .as_ref()
            .and_then(|c| c.instruments.first_scope())
        {
            Some(sampler) => sampler.zoomed_time_pos_edge(
                old_time_div,
                clamped_new,
                self.scope_time_pos,
                anchor_fraction,
                self.scope_trigger,
                self.scope_trig_level,
                self.scope_trig_rising,
                h_divs,
            ),
            None => instruments::zoomed_time_pos_untriggered(
                old_time_div,
                clamped_new,
                self.scope_time_pos,
                anchor_fraction,
                h_divs,
            ),
        };
        self.scope_time_div = clamped_new;
        self.scope_time_pos = new_pos;
        let c = self.publish_instrument_views_inner(true);
        self.dirty_plot_items();
        c
    }

    pub fn set_scope_volt_div(&mut self, ch: usize, v: f64) -> Change {
        if ch < 4 {
            self.scope_volt_div[ch] = v.max(1e-12);
        }
        let c = self.publish_instrument_views_inner(true);
        self.dirty_plot_items();
        c
    }

    pub fn set_scope_volt_pos(&mut self, ch: usize, v: f64) -> Change {
        if ch < 4 {
            self.scope_volt_pos[ch] = v;
        }
        let c = self.publish_instrument_views_inner(true);
        self.dirty_plot_items();
        c
    }

    pub fn set_scope_tracks(&mut self, tracks: i32) -> Change {
        self.scope_tracks = match tracks {
            2 => 2,
            4 => 4,
            _ => 1,
        };
        let c = self.publish_instrument_views_inner(true);
        self.dirty_plot_items();
        c
    }

    pub fn set_scope_hidden(&mut self, ch: usize, hide: bool) -> Change {
        if ch < 4 {
            self.scope_hidden[ch] = hide;
        }
        let c = self.publish_instrument_views_inner(true);
        self.dirty_plot_items();
        c
    }

    pub fn set_scope_trigger(&mut self, ch: i32) -> Change {
        self.scope_trigger = ch;
        let c = self.publish_instrument_views_inner(true);
        self.dirty_plot_items();
        c
    }

    pub fn set_scope_trig_level(&mut self, level: f64) -> Change {
        self.scope_trig_level = level;
        let c = self.publish_instrument_views_inner(true);
        self.dirty_plot_items();
        c
    }

    pub fn set_scope_trig_rising(&mut self, rising: bool) -> Change {
        self.scope_trig_rising = rising;
        let c = self.publish_instrument_views_inner(true);
        self.dirty_plot_items();
        c
    }

    pub fn set_scope_filter(&mut self, v: f64) -> Change {
        self.scope_filter = v.max(0.0);
        if let Some(circuit) = self.running.as_mut() {
            circuit.scope_filter = self.scope_filter;
        }
        self.dirty_plot_items();
        Change {
            plots: true,
            ..Change::default()
        }
    }

    pub fn set_la_time_div(&mut self, v: f64) -> Change {
        self.la_time_div = v.max(1e-12);
        let c = self.publish_instrument_views_inner(true);
        self.dirty_plot_items();
        c
    }

    pub fn set_la_time_pos(&mut self, v: f64) -> Change {
        self.la_time_pos = v;
        let c = self.publish_instrument_views_inner(true);
        self.dirty_plot_items();
        c
    }

    /// Change logic-analyzer `time_div` while adjusting `time_pos` so the
    /// timestamp at horizontal screen fraction `anchor_fraction` (`0.0`..=`1.0`)
    /// stays fixed.
    pub fn zoom_la_at(&mut self, new_time_div: f64, anchor_fraction: f64) -> Change {
        if !new_time_div.is_finite() {
            return Change::default();
        }
        let old_time_div = self.la_time_div;
        let clamped_new = new_time_div.max(1e-12);
        let h_divs = instruments::la_h_divs(self.la_view_w, self.la_view_h);
        let la_thr = 0.5 * (self.la_threshold_r + self.la_threshold_f);
        let new_pos = match self.running.as_ref().and_then(|c| c.instruments.first_la()) {
            Some(sampler) => sampler.zoomed_time_pos(
                old_time_div,
                clamped_new,
                self.la_time_pos,
                anchor_fraction,
                self.la_trigger,
                la_thr,
                h_divs,
            ),
            None => instruments::zoomed_time_pos_untriggered(
                old_time_div,
                clamped_new,
                self.la_time_pos,
                anchor_fraction,
                h_divs,
            ),
        };
        self.la_time_div = clamped_new;
        self.la_time_pos = new_pos;
        let c = self.publish_instrument_views_inner(true);
        self.dirty_plot_items();
        c
    }

    pub fn set_la_trigger(&mut self, ch: i32) -> Change {
        self.la_trigger = ch;
        if let Some(circuit) = self.running.as_mut() {
            circuit.la_trigger = ch;
        }
        let c = self.publish_instrument_views_inner(true);
        self.dirty_plot_items();
        c
    }

    pub fn set_la_thresholds(&mut self, rise: f64, fall: f64) -> Change {
        self.la_threshold_r = rise;
        self.la_threshold_f = fall;
        if let Some(circuit) = self.running.as_mut() {
            circuit.la_threshold_r = rise;
            circuit.la_threshold_f = fall;
        }
        let c = self.publish_instrument_views_inner(true);
        self.dirty_plot_items();
        c
    }

    pub fn scope_time_div(&self) -> f64 {
        self.scope_time_div
    }

    pub fn scope_time_pos(&self) -> f64 {
        self.scope_time_pos
    }

    pub fn scope_volt_div(&self) -> [f64; 4] {
        self.scope_volt_div
    }

    pub fn scope_volt_pos(&self) -> [f64; 4] {
        self.scope_volt_pos
    }

    pub fn scope_tracks(&self) -> i32 {
        self.scope_tracks
    }

    pub fn scope_hidden(&self) -> [bool; 4] {
        self.scope_hidden
    }

    pub fn scope_trigger(&self) -> i32 {
        self.scope_trigger
    }

    pub fn scope_trig_level(&self) -> f64 {
        self.scope_trig_level
    }

    pub fn scope_trig_rising(&self) -> bool {
        self.scope_trig_rising
    }

    pub fn auto_scale_scope(&self, ch: usize) -> Option<crate::instruments::AutoScaleResult> {
        let h_divs = crate::instruments::scope_h_divs(self.scope_view_w);
        let v_divs =
            crate::instruments::scope_v_divs_per_track(self.scope_view_h, self.scope_tracks);
        if let Some(scope) = self
            .running
            .as_ref()
            .and_then(|c| c.instruments.first_scope())
        {
            if let Some(res) = scope.auto_scale_for(ch, h_divs, v_divs) {
                return Some(res);
            }
        }
        if let Some(channel) = self.scope_traces.channels.get(ch) {
            if channel.samples.len() >= 2 && channel.connected {
                let mut min_v = f64::INFINITY;
                let mut max_v = f64::NEG_INFINITY;
                for &v in &channel.samples {
                    if v < min_v {
                        min_v = v;
                    }
                    if v > max_v {
                        max_v = v;
                    }
                }
                let v_divs = crate::instruments::scope_v_divs_per_track(
                    self.scope_view_h,
                    self.scope_tracks,
                );
                let (volt_div, volt_pos) = crate::instruments::fit_volt_div(min_v, max_v, v_divs);
                return Some(crate::instruments::AutoScaleResult {
                    volt_div,
                    volt_pos,
                    time_div: None,
                });
            }
        }
        None
    }

    pub fn auto_scale_scope_all(&self) -> crate::instruments::AutoScaleAllResult {
        let h_divs = crate::instruments::scope_h_divs(self.scope_view_w);
        let v_divs =
            crate::instruments::scope_v_divs_per_track(self.scope_view_h, self.scope_tracks);
        if let Some(scope) = self
            .running
            .as_ref()
            .and_then(|c| c.instruments.first_scope())
        {
            return scope.auto_scale_all_for(h_divs, v_divs);
        }
        let mut results = Vec::new();
        for ch in 0..4 {
            results.push(self.auto_scale_scope(ch));
        }
        crate::instruments::AutoScaleAllResult {
            channels: results,
            time_div: None,
        }
    }

    pub fn la_time_div(&self) -> f64 {
        self.la_time_div
    }

    pub fn la_time_pos(&self) -> f64 {
        self.la_time_pos
    }

    pub fn la_trigger(&self) -> i32 {
        self.la_trigger
    }

    pub fn la_threshold_r(&self) -> f64 {
        self.la_threshold_r
    }

    pub fn la_threshold_f(&self) -> f64 {
        self.la_threshold_f
    }

    pub(crate) fn extract_wire_scope_traces(&mut self) -> bool {
        let Some(circuit) = self.running.as_ref() else {
            let had = !self.wire_scope_traces.is_empty();
            self.wire_scope_traces.clear();
            return had;
        };
        let h_divs = instruments::overlay_scope_h_divs(self.wire_scope_view_w);
        let n = instruments::display_columns(h_divs);
        let mut changed = false;
        let mut active_ws_ids = Vec::with_capacity(self.scene.wire_scopes.len());
        for ws in &self.scene.wire_scopes {
            active_ws_ids.push(ws.id.clone());
            let next_buf = circuit
                .instruments
                .wire_scopes
                .get(&ws.id)
                .map(|sampler| {
                    sampler.traces_with_count_edge(
                        ws.time_div,
                        ws.time_pos,
                        -1,
                        0.0,
                        true,
                        &instruments::SCOPE_COLORS,
                        None,
                        n,
                        h_divs,
                    )
                })
                .unwrap_or_else(instruments::empty_scope_traces);
            if self.wire_scope_traces.get(&ws.id) != Some(&next_buf) {
                self.wire_scope_traces.insert(ws.id.clone(), next_buf);
                changed = true;
            }
        }
        let prev_ws_len = self.wire_scope_traces.len();
        self.wire_scope_traces
            .retain(|id, _| active_ws_ids.iter().any(|a| a == id));
        if self.wire_scope_traces.len() != prev_ws_len {
            changed = true;
        }
        changed
    }

    pub(crate) fn refresh_wire_scope_traces(&mut self) -> Change {
        let plots = self.extract_wire_scope_traces();
        Change {
            plots,
            ..Change::default()
        }
    }
}

fn scope_window_buffer(
    sampler: &crate::instruments::ScopeSampler,
    time_div: f64,
    time_pos: f64,
    trigger: i32,
    level: f64,
    rising: bool,
    view_w: f64,
) -> crate::plot::PlotBuffer {
    let h_divs = crate::instruments::scope_h_divs(view_w);
    let n = crate::instruments::display_columns(h_divs);
    sampler.traces_with_count_edge(
        time_div,
        time_pos,
        trigger,
        level,
        rising,
        &crate::instruments::SCOPE_COLORS,
        None,
        n,
        h_divs,
    )
}

fn la_window_buffer(
    sampler: &crate::instruments::ScopeSampler,
    time_div: f64,
    time_pos: f64,
    trigger: i32,
    level: f64,
    view_w: f64,
    view_h: f64,
) -> crate::plot::PlotBuffer {
    let h_divs = crate::instruments::la_h_divs(view_w, view_h);
    let n = crate::instruments::display_columns(h_divs);
    sampler.traces_with_count(
        time_div,
        time_pos,
        trigger,
        level,
        &crate::instruments::LA_COLORS,
        Some(level),
        n,
        h_divs,
    )
}

fn compute_wire_currents(
    scene: &crate::canvas::Scene,
    circuit: &crate::Circuit,
) -> std::collections::HashMap<String, f64> {
    use crate::canvas::scene::wires::pin_belongs;
    use rustc_hash::{FxHashMap, FxHashSet};

    let mut result = std::collections::HashMap::new();

    let node_ids: FxHashSet<String> = scene
        .items()
        .iter()
        .filter(|it| it.is_node())
        .map(|it| it.id.clone())
        .collect();

    let pin_to_vertex = |pin_id: &str| -> String {
        for nid in &node_ids {
            if pin_belongs(pin_id, std::slice::from_ref(nid)) {
                return format!("node:{nid}");
            }
        }
        format!("pin:{pin_id}")
    };

    let mut vertex_to_idx: FxHashMap<String, usize> = FxHashMap::default();
    let mut vertex_keys: Vec<String> = Vec::new();

    let mut get_vertex = |key: String| -> usize {
        if let Some(&idx) = vertex_to_idx.get(&key) {
            idx
        } else {
            let idx = vertex_keys.len();
            vertex_to_idx.insert(key.clone(), idx);
            vertex_keys.push(key);
            idx
        }
    };

    let mut edges: Vec<(String, usize, usize)> = Vec::new();
    for w in scene.wires() {
        if w.closed() {
            if let Some(end_pin) = &w.end_pin {
                let u = get_vertex(pin_to_vertex(&w.start_pin));
                let v = get_vertex(pin_to_vertex(end_pin));
                edges.push((w.id.clone(), u, v));
            }
        }
    }

    let num_v = vertex_keys.len();
    if num_v == 0 || edges.is_empty() {
        return result;
    }

    let mut inj_current = vec![0.0; num_v];
    for (i, key) in vertex_keys.iter().enumerate() {
        if let Some(pin_id) = key.strip_prefix("pin:") {
            inj_current[i] = circuit.current_out_of_pin(pin_id).unwrap_or(0.0);
        }
    }

    // Union-Find to partition into connected components
    let mut parent: Vec<usize> = (0..num_v).collect();
    fn find(p: &mut [usize], i: usize) -> usize {
        if p[i] != i {
            let root = find(p, p[i]);
            p[i] = root;
        }
        p[i]
    }
    for &(_, u, v) in &edges {
        let root_u = find(&mut parent, u);
        let root_v = find(&mut parent, v);
        if root_u != root_v {
            parent[root_u] = root_v;
        }
    }

    let mut comp_verts: FxHashMap<usize, Vec<usize>> = FxHashMap::default();
    for i in 0..num_v {
        let root = find(&mut parent, i);
        comp_verts.entry(root).or_default().push(i);
    }

    let mut comp_edges: FxHashMap<usize, Vec<usize>> = FxHashMap::default();
    for (e_idx, &(_, u, _)) in edges.iter().enumerate() {
        let root = find(&mut parent, u);
        comp_edges.entry(root).or_default().push(e_idx);
    }

    for (root, verts) in comp_verts {
        let Some(c_edges) = comp_edges.get(&root) else {
            continue;
        };
        let nv = verts.len();
        if nv < 2 || c_edges.is_empty() {
            continue;
        }

        if nv == 2 && c_edges.len() == 1 {
            let (wire_id, u, v) = &edges[c_edges[0]];
            let i_u = inj_current[*u];
            let i_v = inj_current[*v];
            let curr = if i_u.abs() > 1e-12 {
                i_u
            } else if i_v.abs() > 1e-12 {
                -i_v
            } else {
                0.0
            };
            if curr.abs() > 1e-12 {
                result.insert(wire_id.clone(), curr);
            }
            continue;
        }

        let mut local_map = FxHashMap::default();
        for (local_i, &v) in verts.iter().enumerate() {
            local_map.insert(v, local_i);
        }

        let mut b = vec![0.0; nv];
        for (local_i, &v) in verts.iter().enumerate() {
            b[local_i] = inj_current[v];
        }

        let sum_b: f64 = b.iter().sum();
        let mean_b = sum_b / (nv as f64);
        for val in &mut b {
            *val -= mean_b;
        }

        let mut l = vec![vec![0.0; nv]; nv];
        for &e_idx in c_edges {
            let (_, u, v) = &edges[e_idx];
            let lu = local_map[u];
            let lv = local_map[v];
            if lu != lv {
                l[lu][lu] += 1.0;
                l[lv][lv] += 1.0;
                l[lu][lv] -= 1.0;
                l[lv][lu] -= 1.0;
            }
        }

        let m = nv - 1;
        let mut a = vec![vec![0.0; m]; m];
        let mut rhs = vec![0.0; m];
        for i in 0..m {
            rhs[i] = b[i];
            for j in 0..m {
                a[i][j] = l[i][j];
            }
        }

        if let Some(x) = solve_linear(&a, &rhs) {
            let mut v_pot = vec![0.0; nv];
            for i in 0..m {
                v_pot[i] = x[i];
            }
            v_pot[nv - 1] = 0.0;
            for &e_idx in c_edges {
                let (wire_id, u, v) = &edges[e_idx];
                let lu = local_map[u];
                let lv = local_map[v];
                let curr = v_pot[lu] - v_pot[lv];
                if curr.abs() > 1e-12 {
                    result.insert(wire_id.clone(), curr);
                }
            }
        } else {
            for &e_idx in c_edges {
                let (wire_id, u, v) = &edges[e_idx];
                let i_u = inj_current[*u];
                let i_v = inj_current[*v];
                let curr = if i_u.abs() > 1e-12 {
                    i_u
                } else if i_v.abs() > 1e-12 {
                    -i_v
                } else {
                    0.0
                };
                if curr.abs() > 1e-12 {
                    result.insert(wire_id.clone(), curr);
                }
            }
        }
    }

    result
}

fn solve_linear(a: &[Vec<f64>], b: &[f64]) -> Option<Vec<f64>> {
    let n = b.len();
    if n == 0 {
        return Some(Vec::new());
    }
    let mut mat: Vec<Vec<f64>> = a.iter().map(|row| row[..n].to_vec()).collect();
    let mut rhs = b.to_vec();

    for i in 0..n {
        let mut max_row = i;
        let mut max_val = mat[i][i].abs();
        for k in (i + 1)..n {
            if mat[k][i].abs() > max_val {
                max_val = mat[k][i].abs();
                max_row = k;
            }
        }
        if max_val < 1e-12 {
            return None;
        }
        mat.swap(i, max_row);
        rhs.swap(i, max_row);

        for k in (i + 1)..n {
            let factor = mat[k][i] / mat[i][i];
            rhs[k] -= factor * rhs[i];
            for j in i..n {
                mat[k][j] -= factor * mat[i][j];
            }
        }
    }

    let mut x = vec![0.0; n];
    for i in (0..n).rev() {
        let mut sum = rhs[i];
        for j in (i + 1)..n {
            sum -= mat[i][j] * x[j];
        }
        x[i] = sum / mat[i][i];
    }
    Some(x)
}

fn reset_part_visual_state(part: &mut Part) {
    match part {
        Part::DcMotor(motor) => {
            motor.speed = 0.0;
        }
        Part::TftDisplay(tft) => {
            tft.fb.clear();
            tft.last_sync_seq = 0;
            tft.image_cache = None;
        }
        Part::Pcf8833(pcf) => {
            pcf.fb.clear();
            pcf.last_sync_seq = 0;
            pcf.image_cache = None;
        }
        Part::Subcircuit(subc) => {
            for ch in &mut subc.board_children {
                reset_part_visual_state(&mut ch.part);
            }
        }
        _ => {}
    }
}

fn collect_board_child_volts(
    subc: &Subcircuit,
    instance_id: &str,
    circuit: &Circuit,
    new_volts: &mut HashMap<String, f64>,
) {
    for ch in &subc.board_children {
        let sim_id = subc.child_sim_id(instance_id, &ch.inner_id);
        for pin_id in subcircuit::part_pin_ids(&sim_id, &ch.part) {
            if let Some(v) = circuit.pin_voltage(&pin_id) {
                new_volts.insert(pin_id, v);
            }
        }
        if let Part::Subcircuit(nested) = ch.part.as_ref() {
            collect_board_child_volts(nested, &sim_id, circuit, new_volts);
        }
    }
}

fn sync_part_from_circuit(part: &mut Part, sim_id: &str, circuit: &Circuit) -> (bool, bool) {
    let mut dirty = false;
    let mut anim = false;
    match part {
        Part::DcMotor(motor) => {
            if let Some(comp) = circuit.components().iter().find(|c| c.id == sim_id) {
                if let Kind::DcMotor {
                    speed: s, angle: a, ..
                } = comp.kind
                {
                    if (motor.speed - s).abs() > 1e-6 || (motor.angle - a).abs() > 1e-4 {
                        motor.speed = s;
                        motor.angle = a;
                        anim = true;
                        dirty = true;
                    }
                }
            }
        }
        Part::Relay(relay) => {
            if let Some(comp) = circuit.components().iter().find(|c| c.id == sim_id) {
                if let Kind::Relay { active: a, .. } = comp.kind {
                    if relay.active != a {
                        relay.active = a;
                        dirty = true;
                    }
                }
            }
        }
        Part::Servo(servo) => {
            if let Some(comp) = circuit.components().iter().find(|c| c.id == sim_id) {
                if let Kind::Servo { pos: p, .. } = comp.kind {
                    if (servo.pos - p).abs() > 1e-3 {
                        servo.pos = p;
                        dirty = true;
                        anim = true;
                    }
                }
            }
        }
        Part::Stepper(motor) => {
            if let Some(comp) = circuit.components().iter().find(|c| c.id == sim_id) {
                if let Kind::Stepper { angle: a, .. } = comp.kind {
                    if (motor.angle - a).abs() > 1e-4 {
                        motor.angle = a;
                        dirty = true;
                        anim = true;
                    }
                }
            }
        }
        Part::TftDisplay(tft_part) => {
            if let Some(comp) = circuit.components().iter().find(|c| c.id == sim_id) {
                if let Kind::TftDisplay { tft, .. } = &comp.kind {
                    if tft_part.last_sync_seq != tft.dirty_seq {
                        tft_part.last_sync_seq = tft.dirty_seq;
                        tft_part.bgr = tft.bgr;
                        let active_fb = if tft.display_on && !tft.sleep {
                            &tft.fb[..]
                        } else {
                            &[][..]
                        };
                        tft_part.fb.clear();
                        tft_part.fb.extend_from_slice(active_fb);
                        tft_part.update_image_cache();
                        dirty = true;
                    }
                }
            }
        }
        Part::Pcf8833(pcf_part) => {
            if let Some(comp) = circuit.components().iter().find(|c| c.id == sim_id) {
                if let Kind::Pcf8833Display { pcf, .. } = &comp.kind {
                    if pcf_part.last_sync_seq != pcf.tft.dirty_seq {
                        pcf_part.last_sync_seq = pcf.tft.dirty_seq;
                        let active_fb = if pcf.tft.display_on && !pcf.tft.sleep {
                            &pcf.tft.fb[..]
                        } else {
                            &[][..]
                        };
                        pcf_part.fb.clear();
                        pcf_part.fb.extend_from_slice(active_fb);
                        pcf_part.update_image_cache();
                        dirty = true;
                    }
                }
            }
        }
        Part::Potentiometer(pot) => {
            if let Some(comp) = circuit.components().iter().find(|c| c.id == sim_id) {
                if let Kind::Potentiometer { resistance, wiper } = comp.kind {
                    if (pot.wiper - wiper).abs() > 1e-6
                        || (pot.resistance - resistance).abs() > 1e-6
                    {
                        pot.wiper = wiper;
                        pot.resistance = resistance;
                        dirty = true;
                        anim = true;
                    }
                }
            }
        }
        Part::VarResistor(vr) => {
            if let Some(comp) = circuit.components().iter().find(|c| c.id == sim_id) {
                if let Kind::VarResistor { resistance } = comp.kind {
                    if (vr.resistance - resistance).abs() > 1e-6 {
                        vr.resistance = resistance;
                        dirty = true;
                        anim = true;
                    }
                }
            }
        }
        Part::VarCapacitor(vc) => {
            if let Some(comp) = circuit.components().iter().find(|c| c.id == sim_id) {
                if let Kind::VarCapacitor { capacitance, .. } = comp.kind {
                    if (vc.capacitance - capacitance).abs() > 1e-15 {
                        vc.capacitance = capacitance;
                        dirty = true;
                        anim = true;
                    }
                }
            }
        }
        Part::VarInductor(vl) => {
            if let Some(comp) = circuit.components().iter().find(|c| c.id == sim_id) {
                if let Kind::VarInductor { inductance, .. } = comp.kind {
                    if (vl.inductance - inductance).abs() > 1e-15 {
                        vl.inductance = inductance;
                        dirty = true;
                        anim = true;
                    }
                }
            }
        }
        Part::Ldr(ldr) => {
            if let Some(comp) = circuit.components().iter().find(|c| c.id == sim_id) {
                if let Kind::Ldr { lux, .. } = comp.kind {
                    if (ldr.lux - lux).abs() > 1e-6 {
                        ldr.lux = lux;
                        dirty = true;
                        anim = true;
                    }
                }
            }
        }
        Part::Csource(cs) => {
            if let Some(comp) = circuit.components().iter().find(|c| c.id == sim_id) {
                if let Kind::Csource {
                    control_pins,
                    curr_source,
                    volt,
                    current,
                    ..
                } = comp.kind
                {
                    if !control_pins {
                        if curr_source && (cs.current - current).abs() > 1e-6 {
                            cs.current = current;
                            dirty = true;
                            anim = true;
                        } else if !curr_source && (cs.volt - volt).abs() > 1e-6 {
                            cs.volt = volt;
                            dirty = true;
                            anim = true;
                        }
                    }
                }
            }
        }
        Part::VoltSource(vs) => {
            if let Some(comp) = circuit.components().iter().find(|c| c.id == sim_id) {
                if let Kind::VoltSource { value, .. } = comp.kind {
                    if (vs.value - value).abs() > 1e-6 {
                        vs.value = value;
                        dirty = true;
                        anim = true;
                    }
                }
            }
        }
        Part::CurrSource(cs) => {
            if let Some(comp) = circuit.components().iter().find(|c| c.id == sim_id) {
                if let Kind::CurrSource { value, .. } = comp.kind {
                    if (cs.value - value).abs() > 1e-6 {
                        cs.value = value;
                        dirty = true;
                        anim = true;
                    }
                }
            }
        }
        Part::Dial(dial) => {
            if let Some(comp) = circuit.components().iter().find(|c| c.id == sim_id) {
                if let Kind::Dial { value, .. } = comp.kind {
                    if (dial.value - value).abs() > 1e-6 {
                        dial.value = value;
                        dirty = true;
                        anim = true;
                    }
                }
            }
        }
        Part::Shape(shape) => {
            if shape.shape_kind == ShapeKind::Text {
                if let Some(comp) = circuit.components().iter().find(|c| c.id == sim_id) {
                    if let Kind::Shape { ref text, .. } = comp.kind {
                        if shape.text != *text {
                            shape.text = text.clone();
                            dirty = true;
                            anim = true;
                        }
                    }
                }
            }
        }
        Part::Subcircuit(subc) => {
            let num_id = subcircuit::instance_num_id(sim_id, &subc.device);
            for ch in &mut subc.board_children {
                let ch_sim_id = format!("{num_id}@{}", ch.inner_id);
                let (cd, ca) = sync_part_from_circuit(&mut ch.part, &ch_sim_id, circuit);
                dirty |= cd;
                anim |= ca;
            }
        }
        _ => {}
    }
    (dirty, anim)
}

fn board_children_dirty(
    subc: &Subcircuit,
    instance_id: &str,
    circuit: &Circuit,
    old_volts: &HashMap<String, f64>,
    new_volts: &HashMap<String, f64>,
    analog_visual: &mut HashMap<String, i32>,
) -> bool {
    let mut dirty = false;
    for ch in &subc.board_children {
        let sim_id = subc.child_sim_id(instance_id, &ch.inner_id);
        for pin_id in subcircuit::part_pin_ids(&sim_id, &ch.part) {
            let old_high = old_volts.get(&pin_id).map(|v| dirty::pin_logic_high(*v));
            let new_high = new_volts.get(&pin_id).map(|v| dirty::pin_logic_high(*v));
            if old_high != new_high {
                dirty = true;
            }
        }
        if let Some(bucket) = dirty::analog_visual_bucket_for_part(&ch.part, &sim_id, circuit) {
            if analog_visual.get(&sim_id) != Some(&bucket) {
                dirty = true;
                analog_visual.insert(sim_id.clone(), bucket);
            }
        }
        if let Part::Subcircuit(nested) = ch.part.as_ref() {
            if board_children_dirty(
                nested,
                &sim_id,
                circuit,
                old_volts,
                new_volts,
                analog_visual,
            ) {
                dirty = true;
            }
        }
    }
    dirty
}

fn eval_part_overload(
    canvas: &Canvas,
    part: &Part,
    sim_id: &str,
    prev_state: &ItemOverloadState,
) -> ItemOverloadState {
    match part {
        Part::ElCapacitor(_) => {
            let v_pos = canvas.item_pin_voltage(sim_id, PIN_LEFT).unwrap_or(0.0);
            let v_neg = canvas.item_pin_voltage(sim_id, PIN_RIGHT).unwrap_or(0.0);
            overload::eval_el_capacitor(v_pos, v_neg)
        }
        Part::Led(p) => {
            let current = canvas
                .item_pin_current(sim_id, PIN_LEFT)
                .unwrap_or(0.0)
                .abs();
            overload::eval_led(
                current,
                p.max_current,
                prev_state.warning,
                prev_state.crashed,
            )
        }
        Part::SevenSegment(p) => {
            let current = canvas.led_max_die_current(sim_id).unwrap_or(0.0);
            overload::eval_led(
                current,
                p.max_current,
                prev_state.warning,
                prev_state.crashed,
            )
        }
        Part::LedBar(p) => {
            let current = canvas.led_max_die_current(sim_id).unwrap_or(0.0);
            overload::eval_led(
                current,
                p.max_current,
                prev_state.warning,
                prev_state.crashed,
            )
        }
        Part::LedMatrix(p) => {
            let current = canvas.led_max_die_current(sim_id).unwrap_or(0.0);
            overload::eval_led(
                current,
                p.max_current,
                prev_state.warning,
                prev_state.crashed,
            )
        }
        Part::RgbLed(p) => {
            let r_cur = canvas
                .item_pin_current(sim_id, PIN_RGB_R)
                .unwrap_or(0.0)
                .abs();
            let g_cur = canvas
                .item_pin_current(sim_id, PIN_RGB_G)
                .unwrap_or(0.0)
                .abs();
            let b_cur = canvas
                .item_pin_current(sim_id, PIN_RGB_B)
                .unwrap_or(0.0)
                .abs();
            overload::eval_rgb_led_per_channel(
                [r_cur, g_cur, b_cur],
                [p.i_max_r, p.i_max_g, p.i_max_b],
                prev_state.warning,
                prev_state.crashed,
            )
        }
        Part::Lamp(p) => {
            let current = canvas
                .item_pin_current(sim_id, PIN_LEFT)
                .unwrap_or(0.0)
                .abs();
            let max_cur = if p.voltage > 1e-6 {
                p.power / p.voltage
            } else {
                1.0
            };
            overload::eval_lamp(current, max_cur, prev_state.warning, prev_state.crashed)
        }
        Part::Diode(p) => {
            let current = canvas
                .item_pin_current(sim_id, PIN_LEFT)
                .unwrap_or(0.0)
                .abs();
            overload::eval_diode(
                current,
                p.max_current,
                prev_state.warning,
                prev_state.crashed,
            )
        }
        Part::Voltmeter(_) | Part::Ammeter(_) => {
            let meter_val = canvas
                .running
                .as_ref()
                .and_then(|c| c.instruments.meters.get(sim_id))
                .map(|s| s.value)
                .unwrap_or_else(|| {
                    let v_pos = canvas.item_pin_voltage(sim_id, PIN_LEFT).unwrap_or(0.0);
                    let v_neg = canvas.item_pin_voltage(sim_id, PIN_RIGHT).unwrap_or(0.0);
                    v_pos - v_neg
                });
            overload::eval_meter(meter_val.abs())
        }
        _ => ItemOverloadState::default(),
    }
}

fn load_companion_elf(firmware: &Path) {
    let mut candidates = vec![
        firmware.with_extension("elf"),
        firmware.with_extension("ino.elf"),
    ];
    let s = firmware.to_string_lossy();
    if let Some(prefix) = s.strip_suffix(".merged.bin") {
        candidates.push(PathBuf::from(format!("{prefix}.elf")));
    }
    let session = DebugSession::global();
    for cand in candidates {
        if session.load_elf_if_changed(&cand) {
            return;
        }
    }
}

impl Canvas {
    fn active_debug_target_uid(&self, devices: &[ProgrammableDevice]) -> Option<String> {
        if let Some(aid) = self.active_device_id.as_deref()
            && !aid.is_empty()
        {
            if let Some(dev) = devices.iter().find(|d| d.uid == aid || d.id == aid) {
                return Some(dev.uid.clone());
            }
            return Some(aid.to_string());
        }
        devices
            .iter()
            .find(|d| d.is_active)
            .or_else(|| devices.first())
            .map(|d| d.uid.clone())
    }

    fn firmware_display_name(&self, uid: &str, raw_firmware: Option<&str>) -> Option<String> {
        if let Some(path) = self.firmware_path_for(uid) {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            if !name.is_empty() {
                return Some(name);
            }
        }
        let raw = raw_firmware?.trim();
        if raw.is_empty() {
            return None;
        }
        let name = Path::new(raw)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| raw.to_string());
        (!name.is_empty()).then_some(name)
    }

    pub(crate) fn format_stop_summary(&self) -> String {
        self.format_stop_summary_with_debug(
            DebugSession::global(),
            DebugSession::is_active_global(),
        )
    }

    pub(crate) fn format_stop_summary_with_debug(
        &self,
        debug_session: &DebugSession,
        debug_active_now: bool,
    ) -> String {
        let mut lines = vec!["Simulation stopped".to_string()];

        // 1. Simulation time, wall-clock duration, and average speed.
        let current_sim_ps = self
            .running
            .as_ref()
            .map(|c| c.circ_time.saturating_sub(1))
            .unwrap_or(0);
        let total_sim_ps = self
            .sim_session
            .as_ref()
            .map(|s| s.accumulated_sim_ps.saturating_add(current_sim_ps))
            .unwrap_or(current_sim_ps);

        let mut time_parts = vec![format!(
            "Sim time: {}",
            format_sim_duration_ps(total_sim_ps)
        )];
        if let Some(sess) = self.sim_session.as_ref() {
            let wall_total = sess.started_at.elapsed();
            let mut paused_total = sess.paused_duration;
            if let Some(paused_at) = sess.paused_at {
                paused_total = paused_total.saturating_add(paused_at.elapsed());
            }
            let active_wall = wall_total.saturating_sub(paused_total);
            if paused_total >= Duration::from_millis(1) {
                time_parts.push(format!(
                    "Wall time: {} (paused {})",
                    format_wall_duration(wall_total),
                    format_wall_duration(paused_total)
                ));
            } else {
                time_parts.push(format!("Wall time: {}", format_wall_duration(wall_total)));
            }
            if total_sim_ps > 0 && active_wall.as_secs_f64() > 0.0 {
                let sim_s = total_sim_ps as f64 / 1e12;
                let avg_speed = (sim_s / active_wall.as_secs_f64()) * 100.0;
                let target_speed = self.scene.settings().speed_percent();
                if (target_speed - 100.0).abs() > 0.05 {
                    time_parts.push(format!(
                        "Avg speed: {:.1}% (target {})",
                        avg_speed,
                        format_target_speed(target_speed)
                    ));
                } else {
                    time_parts.push(format!("Avg speed: {:.1}%", avg_speed));
                }
            }
        }
        lines.push(format!("  {}", time_parts.join(" | ")));

        // 2. MCU(s) and Debugged MCU context.
        let devices = self.collect_programmable_devices(self.active_device_id.as_deref());
        let debug_used =
            debug_active_now || self.sim_session.as_ref().is_some_and(|s| s.debug_used);
        let debug_uid = if debug_used {
            self.sim_session
                .as_ref()
                .and_then(|s| s.debug_target_uid.clone())
                .or_else(|| self.active_debug_target_uid(&devices))
        } else {
            None
        };

        let mut debug_lines = Vec::new();
        let mut other_mcu_lines = Vec::new();
        let mut qemu_errors = Vec::new();

        for dev in &devices {
            let display = format_device_display(dev);
            let sim_id = self.resolve_sim_mcu_id(&dev.uid);
            let is_debugged = debug_uid.as_deref() == Some(dev.uid.as_str())
                || debug_uid.as_deref() == Some(dev.id.as_str());

            let mut firmware: Option<String> = None;
            let mut clock: Option<String> = None;
            let mut pc: Option<u32> = None;
            let mut is_qemu = false;

            if let Some(circuit) = self.running.as_ref() {
                if let Some((_, m)) = circuit.mcus().find(|(id, _)| *id == sim_id) {
                    firmware = self.firmware_display_name(&dev.uid, m.firmware.as_deref());
                    if m.device.freq > 0.0 {
                        clock = Some(units::format_si(m.device.freq, "Hz"));
                    }
                    pc = Some(m.device.pc());
                } else if let Some((_, q)) = circuit.qemu_devices().find(|(id, _)| *id == sim_id) {
                    is_qemu = true;
                    firmware = self.firmware_display_name(
                        &dev.uid,
                        (!q.firmware.is_empty()).then_some(q.firmware.as_str()),
                    );
                    if is_debugged && debug_session.is_remote_attached() {
                        pc = Some(debug_session.remote_pc());
                    }
                    if let Some(err) = q.last_error.as_ref() {
                        qemu_errors.push(format!("  Error: QEMU ({display}): {err}"));
                    }
                }
            }
            if firmware.is_none() {
                firmware = self.firmware_display_name(&dev.uid, None);
            }

            let qemu_tag = if is_qemu {
                if is_debugged && debug_session.is_remote_attached() {
                    " [QEMU/GDB]"
                } else {
                    " [QEMU]"
                }
            } else {
                ""
            };

            let mut parts = vec![format!("{display}{qemu_tag}")];
            if let Some(fw) = firmware {
                parts.push(format!("Firmware: {fw}"));
            }
            if let Some(clk) = clock {
                parts.push(format!("Clock: {clk}"));
            }

            if is_debugged {
                if !debug_active_now {
                    if let Some(p) = pc {
                        parts.push(format!("PC: {}", format_pc(p, is_qemu)));
                    }
                    parts.push("debug detached before stop".to_string());
                }
                debug_lines.push(format!("  Debugged MCU: {}", parts.join(" | ")));

                if debug_active_now {
                    let dbg_pc = debug_session.last_pc().or(pc);
                    let state = debug_session.state();
                    let loc = debug_session.active_location().or_else(|| match &state {
                        DebugState::Paused(BreakReason::Breakpoint { location, .. }) => {
                            location.clone()
                        }
                        _ => None,
                    });
                    let bp_count = debug_session.breakpoint_count();
                    let state_desc = format_debug_state(&state);

                    let mut dbg_parts = Vec::new();
                    let loc_str = loc.as_ref().map(|l| {
                        let file = l
                            .file
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| l.file.display().to_string());
                        format!("{file}:{}", l.line)
                    });
                    match (loc_str, dbg_pc) {
                        (Some(loc_s), Some(p)) => {
                            dbg_parts.push(format!(
                                "{loc_s} (PC {}, {state_desc})",
                                format_pc(p, is_qemu)
                            ));
                        }
                        (Some(loc_s), None) => {
                            dbg_parts.push(format!("{loc_s} ({state_desc})"));
                        }
                        (None, Some(p)) => {
                            dbg_parts.push(format!("PC {} ({state_desc})", format_pc(p, is_qemu)));
                        }
                        (None, None) => {
                            dbg_parts.push(state_desc.to_string());
                        }
                    }
                    if bp_count > 0 {
                        dbg_parts.push(format!("Breakpoints: {bp_count}"));
                    }
                    debug_lines.push(format!("  Debug state: {}", dbg_parts.join(" | ")));
                }
            } else {
                if let Some(p) = pc {
                    parts.push(format!("PC: {}", format_pc(p, is_qemu)));
                }
                other_mcu_lines.push(format!("  MCU: {}", parts.join(" | ")));
            }
        }

        lines.extend(debug_lines);
        lines.extend(other_mcu_lines);

        // 3. Diagnostics (only printed if overloads, warnings, or errors occurred).
        if let Some(sess) = self.sim_session.as_ref() {
            if !sess.overloaded_items.is_empty() {
                let crashed_count = sess.overloaded_items.values().filter(|&&c| c).count();
                let warn_count = sess.overloaded_items.len() - crashed_count;
                let counts = match (warn_count, crashed_count) {
                    (w, c) if w > 0 && c > 0 => {
                        format!(
                            "{w} {}, {c} crashed",
                            if w == 1 { "warning" } else { "warnings" }
                        )
                    }
                    (0, c) => format!("{c} crashed"),
                    (w, 0) => format!("{w} {}", if w == 1 { "warning" } else { "warnings" }),
                    _ => unreachable!(),
                };
                const MAX_LISTED: usize = 5;
                let total = sess.overloaded_items.len();
                let mut ids: Vec<&str> = sess
                    .overloaded_items
                    .keys()
                    .take(MAX_LISTED)
                    .map(String::as_str)
                    .collect();
                let extra = total.saturating_sub(MAX_LISTED);
                let extra_str = if extra > 0 {
                    format!("+{extra} more")
                } else {
                    String::new()
                };
                if !extra_str.is_empty() {
                    ids.push(&extra_str);
                }
                lines.push(format!(
                    "  Warning: Overloads: {counts} ({})",
                    ids.join(", ")
                ));
            }
            if sess.non_convergence_warnings > 0 {
                let n = sess.non_convergence_warnings;
                lines.push(format!(
                    "  Warning: Non-convergence occurred {n} {}",
                    if n == 1 { "time" } else { "times" }
                ));
            }
        }
        lines.extend(qemu_errors);
        if let Some(err) = self.sim_error.as_deref() {
            lines.push(format!("  Error: {err}"));
        } else if let Some(sess) = self.sim_session.as_ref()
            && sess.solve_errors > 0
        {
            let n = sess.solve_errors;
            lines.push(format!(
                "  Error: {n} solve {} occurred during session",
                if n == 1 { "error" } else { "errors" }
            ));
        }

        lines.join("\n")
    }
}

fn format_hms(secs: f64) -> Option<String> {
    if secs >= 3600.0 {
        let total_s = secs.floor() as u64;
        let hours = total_s / 3600;
        let mins = (total_s % 3600) / 60;
        let rem_s = secs - (hours * 3600 + mins * 60) as f64;
        Some(format!("{hours}h {mins:02}m {rem_s:05.2}s"))
    } else if secs >= 60.0 {
        let total_s = secs.floor() as u64;
        let mins = total_s / 60;
        let rem_s = secs - (mins * 60) as f64;
        Some(format!("{mins}m {rem_s:05.2}s"))
    } else {
        None
    }
}

fn format_sim_duration_ps(ps: u64) -> String {
    if ps == 0 {
        return "0 s".to_string();
    }
    let secs = ps as f64 / 1e12;
    format_hms(secs).unwrap_or_else(|| units::format_si_precision(secs, "s", 3))
}

fn format_wall_duration(dur: Duration) -> String {
    let secs = dur.as_secs_f64();
    if let Some(hms) = format_hms(secs) {
        hms
    } else if secs >= 1.0 {
        format!("{secs:.2} s")
    } else if secs >= 1e-3 {
        format!("{:.1} ms", secs * 1e3)
    } else {
        format!("{} µs", dur.as_micros())
    }
}

fn format_target_speed(pct: f64) -> String {
    if (pct - pct.round()).abs() < 0.05 {
        format!("{pct:.0}%")
    } else {
        format!("{pct:.1}%")
    }
}

fn format_device_display(dev: &ProgrammableDevice) -> String {
    let clean_kind = package::clean_chip_label(&dev.kind);
    let kind_str = if !clean_kind.is_empty() {
        clean_kind
    } else {
        dev.kind.as_str()
    };
    if !dev.label.is_empty() && !kind_str.is_empty() && !dev.label.eq_ignore_ascii_case(kind_str) {
        format!("{} ({kind_str})", dev.label)
    } else if !dev.label.is_empty() {
        dev.label.clone()
    } else if !kind_str.is_empty() {
        kind_str.to_string()
    } else {
        dev.id.clone()
    }
}

fn format_pc(pc: u32, is_qemu: bool) -> String {
    if is_qemu || pc > 0xffff {
        format!("0x{pc:08x}")
    } else {
        format!("0x{pc:04x}")
    }
}

fn format_debug_state(state: &DebugState) -> &'static str {
    match state {
        DebugState::Idle => "idle",
        DebugState::Running => "running",
        DebugState::Paused(BreakReason::Breakpoint { .. }) => "paused at breakpoint",
        DebugState::Paused(BreakReason::StepCompleted) => "paused after step",
        DebugState::Paused(BreakReason::ManualPause) => "paused",
        DebugState::Paused(BreakReason::Trap) => "paused on trap",
        DebugState::Paused(BreakReason::Watchpoint { .. }) => "paused on watchpoint",
        DebugState::SteppingInto
        | DebugState::SteppingOver { .. }
        | DebugState::SteppingOut { .. } => "stepping",
    }
}
