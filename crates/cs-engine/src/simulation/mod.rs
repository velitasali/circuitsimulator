//! Headless circuit simulation coordinator: timekeeping, stepping loop, and public facade.

use rustc_hash::FxHashMap;

use crate::Result;
use crate::digital::{EventQueue, EventTarget, GateUpdate, PinAction, ps_to_secs};
use crate::elements::{ANALOG_DT_DEFAULT, Comp, Kind};
use crate::instruments::InstrumentState;
use crate::matrix::CircMatrix;
use crate::net::ENode;
use crate::serial;

pub(crate) use periph_sync::CachedInstrument;

mod ac;
mod builder;
pub mod dc_sweep;
mod digital_queue;
mod links;
mod matrix_solver;
mod netlist;
mod nonlinear;
mod periph_proto;
mod periph_sync;
mod reactive;
#[cfg(test)]
mod tests;

pub use ac::{AcPoint, AcTrace};
pub use dc_sweep::{
    DcCurve, DcPoint, DcProbeSeries, DcSourceInfo, DcSweepMultiParams, DcSweepMultiResult,
    DcSweepParams, DcSweepResult,
};

#[derive(Clone, Debug)]
pub struct Circuit {
    components: Vec<Comp>,
    connectors: Vec<(String, String)>,
    nodes: Vec<ENode>,
    pin_net: FxHashMap<String, usize>,
    matrix: CircMatrix,
    volts_buf: Vec<f64>,
    pin_caches: Vec<crate::elements::PinCache>,
    skipped: Vec<String>,
    /// Analog clock period in seconds (C++ `reaStep` picoseconds / 1e12).
    pub dt: f64,
    /// Accumulated analog time in seconds.
    pub time: f64,
    /// C++ `Simulator::m_maxNlstp` (default 100000).
    pub max_nl_steps: u32,
    pub instruments: InstrumentState,
    /// C++ `Simulator::m_circTime` (picoseconds). Starts at 1.
    pub circ_time: u64,
    /// C++ `Simulator::m_slopeSteps` (0 = instant edges).
    pub slope_steps: i32,
    events: EventQueue,
    sim_started: bool,
    mcu_actions_buf: Vec<(usize, PinAction)>,
    audio_sink: Option<std::sync::Arc<std::sync::Mutex<dyn crate::audio::AudioSink>>>,
    /// Speed in picoseconds per second (default 1e12 = 100% speed).
    pub ps_per_sec: u64,
    pub last_motor_ps: u64,
    nodes_dirty: bool,
    /// True after `update_reactive()` advances companion states for the next
    /// step while `nodes` still hold the solved voltages of the current step.
    reactive_updated: bool,
    digital_updates_buf: Vec<(usize, GateUpdate, usize)>,
    has_instruments_cached: bool,
    has_digital_cached: bool,
    has_nonlinear_cached: bool,
    instrument_caches: Vec<CachedInstrument>,
    has_motors_cached: bool,
    time_sources_cached: Vec<usize>,
    /// The next `re_solve` keeps device stamps. Set when a named-net edit
    /// regroups nodes and copies their voltages forward.
    regroup_pending: bool,
    /// Wall-clock deadline of the current [`Self::run_until_budgeted`] frame.
    /// Cleared before that frame returns so a stale deadline cannot stall a guest.
    frame_deadline: Option<std::time::Instant>,
    /// Absolute picoseconds this frame may reach. Peripheral catch-up stops here.
    step_horizon: u64,
    /// A co-sim guest is behind this frame and the wall budget is spent.
    /// Circuit time stays put instead of jumping to the frame end.
    yield_frame: bool,
    /// Non-electrical component links (`from_id -> ordered target_ids`).
    comp_links: FxHashMap<String, Vec<String>>,
    /// Resolved component links (`src_idx -> ordered dst_indices`).
    resolved_links: Vec<(usize, Vec<usize>)>,
    /// Last emitted numeric value per linker source index (avoids redundant callbacks).
    last_linked_sent: FxHashMap<usize, f64>,
    /// Cached debug breakpoint PCs and state synced by generation counter so
    /// MCU batches never acquire `DebugSession` mutexes per instruction.
    debug_bp_gen: u64,
    debug_state_gen: u64,
    debug_break_pcs: Vec<u32>,
    debug_batch_state: crate::debug::BatchDebugState,
    /// When set, only the MCU whose component ID matches this string interacts with
    /// the global `DebugSession` (single active debug target in multi-MCU circuits).
    pub debug_target_mcu: Option<String>,
    /// Hysteresis filter voltage passed into oscilloscope `ScopeSampler::push`.
    pub scope_filter: f64,
    /// Rising threshold voltage for logic analyzer `ScopeSampler::push_digital`.
    pub la_threshold_r: f64,
    /// Falling threshold voltage for logic analyzer `ScopeSampler::push_digital`.
    pub la_threshold_f: f64,
    /// Trigger channel for logic analyzer `ScopeSampler::push_digital` (`-1` = none).
    pub la_trigger: i32,
    /// Passive virtual oscilloscope probes watching wire pin nodes `(scope_id, pin_ids)`.
    pub wire_scopes: Vec<(String, Vec<String>)>,
}

