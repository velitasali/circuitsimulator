pub mod comparator;
pub mod diode;
pub mod electromechanical;
pub mod opamp;
pub mod thyristor;
pub mod transformer;
pub mod transistor;
pub mod volt_reg;

use crate::CERO_DOUB;
use crate::digital::{FlipFlopState, GateState, LatchState, McuPinState, TestUnitState};
use crate::instruments;
use crate::mcu::{McuComp, McuItemSpec};
use crate::net::ENode;
use crate::qemu::QemuComp;
use crate::script::ScriptCpu;
use std::collections::BTreeMap;
use std::sync::Arc;

pub use comparator::{
    COMPARATOR_DEFAULT_OUT_HIGH, COMPARATOR_DEFAULT_OUT_IMP, COMPARATOR_DEFAULT_OUT_LOW,
    ComparatorState,
};
pub use diode::{
    DIODE_DEFAULT_EM, DIODE_DEFAULT_RS, DIODE_DEFAULT_SAT_NA, DiodeState, LED_DEFAULT_IMAX,
    LED_DEFAULT_OHMS, LED_DEFAULT_VTH, LedState, VT as DIODE_VT, ZENER_DEFAULT_BV,
};
pub use electromechanical::{RelayState, ServoState, StepperState};
pub use opamp::{
    OPAMP_ACCURACY, OPAMP_DEFAULT_GAIN, OPAMP_DEFAULT_OUT_IMP, OPAMP_DEFAULT_VOLT_NEG,
    OPAMP_DEFAULT_VOLT_POS, OpAmpState,
};
pub use thyristor::{DiacState, ScrState, TriacState};
pub use transformer::{MultiWindingCompanion, TRANSFORMER_BLEED_ADMIT, TransformerState};
pub use transistor::{
    BJT_DEFAULT_GAIN, BJT_DEFAULT_SAT, BJT_RGAIN, BjtState, JFET_ACCURACY, JFET_DEFAULT_IDSS,
    JFET_DEFAULT_LAMBDA_INV, JFET_DEFAULT_VP, JfetState, MOSFET_ACCURACY, MOSFET_DEFAULT_RDSON,
    MOSFET_DEFAULT_VTH, MosfetState, VT as BJT_VT,
};
pub use volt_reg::{
    VOLTREG_ADMIT, VOLTREG_CURRENT_EPS, VOLTREG_DEFAULT_VREF, VOLTREG_DROPOUT, VoltRegState,
};

/// IoPin source-mode admittance: `1 / cero_doub` = 1e9 S (1 nΩ).
pub const SOURCE_ADMIT: f64 = 1.0 / CERO_DOUB;

/// Series sense between `cpPin` and `cmPin` of a current-controlled source.
pub const CSOURCE_SENSE_OHMS: f64 = 1.0;

/// Filament thermal time constant. Heat moves from electrical power toward nominal power.
pub const LAMP_THERMAL_TAU: f64 = 0.02;

pub const RESISTOR_DEFAULT_OHMS: f64 = 100.0;
pub const BATTERY_DEFAULT_VOLTS: f64 = 5.0;
/// Battery constructor sets `m_admit = 1e3` → 1 mΩ.
pub const BATTERY_DEFAULT_OHMS: f64 = 1e-3;
pub const FIXED_VOLT_DEFAULT: f64 = 5.0;
/// C++ CapacitorBase default `10 µF`.
pub const CAPACITOR_DEFAULT_FARADS: f64 = 10e-6;
/// C++ CapacitorBase default ESR `1 µΩ`.
pub const CAPACITOR_DEFAULT_OHMS: f64 = 1e-6;
/// C++ Inductor default `1 H`.
pub const INDUCTOR_DEFAULT_HENRIES: f64 = 1.0;
/// C++ Inductor default winding resistance `1 µΩ`.
pub const INDUCTOR_DEFAULT_OHMS: f64 = 1e-6;
/// C++ `MechContact::setSwitch` closed admitance.
pub const SWITCH_CLOSED_ADMIT: f64 = 1e3;
/// C++ AnalogClock default period `1e6` picoseconds.
pub const ANALOG_DT_DEFAULT: f64 = 1e-6;

pub(crate) const RESISTOR_MIN_OHMS: f64 = 1e-12;
const BATTERY_MIN_OHMS: f64 = 1e-14;
const CAP_MIN: f64 = 1e-15;
const IND_MIN: f64 = 1e-12;

/// Read a cached pin's node voltage, or `None` when the pin is unwired.
#[inline]
pub(crate) fn node_volt(slot: Option<usize>, nodes: &[ENode]) -> Option<f64> {
    slot.and_then(|i| nodes.get(i)).map(|n| n.volt)
}

/// Backward-Euler companion conductance for a capacitor with series ESR `resistance`.
///
/// Returns `G_eff = 1 / (R + dt / C)`, or `0.0` when `capacitance <= 0.0` or `dt <= 0.0`.
#[inline]
pub fn capacitor_companion_g(capacitance: f64, resistance: f64, dt: f64) -> f64 {
    if capacitance <= 0.0 || dt <= 0.0 {
        return 0.0;
    }
    if resistance <= 0.0 {
        return capacitance / dt;
    }
    1.0 / (resistance + dt / capacitance)
}

/// Backward-Euler companion `(g, i_src)` for an inductor with series winding `resistance`.
///
/// `ieq` stores the negative of the previous left-to-right inductor current (`-i_prev`),
/// matching `stamp_two_terminal` and `Inductor::init_curr`.
/// Returns `(G, G * (L / dt) * ieq)` with `G = 1 / (R + L / dt)`.
#[inline]
pub fn inductor_companion(inductance: f64, resistance: f64, ieq: f64, dt: f64) -> (f64, f64) {
    if dt <= 0.0 {
        return (0.0, 0.0);
    }
    let l = inductance.max(IND_MIN);
    if resistance <= 0.0 {
        return (dt / l, ieq);
    }
    let l_over_dt = l / dt;
    let g = 1.0 / (resistance + l_over_dt);
    (g, g * l_over_dt * ieq)
}

mod constructors;
pub mod pins;
pub use pins::*;
mod rebind;
mod runtime;
mod stamp;

