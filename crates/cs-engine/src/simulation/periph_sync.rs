//! Peripheral synchronization hooks (MCU, QEMU cosim, AngelScript, Audio, Motors, Instruments).

use crate::debug::DebugSession;
use crate::digital::EventTarget;
use crate::elements::Kind;
use crate::instruments::{SCOPE_DEFAULT_BUFFER_SIZE, ScopeSampler};
use crate::mcu::McuSnap;
use crate::qemu::QemuComp;

use super::Circuit;

#[derive(Clone, Debug)]
pub(crate) enum CachedInstrument {
    Oscope {
        comp_id: String,
        gnd_node: Option<usize>,
        pins: [Option<usize>; 4],
        buffer_size: usize,
    },
    WireScope {
        scope_id: String,
        pins: [Option<usize>; 4],
        buffer_size: usize,
    },
    LAnalizer {
        comp_id: String,
        gnd_node: Option<usize>,
        pins: [Option<usize>; 8],
        buffer_size: usize,
    },
    Voltmeter {
        comp_idx: usize,
        comp_id: String,
        left_node: Option<usize>,
        right_node: Option<usize>,
    },
    Ammeter {
        comp_idx: usize,
        comp_id: String,
        left_node: Option<usize>,
        right_node: Option<usize>,
    },
    FreqMeter {
        comp_idx: usize,
        comp_id: String,
        left_node: Option<usize>,
    },
}

impl Circuit {
    pub fn first_mcu(&self) -> Option<(&str, &crate::mcu::McuComp)> {
        self.components.iter().find_map(|c| match &c.kind {
            Kind::Mcu(m) => Some((c.id.as_str(), m)),
            _ => None,
        })
    }

    pub fn first_mcu_mut(&mut self) -> Option<(&str, &mut crate::mcu::McuComp)> {
        self.components.iter_mut().find_map(|c| match &mut c.kind {
            Kind::Mcu(m) => Some((c.id.as_str(), m)),
            _ => None,
        })
    }

    pub fn mcus(&self) -> impl Iterator<Item = (&str, &crate::mcu::McuComp)> {
        self.components.iter().filter_map(|c| match &c.kind {
            Kind::Mcu(m) => Some((c.id.as_str(), m)),
            _ => None,
        })
    }

    pub fn mcus_mut(&mut self) -> impl Iterator<Item = (&str, &mut crate::mcu::McuComp)> {
        self.components
            .iter_mut()
            .filter_map(|c| match &mut c.kind {
                Kind::Mcu(m) => Some((c.id.as_str(), m)),
                _ => None,
            })
    }

    pub fn first_qemu(&self) -> Option<(&str, &QemuComp)> {
        self.components.iter().find_map(|c| match &c.kind {
            Kind::QemuDevice(q) => Some((c.id.as_str(), q)),
            _ => None,
        })
    }

    pub fn qemu_devices(&self) -> impl Iterator<Item = (&str, &QemuComp)> {
        self.components.iter().filter_map(|c| match &c.kind {
            Kind::QemuDevice(q) => Some((c.id.as_str(), q)),
            _ => None,
        })
    }

    /// C++ `MCUMonitor::updateStep` snapshot of the first MCU or QEMU device.
    pub fn mcu_snap(&self) -> McuSnap {
        self.first_mcu()
            .map(|(id, m)| McuSnap::from_mcu(id, m))
            .or_else(|| {
                self.first_qemu()
                    .map(|(id, _)| McuSnap::from_qemu(id, DebugSession::global().remote_pc()))
            })
            .unwrap_or_default()
    }

    pub fn poke_mcu_ram(&mut self, addr: u16, value: u8) -> bool {
        if let Some((_, m)) = self.first_mcu_mut() {
            m.device.set_monitor_ram(addr, value);
            true
        } else {
            false
        }
    }

    pub fn poke_mcu_flash(&mut self, addr: u32, value: u16) -> bool {
        if let Some((_, m)) = self.first_mcu_mut() {
            m.device.set_flash(addr as usize, value);
            true
        } else {
            false
        }
    }