impl Default for Circuit {
    fn default() -> Self {
        Self {
            components: Vec::new(),
            connectors: Vec::new(),
            nodes: Vec::new(),
            pin_net: FxHashMap::default(),
            matrix: CircMatrix::default(),
            volts_buf: Vec::new(),
            pin_caches: Vec::new(),
            skipped: Vec::new(),
            dt: ANALOG_DT_DEFAULT,
            time: 0.0,
            max_nl_steps: 100_000,
            instruments: InstrumentState::default(),
            circ_time: 1,
            slope_steps: 0,
            events: EventQueue::new(),
            sim_started: false,
            mcu_actions_buf: Vec::new(),
            audio_sink: None,
            ps_per_sec: 1_000_000_000_000,
            last_motor_ps: 1,
            nodes_dirty: true,
            reactive_updated: false,
            digital_updates_buf: Vec::new(),
            has_instruments_cached: true,
            has_digital_cached: true,
            has_nonlinear_cached: true,
            instrument_caches: Vec::new(),
            has_motors_cached: false,
            time_sources_cached: Vec::new(),
            regroup_pending: false,
            frame_deadline: None,
            step_horizon: u64::MAX,
            yield_frame: false,
            comp_links: FxHashMap::default(),
            resolved_links: Vec::new(),
            last_linked_sent: FxHashMap::default(),
            debug_bp_gen: u64::MAX,
            debug_state_gen: u64::MAX,
            debug_break_pcs: Vec::new(),
            debug_batch_state: crate::debug::BatchDebugState::Idle,
            debug_target_mcu: None,
            scope_filter: 0.1,
            la_threshold_r: crate::LA_THRESHOLD_DEFAULT,
            la_threshold_f: crate::LA_THRESHOLD_DEFAULT,
            la_trigger: -1,
            wire_scopes: Vec::new(),
        }
    }
}

impl Circuit {
    pub fn new() -> Self {
        Self::default()
    }

    pub(super) fn is_debug_target_mcu(&self, comp_idx: usize) -> bool {
        match self.debug_target_mcu.as_deref() {
            Some(target) => self
                .components
                .get(comp_idx)
                .is_some_and(|c| c.id == target),
            None => true,
        }
    }

    pub fn solve(&mut self) -> Result<()> {
        self.build_nets();
        self.circ_time = 1;
        self.last_motor_ps = 1;
        self.events.clear();
        self.sim_started = false;
        self.last_linked_sent.clear();
        self.reset_device_stamps();
        if self.nodes.is_empty() {
            self.propagate_links();
            self.sample_instruments();
            self.update_motors_dt(0);
            return Ok(());
        }
        if let Err(e) = self.solve_circuit() {
            crate::logging::log_sim(format!("Simulation solve error: {e}"));
            return Err(e);
        }
        self.drain_logic_events()?;
        self.sample_instruments();
        self.last_motor_ps = self.circ_time;
        self.update_motors_dt(0);
        if self.propagate_links() {
            self.solve_circuit()?;
        }
        Ok(())
    }

    /// Fast re-solve when component parameters change in-place.
    /// Skips rebuilding nets and topology, directly re-stamps and solves the matrix.
    ///
    /// A named-net regroup leaves `regroup_pending`. That solve keeps device
    /// stamps and starts from the voltages copied onto the new nodes.
    /// With no nodes there is nothing to stamp, so the clock and device state stay.
    pub fn re_solve(&mut self) -> Result<()> {
        if self.nodes.is_empty() {
            self.propagate_links();
            self.sample_instruments();
            self.update_motors_dt(0);
            return Ok(());
        }
        let keep_stamps = std::mem::take(&mut self.regroup_pending);
        if !keep_stamps {
            self.reset_analog_nonlinear_stamps();
        }
        if let Err(e) = self.solve_circuit() {
            crate::logging::log_sim(format!("Simulation solve error: {e}"));
            return Err(e);
        }
        self.drain_logic_events()?;
        self.sample_instruments();
        self.update_motors_dt(0);
        if self.propagate_links() {
            self.solve_circuit()?;
        }
        self.ensure_analog_clock();
        Ok(())
    }