#[derive(Clone, Debug)]
pub enum Kind {
    Resistor {
        resistance: f64,
    },
    Battery {
        voltage: f64,
        resistance: f64,
    },
    Ground,
    FixedVolt {
        voltage: f64,
    },
    Junction,
    /// Backward-Euler companion with series ESR: `G = 1 / (R + dt/C)`, `Ieq = V_c · G`.
    Capacitor {
        capacitance: f64,
        resistance: f64,
        volt: f64,
        current: f64,
    },
    ElCapacitor {
        capacitance: f64,
        resistance: f64,
        volt: f64,
        current: f64,
    },
    /// Backward-Euler companion with series winding resistance:
    /// `G = 1 / (R + L/dt)`, `Isrc = G · (L/dt) · ieq`, where `ieq = -i_prev`.
    Inductor {
        inductance: f64,
        resistance: f64,
        ieq: f64,
    },
    Switch {
        closed: bool,
        poles: usize,
        double_throw: bool,
    },
    Diode {
        state: DiodeState,
        zener: bool,
    },
    Led {
        state: LedState,
    },
    Bjt {
        state: BjtState,
    },
    Mosfet {
        state: MosfetState,
    },
    OpAmp {
        state: OpAmpState,
    },
    Jfet {
        state: JfetState,
    },
    Comparator {
        state: ComparatorState,
    },
    VoltReg {
        state: VoltRegState,
    },
    Probe {
        threshold: f64,
        small: bool,
    },
    Voltmeter {
        rms: bool,
        last_out: f64,
    },
    Ammeter {
        rms: bool,
        last_out: f64,
    },
    FreqMeter {
        filter: f64,
    },
    Oscope {
        connect_gnd: bool,
        input_imped: f64,
        buffer_size: usize,
        tunnels: [String; 4],
    },
    LAnalizer {
        connect_gnd: bool,
        input_imped: f64,
        buffer_size: usize,
        tunnels: [String; 8],
    },
    Gate(GateState),
    FlipFlop(FlipFlopState),
    Latch(LatchState),
    McuPin(McuPinState),
    /// C++ `Mcu` / `eMcu`. Drawn later (catalog-last); simulates headless.
    Mcu(McuComp),
    /// Placeholder until [`crate::subcircuit::expand_parsed`] loads `{device}.mcu`.
    McuItem(McuItemSpec),
    /// C++ `QemuDevice` / `Esp32` / `Stm32`. GPIO attached; live spawn optional. Not drawn.
    QemuDevice(QemuComp),
    /// C++ `ScriptCpu`. AngelScript `IoPort` / `IoPin` / `McuPort` / `McuPin`; not drawn.
    ScriptCpu(Box<ScriptCpu>),
    /// C++ `TestUnit`. Not drawn on the canvas (catalog-last).
    TestUnit(TestUnitState),
    /// C++ `Hd44780` character LCD display.
    Hd44780(crate::digital::Hd44780State),
    /// C++ `Ssd1306` graphical OLED display.
    Ssd1306(crate::digital::Ssd1306State),
    Mux(crate::digital::MuxState),
    Demux(crate::digital::DemuxState),
    BcdToDec(crate::digital::BcdToDecState),
    DecToBcd(crate::digital::DecToBcdState),
    BcdTo7S(crate::digital::BcdTo7SState),
    I2CToParallel(crate::digital::I2CToParallelState),
    Adc(crate::digital::AdcState),
    Dac(crate::digital::DacState),
    Counter(crate::digital::CounterState),
    BinCounter(crate::digital::BinCounterState),
    FullAdder(crate::digital::FullAdderState),
    HalfAdder(crate::digital::FullAdderState),
    MagnitudeComp(crate::digital::MagnitudeCompState),
    ShiftReg(crate::digital::ShiftRegState),
    Function(crate::digital::FunctionState),
    Memory(crate::digital::MemoryState),
    DynamicMemory(crate::digital::DynamicMemoryState),
    I2CRam(crate::digital::I2CRamState),
    Lm555(crate::digital::Lm555State),
    /// Named net alias (C++ `Tunnel`). `pin_id` is the full pin id.
    Tunnel {
        name: String,
        pin_id: String,
    },
    /// Placeholder until [`crate::subcircuit::expand_parsed`] flattens it.
    Subcircuit {
        device: String,
        logic_symbol: bool,
        package_name: Option<String>,
        exposed_overrides: BTreeMap<(String, String), String>,
    },
    Clock {
        voltage: f64,
        freq_khz: f64,
        state: bool,
    },
    Rail {
        voltage: f64,
    },
    VoltSource {
        value: f64,
        running: bool,
    },
    CurrSource {
        value: f64,
        running: bool,
    },
    Csource {
        control_pins: bool,
        curr_source: bool,
        curr_control: bool,
        gain: f64,
        volt: f64,
        current: f64,
        /// Last control sample (`Vcp-Vcm`, or sense current when `curr_control`).
        ctrl: f64,
        /// Ohms of the current-sense branch between the control pins.
        sense_ohms: f64,
    },
    WaveGen {
        wave_type: String,
        freq_hz: f64,
        amplitude: f64,
        offset: f64,
        duty: f64,
        phase: f64,
        steps: i32,
        bipolar: bool,
        floating: bool,
        file: String,
        wav_data: Option<Arc<Vec<f64>>>,
        wav_index: usize,
        v_out: f64,
    },
    Push {
        closed: bool,
        poles: usize,
    },
    SwitchDip {
        size: usize,
        state: u32,
        common_pin: bool,
    },
    KeyPad {
        rows: usize,
        cols: usize,
        key: String,
        diodes: bool,
        dir: bool,
        pressed: Option<(usize, usize)>,
        diode: DiodeState,
    },
    Relay {
        norm_close: bool,
        double_throw: bool,
        poles: usize,
        i_on: f64,
        i_off: f64,
        /// Coil resistance. With `inductance == 0` the coil is that resistor.
        r_coil: f64,
        /// Series coil inductance. Zero keeps the resistive stamp.
        inductance: f64,
        /// Coil current from `lPin` to `rPin`, updated by the RL companion.
        coil_i: f64,
        active: bool,
        state: RelayState,
    },
    Potentiometer {
        resistance: f64,
        wiper: f64,
    },
    TouchPad {
        width: i32,
        height: i32,
        rx_min: f64,
        rx_max: f64,
        ry_min: f64,
        ry_max: f64,
        x_pos: i32,
        y_pos: i32,
    },
    Ky023 {
        stick_x: f64,
        stick_y: f64,
        btn_down: bool,
    },
    Ky040 {
        steps: u32,
        dial_val: i32,
        btn_closed: bool,
        state_a: bool,
        state_b: bool,
    },
    Sr04 {
        distance: f64,
        use_slider: bool,
        trigger_high: bool,
        echo_high: bool,
        echo: crate::digital::Sr04Echo,
    },
    Dht22 {
        model: String,
        temp: f64,
        humi: f64,
        out_state: bool,
        pin_driven: bool,
        link: crate::digital::DhtLink,
    },
    Ds18b20 {
        rom: String,
        temp: f64,
        dq_low: bool,
        wire: crate::digital::OwLink,
    },
    Ds1621 {
        temp: f64,
        th: f64,
        tl: f64,
        active: bool,
        tout_high: bool,
        sda_low: bool,
        scl_low: bool,
        bus: crate::digital::Ds1621Bus,
    },
    Ds1307 {
        time_updated: bool,
        sqw_freq: f64,
        sqw_enabled: bool,
        sqw_state: bool,
        sda_low: bool,
        scl_low: bool,
        bus: crate::digital::Ds1307Bus,
    },
    DcMotor {
        rpm_nominal: i32,
        volt_nominal: f64,
        resistance: f64,
        speed: f64,
        angle: f64,
    },
    Stepper {
        bipolar: bool,
        steps: i32,
        resistance: f64,
        angle: f64,
        state: StepperState,
    },
    Servo {
        speed: f64,
        min_pulse: f64,
        max_pulse: f64,
        pos: f64,
        target_pos: f64,
        pulse_start_ps: u64,
        sig_high: bool,
        state: ServoState,
    },
    SdCard {
        file: String,
        card_inserted: bool,
        spi: crate::digital::SdCardSpi,
    },
    Esp01 {
        baud_rate: u32,
        debug: bool,
        uart: crate::digital::EspUart,
    },
    TftDisplay {
        controller: String,
        width: u32,
        height: u32,
        scale: f64,
        bgr: bool,
        tft: crate::digital::TftState,
    },
    Pcd8544(crate::digital::Pcd8544State),
    Sh1107(crate::digital::Sh1107State),
    Ks0108(crate::digital::Ks0108State),
    Pcf8833Display {
        width: u32,
        height: u32,
        pcf: crate::digital::Pcf8833State,
    },
    Aip31068(crate::digital::Aip31068State),
    VarResistor {
        resistance: f64,
    },
    ResistorDip {
        size: usize,
        resistance: f64,
        bussed: bool,
        pu_volt: f64,
    },
    Ldr {
        resistance: f64,
        lux: f64,
        r_dark: f64,
        r_light: f64,
    },
    Thermistor {
        resistance: f64,
        temp_c: f64,
    },
    Rtd {
        resistance: f64,
        temp_c: f64,
    },
    Strain {
        resistance: f64,
        strain: f64,
    },
    VarCapacitor {
        capacitance: f64,
        resistance: f64,
        volt: f64,
        current: f64,
    },
    VarInductor {
        inductance: f64,
        resistance: f64,
        ieq: f64,
    },
    Transformer {
        state: TransformerState,
    },
    Scr {
        state: ScrState,
    },
    Diac {
        state: DiacState,
    },
    Triac {
        state: TriacState,
    },
    AnalogMux {
        channels: usize,
        selected: usize,
        on_res: f64,
    },
    RgbLed {
        common_anode: bool,
        /// Red, green, blue dice. Anode/cathode follow `common_anode`.
        leds: [LedState; 3],
    },
    LedBar {
        segments: usize,
        grounded: bool,
        leds: Vec<LedState>,
    },
    SevenSegment {
        common_anode: bool,
        /// How many digit commons to publish (`pin_commona` …).
        num_displays: usize,
        /// One companion per digit segment (`pin_a` … `pin_dot` × each common).
        leds: Vec<LedState>,
    },
    LedMatrix {
        rows: usize,
        cols: usize,
        vertical_pins: bool,
        color: String,
        threshold: f64,
        max_current: f64,
        resistance: f64,
        /// One die per row/column crosspoint. Row pin is the anode.
        leds: Vec<LedState>,
    },
    Max72xx {
        modules: usize,
        color: String,
        fb: crate::digital::Max72Fb,
    },
    Ws2812 {
        count: usize,
        rows: usize,
        cols: usize,
        rst_time_ns: u32,
        t0h_ns: u32,
        t0l_ns: u32,
        t1h_ns: u32,
        t1l_ns: u32,
        fb: crate::digital::Ws2812Fb,
    },
    Dial {
        value: f64,
        min_val: f64,
        max_val: f64,
        step: f64,
    },
    Shape {
        shape_kind: String,
        width: f64,
        height: f64,
        text: String,
        color: String,
        font: String,
        font_color: String,
        font_size: i32,
        border: i32,
        opacity: f64,
    },
    SevenSegmentBCD {
        color: String,
        common_anode: bool,
    },
    Lamp {
        voltage: f64,
        power: f64,
        r_cold: f64,
        /// Filament resistance at the current temperature. Starts at `r_cold`.
        resistance: f64,
        /// 0 = cold filament, 1 = hot filament at nominal power.
        heat: f64,
        /// Thermal time constant in seconds. The property default is 20 ms.
        tau: f64,
    },
    AudioOut {
        source: crate::audio::Source,
        last_v: f64,
    },
    Bus {
        width: usize,
    },
    Header {
        pins_count: usize,
    },
    Socket {
        pins_count: usize,
    },
    SerialPort {
        port_name: String,
        baud_rate: u32,
        data_bits: usize,
        stop_bits: usize,
        uart: crate::digital::SerialUart,
    },
    SerialTerm {
        baud_rate: u32,
        data_bits: usize,
        stop_bits: usize,
        uart: crate::digital::SerialUart,
    },
    SubPackage,
}