    pub fn poke_mcu_eeprom(&mut self, addr: u16, value: u8) -> bool {
        if let Some((_, m)) = self.first_mcu_mut() {
            m.device.set_eeprom(addr as usize, value);
            true
        } else {
            false
        }
    }

    pub fn apply_mcu_poke(&mut self, poke: crate::mcu::McuPoke) -> bool {
        match poke {
            crate::mcu::McuPoke::Ram { addr, value } => self.poke_mcu_ram(addr, value),
            crate::mcu::McuPoke::Flash { addr, value } => self.poke_mcu_flash(addr, value),
            crate::mcu::McuPoke::Eeprom { addr, value } => self.poke_mcu_eeprom(addr, value),
        }
    }

    pub fn qemu_mut(&mut self, id: &str) -> Option<&mut crate::qemu::QemuComp> {
        self.components.iter_mut().find_map(|c| {
            if c.id == id {
                if let Kind::QemuDevice(q) = &mut c.kind {
                    return Some(q);
                }
            }
            None
        })
    }

    pub fn has_audio_out(&self) -> bool {
        self.components
            .iter()
            .any(|c| matches!(&c.kind, Kind::AudioOut { .. }))
    }

    pub fn set_audio_sink(
        &mut self,
        sink: std::sync::Arc<std::sync::Mutex<dyn crate::audio::AudioSink>>,
    ) {
        if let Ok(mut s) = sink.lock() {
            s.resume();
        }
        self.audio_sink = Some(sink);
    }

    pub fn clear_audio_sink(&mut self) {
        self.audio_sink = None;
    }

    pub fn flush_audio(&mut self) {
        if let Some(sink) = &self.audio_sink {
            for c in &mut self.components {
                if let Kind::AudioOut { source, .. } = &mut c.kind {
                    let samples = source.take_samples();
                    if !samples.is_empty() {
                        if let Ok(mut s) = sink.lock() {
                            s.write(&samples);
                        }
                    }
                }
            }
        }
    }

    pub fn take_audio_samples(&mut self) -> Vec<i16> {
        let mut all = Vec::new();
        for c in &mut self.components {
            if let Kind::AudioOut { source, .. } = &mut c.kind {
                all.extend(source.take_samples());
            }
        }
        all
    }

    pub fn scan_has_instruments(&self) -> bool {
        !self.wire_scopes.is_empty()
            || self.components.iter().any(|c| {
                matches!(
                    &c.kind,
                    Kind::Probe { .. }
                        | Kind::Voltmeter { .. }
                        | Kind::Ammeter { .. }
                        | Kind::FreqMeter { .. }
                        | Kind::Oscope { .. }
                        | Kind::LAnalizer { .. }
                )
            })
    }

    /// Update the set of passive wire-scope probes on this circuit. Works both
    /// before `solve()` and live while the simulation is running without
    /// rebuilding the MNA matrix.
    pub fn set_wire_scopes(&mut self, specs: Vec<(String, Vec<String>)>) {
        self.wire_scopes = specs;
        self.instrument_caches
            .retain(|c| !matches!(c, CachedInstrument::WireScope { .. }));
        let mut active_ids = Vec::with_capacity(self.wire_scopes.len());
        let cap = SCOPE_DEFAULT_BUFFER_SIZE;
        for (scope_id, pin_ids) in &self.wire_scopes {
            active_ids.push(scope_id.clone());
            let mut pins = [None; 4];
            for (i, pid) in pin_ids.iter().take(4).enumerate() {
                pins[i] = self.pin_net.get(pid).copied();
            }
            self.instrument_caches.push(CachedInstrument::WireScope {
                scope_id: scope_id.clone(),
                pins,
                buffer_size: cap,
            });
            self.instruments
                .wire_scopes
                .entry(scope_id.clone())
                .or_insert_with(|| ScopeSampler::scope_with_capacity(cap));
        }
        self.instruments
            .wire_scopes
            .retain(|id, _| active_ids.iter().any(|a| a == id));
        self.has_instruments_cached = self.scan_has_instruments();
        if self.sim_started && !self.wire_scopes.is_empty() {
            self.sample_instruments();
        }
    }