    /// Advance one analog clock period, including digital events in that window.
    pub fn step(&mut self) -> Result<()> {
        if self.nodes.is_empty() && self.pin_net.is_empty() {
            self.solve()?;
        }
        if !self.sim_started {
            if self.nodes.is_empty() && !self.components.is_empty() {
                self.solve()?;
            }
            self.circ_time = 1;
            self.last_motor_ps = 1;
            self.events.clear();
            self.sim_started = true;
            if self.has_reactive() {
                self.events.add(
                    self.circ_time.saturating_add(self.analog_ps()),
                    EventTarget::AnalogClock,
                );
            }
            self.start_mcus();
        }
        let end = self.circ_time.saturating_add(self.analog_ps());
        self.run_until(end)
    }

    pub fn step_n(&mut self, n: usize) -> Result<()> {
        for _ in 0..n {
            self.step()?;
        }
        Ok(())
    }

    /// Run the C++ `runCircuit` loop up to `end` picoseconds (absolute).
    pub fn run_until(&mut self, end: u64) -> Result<()> {
        self.run_until_budgeted(end, None)
    }

    /// Run the C++ `runCircuit` loop up to `end` picoseconds with an optional wall-clock time limit.
    pub fn run_until_budgeted(
        &mut self,
        end: u64,
        max_dur: Option<std::time::Duration>,
    ) -> Result<()> {
        if !self.sim_started && self.nodes.is_empty() && !self.components.is_empty() {
            self.build_nets();
            self.reset_device_stamps();
            if !self.nodes.is_empty() {
                self.solve_circuit()?;
            }
        }
        let mut needs_solve = false;
        self.frame_deadline = max_dur.map(|limit| std::time::Instant::now() + limit);
        self.step_horizon = end;
        self.yield_frame = false;
        let mut paused = false;
        let mut iter = 0u32;
        loop {
            if crate::debug::DebugSession::is_paused_global() {
                paused = true;
                break;
            }
            if self.yield_frame {
                break;
            }
            if (iter & 31) == 0
                && self
                    .frame_deadline
                    .is_some_and(|deadline| std::time::Instant::now() >= deadline)
            {
                break;
            }
            iter = iter.wrapping_add(1);
            if self.check_pending_serial() {
                self.solve_circuit()?;
                self.ensure_analog_clock();
            }
            let Some((t, target)) = self.events.pop_due(end) else {
                break;
            };
            self.circ_time = t;
            let changed = self.run_event(target)?;
            if changed {
                needs_solve = true;
                self.ensure_analog_clock();
            }
            if needs_solve {
                self.solve_circuit()?;
                needs_solve = false;
            } else {
                self.nodes_dirty = false;
            }
            if self.has_instruments() {
                self.time = ps_to_secs(self.circ_time.saturating_sub(1));
                self.sample_instruments();
            }
            if self.yield_frame {
                break;
            }
        }
        if needs_solve {
            self.solve_circuit()?;
        }
        // An empty queue, or a next wake past this frame, means the circuit
        // is caught up. A yielded guest is not: leave `circ_time` where the
        // last event ran so the next frame resumes there.
        if self.sim_started && !self.yield_frame && !paused {
            let next = self.events.peek_time();
            if next.is_none_or(|t| t > end) {
                self.circ_time = end;
            }
        }
        self.frame_deadline = None;
        self.yield_frame = false;
        self.step_horizon = u64::MAX;
        self.time = ps_to_secs(self.circ_time.saturating_sub(1));
        self.sample_instruments();
        let dt_ps = self.circ_time.saturating_sub(self.last_motor_ps);
        let motor_changed = self.update_motors_dt(dt_ps);
        if (motor_changed || self.propagate_links()) && !self.nodes.is_empty() {
            self.solve_circuit()?;
        }
        self.last_motor_ps = self.circ_time;
        self.flush_audio();
        Ok(())
    }

    /// Restamp and resolve without re-initializing device state. Used after
    /// live changes (MCU pin drive, switch) during a running sim.
    pub fn update(&mut self) -> Result<()> {
        if self.nodes.is_empty() {
            return self.solve();
        }
        self.solve_circuit()?;
        self.drain_logic_events()?;
        self.sample_instruments();
        let dt_ps = self.circ_time.saturating_sub(self.last_motor_ps);
        let motor_changed = self.update_motors_dt(dt_ps);
        if motor_changed || self.propagate_links() {
            self.solve_circuit()?;
        }
        self.last_motor_ps = self.circ_time;
        self.ensure_analog_clock();
        Ok(())
    }

    /// Advance `ps` picoseconds from the current circuit time.
    pub fn run_ps(&mut self, ps: u64) -> Result<()> {
        self.run_ps_budgeted(ps, None)
    }