#[derive(Clone, Debug, Default)]
pub struct PinCache {
    pub left: Option<usize>,
    pub right: Option<usize>,
    pub gnd: Option<usize>,
    pub out: Option<usize>,
    pub mid: Option<usize>,
    pub in0: Option<usize>,
    pub in1: Option<usize>,
    pub collector: Option<usize>,
    pub emitter: Option<usize>,
    pub base: Option<usize>,
    pub drain: Option<usize>,
    pub source: Option<usize>,
    pub gate: Option<usize>,
    pub input_p: Option<usize>,
    pub input_n: Option<usize>,
    pub output_amp: Option<usize>,
    pub power_pos: Option<usize>,
    pub power_neg: Option<usize>,
    pub probe: Option<usize>,
    pub voltreg_in: Option<usize>,
    pub voltreg_out: Option<usize>,
    pub voltreg_ref: Option<usize>,
    pub plot_gnd: Option<usize>,
    pub oscope_pins: [Option<usize>; 4],
    pub la_pins: [Option<usize>; 8],
    pub mux_en: Option<usize>,
    pub mux_addr: [Option<usize>; 4],
    pub switch_poles: Vec<(Option<usize>, Option<usize>, Option<usize>)>,
    /// Anode and cathode nodes for each LED die, in `led_pin_pairs` order.
    pub led_dies: Vec<(Option<usize>, Option<usize>)>,
    /// Row pins (`0..rows`) followed by column pins (`rows..rows+cols`) for `KeyPad`.
    pub keypad_pins: Vec<Option<usize>>,
}

#[derive(Clone, Debug)]
pub struct Comp {
    pub id: String,
    pub kind: Kind,
}