    pub fn has_instruments(&self) -> bool {
        self.has_instruments_cached
    }

    #[inline]

    /// C++ `QemuDevice::stopQemuProcess` while the circuit is paused.
    pub fn pause_qemu(&mut self) {
        for c in &mut self.components {
            if let Kind::QemuDevice(q) = &mut c.kind {
                q.pause();
            }
        }
    }

    /// C++ `QemuDevice::resumeQemuProcess`.
    pub fn resume_qemu(&mut self) {
        for c in &mut self.components {
            if let Kind::QemuDevice(q) = &mut c.kind {
                q.resume();
            }
        }
    }

    pub(super) fn start_mcus(&mut self) {
        let sample_rate = self
            .audio_sink
            .as_ref()
            .and_then(|s| s.lock().ok().map(|s| s.sample_rate()))
            .unwrap_or(crate::audio::SAMPLE_RATE);
        let audio_period_ps = crate::audio::sample_period_ps(sample_rate, self.ps_per_sec).max(1);

        for i in 0..self.components.len() {
            let ps = match &mut self.components[i].kind {
                Kind::Mcu(m) => {
                    if m.reset_held {
                        None
                    } else if m.is_ext_clock_driven() {
                        m.device.start();
                        None
                    } else if m.device.freq <= 0.0 {
                        None
                    } else {
                        m.device.start();
                        Some(m.device.ps_tick.max(1))
                    }
                }
                Kind::ScriptCpu(s) => Some(s.ps_tick.max(1)),
                Kind::QemuDevice(q) => {
                    if q.is_live() {
                        Some(1)
                    } else {
                        q.next_event_delay(self.circ_time)
                    }
                }
                Kind::AudioOut { .. } => Some(audio_period_ps),
                Kind::WaveGen { .. } => self.components[i].wavegen_next_event_ps(self.circ_time),
                Kind::Clock { .. } => self.components[i].clock_next_event_ps(self.circ_time),
                Kind::Ds1307 {
                    sqw_enabled,
                    sqw_freq,
                    bus,
                    ..
                } => {
                    if *sqw_enabled {
                        bus.armed = true;
                        crate::digital::sqw_half(*sqw_freq)
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if let Some(ps) = ps {
                self.events
                    .add(self.circ_time.saturating_add(ps), EventTarget::Device(i));
            }
        }
    }

    pub fn update_motors_dt(&mut self, dt_ps: u64) -> bool {
        if !self.has_motors_cached {
            return false;
        }
        let nodes = &self.nodes;
        let pin_caches = &self.pin_caches;
        let dt_s = dt_ps as f64 / 1e12;
        let mut stamp_changed = false;
        for (i, c) in self.components.iter_mut().enumerate() {
            if let Kind::DcMotor {
                rpm_nominal,
                volt_nominal,
                resistance: _,
                ref mut speed,
                ref mut angle,
            } = c.kind
            {
                let pc = pin_caches.get(i);
                let v0 = pc
                    .and_then(|p| p.left)
                    .and_then(|j| nodes.get(j))
                    .map(|n| n.volt)
                    .unwrap_or(0.0);
                let v1 = pc
                    .and_then(|p| p.right)
                    .and_then(|j| nodes.get(j))
                    .map(|n| n.volt)
                    .unwrap_or(0.0);
                let v = v0 - v1;
                let s = if volt_nominal > 1e-9 {
                    v / volt_nominal
                } else {
                    0.0
                };
                *speed = s;
                if dt_s > 0.0 {
                    let rpm = rpm_nominal.max(1) as f64;
                    let d_ang = 360.0 * (rpm / 60.0) * s * dt_s;
                    *angle = (*angle + d_ang).rem_euclid(360.0);
                }
            } else if let Kind::Servo {
                speed,
                ref mut pos,
                target_pos,
                ref mut state,
                ..
            } = c.kind
            {
                let pc = pin_caches.get(i);
                let volt = |slot: Option<usize>| -> Option<f64> {
                    slot.and_then(|j| nodes.get(j)).map(|n| n.volt)
                };
                let v_plus = pc.and_then(|p| volt(p.left)).unwrap_or(0.0);
                let v_gnd = pc.and_then(|p| volt(p.mid)).unwrap_or(0.0);
                let v_supply = (v_plus - v_gnd).max(0.0);
                let prev_draw = state.current_draw;
                state.step_dynamics(pos, target_pos, speed, v_supply, dt_s);
                if (state.current_draw - prev_draw).abs() > 1e-4 {
                    stamp_changed = true;
                }
            } else if let Kind::Stepper {
                bipolar,
                steps,
                resistance,
                ref mut angle,
                ref mut state,
            } = c.kind
            {
                let pc = pin_caches.get(i);
                let volt = |slot: Option<usize>| -> Option<f64> {
                    slot.and_then(|j| nodes.get(j)).map(|n| n.volt)
                };
                let va1 = pc.and_then(|p| volt(p.left));
                let va2 = pc.and_then(|p| volt(p.right));
                let vco = pc.and_then(|p| volt(p.mid));
                let vb1 = pc.and_then(|p| volt(p.in0));
                let vb2 = pc.and_then(|p| volt(p.in1));
                let r = resistance.max(1e-6);
                let coil = |a: Option<f64>, b: Option<f64>| match (a, b) {
                    (Some(a), Some(b)) => (a - b) / r,
                    _ => 0.0,
                };
                let (ia, ib) = if bipolar {
                    (coil(va1, va2), coil(vb1, vb2))
                } else {
                    (
                        coil(va1, vco) - coil(va2, vco),
                        coil(vb1, vco) - coil(vb2, vco),
                    )
                };
                state.step_dynamics(angle, ia, ib, steps, resistance, dt_s);
            }
        }
        stamp_changed
    }

    pub(super) fn sample_instruments(&mut self) {
        if !self.has_instruments() {
            return;
        }
        let t = self.time;
        let nodes = &self.nodes;

        for inst in &self.instrument_caches {
            match inst {
                CachedInstrument::Voltmeter {
                    comp_idx,
                    comp_id,
                    left_node,
                    right_node,
                } => {
                    let v = match (
                        left_node.and_then(|i| nodes.get(i)),
                        right_node.and_then(|i| nodes.get(i)),
                    ) {
                        (Some(n0), Some(n1)) => n0.volt - n1.volt,
                        _ => 0.0,
                    };
                    // `rms` is a kind field. The cache keeps node indices only.
                    let rms = match self.components.get(*comp_idx).map(|c| &c.kind) {
                        Some(Kind::Voltmeter { rms, .. }) => *rms,
                        _ => false,
                    };
                    let stats = match self.instruments.meters.get_mut(comp_id) {
                        Some(s) => s,
                        None => self.instruments.meters.entry(comp_id.clone()).or_default(),
                    };
                    stats.sample(v, rms, t);
                    let out = stats.display_value(rms);
                    if let Some(c) = self.components.get_mut(*comp_idx) {
                        if let Kind::Voltmeter { last_out, .. } = &mut c.kind {
                            *last_out = out;
                        }
                    }
                }
                CachedInstrument::Ammeter {
                    comp_idx,
                    comp_id,
                    left_node,
                    right_node,
                } => {
                    let i = match (
                        left_node.and_then(|i| nodes.get(i)),
                        right_node.and_then(|i| nodes.get(i)),
                    ) {
                        (Some(n0), Some(n1)) => {
                            (n0.volt - n1.volt) / crate::instruments::AMMETER_OHMS
                        }
                        _ => 0.0,
                    };
                    let rms = match self.components.get(*comp_idx).map(|c| &c.kind) {
                        Some(Kind::Ammeter { rms, .. }) => *rms,
                        _ => false,
                    };
                    let stats = match self.instruments.meters.get_mut(comp_id) {
                        Some(s) => s,
                        None => self.instruments.meters.entry(comp_id.clone()).or_default(),
                    };
                    stats.sample(i, rms, t);
                    let out = stats.display_value(rms);
                    if let Some(c) = self.components.get_mut(*comp_idx) {
                        if let Kind::Ammeter { last_out, .. } = &mut c.kind {
                            *last_out = out;
                        }
                    }
                }
                CachedInstrument::FreqMeter {
                    comp_idx,
                    comp_id,
                    left_node,
                } => {
                    let v = left_node
                        .and_then(|i| nodes.get(i))
                        .map(|n| n.volt)
                        .unwrap_or(0.0);
                    let filter = match self.components.get(*comp_idx).map(|c| &c.kind) {
                        Some(Kind::FreqMeter { filter }) => *filter,
                        _ => 0.1,
                    };
                    let st = match self.instruments.freq.get_mut(comp_id) {
                        Some(s) => s,
                        None => self.instruments.freq.entry(comp_id.clone()).or_default(),
                    };
                    st.sample(v, filter, t);
                }
                CachedInstrument::Oscope {
                    comp_id,
                    gnd_node,
                    pins,
                    buffer_size,
                } => {
                    let g = gnd_node
                        .and_then(|n| nodes.get(n))
                        .map(|nd| nd.volt)
                        .unwrap_or(0.0);
                    let mut vals = [0.0; 4];
                    let mut connected = [false; 4];
                    for (i, p_opt) in pins.iter().enumerate() {
                        if let Some(n) = p_opt {
                            // A name that matches nothing is this plot pin alone.
                            let alone = nodes.get(*n).is_some_and(|nd| nd.pin_ids.len() <= 1);
                            if !alone {
                                connected[i] = true;
                                let v = nodes.get(*n).map(|nd| nd.volt).unwrap_or(0.0);
                                vals[i] = v - g;
                            }
                        }
                    }
                    let s = match self.instruments.scopes.get_mut(comp_id) {
                        Some(s) => s,
                        None => self
                            .instruments
                            .scopes
                            .entry(comp_id.clone())
                            .or_insert_with(|| ScopeSampler::scope_with_capacity(*buffer_size)),
                    };
                    s.push(t, &vals, &connected, -1, 0.0, true, self.scope_filter);
                }
                CachedInstrument::WireScope {
                    scope_id,
                    pins,
                    buffer_size,
                } => {
                    let mut vals = [0.0; 4];
                    let mut connected = [false; 4];
                    for (i, p_opt) in pins.iter().enumerate() {
                        if let Some(n) = p_opt {
                            connected[i] = true;
                            vals[i] = nodes.get(*n).map(|nd| nd.volt).unwrap_or(0.0);
                        }
                    }
                    let s = match self.instruments.wire_scopes.get_mut(scope_id) {
                        Some(s) => s,
                        None => self
                            .instruments
                            .wire_scopes
                            .entry(scope_id.clone())
                            .or_insert_with(|| ScopeSampler::scope_with_capacity(*buffer_size)),
                    };
                    s.push(t, &vals, &connected, -1, 0.0, true, self.scope_filter);
                }
                CachedInstrument::LAnalizer {
                    comp_id,
                    gnd_node,
                    pins,
                    buffer_size,
                } => {
                    let g = gnd_node
                        .and_then(|n| nodes.get(n))
                        .map(|nd| nd.volt)
                        .unwrap_or(0.0);
                    let mut vals = [0.0; 8];
                    let mut connected = [false; 8];
                    for (i, p_opt) in pins.iter().enumerate() {
                        if let Some(n) = p_opt {
                            let alone = nodes.get(*n).is_some_and(|nd| nd.pin_ids.len() <= 1);
                            if !alone {
                                connected[i] = true;
                                let v = nodes.get(*n).map(|nd| nd.volt).unwrap_or(0.0);
                                vals[i] = v - g;
                            }
                        }
                    }
                    let s = match self.instruments.las.get_mut(comp_id) {
                        Some(s) => s,
                        None => self
                            .instruments
                            .las
                            .entry(comp_id.clone())
                            .or_insert_with(|| ScopeSampler::analyzer_with_capacity(*buffer_size)),
                    };
                    s.push_digital(
                        t,
                        &vals,
                        &connected,
                        self.la_threshold_r,
                        self.la_threshold_f,
                        self.la_trigger,
                    );
                }
            }
        }
    }
}