    /// Advance up to `ps` picoseconds with an optional wall-clock time limit.
    pub fn run_ps_budgeted(&mut self, ps: u64, max_dur: Option<std::time::Duration>) -> Result<()> {
        if !self.sim_started {
            self.sim_started = true;
            if self.nodes.is_empty() {
                self.build_nets();
                self.reset_device_stamps();
            }
            self.circ_time = 1;
            self.events.clear();
            if !self.nodes.is_empty() {
                self.solve_circuit()?;
            }
            if self.has_reactive() {
                self.events.add(
                    self.circ_time.saturating_add(self.analog_ps()),
                    EventTarget::AnalogClock,
                );
            }
            self.start_mcus();
        }
        let end = self.circ_time.saturating_add(ps);
        self.run_until_budgeted(end, max_dur)
    }

    pub(super) fn ensure_analog_clock(&mut self) {
        if self.has_reactive() && !self.events.has_event(&EventTarget::AnalogClock) {
            self.events.add(
                self.circ_time.saturating_add(self.analog_ps()),
                EventTarget::AnalogClock,
            );
        }
    }

    pub(super) fn analog_clock_event(&mut self) -> Result<bool> {
        let sources_changed = self.update_sources();
        self.solve_circuit()?;
        if self.has_reactive() {
            self.update_reactive();
        }
        let should_reschedule = self.has_reactive() || sources_changed;
        if should_reschedule {
            self.events.add(
                self.circ_time.saturating_add(self.analog_ps()),
                EventTarget::AnalogClock,
            );
        }
        Ok(false)
    }

    pub(super) fn check_pending_serial(&mut self) -> bool {
        if !serial::has_pending_send() {
            return false;
        }
        let t = self.circ_time;
        let mut any_armed = false;
        for (i, c) in self.components.iter_mut().enumerate() {
            match &mut c.kind {
                Kind::SerialPort {
                    baud_rate,
                    data_bits,
                    stop_bits,
                    uart,
                    ..
                }
                | Kind::SerialTerm {
                    baud_rate,
                    data_bits,
                    stop_bits,
                    uart,
                } => {
                    let drive = uart.poll_send(&c.id, *baud_rate, *data_bits, *stop_bits, t);
                    if drive.changed || drive.arm_at.is_some() {
                        if let Some(at) = drive.arm_at {
                            let target = EventTarget::Device(i);
                            if drive.replace {
                                self.events.cancel(target);
                            }
                            self.events.add(at, target);
                        }
                        any_armed = true;
                    }
                }
                _ => {}
            }
        }
        any_armed
    }

    pub fn component_memory_bytes(&self, id: &str) -> Option<Vec<u8>> {
        let comp = self.components.iter().find(|c| c.id == id)?;
        match &comp.kind {
            Kind::Memory(m) => Some(m.data.clone()),
            Kind::DynamicMemory(m) => Some(m.data.clone()),
            Kind::I2CRam(m) => Some(m.data.clone()),
            Kind::SdCard { spi, .. } => Some(spi.memory.clone()),
            _ => None,
        }
    }

    pub fn set_component_memory_bytes(&mut self, id: &str, data: &[u8]) -> bool {
        let Some(comp) = self.components.iter_mut().find(|c| c.id == id) else {
            return false;
        };
        match &mut comp.kind {
            Kind::Memory(m) => {
                let n = m.data.len().min(data.len());
                m.data[..n].copy_from_slice(&data[..n]);
                true
            }
            Kind::DynamicMemory(m) => {
                let n = m.data.len().min(data.len());
                m.data[..n].copy_from_slice(&data[..n]);
                true
            }
            Kind::I2CRam(m) => {
                let n = m.data.len().min(data.len());
                m.data[..n].copy_from_slice(&data[..n]);
                true
            }
            Kind::SdCard { spi, .. } => {
                if data.len() > spi.memory.len() {
                    spi.memory.resize(data.len(), 0);
                }
                spi.memory[..data.len()].copy_from_slice(data);
                true
            }
            _ => false,
        }
    }

    pub fn set_component_memory_byte(&mut self, id: &str, addr: usize, val: u8) -> bool {
        let Some(comp) = self.components.iter_mut().find(|c| c.id == id) else {
            return false;
        };
        match &mut comp.kind {
            Kind::Memory(m) => {
                if addr < m.data.len() {
                    m.data[addr] = val;
                    true
                } else {
                    false
                }
            }
            Kind::DynamicMemory(m) => {
                if addr < m.data.len() {
                    m.data[addr] = val;
                    true
                } else {
                    false
                }
            }
            Kind::I2CRam(m) => {
                if addr < m.data.len() {
                    m.data[addr] = val;
                    true
                } else {
                    false
                }
            }
            Kind::SdCard { spi, .. } => {
                if addr < spi.memory.len() {
                    spi.memory[addr] = val;
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }
}