impl Kind {
    /// Non-linear companion model update for Newton-Raphson iterations.
    /// Returns `true` if this element has converged, `false` otherwise.
    pub fn update_nonlinear(
        &mut self,
        cache: &PinCache,
        nodes: &[ENode],
        dt: f64,
        sim_time: f64,
    ) -> bool {
        match self {
            Kind::Diode { state, .. } => state.update_nonlinear(cache, nodes),
            Kind::Led { state } => state.update_nonlinear(cache, nodes),
            Kind::Bjt { state } => state.update_nonlinear(cache, nodes),
            Kind::Mosfet { state } => state.update_nonlinear(cache, nodes),
            Kind::OpAmp { state } => state.update_nonlinear(cache, nodes),
            Kind::Jfet { state } => state.update_nonlinear(cache, nodes),
            Kind::VoltReg { state } => state.update_nonlinear(cache, nodes),
            Kind::Scr { state } => state.update_nonlinear(cache, nodes, dt, sim_time),
            Kind::Triac { state } => state.update_nonlinear(cache, nodes, dt, sim_time),
            Kind::Diac { state } => state.update_nonlinear(cache, nodes, dt, sim_time),
            Kind::AnalogMux {
                channels,
                selected,
                on_res: _,
            } => {
                let ven = cache
                    .mux_en
                    .and_then(|i| nodes.get(i))
                    .map(|n| n.volt)
                    .unwrap_or(0.0);
                let enabled = ven < 2.5;
                let mut sel = 0usize;
                for i in 0..4 {
                    let va = cache.mux_addr[i]
                        .and_then(|idx| nodes.get(idx))
                        .map(|n| n.volt)
                        .unwrap_or(0.0);
                    if va > 2.5 {
                        sel |= 1 << i;
                    }
                }
                if !enabled || sel >= *channels {
                    sel = usize::MAX;
                }
                if *selected != sel {
                    *selected = sel;
                    false
                } else {
                    true
                }
            }
            Kind::Servo {
                pos,
                target_pos,
                state,
                ..
            } => {
                let vp = node_volt(cache.left, nodes).unwrap_or(0.0);
                let vg = node_volt(cache.mid, nodes).unwrap_or(0.0);
                let v_supply = (vp - vg).abs();
                let prev_draw = state.current_draw;
                state.update_electrical(*pos, *target_pos, v_supply);
                (state.current_draw - prev_draw).abs() < 1e-4
            }
            Kind::Relay {
                norm_close,
                i_on,
                i_off,
                r_coil,
                inductance,
                coil_i,
                active,
                state,
                ..
            } => {
                let (Some(n0), Some(n1)) = (cache.left, cache.right) else {
                    if *active {
                        *active = false;
                        state.contact_closed = false;
                        return false;
                    }
                    return true;
                };
                let vl = nodes.get(n0).map(|n| n.volt).unwrap_or(0.0);
                let vr = nodes.get(n1).map(|n| n.volt).unwrap_or(0.0);
                let i = if *inductance > 0.0 {
                    coil_i.abs()
                } else {
                    (vl - vr).abs() / r_coil.max(1e-6)
                };
                let on_th = *i_on;
                let off_th = i_off.min(*i_on);
                // The coil shares its node with a finite-admit voltage source, so
                // V/R lands a fraction of a nanoamp under a threshold set to V/R.
                const I_EPS: f64 = 1e-9;
                let next = if i + I_EPS >= on_th {
                    true
                } else if i + I_EPS < off_th {
                    false
                } else {
                    *active
                };
                let mut changed = false;
                if *active != next {
                    *active = next;
                    state.on_armature_switch(sim_time);
                    changed = true;
                }

                let is_energized = if *norm_close { !*active } else { *active };
                let v_common = cache
                    .in0
                    .and_then(|j| nodes.get(j))
                    .map(|n| n.volt)
                    .unwrap_or(0.0);
                let v_throw = cache
                    .in1
                    .and_then(|j| nodes.get(j))
                    .map(|n| n.volt)
                    .unwrap_or(0.0);
                let v_contact = v_common - v_throw;
                let i_contact = v_contact * state.contact_conductance();

                if state.update_contact_state(is_energized, v_contact, i_contact, sim_time) {
                    changed = true;
                }

                !changed
            }
            Kind::Csource {
                control_pins,
                curr_control,
                ctrl,
                sense_ohms,
                ..
            } => {
                if !*control_pins {
                    return true;
                }
                let vcp = cache
                    .input_p
                    .and_then(|i| nodes.get(i))
                    .map(|n| n.volt)
                    .unwrap_or(0.0);
                let vcm = cache
                    .input_n
                    .and_then(|i| nodes.get(i))
                    .map(|n| n.volt)
                    .unwrap_or(0.0);
                let sample = if *curr_control {
                    (vcp - vcm) / sense_ohms.max(1e-9)
                } else {
                    vcp - vcm
                };
                if (sample - *ctrl).abs() > 1e-9 {
                    *ctrl = sample;
                    false
                } else {
                    true
                }
            }
            Kind::KeyPad {
                rows,
                cols,
                diodes,
                dir,
                pressed,
                diode,
                ..
            } => {
                if !*diodes {
                    return true;
                }
                let Some((r, c)) = *pressed else {
                    let was_zero = diode.current == 0.0 && diode.volt_pn == 0.0;
                    diode.reset_stamp();
                    return was_zero;
                };
                if r >= *rows || c >= *cols {
                    let was_zero = diode.current == 0.0 && diode.volt_pn == 0.0;
                    diode.reset_stamp();
                    return was_zero;
                }
                let row_node = cache.keypad_pins.get(r).copied().flatten();
                let col_node = cache.keypad_pins.get(*rows + c).copied().flatten();
                let (anode, cathode) = if *dir {
                    (col_node, row_node)
                } else {
                    (row_node, col_node)
                };
                match (
                    anode.and_then(|i| nodes.get(i)).map(|n| n.volt),
                    cathode.and_then(|i| nodes.get(i)).map(|n| n.volt),
                ) {
                    (Some(va), Some(vk)) => diode.volt_changed(va, vk),
                    _ => {
                        let was_zero = diode.current == 0.0 && diode.volt_pn == 0.0;
                        diode.reset_stamp();
                        was_zero
                    }
                }
            }
            Kind::RgbLed { leds, .. } => diode::update_led_dies(leds, &cache.led_dies, nodes),
            Kind::LedBar { leds, .. } => diode::update_led_dies(leds, &cache.led_dies, nodes),
            Kind::SevenSegment { leds, .. } => diode::update_led_dies(leds, &cache.led_dies, nodes),
            Kind::LedMatrix { leds, .. } => diode::update_led_dies(leds, &cache.led_dies, nodes),
            _ => true,
        }
    }

    /// Calculate the current leaving this component's pin into the connected wire (in Amperes).
    /// Positive current means leaving the pin into the circuit; negative means entering the pin.
    pub fn current_out_of_pin(
        &self,
        comp_id: &str,
        pin: &str,
        suffix: PinSuffix,
        cache: &PinCache,
        nodes: &[ENode],
        dt: f64,
        reactive_updated: bool,
        pin_volt: impl Fn(&str) -> Option<f64>,
    ) -> Option<f64> {
        match (self, suffix) {
            (Kind::Resistor { resistance }, PinSuffix::Left) => {
                let v0 = cache.left.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                let v1 = cache.right.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                Some((v1 - v0) / resistance)
            }
            (Kind::Resistor { resistance }, PinSuffix::Right) => {
                let v0 = cache.left.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                let v1 = cache.right.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                Some((v0 - v1) / resistance)
            }
            (
                Kind::Battery {
                    voltage,
                    resistance,
                },
                PinSuffix::Left,
            ) => {
                let g = 1.0 / *resistance;
                let v0 = cache.left.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                let v1 = cache.right.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                Some((*voltage - v0 + v1) * g)
            }
            (
                Kind::Battery {
                    voltage,
                    resistance,
                },
                PinSuffix::Right,
            ) => {
                let g = 1.0 / *resistance;
                let v0 = cache.left.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                let v1 = cache.right.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                Some((v0 - v1 - *voltage) * g)
            }
            (Kind::Ground, PinSuffix::Ground) => {
                let v = pin_volt(pin)?;
                Some((crate::CERO_DOUB - v) * crate::SOURCE_ADMIT)
            }
            (Kind::FixedVolt { voltage } | Kind::Rail { voltage }, PinSuffix::OutNod) => {
                let v = pin_volt(pin)?;
                Some((*voltage - v) * crate::SOURCE_ADMIT)
            }
            (Kind::Clock { voltage, state, .. }, PinSuffix::OutNod) => {
                let v = pin_volt(pin)?;
                let target = if *state { *voltage } else { 0.0 };
                Some((target - v) * crate::SOURCE_ADMIT)
            }
            (Kind::VoltSource { value, running }, PinSuffix::OutPin) => {
                let v = pin_volt(pin)?;
                let target = if *running { *value } else { 0.0 };
                Some((target - v) * crate::SOURCE_ADMIT)
            }
            (Kind::CurrSource { value, running }, PinSuffix::OutPin) => {
                Some(if *running { *value } else { 0.0 })
            }
            (
                Kind::WaveGen {
                    amplitude,
                    offset,
                    bipolar,
                    floating,
                    v_out,
                    ..
                },
                PinSuffix::OutNod | PinSuffix::GndNod,
            ) => {
                if *bipolar {
                    let volt = 2.0 * *amplitude * (*v_out - 0.5);
                    if *floating {
                        let v0 = cache.out.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                        let v1 = cache.gnd.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                        Some(match suffix {
                            PinSuffix::OutNod => (volt - (v0 - v1)) * crate::SOURCE_ADMIT,
                            PinSuffix::GndNod => ((v0 - v1) - volt) * crate::SOURCE_ADMIT,
                            _ => 0.0,
                        })
                    } else {
                        let half_v = volt / 2.0;
                        let v = pin_volt(pin)?;
                        Some(match suffix {
                            PinSuffix::OutNod => (*offset + half_v - v) * crate::SOURCE_ADMIT,
                            PinSuffix::GndNod => (*offset - half_v - v) * crate::SOURCE_ADMIT,
                            _ => 0.0,
                        })
                    }
                } else if suffix == PinSuffix::OutNod {
                    let volt_base = *offset - *amplitude;
                    let target = volt_base + 2.0 * *amplitude * *v_out;
                    let v = pin_volt(pin)?;
                    Some((target - v) * crate::SOURCE_ADMIT)
                } else {
                    None
                }
            }
            (Kind::Potentiometer { resistance, wiper }, suffix) => {
                let r1 = (*wiper * resistance).max(RESISTOR_MIN_OHMS);
                let r2 = ((1.0 - wiper) * resistance).max(RESISTOR_MIN_OHMS);
                let va = cache.left.and_then(|i| nodes.get(i)).map(|n| n.volt);
                let vm = cache.mid.and_then(|i| nodes.get(i)).map(|n| n.volt);
                let vb = cache.right.and_then(|i| nodes.get(i)).map(|n| n.volt);
                match suffix {
                    PinSuffix::Left => {
                        let (va, vm) = (va?, vm?);
                        Some((vm - va) / r1)
                    }
                    PinSuffix::Right => {
                        let (vb, vm) = (vb?, vm?);
                        Some((vm - vb) / r2)
                    }
                    PinSuffix::Mid => {
                        let vm = vm?;
                        let ia = va.map(|va| (va - vm) / r1).unwrap_or(0.0);
                        let ib = vb.map(|vb| (vb - vm) / r2).unwrap_or(0.0);
                        Some(ia + ib)
                    }
                    _ => None,
                }
            }
            (
                Kind::VarResistor { resistance }
                | Kind::Ldr { resistance, .. }
                | Kind::Thermistor { resistance, .. }
                | Kind::Rtd { resistance, .. }
                | Kind::Strain { resistance, .. }
                | Kind::Lamp { resistance, .. }
                | Kind::DcMotor { resistance, .. },
                PinSuffix::Left,
            ) => {
                let v0 = cache.left.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                let v1 = cache.right.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                Some((v1 - v0) / resistance)
            }
            (
                Kind::VarResistor { resistance }
                | Kind::Ldr { resistance, .. }
                | Kind::Thermistor { resistance, .. }
                | Kind::Rtd { resistance, .. }
                | Kind::Strain { resistance, .. }
                | Kind::Lamp { resistance, .. }
                | Kind::DcMotor { resistance, .. },
                PinSuffix::Right,
            ) => {
                let v0 = cache.left.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                let v1 = cache.right.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                Some((v0 - v1) / resistance)
            }
            (Kind::AudioOut { source, .. }, PinSuffix::Left) => {
                let admit = source.stamp_admit();
                let v0 = cache.left.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                let v1 = cache.right.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                Some((v1 - v0) * admit)
            }
            (Kind::AudioOut { source, .. }, PinSuffix::Right) => {
                let admit = source.stamp_admit();
                let v0 = cache.left.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                let v1 = cache.right.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                Some((v0 - v1) * admit)
            }
            (Kind::Junction, _) => None,
            (
                Kind::Capacitor {
                    capacitance,
                    resistance,
                    volt,
                    current,
                }
                | Kind::ElCapacitor {
                    capacitance,
                    resistance,
                    volt,
                    current,
                }
                | Kind::VarCapacitor {
                    capacitance,
                    resistance,
                    volt,
                    current,
                },
                PinSuffix::Left | PinSuffix::Right,
            ) => {
                let v0 = cache.left.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                let v1 = cache.right.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                let i = if reactive_updated {
                    *current
                } else {
                    let g = capacitor_companion_g(*capacitance, *resistance, dt.max(1e-18));
                    (v0 - v1 - *volt) * g
                };
                Some(if suffix == PinSuffix::Left { -i } else { i })
            }
            (
                Kind::Inductor {
                    inductance,
                    resistance,
                    ieq,
                }
                | Kind::VarInductor {
                    inductance,
                    resistance,
                    ieq,
                },
                PinSuffix::Left | PinSuffix::Right,
            ) => {
                let v0 = cache.left.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                let v1 = cache.right.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                let i = if reactive_updated {
                    -*ieq
                } else {
                    let (g, i_src) =
                        inductor_companion(*inductance, *resistance, *ieq, dt.max(1e-18));
                    (v0 - v1) * g - i_src
                };
                Some(if suffix == PinSuffix::Left { -i } else { i })
            }
            (
                Kind::Transformer { state },
                PinSuffix::TransformerP1
                | PinSuffix::TransformerP2
                | PinSuffix::TransformerS1
                | PinSuffix::TransformerS2
                | PinSuffix::TransformerCt
                | PinSuffix::TransformerA1
                | PinSuffix::TransformerA2,
            ) => {
                let i_wind = if reactive_updated {
                    [state.i1, state.i2, state.i3, state.i4]
                } else {
                    let comp = state.companion(dt);
                    let p1 = cache.left;
                    let p2 = cache.right;
                    let s1 = cache.in0;
                    let s2 = cache.in1;
                    let ct = cache.mid;
                    let a1 = cache.collector;
                    let a2 = cache.emitter;

                    let dim = comp.dim;
                    let pairs: [(Option<usize>, Option<usize>); 4] = match dim {
                        2 => [(p1, p2), (s1, s2), (None, None), (None, None)],
                        3 if state.center_tap => [(p1, p2), (s1, ct), (ct, s2), (None, None)],
                        3 => [(p1, p2), (s1, s2), (a1, a2), (None, None)],
                        4 => [(p1, p2), (s1, ct), (ct, s2), (a1, a2)],
                        _ => return None,
                    };

                    let mut v = [0.0; 4];
                    let mut closed = [false; 4];
                    for w in 0..dim {
                        let (na, nb) = pairs[w];
                        if let (Some(a), Some(b)) = (na, nb) {
                            if a < nodes.len() && b < nodes.len() {
                                v[w] = nodes[a].volt - nodes[b].volt;
                                closed[w] = true;
                            }
                        }
                    }

                    let mut i_wind = [0.0; 4];
                    for j in 0..dim {
                        if closed[j] {
                            let mut sum = comp.i_hist[j];
                            for col in 0..dim {
                                if closed[col] {
                                    sum += comp.g[j][col] * v[col];
                                }
                            }
                            i_wind[j] = sum;
                        }
                    }
                    i_wind
                };

                let ip = i_wind[0];
                match suffix {
                    PinSuffix::TransformerP1 => Some(-ip),
                    PinSuffix::TransformerP2 => Some(ip),
                    PinSuffix::TransformerS1 => Some(-i_wind[1]),
                    PinSuffix::TransformerCt => Some(i_wind[1] - i_wind[2]),
                    PinSuffix::TransformerS2 => {
                        let is = if state.center_tap {
                            i_wind[2]
                        } else {
                            i_wind[1]
                        };
                        Some(is)
                    }
                    PinSuffix::TransformerA1 => {
                        let ia = if state.center_tap {
                            i_wind[3]
                        } else {
                            i_wind[2]
                        };
                        Some(-ia)
                    }
                    PinSuffix::TransformerA2 => {
                        let ia = if state.center_tap {
                            i_wind[3]
                        } else {
                            i_wind[2]
                        };
                        Some(ia)
                    }
                    _ => None,
                }
            }
            (
                Kind::Switch {
                    closed,
                    poles,
                    double_throw,
                },
                suffix,
            ) => match suffix {
                PinSuffix::SwitchP(pole_idx) | PinSuffix::IndexedLeft(pole_idx)
                    if pole_idx < *poles =>
                {
                    let (target_pin, conducts) = if *double_throw {
                        let target = if *closed {
                            format!("{comp_id}-switch{}pinN", 2 * pole_idx)
                        } else {
                            format!("{comp_id}-switch{}pinN", 2 * pole_idx + 1)
                        };
                        (target, true)
                    } else {
                        (format!("{comp_id}-switch{pole_idx}pinN"), *closed)
                    };
                    if !conducts {
                        return Some(0.0);
                    }
                    let (v0, v1) = if !*double_throw && *poles == 1 && pole_idx == 0 {
                        let v0 = cache.left.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                        let v1 = cache.right.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                        (v0, v1)
                    } else {
                        let v0 = pin_volt(pin)?;
                        let v1 = pin_volt(&target_pin)?;
                        (v0, v1)
                    };
                    let i = (v0 - v1) * crate::SWITCH_CLOSED_ADMIT;
                    Some(-i)
                }
                PinSuffix::Left if *poles == 1 => {
                    let target_pin = if *double_throw {
                        if *closed {
                            format!("{comp_id}-switch0pinN")
                        } else {
                            format!("{comp_id}-switch1pinN")
                        }
                    } else {
                        format!("{comp_id}-switch0pinN")
                    };
                    let conducts = *double_throw || *closed;
                    if !conducts {
                        return Some(0.0);
                    }
                    let (v0, v1) = if !*double_throw {
                        let v0 = cache.left.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                        let v1 = cache.right.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                        (v0, v1)
                    } else {
                        let v0 = pin_volt(pin)?;
                        let v1 = pin_volt(&target_pin)?;
                        (v0, v1)
                    };
                    let i = (v0 - v1) * crate::SWITCH_CLOSED_ADMIT;
                    Some(-i)
                }
                PinSuffix::SwitchN(idx) | PinSuffix::IndexedRight(idx) => {
                    let (pole_idx, conducts) = if *double_throw {
                        let pole = idx / 2;
                        let is_throw_0 = idx % 2 == 0;
                        (pole, is_throw_0 == *closed)
                    } else {
                        (idx, *closed)
                    };
                    if pole_idx >= *poles {
                        return None;
                    }
                    if !conducts {
                        return Some(0.0);
                    }
                    let (v0, v1) = if !*double_throw && *poles == 1 && pole_idx == 0 {
                        let v0 = cache.left.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                        let v1 = cache.right.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                        (v0, v1)
                    } else {
                        let lp = format!("{comp_id}-pinP{pole_idx}");
                        let v0 = pin_volt(&lp)?;
                        let v1 = pin_volt(pin)?;
                        (v0, v1)
                    };
                    let i = (v0 - v1) * crate::SWITCH_CLOSED_ADMIT;
                    Some(i)
                }
                PinSuffix::Right if *poles == 1 => {
                    let idx = 0;
                    let conducts = if *double_throw { *closed } else { *closed };
                    if !conducts {
                        return Some(0.0);
                    }
                    let (v0, v1) = if !*double_throw {
                        let v0 = cache.left.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                        let v1 = cache.right.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                        (v0, v1)
                    } else {
                        let lp = format!("{comp_id}-pinP{idx}");
                        let v0 = pin_volt(&lp)?;
                        let v1 = pin_volt(pin)?;
                        (v0, v1)
                    };
                    let i = (v0 - v1) * crate::SWITCH_CLOSED_ADMIT;
                    Some(i)
                }
                _ => None,
            },
            (Kind::Diode { state, .. }, PinSuffix::Left) => Some(-state.current),
            (Kind::Led { state }, PinSuffix::Left) => Some(-state.current),
            (Kind::Diode { state, .. }, PinSuffix::Right) => Some(state.current),
            (Kind::Led { state }, PinSuffix::Right) => Some(state.current),
            (
                Kind::RgbLed { common_anode, leds },
                PinSuffix::Right | PinSuffix::Ground | PinSuffix::RgbB | PinSuffix::RgbC,
            ) => {
                let ir = leds.first().map(|led| led.current).unwrap_or(0.0);
                let ig = leds.get(1).map(|led| led.current).unwrap_or(0.0);
                let ib = leds.get(2).map(|led| led.current).unwrap_or(0.0);
                Some(match suffix {
                    PinSuffix::Right => {
                        if *common_anode {
                            ir
                        } else {
                            -ir
                        }
                    }
                    PinSuffix::Ground => {
                        if *common_anode {
                            ig
                        } else {
                            -ig
                        }
                    }
                    PinSuffix::RgbB => {
                        if *common_anode {
                            ib
                        } else {
                            -ib
                        }
                    }
                    PinSuffix::RgbC => {
                        if *common_anode {
                            -(ir + ig + ib)
                        } else {
                            ir + ig + ib
                        }
                    }
                    _ => 0.0,
                })
            }
            (Kind::LedBar { leds, .. }, PinSuffix::IndexedLeft(i)) => {
                leds.get(i).map(|led| -led.current)
            }
            (Kind::LedBar { leds, grounded, .. }, PinSuffix::IndexedRight(i)) if !*grounded => {
                leds.get(i).map(|led| led.current)
            }
            (Kind::Bjt { state }, PinSuffix::Collector) => Some(-state.ic),
            (Kind::Bjt { state }, PinSuffix::Emitter) => Some(-state.ie),
            (Kind::Bjt { state }, PinSuffix::Base) => Some(-state.base_curr),
            (Kind::Mosfet { state }, PinSuffix::Drain | PinSuffix::Source) => {
                let vd = cache.drain.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                let vs = cache.source.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                let i = state.admit * (vd - vs) - state.current;
                Some(if suffix == PinSuffix::Drain { -i } else { i })
            }
            (Kind::Mosfet { .. }, PinSuffix::Gate) => Some(0.0),
            (Kind::OpAmp { state }, PinSuffix::OutputAmp) => {
                let v = pin_volt(pin)?;
                Some((state.last_out - v) * state.admit())
            }
            (
                Kind::OpAmp { .. },
                PinSuffix::InputPos
                | PinSuffix::InputNeg
                | PinSuffix::PowerPos
                | PinSuffix::PowerNeg,
            ) => Some(0.0),
            (Kind::Jfet { state }, PinSuffix::Drain | PinSuffix::Source) => {
                let vd = cache.drain.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                let vs = cache.source.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                let i = state.admit * (vd - vs);
                Some(if suffix == PinSuffix::Drain { -i } else { i })
            }
            (Kind::Jfet { .. }, PinSuffix::Gate) => Some(0.0),
            (Kind::Comparator { state }, PinSuffix::Out) => {
                let v = pin_volt(pin)?;
                Some(state.output.current_out(v))
            }
            (Kind::Comparator { .. }, PinSuffix::CompIn0 | PinSuffix::CompIn1) => Some(0.0),
            (Kind::VoltReg { state }, PinSuffix::VoltRegIn | PinSuffix::OutputAmp) => {
                let vin = cache
                    .voltreg_in
                    .and_then(|i| nodes.get(i))
                    .map(|n| n.volt)?;
                let vout = cache
                    .voltreg_out
                    .and_then(|i| nodes.get(i))
                    .map(|n| n.volt)?;
                let i = (vin - vout) * state.admit - state.last_current;
                Some(if suffix == PinSuffix::VoltRegIn {
                    -i
                } else {
                    i
                })
            }
            (Kind::VoltReg { .. }, PinSuffix::VoltRegRef) => Some(0.0),
            (Kind::Scr { state }, suffix) => match suffix {
                PinSuffix::Left | PinSuffix::Named("aPin") => Some(-state.i_anode),
                PinSuffix::Right | PinSuffix::Named("kPin") => Some(state.i_anode + state.i_gate),
                PinSuffix::Ground | PinSuffix::Gate | PinSuffix::Named("gPin") => {
                    Some(-state.i_gate)
                }
                _ => None,
            },
            (Kind::Triac { state }, suffix) => match suffix {
                PinSuffix::Left | PinSuffix::Named("mt1Pin") => Some(state.i_main + state.i_gate),
                PinSuffix::Right | PinSuffix::Named("mt2Pin") => Some(-state.i_main),
                PinSuffix::Ground | PinSuffix::Gate | PinSuffix::Named("gPin") => {
                    Some(-state.i_gate)
                }
                _ => None,
            },
            (Kind::Diac { state }, PinSuffix::Left) => Some(-state.i_main),
            (Kind::Diac { state }, PinSuffix::Right) => Some(state.i_main),
            (Kind::Probe { .. }, PinSuffix::ProbeIn) => {
                let v = pin_volt(pin)?;
                Some(-v * crate::instruments::PROBE_ADMIT)
            }
            (Kind::Voltmeter { .. }, PinSuffix::Left | PinSuffix::Right) => {
                let v0 = cache.left.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                let v1 = cache.right.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                let i = (v0 - v1) / crate::instruments::VOLTMETER_OHMS;
                Some(if suffix == PinSuffix::Left { -i } else { i })
            }
            (Kind::Voltmeter { last_out, .. }, PinSuffix::OutNod) => {
                let v = pin_volt(pin)?;
                Some((*last_out - v) * crate::SOURCE_ADMIT)
            }
            (Kind::Ammeter { .. }, PinSuffix::Left | PinSuffix::Right) => {
                let v0 = cache.left.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                let v1 = cache.right.and_then(|i| nodes.get(i)).map(|n| n.volt)?;
                let i = (v0 - v1) / crate::instruments::AMMETER_OHMS;
                Some(if suffix == PinSuffix::Left { -i } else { i })
            }
            (Kind::Ammeter { last_out, .. }, PinSuffix::OutNod) => {
                let v = pin_volt(pin)?;
                Some((*last_out - v) * crate::SOURCE_ADMIT)
            }
            (Kind::FreqMeter { .. }, _) => {
                let v = pin_volt(pin).unwrap_or(0.0);
                Some(-v * crate::instruments::PLOT_INPUT_ADMIT)
            }
            (Kind::SdCard { spi, .. }, _) => {
                if pin.ends_with("-PinDO") && spi.do_driven {
                    let v = pin_volt(pin).unwrap_or(0.0);
                    let v_target = if spi.do_high { 3.3 } else { 0.0 };
                    Some((v_target - v) * crate::SOURCE_ADMIT)
                } else {
                    let v = pin_volt(pin).unwrap_or(0.0);
                    Some(-v * crate::instruments::PLOT_INPUT_ADMIT)
                }
            }
            (Kind::SerialPort { uart, .. } | Kind::SerialTerm { uart, .. }, _) => {
                let v = pin_volt(pin).unwrap_or(0.0);
                if pin.ends_with("-tx") {
                    let v_target = if uart.tx_high { 5.0 } else { 0.0 };
                    Some((v_target - v) * crate::SOURCE_ADMIT)
                } else {
                    Some(-v * crate::instruments::PLOT_INPUT_ADMIT)
                }
            }
            (
                Kind::SevenSegmentBCD { .. }
                | Kind::TftDisplay { .. }
                | Kind::Pcf8833Display { .. },
                _,
            ) => {
                let v = pin_volt(pin).unwrap_or(0.0);
                Some(-v * crate::instruments::PLOT_INPUT_ADMIT)
            }
            (
                Kind::LedMatrix {
                    rows, cols, leds, ..
                },
                _,
            ) => {
                let suffix = pin
                    .strip_prefix(comp_id)
                    .and_then(|rest| rest.strip_prefix('-'))
                    .unwrap_or("");
                let r = (*rows).max(1);
                let c = (*cols).max(1);
                if let Some(rest) = suffix.strip_prefix("rPin") {
                    let Ok(row) = rest.parse::<usize>() else {
                        return None;
                    };
                    if row >= r {
                        return None;
                    }
                    let mut sum = 0.0;
                    for col in 0..c {
                        if let Some(led) = leds.get(row * c + col) {
                            sum -= led.current;
                        }
                    }
                    Some(sum)
                } else if let Some(rest) = suffix.strip_prefix("cPin") {
                    let Ok(col) = rest.parse::<usize>() else {
                        return None;
                    };
                    if col >= c {
                        return None;
                    }
                    let mut sum = 0.0;
                    for row in 0..r {
                        if let Some(led) = leds.get(row * c + col) {
                            sum += led.current;
                        }
                    }
                    Some(sum)
                } else {
                    None
                }
            }
            (
                Kind::SevenSegment {
                    common_anode,
                    num_displays,
                    leds,
                },
                _,
            ) => {
                let n = (*num_displays).clamp(1, 8);
                let suffix = pin
                    .strip_prefix(comp_id)
                    .and_then(|rest| rest.strip_prefix('-'))
                    .unwrap_or("");
                const SEGS: [&str; 8] = [
                    "pin_a", "pin_b", "pin_c", "pin_d", "pin_e", "pin_f", "pin_g", "pin_dot",
                ];
                if let Some(seg_i) = SEGS.iter().position(|name| *name == suffix) {
                    let mut sum = 0.0;
                    for digit in 0..n {
                        if let Some(led) = leds.get(digit * 8 + seg_i) {
                            sum += if *common_anode {
                                led.current
                            } else {
                                -led.current
                            };
                        }
                    }
                    Some(sum)
                } else if let Some(rest) = suffix.strip_prefix("pin_common") {
                    let Some(letter) = rest.chars().next() else {
                        return None;
                    };
                    let digit = (letter as u8).wrapping_sub(b'a') as usize;
                    if digit >= n {
                        return None;
                    }
                    let mut sum = 0.0;
                    for seg_i in 0..8 {
                        if let Some(led) = leds.get(digit * 8 + seg_i) {
                            sum += if *common_anode {
                                -led.current
                            } else {
                                led.current
                            };
                        }
                    }
                    Some(sum)
                } else {
                    None
                }
            }
            (
                Kind::Oscope {
                    connect_gnd,
                    input_imped,
                    ..
                },
                _,
            ) => {
                let admit = instruments::plot_input_admit(*input_imped);
                if *connect_gnd {
                    return match suffix {
                        PinSuffix::IndexedPin(ch) if ch < 4 => {
                            let vp = cache.oscope_pins[ch]
                                .and_then(|n| nodes.get(n))
                                .map(|nd| nd.volt)
                                .or_else(|| pin_volt(pin))
                                .unwrap_or(0.0);
                            Some(-vp * admit)
                        }
                        _ => Some(0.0),
                    };
                }
                let Some(g) = cache.plot_gnd else {
                    return Some(0.0);
                };
                let vg = nodes.get(g).map(|nd| nd.volt).unwrap_or(0.0);
                match suffix {
                    PinSuffix::Named("PinG") => {
                        let mut i_out = 0.0;
                        for &p in &cache.oscope_pins {
                            if let Some(n) = p
                                && n != g
                            {
                                let vp = nodes.get(n).map(|nd| nd.volt).unwrap_or(0.0);
                                i_out += (vp - vg) * admit;
                            }
                        }
                        Some(i_out)
                    }
                    PinSuffix::IndexedPin(ch) if ch < 4 => {
                        let vp = cache.oscope_pins[ch]
                            .and_then(|n| nodes.get(n))
                            .map(|nd| nd.volt)
                            .or_else(|| pin_volt(pin))
                            .unwrap_or(0.0);
                        Some((vg - vp) * admit)
                    }
                    _ => Some(0.0),
                }
            }
            (
                Kind::LAnalizer {
                    connect_gnd,
                    input_imped,
                    ..
                },
                _,
            ) => {
                let admit = instruments::plot_input_admit(*input_imped);
                if *connect_gnd {
                    return match suffix {
                        PinSuffix::IndexedPin(ch) if ch < 8 => {
                            let vp = cache.la_pins[ch]
                                .and_then(|n| nodes.get(n))
                                .map(|nd| nd.volt)
                                .or_else(|| pin_volt(pin))
                                .unwrap_or(0.0);
                            Some(-vp * admit)
                        }
                        _ => Some(0.0),
                    };
                }
                let Some(g) = cache.plot_gnd else {
                    return Some(0.0);
                };
                let vg = nodes.get(g).map(|nd| nd.volt).unwrap_or(0.0);
                match suffix {
                    PinSuffix::Named("PinG") => {
                        let mut i_out = 0.0;
                        for &p in &cache.la_pins {
                            if let Some(n) = p
                                && n != g
                            {
                                let vp = nodes.get(n).map(|nd| nd.volt).unwrap_or(0.0);
                                i_out += (vp - vg) * admit;
                            }
                        }
                        Some(i_out)
                    }
                    PinSuffix::IndexedPin(ch) if ch < 8 => {
                        let vp = cache.la_pins[ch]
                            .and_then(|n| nodes.get(n))
                            .map(|nd| nd.volt)
                            .or_else(|| pin_volt(pin))
                            .unwrap_or(0.0);
                        Some((vg - vp) * admit)
                    }
                    _ => Some(0.0),
                }
            }
            (Kind::Gate(g), _) => {
                for p in g
                    .inputs
                    .iter()
                    .chain(std::iter::once(&g.output))
                    .chain(g.oe.as_ref())
                {
                    if p.id == pin {
                        let v = pin_volt(pin).unwrap_or(0.0);
                        return Some(p.current_out(v));
                    }
                }
                None
            }
            (Kind::FlipFlop(f), _) => {
                for p in [&f.d, &f.j, &f.k, &f.t, &f.set, &f.rst, &f.clk, &f.q, &f.qn] {
                    if p.id == pin {
                        let v = pin_volt(pin).unwrap_or(0.0);
                        return Some(p.current_out(v));
                    }
                }
                None
            }
            (Kind::Latch(l), _) => {
                for p in l
                    .inputs
                    .iter()
                    .chain(l.outputs.iter())
                    .chain([&l.clk, &l.reset, &l.oe])
                {
                    if p.id == pin {
                        let v = pin_volt(pin).unwrap_or(0.0);
                        return Some(p.current_out(v));
                    }
                }
                None
            }
            (Kind::McuPin(mcu_pin), _) => {
                if mcu_pin.pin.id == pin {
                    let v = pin_volt(pin).unwrap_or(0.0);
                    Some(mcu_pin.pin.current_out(v))
                } else {
                    None
                }
            }
            (Kind::Mcu(mcu), _) => {
                let p = mcu.pins.iter().find(|p| p.id == pin)?;
                let v = pin_volt(pin).unwrap_or(0.0);
                Some(p.current_out(v))
            }
            (Kind::QemuDevice(qemu), _) => {
                let p = qemu.pins.iter().find(|p| p.id == pin)?;
                let v = pin_volt(pin).unwrap_or(0.0);
                Some(p.current_out(v))
            }
            (Kind::ScriptCpu(cpu), _) => {
                let p = cpu.pins.iter().find(|p| p.id == pin)?;
                let v = pin_volt(pin).unwrap_or(0.0);
                Some(p.current_out(v))
            }
            (
                Kind::KeyPad {
                    rows,
                    cols,
                    diodes,
                    dir,
                    pressed,
                    diode,
                    ..
                },
                PinSuffix::IndexedPin(pin_idx),
            ) => {
                let Some((r, c)) = *pressed else {
                    return Some(0.0);
                };
                if r >= *rows || c >= *cols {
                    return Some(0.0);
                }
                let row_idx = r;
                let col_idx = *rows + c;
                if pin_idx != row_idx && pin_idx != col_idx {
                    return Some(0.0);
                }
                if *diodes {
                    let (anode_idx, cathode_idx) = if *dir {
                        (col_idx, row_idx)
                    } else {
                        (row_idx, col_idx)
                    };
                    if pin_idx == anode_idx {
                        Some(-diode.current)
                    } else if pin_idx == cathode_idx {
                        Some(diode.current)
                    } else {
                        Some(0.0)
                    }
                } else {
                    let v_row = cache
                        .keypad_pins
                        .get(row_idx)
                        .copied()
                        .flatten()
                        .and_then(|i| nodes.get(i))
                        .map(|n| n.volt)?;
                    let v_col = cache
                        .keypad_pins
                        .get(col_idx)
                        .copied()
                        .flatten()
                        .and_then(|i| nodes.get(i))
                        .map(|n| n.volt)?;
                    let i_row_to_col = (v_row - v_col) * crate::SWITCH_CLOSED_ADMIT;
                    Some(if pin_idx == row_idx {
                        -i_row_to_col
                    } else {
                        i_row_to_col
                    })
                }
            }
            (Kind::Servo { state, .. }, _) => {
                if pin.ends_with("-PinV+") {
                    Some(-state.current_draw)
                } else if pin.ends_with("-PinGnd") {
                    Some(state.current_draw)
                } else if pin.ends_with("-PinSig") {
                    let v = pin_volt(pin).unwrap_or(0.0);
                    Some(-v * 1e-7)
                } else {
                    None
                }
            }
            (
                Kind::Stepper {
                    bipolar,
                    resistance,
                    ..
                },
                _,
            ) => {
                let r = resistance.max(1e-6);
                let va1 = pin_volt(&format!("{comp_id}-PinA1")).unwrap_or(0.0);
                let va2 = pin_volt(&format!("{comp_id}-PinA2")).unwrap_or(0.0);
                let vb1 = pin_volt(&format!("{comp_id}-PinB1")).unwrap_or(0.0);
                let vb2 = pin_volt(&format!("{comp_id}-PinB2")).unwrap_or(0.0);
                let vco = pin_volt(&format!("{comp_id}-PinCo")).unwrap_or(0.0);
                if pin.ends_with("-PinA1") {
                    Some(if *bipolar {
                        (va2 - va1) / r
                    } else {
                        (vco - va1) / r
                    })
                } else if pin.ends_with("-PinA2") {
                    Some(if *bipolar {
                        (va1 - va2) / r
                    } else {
                        (vco - va2) / r
                    })
                } else if pin.ends_with("-PinB1") {
                    Some(if *bipolar {
                        (vb2 - vb1) / r
                    } else {
                        (vco - vb1) / r
                    })
                } else if pin.ends_with("-PinB2") {
                    Some(if *bipolar {
                        (vb1 - vb2) / r
                    } else {
                        (vco - vb2) / r
                    })
                } else if pin.ends_with("-PinCo") && !*bipolar {
                    Some(((va1 - vco) + (va2 - vco) + (vb1 - vco) + (vb2 - vco)) / r)
                } else {
                    None
                }
            }
            (Kind::Relay { coil_i, state, .. }, _) => {
                if pin.ends_with("-lPin") {
                    Some(-coil_i)
                } else if pin.ends_with("-rPin") {
                    Some(*coil_i)
                } else if pin.contains("-c1") || pin.contains("-c2") || pin.contains("-c3") {
                    let v = pin_volt(pin).unwrap_or(0.0);
                    let g = state.contact_conductance();
                    Some(-v * g)
                } else {
                    None
                }
            }
            _ => None,
        }
    }
}

/// Coupled-inductor Backward-Euler 2-port companion model parameters:
/// `(g11, g22, g12, i_hist1, i_hist2)` such that:
/// `i_p = g11 * v1 + g12 * v2 + i_hist1`
/// `i_s = g12 * v1 + g22 * v2 + i_hist2`
/// where `v1 = V(p1) - V(p2)` and `v2 = V(s1) - V(s2)`.
#[inline]
#[allow(clippy::too_many_arguments, dead_code)]
pub(crate) fn transformer_companion(
    inductance1: f64,
    inductance2: f64,
    coupling: f64,
    r_coil1: f64,
    r_coil2: f64,
    i1: f64,
    i2: f64,
    dt: f64,
) -> (f64, f64, f64, f64, f64) {
    let mut state = TransformerState::new(inductance1, inductance2, coupling, r_coil1, r_coil2);
    state.i1 = i1;
    state.i2 = i2;
    let comp = state.companion(dt);
    (
        comp.g[0][0],
        comp.g[1][1],
        comp.g[0][1],
        comp.i_hist[0],
        comp.i_hist[1],
    )
}
