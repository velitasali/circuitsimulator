//! Live instruments: probes, meters, oscilloscope and logic-analyzer capture.
//! No Qt. Display traces are `PlotBuffer`s drawn by the Rust screen painters.

use rustc_hash::FxHashMap;

use crate::plot::{Channel, PlotBuffer};
use crate::theme::ColorTheme;

/// C++ Probe default threshold.
pub const PROBE_DEFAULT_THRESHOLD: f64 = 2.5;
/// C++ `IoPin::setImpedance(1e9)` → G = 1e-9 S.
pub const PROBE_ADMIT: f64 = 1e-9;
/// C++ `eElement::high_imp` used as voltmeter resistance.
pub const VOLTMETER_OHMS: f64 = crate::HIGH_IMP;
/// C++ Amperimeter `setResistance(1e-6)`.
pub const AMMETER_OHMS: f64 = 1e-6;
/// C++ PlotBase `m_inputAdmit` (connect-to-ground).
pub const PLOT_INPUT_ADMIT: f64 = 1e-7;

/// Convert a plot instrument's `input_imped` (stored in MΩ) to conductance (S).
#[inline]
pub fn plot_input_admit(input_imped_mohm: f64) -> f64 {
    if input_imped_mohm > 0.0 {
        1.0 / (input_imped_mohm * 1e6)
    } else {
        PLOT_INPUT_ADMIT
    }
}
/// C++ Oscope default Time/Div = 1e9 ps = 1 ms.
pub const SCOPE_TIME_DIV_DEFAULT: f64 = 1e-3;
/// Logical pixels per graticule division in the expanded oscilloscope.
/// The default window is about ten rows tall; a wider window shows more time
/// and a taller one shows more volts. The square does not scale with the window.
pub const SCOPE_DIV_PX: f64 = 48.0;
/// Logical pixels per graticule division in the compact multi-oscilloscope overlay.
pub const OVERLAY_SCOPE_DIV_PX: f64 = 24.0;
/// Expanded logic analyzer rows. Row height follows the window, and each time
/// column is one row wide, so a wider window shows more time.
pub const LA_WINDOW_ROWS: usize = 8;
/// C++ LAnalizer default thresholds.
pub const LA_THRESHOLD_DEFAULT: f64 = 2.5;
pub const SCOPE_CHANNELS: usize = 4;
pub const LA_CHANNELS: usize = 8;
pub const SCOPE_DEFAULT_BUFFER_SIZE: usize = 600_000;
pub const LA_DEFAULT_BUFFER_SIZE: usize = 100_000;
pub const MIN_BUFFER_SIZE: usize = 100;
pub const MAX_BUFFER_SIZE: usize = 10_000_000;
const DISPLAY_N: usize = 512;
pub const SCOPE_CANVAS_DISPLAY_N: usize = 256;
/// Raw edges kept inside one display column. Busier columns draw their min/max
/// instead of dropping edges between the column sample points.
const MAX_PLOT_EVENTS: usize = 24;
/// A monotonic column with more samples than this is a smooth slope. Fewer
/// samples is a step, and the step is drawn at its own time.
const STEP_EVENT_LIMIT: usize = 4;
const REVERSAL_EPS: f64 = 1e-4;
const PLOT_EPS: f64 = 1e-6;

/// Trace colors the samplers already take as `&[&str]`.
/// Instrument painters read the dark palette, so these tables do too.
pub const SCOPE_COLORS: [&str; SCOPE_CHANNELS] = ColorTheme::scope_color_strs(true);
pub const LA_COLORS: [&str; LA_CHANNELS] = ColorTheme::la_color_strs(true);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutoScaleResult {
    pub volt_div: f64,
    pub volt_pos: f64,
    pub time_div: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AutoScaleAllResult {
    pub channels: Vec<Option<AutoScaleResult>>,
    pub time_div: Option<f64>,
}

pub const SCOPE_VOLT_DIV_STEPS: [f64; 33] = [
    1e-4, 2e-4, 5e-4, 1e-3, 2e-3, 5e-3, 1e-2, 2e-2, 5e-2, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 20.0,
    50.0, 100.0, 200.0, 500.0, 1e3, 2e3, 5e3, 1e4, 2e4, 5e4, 1e5, 2e5, 5e5, 1e6, 2e6, 5e6,
];

pub const SCOPE_TIME_DIV_STEPS: [f64; 34] = [
    1e-9, 2e-9, 5e-9, 1e-8, 2e-8, 5e-8, 1e-7, 2e-7, 5e-7, 1e-6, 2e-6, 5e-6, 1e-5, 2e-5, 5e-5, 1e-4,
    2e-4, 5e-4, 1e-3, 2e-3, 5e-3, 1e-2, 2e-2, 5e-2, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 50.0,
    100.0,
];

pub fn snap_to_step(val: f64, steps: &[f64]) -> f64 {
    if steps.is_empty() {
        return val;
    }
    for &s in steps {
        if s >= val * 0.999 {
            return s;
        }
    }
    *steps.last().unwrap()
}

/// Horizontal divisions for an expanded scope of `width` logical pixels.
/// A closed window (`width` under 2) keeps the schematic's 10 divisions.
pub fn scope_h_divs(width: f64) -> f64 {
    if !width.is_finite() || width < 2.0 {
        10.0
    } else {
        (width / SCOPE_DIV_PX).max(0.25)
    }
}

/// Vertical divisions in one scope track for an expanded window of `height`
/// logical pixels. Each track scales its vertical division height by
/// `1 / tracks`, so every track keeps the same division count as 1-track mode.
/// A closed window keeps 10.
pub fn scope_v_divs_per_track(height: f64, _tracks: i32) -> f64 {
    if !height.is_finite() || height < 2.0 {
        return 10.0;
    }
    (height / SCOPE_DIV_PX).max(0.25)
}

/// Horizontal divisions for a compact overlay oscilloscope of `width` logical pixels.
pub fn overlay_scope_h_divs(width: f64) -> f64 {
    if !width.is_finite() || width < 2.0 {
        10.0
    } else {
        (width / OVERLAY_SCOPE_DIV_PX).max(0.25)
    }
}

/// Vertical divisions for a compact overlay oscilloscope of `height` logical pixels.
pub fn overlay_scope_v_divs(height: f64) -> f64 {
    if !height.is_finite() || height < 2.0 {
        5.0
    } else {
        (height / OVERLAY_SCOPE_DIV_PX).max(0.25)
    }
}

/// Time columns in the expanded logic analyzer. Cells are square: a column is
/// as wide as one of the eight rows. A closed window keeps 10.
pub fn la_h_divs(width: f64, height: f64) -> f64 {
    if !width.is_finite() || !height.is_finite() || width < 2.0 || height < 2.0 {
        10.0
    } else {
        (width * LA_WINDOW_ROWS as f64 / height).max(0.25)
    }
}

/// Display columns for a window of `h_divs` time divisions. Ten divisions stay
/// at [`DISPLAY_N`] so a wider span keeps the same time per column, capped so
/// a very wide window cannot allocate without limit.
pub fn display_columns(h_divs: f64) -> usize {
    let per_div = DISPLAY_N as f64 / 10.0;
    let n = (h_divs.max(0.25) * per_div).round() as usize;
    n.clamp(2, 4096)
}

/// Display columns for an on-canvas oscilloscope symbol showing `h_divs`
/// horizontal divisions. Ten divisions stay at [`SCOPE_CANVAS_DISPLAY_N`].
pub fn canvas_scope_display_columns(h_divs: f64) -> usize {
    let per_div = SCOPE_CANVAS_DISPLAY_N as f64 / 10.0;
    let n = (h_divs.max(0.25) * per_div).round() as usize;
    n.clamp(16, 4096)
}

/// Display columns for an on-canvas logic-analyzer symbol showing `h_divs`
/// horizontal divisions (96 columns per 10 divisions, matching default density).
pub fn canvas_la_display_columns(h_divs: f64) -> usize {
    let n = (h_divs.max(0.25) * 9.6).round() as usize;
    n.clamp(16, 2048)
}

/// Compute the new `time_pos` when no live sampler is attached (`t_base` is
/// constant), keeping the timestamp at horizontal screen fraction
/// `anchor_fraction` (`0.0` = left edge, `1.0` = right edge) fixed.
pub fn zoomed_time_pos_untriggered(
    old_time_div: f64,
    new_time_div: f64,
    time_pos: f64,
    anchor_fraction: f64,
    h_divs: f64,
) -> f64 {
    let h_divs = if h_divs.is_finite() {
        h_divs.max(1e-3)
    } else {
        10.0
    };
    let old_window = (old_time_div.max(1e-12) * h_divs).max(1e-12);
    let new_window = (new_time_div.max(1e-12) * h_divs).max(1e-12);
    let f = if anchor_fraction.is_finite() {
        anchor_fraction.clamp(0.0, 1.0)
    } else {
        0.5
    };
    time_pos + (1.0 - f) * (old_window - new_window)
}

/// Volt/div and vertical center that fit `min_v..=max_v` in about 80% of
/// `v_divs`. A flat signal uses about 40% of the rows.
pub fn fit_volt_div(min_v: f64, max_v: f64, v_divs: f64) -> (f64, f64) {
    let v_divs = v_divs.max(1e-3);
    let ampli = max_v - min_v;
    if ampli <= 1e-6 {
        let raw = if max_v.abs() > 1e-6 {
            max_v.abs() / (v_divs * 0.4)
        } else {
            1.0
        };
        (snap_to_step(raw, &SCOPE_VOLT_DIV_STEPS), max_v)
    } else {
        let raw = ampli / (v_divs * 0.8);
        (
            snap_to_step(raw, &SCOPE_VOLT_DIV_STEPS),
            min_v + ampli * 0.5,
        )
    }
}

pub fn snap_closest_step(val: f64, steps: &[f64]) -> f64 {
    if steps.is_empty() {
        return val;
    }
    let mut best = steps[0];
    let mut min_diff = f64::INFINITY;
    let log_val = val.max(1e-15).ln();
    for &s in steps {
        let diff = (s.max(1e-15).ln() - log_val).abs();
        if diff < min_diff {
            min_diff = diff;
            best = s;
        }
    }
    best
}

#[derive(Clone, Debug, Default)]
pub struct MeterStats {
    pub value: f64,
    pub max: f64,
    pub sum: f64,
    pub n: u64,
    pub sum_sq: f64,
    pub n_sq: u64,
    pub freq: f64,
    pub last: f64,
    pub last_cross_t: f64,
    pub had_cross: bool,
}

impl MeterStats {
    pub fn sample(&mut self, x: f64, rms: bool, t: f64) {
        let stat = if rms { x.abs() } else { x };
        if self.n == 0 || stat > self.max {
            self.max = stat;
        }
        self.sum += stat;
        self.n += 1;
        if rms {
            self.sum_sq += x * x;
            self.n_sq += 1;
            if self.last <= 0.0 && x > 0.0 {
                if self.had_cross {
                    let period = t - self.last_cross_t;
                    if period > 0.0 {
                        self.freq = 1.0 / period;
                    }
                }
                self.last_cross_t = t;
                self.had_cross = true;
            } else if self.had_cross && self.freq > 0.0 {
                let last_period = 1.0 / self.freq;
                if t - self.last_cross_t > last_period * 3.0 {
                    self.freq = 0.0;
                    self.had_cross = false;
                }
            }
        }
        self.last = x;
        self.value = x;
    }

    pub fn avg(&self) -> f64 {
        if self.n == 0 {
            0.0
        } else {
            self.sum / self.n as f64
        }
    }

    pub fn rms(&self) -> f64 {
        if self.n_sq == 0 {
            0.0
        } else {
            (self.sum_sq / self.n_sq as f64).sqrt()
        }
    }

    pub fn display_value(&self, rms: bool) -> f64 {
        if rms { self.rms() } else { self.value }
    }
}

#[derive(Clone, Debug, Default)]
pub struct FreqMeterState {
    pub freq: f64,
    pub last: f64,
    pub rising: bool,
    pub falling: bool,
    pub num_max: u32,
    pub last_max: f64,
    pub total_p: f64,
    pub period: f64,
}

impl FreqMeterState {
    pub fn sample(&mut self, data: f64, filter: f64, t: f64) {
        let delta = data - self.last;
        if delta > filter {
            if self.falling && !self.rising {
                self.falling = false;
            }
            self.rising = true;
            self.last = data;
        } else if delta < -filter {
            if self.rising && !self.falling {
                if self.num_max > 0 {
                    self.period = t - self.last_max;
                    self.total_p += self.period;
                }
                self.last_max = t;
                self.num_max += 1;
                self.rising = false;
            }
            self.falling = true;
            self.last = data;
        }
        if self.num_max > 1 && self.total_p > 0.0 {
            let avg = self.total_p / (self.num_max as f64 - 1.0);
            if avg > 0.0 {
                self.freq = 1.0 / avg;
            }
            if self.num_max > 8 {
                self.total_p = 0.0;
                self.num_max = 1;
                self.last_max = t;
            }
        }
        if self.period > 0.0 && t - self.last_max > self.period * 4.0 {
            self.freq = 0.0;
            self.period = 0.0;
            self.total_p = 0.0;
            self.num_max = 0;
        }
    }
}

#[derive(Clone, Debug)]
pub struct ScopeSampler {
    t: Vec<f64>,
    ch: Vec<Vec<f64>>,
    i: usize,
    n: usize,
    cap: usize,
    nch: usize,
    first_t: f64,
    trig_t: f64,
    prev: Vec<f64>,
    high: Vec<bool>,
    digital_quantized: bool,
    pub connected: Vec<bool>,
    pub freq_meters: Vec<FreqMeterState>,
}

impl ScopeSampler {
    pub fn scope() -> Self {
        Self::scope_with_capacity(SCOPE_DEFAULT_BUFFER_SIZE)
    }

    pub fn analyzer() -> Self {
        Self::analyzer_with_capacity(LA_DEFAULT_BUFFER_SIZE)
    }

    pub fn scope_with_capacity(cap: usize) -> Self {
        Self::with_channels(SCOPE_CHANNELS, cap)
    }

    pub fn analyzer_with_capacity(cap: usize) -> Self {
        Self::with_channels(LA_CHANNELS, cap)
    }

    pub fn len(&self) -> usize {
        self.n
    }

    pub fn is_empty(&self) -> bool {
        self.n == 0
    }

    pub fn capacity(&self) -> usize {
        self.cap
    }

    pub fn allocated_len(&self) -> usize {
        self.t.len()
    }

    #[inline]
    fn start_idx(&self) -> usize {
        if self.n < self.cap { 0 } else { self.i }
    }

    #[inline]
    fn last_idx(&self) -> usize {
        if self.i == 0 {
            self.cap - 1
        } else {
            self.i - 1
        }
    }

    #[inline]
    fn prev_idx(&self, idx: usize) -> usize {
        if idx == 0 { self.cap - 1 } else { idx - 1 }
    }

    /// Resize the ring buffer's maximum sample depth while keeping up to `new_cap`
    /// most recent samples in chronological order without eagerly pre-allocating.
    pub fn set_capacity(&mut self, new_cap: usize) {
        let new_cap = new_cap.max(1);
        if new_cap == self.cap {
            return;
        }
        if self.n == 0 {
            self.cap = new_cap;
            self.i = 0;
            self.t.clear();
            self.t.shrink_to_fit();
            for ch in &mut self.ch {
                ch.clear();
                ch.shrink_to_fit();
            }
            return;
        }
        let keep = self.n.min(new_cap);
        let skip = self.n - keep;
        let start = self.start_idx();
        let mut new_t = Vec::with_capacity(keep);
        let mut new_ch: Vec<Vec<f64>> = (0..self.nch).map(|_| Vec::with_capacity(keep)).collect();
        for k in skip..self.n {
            let idx = (start + k) % self.cap;
            new_t.push(self.t[idx]);
            for c in 0..self.nch {
                new_ch[c].push(self.ch[c][idx]);
            }
        }
        self.t = new_t;
        self.ch = new_ch;
        self.n = keep;
        self.cap = new_cap;
        self.i = if keep == new_cap { 0 } else { keep };
        if skip > 0 {
            self.first_t = self.t[0];
        }
    }

    /// Zero one channel and leave the others in the ring.
    pub fn blank_channel(&mut self, ch: usize) {
        if ch >= self.nch {
            return;
        }
        let start = self.start_idx();
        for k in 0..self.n {
            let idx = (start + k) % self.cap;
            self.ch[ch][idx] = 0.0;
        }
        self.connected[ch] = false;
        self.prev[ch] = 0.0;
        self.high[ch] = false;
        self.freq_meters[ch] = FreqMeterState::default();
    }

    fn with_channels(nch: usize, cap: usize) -> Self {
        let cap = cap.max(1);
        Self {
            t: Vec::new(),
            ch: vec![Vec::new(); nch],
            i: 0,
            n: 0,
            cap,
            nch,
            first_t: 0.0,
            trig_t: 0.0,
            prev: vec![0.0; nch],
            high: vec![false; nch],
            digital_quantized: false,
            connected: vec![false; nch],
            freq_meters: vec![FreqMeterState::default(); nch],
        }
    }

    fn record_raw(
        &mut self,
        t: f64,
        values: &[f64],
        connected: &[bool],
        trigger: i32,
        level: f64,
        rising: bool,
        filter: f64,
    ) {
        if self.n == 0 {
            self.first_t = t;
        }
        let growing = self.t.len() < self.cap;
        if growing {
            if self.t.len() == self.t.capacity() {
                let grow = self.t.len().max(256).min(self.cap - self.t.len());
                self.t.reserve_exact(grow);
                for c in 0..self.nch {
                    self.ch[c].reserve_exact(grow);
                }
            }
            self.t.push(t);
        } else {
            self.t[self.i] = t;
        }
        for c in 0..self.nch {
            let is_conn = connected.get(c).copied().unwrap_or(true);
            self.connected[c] = is_conn;
            let v = if is_conn {
                values.get(c).copied().unwrap_or(0.0)
            } else {
                0.0
            };
            if growing {
                self.ch[c].push(v);
            } else {
                self.ch[c][self.i] = v;
            }
            if is_conn {
                self.freq_meters[c].sample(v, filter, t);
            } else {
                self.freq_meters[c] = FreqMeterState::default();
            }
            if trigger == c as i32 && is_conn {
                let prev = self.prev[c];
                let crossed = if rising {
                    prev < level && v >= level
                } else {
                    prev > level && v <= level
                };
                if crossed {
                    self.trig_t = t;
                }
            }
            self.prev[c] = v;
        }
        if growing {
            self.n += 1;
            self.i = if self.n == self.cap { 0 } else { self.n };
        } else {
            self.i = (self.i + 1) % self.cap;
        }
    }

    pub fn push(
        &mut self,
        t: f64,
        values: &[f64],
        connected: &[bool],
        trigger: i32,
        level: f64,
        rising: bool,
        filter: f64,
    ) {
        let mut changed = self.n == 0;
        if !changed {
            let last_idx = self.last_idx();
            for c in 0..self.nch {
                let is_conn = connected.get(c).copied().unwrap_or(true);
                let v = if is_conn {
                    values.get(c).copied().unwrap_or(0.0)
                } else {
                    0.0
                };
                if (self.ch[c][last_idx] - v).abs() > 1e-6 || (self.connected[c] != is_conn) {
                    changed = true;
                    break;
                }
            }
        }

        if changed {
            if self.n > 0 {
                let last_idx = self.last_idx();
                self.t[last_idx] = self.t[last_idx].max(t);
            }
            self.record_raw(t, values, connected, trigger, level, rising, filter);
        } else {
            // Signal has not changed. If the last recorded sample is a hold sample, update its timestamp to t.
            // Otherwise, record a hold sample at t.
            let last_idx = self.last_idx();
            let prev_idx = self.prev_idx(last_idx);

            let is_hold_sample = self.n >= 2 && {
                let mut same_as_prev = true;
                for c in 0..self.nch {
                    if (self.ch[c][last_idx] - self.ch[c][prev_idx]).abs() > 1e-6 {
                        same_as_prev = false;
                        break;
                    }
                }
                same_as_prev
            };

            if is_hold_sample {
                self.t[last_idx] = t;
            } else {
                self.record_raw(t, values, connected, trigger, level, rising, filter);
            }

            // Update frequency meters
            for c in 0..self.nch {
                let is_conn = connected.get(c).copied().unwrap_or(true);
                if is_conn {
                    let v = values.get(c).copied().unwrap_or(0.0);
                    self.freq_meters[c].sample(v, filter, t);
                }
            }
        }
    }

    /// Serialize all connected channels to IEEE 1364 VCD (Value Change Dump) format.
    /// `time_step_ps` specifies the VCD timescale in picoseconds (default `1000` = `1ns`).
    pub fn export_vcd(
        &self,
        channel_names: &[&str],
        time_step_ps: i32,
        thr_r: f64,
        thr_f: f64,
    ) -> String {
        use std::fmt::Write as _;

        let step_ps = time_step_ps.max(1) as u64;
        let timescale = format_vcd_timescale(step_ps);
        let active: Vec<(usize, char, String)> = (0..self.nch)
            .filter(|&c| self.connected.get(c).copied().unwrap_or(false))
            .map(|c| {
                let code = (b'!' + (c as u8).min(90)) as char;
                let name = sanitize_vcd_name(channel_names.get(c).copied().unwrap_or(""), c);
                (c, code, name)
            })
            .collect();

        let mut out = String::new();
        let _ = writeln!(out, "$version\n   CircuitSimulator\n$end");
        let _ = writeln!(out, "$timescale\n   {timescale}\n$end");
        let _ = writeln!(out, "$scope module logic_analyzer $end");
        for (_, code, name) in &active {
            let _ = writeln!(out, "$var wire 1 {code} {name} $end");
        }
        let _ = writeln!(out, "$upscope $end");
        let _ = writeln!(out, "$enddefinitions $end");

        if self.n == 0 || active.is_empty() {
            return out;
        }

        let start = self.start_idx();
        let step_f = step_ps as f64;
        let (eff_r, eff_f) = if self.digital_quantized {
            (0.5, 0.5)
        } else {
            (thr_r, thr_f)
        };
        let mid = 0.5 * (eff_r + eff_f);
        let to_tick = |t_sec: f64| -> u64 { ((t_sec * 1e12) / step_f).round().max(0.0) as u64 };

        let idx0 = start;
        let dump_t = if self.n < self.cap {
            self.first_t.min(self.t[idx0])
        } else {
            self.t[idx0]
        };
        let mut last_tick = to_tick(dump_t);
        let mut bits: Vec<bool> = active
            .iter()
            .map(|&(c, _, _)| self.ch[c][idx0] >= mid)
            .collect();

        let _ = writeln!(out, "#{last_tick}");
        let _ = writeln!(out, "$dumpvars");
        for (i, &(_, code, _)) in active.iter().enumerate() {
            let b = if bits[i] { '1' } else { '0' };
            let _ = writeln!(out, "{b}{code}");
        }
        let _ = writeln!(out, "$end");

        let mut final_tick = last_tick;
        for k in 1..self.n {
            let prev_idx = (start + k - 1) % self.cap;
            let idx = (start + k) % self.cap;
            // In `ScopeSampler::push`, whenever a value changes at time `t`, the
            // previous sample's timestamp `t[prev_idx]` is updated to `t` as a
            // corner point and frozen thereafter (whereas `t[idx]` may later be
            // bumped by a subsequent change). Thus `t[prev_idx]` is the exact
            // transition time for the change entering sample `k`.
            let change_tick = to_tick(self.t[prev_idx]).max(last_tick);
            final_tick = to_tick(self.t[idx]).max(change_tick);
            let mut changes: Vec<(char, char)> = Vec::new();
            for (i, &(c, code, _)) in active.iter().enumerate() {
                let v = self.ch[c][idx];
                let next = if eff_r > eff_f {
                    if bits[i] { v > eff_f } else { v >= eff_r }
                } else {
                    v >= mid
                };
                if next != bits[i] {
                    bits[i] = next;
                    changes.push((if next { '1' } else { '0' }, code));
                }
            }
            if !changes.is_empty() {
                if change_tick > last_tick {
                    let _ = writeln!(out, "#{change_tick}");
                    last_tick = change_tick;
                }
                for (b, code) in changes {
                    let _ = writeln!(out, "{b}{code}");
                }
            }
        }
        if final_tick > last_tick {
            let _ = writeln!(out, "#{final_tick}");
        }
        out
    }

    pub fn push_digital(
        &mut self,
        t: f64,
        values: &[f64],
        connected: &[bool],
        thr_r: f64,
        thr_f: f64,
        trigger: i32,
    ) {
        self.digital_quantized = true;
        let mut bits = vec![0.0; self.nch];
        for c in 0..self.nch {
            let v = values.get(c).copied().unwrap_or(0.0);
            if v >= thr_r {
                self.high[c] = true;
            } else if v <= thr_f {
                self.high[c] = false;
            }
            bits[c] = if self.high[c] { 1.0 } else { 0.0 };
        }
        self.push(t, &bits, connected, trigger, 0.5, true, 0.1);
    }

    pub fn channel_freqs(&self) -> Vec<String> {
        (0..self.nch)
            .map(|c| {
                if self.connected.get(c).copied().unwrap_or(false) {
                    let f = self.freq_meters.get(c).map(|m| m.freq).unwrap_or(0.0);
                    if f >= 1.0 {
                        crate::units::format_si_compact(f, "Hz")
                    } else {
                        "0 Hz".to_string()
                    }
                } else {
                    "0 Hz".to_string()
                }
            })
            .collect()
    }

    pub fn channel_connected(&self) -> Vec<bool> {
        self.connected.clone()
    }

    pub fn last_values(&self) -> Vec<f64> {
        if self.n == 0 {
            return vec![0.0; self.nch];
        }
        let idx = if self.i == 0 {
            self.cap - 1
        } else {
            self.i - 1
        };
        (0..self.nch).map(|c| self.ch[c][idx]).collect()
    }

    fn last_time(&self) -> f64 {
        if self.n == 0 {
            return 0.0;
        }
        let idx = if self.i == 0 {
            self.cap - 1
        } else {
            self.i - 1
        };
        self.t[idx]
    }

    pub fn sample_at(&self, t: f64) -> Vec<f64> {
        if self.n == 0 {
            return vec![0.0; self.nch];
        }
        if self.n == 1 {
            let idx = if self.i == 0 {
                self.cap - 1
            } else {
                self.i - 1
            };
            return (0..self.nch).map(|c| self.ch[c][idx]).collect();
        }
        let start = if self.n < self.cap { 0 } else { self.i };
        let t_first = self.t[start];
        let t_last = self.t[(start + self.n - 1) % self.cap];

        if t <= t_first {
            return (0..self.nch).map(|c| self.ch[c][start]).collect();
        }
        if t >= t_last {
            let last_idx = (start + self.n - 1) % self.cap;
            return (0..self.nch).map(|c| self.ch[c][last_idx]).collect();
        }

        // Binary search for the first sample with timestamp >= t
        let mut low = 0usize;
        let mut high = self.n - 1;
        while low < high {
            let mid = (low + high) / 2;
            let mid_idx = (start + mid) % self.cap;
            if self.t[mid_idx] < t {
                low = mid + 1;
            } else {
                high = mid;
            }
        }

        let k1 = low;
        if k1 == 0 {
            return (0..self.nch).map(|c| self.ch[c][start]).collect();
        }
        // Zero-order hold: the last sample at or before `t` is held until the
        // next recorded sample. The ring only stores value *changes* (plus a
        // hold timestamp), so linear interpolation of those points turns a
        // square wave into a ramp — the same artifact C++ PlotDisplay avoids
        // by inserting a corner point before each new sample.
        let idx1 = (start + k1) % self.cap;
        if self.t[idx1] <= t {
            return (0..self.nch).map(|c| self.ch[c][idx1]).collect();
        }
        let idx0 = (start + k1 - 1) % self.cap;
        (0..self.nch).map(|c| self.ch[c][idx0]).collect()
    }

    fn last_crossing(&self, ch: usize, level: f64, rising: bool) -> Option<f64> {
        if self.n < 2 || ch >= self.nch {
            return None;
        }
        let start = if self.n < self.cap { 0 } else { self.i };

        // Determine channel signal range across recent samples (up to 20,000 samples)
        let search_n = self.n.min(20_000);
        let offset = self.n - search_n;
        let mut min_v = f64::INFINITY;
        let mut max_v = f64::NEG_INFINITY;
        for k in offset..self.n {
            let idx = (start + k) % self.cap;
            let v = self.ch[ch][idx];
            if v < min_v {
                min_v = v;
            }
            if v > max_v {
                max_v = v;
            }
        }
        let span = max_v - min_v;
        if span < 1e-6 {
            return None;
        }

        // If specified trigger level is not within the signal swing, use the signal midpoint.
        let eff_level = if self.digital_quantized {
            0.5
        } else if level > min_v && level < max_v {
            level
        } else {
            (min_v + max_v) * 0.5
        };

        // Search backwards from the latest sample to find the last matching edge immediately.
        for k in (offset.max(1)..self.n).rev() {
            let idx = (start + k) % self.cap;
            let prev_idx = (start + k - 1) % self.cap;
            let cur = self.ch[ch][idx];
            let prev = self.ch[ch][prev_idx];
            let crossed = if rising {
                prev < eff_level && cur >= eff_level
            } else {
                prev > eff_level && cur <= eff_level
            };
            if crossed {
                // `t[prev_idx]` is the corner timestamp frozen at the exact time sample
                // `idx` entered (whereas `t[idx]` is later bumped by the following change).
                return Some(self.t[prev_idx]);
            }
        }
        None
    }

    /// Window of `time_div * 10` seconds, 512 display samples. Trigger channel
    /// (if 0..nch-1 and an edge was seen) centres the window on that edge.
    /// `time_pos` shifts the view window back/forward in simulation history.
    pub fn traces(
        &self,
        time_div: f64,
        time_pos: f64,
        trigger: i32,
        trig_level: f64,
        colors: &[&str],
        digital_thr: Option<f64>,
    ) -> PlotBuffer {
        self.traces_with_count_edge(
            time_div,
            time_pos,
            trigger,
            trig_level,
            true,
            colors,
            digital_thr,
            DISPLAY_N,
            10.0,
        )
    }

    /// Right-edge reference timestamp for a window of `window` seconds before
    /// subtracting `time_pos`.
    pub fn window_t_base(&self, window: f64, trigger: i32, trig_level: f64) -> f64 {
        self.window_t_base_edge(window, trigger, trig_level, true)
    }

    /// Right-edge reference timestamp honoring rising or falling trigger edge.
    pub fn window_t_base_edge(
        &self,
        window: f64,
        trigger: i32,
        trig_level: f64,
        rising: bool,
    ) -> f64 {
        let t_last = self.last_time();
        if trigger >= 0 && (trigger as usize) < self.nch {
            self.last_crossing(trigger as usize, trig_level, rising)
                .map(|t| (t + window * 0.5).min(t_last))
                .unwrap_or(t_last)
        } else {
            t_last
        }
    }

    /// Compute the new `time_pos` that keeps the timestamp at horizontal screen
    /// fraction `anchor_fraction` (`0.0` = left edge, `1.0` = right edge) fixed
    /// when `time_div` changes from `old_time_div` to `new_time_div`.
    pub fn zoomed_time_pos(
        &self,
        old_time_div: f64,
        new_time_div: f64,
        time_pos: f64,
        anchor_fraction: f64,
        trigger: i32,
        trig_level: f64,
        h_divs: f64,
    ) -> f64 {
        self.zoomed_time_pos_edge(
            old_time_div,
            new_time_div,
            time_pos,
            anchor_fraction,
            trigger,
            trig_level,
            true,
            h_divs,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn zoomed_time_pos_edge(
        &self,
        old_time_div: f64,
        new_time_div: f64,
        time_pos: f64,
        anchor_fraction: f64,
        trigger: i32,
        trig_level: f64,
        rising: bool,
        h_divs: f64,
    ) -> f64 {
        let h_divs = if h_divs.is_finite() {
            h_divs.max(1e-3)
        } else {
            10.0
        };
        let old_window = (old_time_div.max(1e-12) * h_divs).max(1e-12);
        let new_window = (new_time_div.max(1e-12) * h_divs).max(1e-12);
        let old_base = self.window_t_base_edge(old_window, trigger, trig_level, rising);
        let new_base = self.window_t_base_edge(new_window, trigger, trig_level, rising);
        zoomed_time_pos_untriggered(
            old_time_div,
            new_time_div,
            time_pos,
            anchor_fraction,
            h_divs,
        ) + (new_base - old_base)
    }

    /// Window of `time_div * h_divs` seconds, `n_display` samples.
    /// The schematic screen passes 10 divisions. An expanded window passes
    /// however many divisions fit.
    #[allow(clippy::too_many_arguments)]
    pub fn traces_with_count(
        &self,
        time_div: f64,
        time_pos: f64,
        trigger: i32,
        trig_level: f64,
        colors: &[&str],
        digital_thr: Option<f64>,
        n_display: usize,
        h_divs: f64,
    ) -> PlotBuffer {
        self.traces_with_count_edge(
            time_div,
            time_pos,
            trigger,
            trig_level,
            true,
            colors,
            digital_thr,
            n_display,
            h_divs,
        )
    }

    /// Like [`Self::traces_with_count`], honoring rising (`true`) or falling (`false`) trigger edge.
    #[allow(clippy::too_many_arguments)]
    pub fn traces_with_count_edge(
        &self,
        time_div: f64,
        time_pos: f64,
        trigger: i32,
        trig_level: f64,
        rising: bool,
        colors: &[&str],
        digital_thr: Option<f64>,
        n_display: usize,
        h_divs: f64,
    ) -> PlotBuffer {
        let n = n_display.max(2);
        let h_divs = if h_divs.is_finite() {
            h_divs.max(1e-3)
        } else {
            10.0
        };
        let window = (time_div.max(1e-12) * h_divs).max(1e-12);
        let t_base = self.window_t_base_edge(window, trigger, trig_level, rising);
        // time_pos shifts the window back/forward in time without buffer loss
        let t_end = t_base - time_pos;
        let t_start = t_end - window;

        let mut channels = Vec::with_capacity(self.nch);
        for c in 0..self.nch {
            let color = colors.get(c).copied().unwrap_or("#ffffff").to_string();
            let is_conn = self.connected.get(c).copied().unwrap_or(false);
            if !is_conn {
                channels.push(Channel {
                    color,
                    samples: Vec::new(),
                    plot: Vec::new(),
                    plot_x: Vec::new(),
                    connected: false,
                });
            } else {
                channels.push(Channel {
                    color,
                    samples: Vec::with_capacity(n),
                    plot: Vec::new(),
                    plot_x: Vec::new(),
                    connected: true,
                });
            }
        }

        if self.n == 0 {
            for ch in &mut channels {
                if ch.connected {
                    ch.samples.resize(n, 0.0);
                }
            }
            return PlotBuffer { channels, n };
        }

        let start = if self.n < self.cap { 0 } else { self.i };
        let denom = (n - 1) as f64;
        let mut k = if self.n > 1 && t_start > self.t[start] {
            let mut low = 0usize;
            let mut high = self.n - 1;
            while low < high {
                let mid = (low + high + 1) / 2;
                let mid_idx = (start + mid) % self.cap;
                if self.t[mid_idx] <= t_start {
                    low = mid;
                } else {
                    high = mid - 1;
                }
            }
            low
        } else {
            0
        };

        // Column i covers (t_i, t_{i+1}]. `samples[i]` stays the hold at t_i.
        // The stroke follows real edges inside the column, so a pulse narrower
        // than the column cannot vanish when the grid shifts by a fraction of
        // a column. A column that reverses more times than we can draw becomes
        // the min/max of everything it contains.
        for i in 0..n - 1 {
            let left = t_start + window * (i as f64) / denom;
            let right = t_start + window * ((i + 1) as f64) / denom;
            let x_left = (i as f64) / denom;
            let x_right = ((i + 1) as f64) / denom;
            while k + 1 < self.n && self.t[(start + k + 1) % self.cap] <= left {
                k += 1;
            }
            let enter_ord = if self.n == 1 || left <= self.t[start] {
                0
            } else {
                k
            };
            let enter_idx = (start + enter_ord) % self.cap;

            let mut ord = enter_ord;
            let mut seen = vec![false; self.nch];
            let mut acc = Vec::with_capacity(self.nch);
            for c in 0..self.nch {
                let enter = self.mapped_sample(c, enter_idx, digital_thr);
                if channels[c].connected {
                    let ch = &mut channels[c];
                    ch.samples.push(enter);
                    push_plot(&mut ch.plot, &mut ch.plot_x, x_left, enter);
                }
                acc.push(ColumnAccum::new(enter));
            }
            while ord + 1 < self.n {
                let next_ord = ord + 1;
                let next_idx = (start + next_ord) % self.cap;
                let t = self.t[next_idx];
                if t > right {
                    break;
                }
                ord = next_ord;
                if t <= left {
                    continue;
                }
                for c in 0..self.nch {
                    if !channels[c].connected {
                        continue;
                    }
                    let v = self.mapped_sample(c, next_idx, digital_thr);
                    acc[c].push(t, v);
                    seen[c] = true;
                }
            }

            for c in 0..self.nch {
                if channels[c].connected && seen[c] {
                    let ch = &mut channels[c];
                    finish_column(
                        &acc[c],
                        &mut ch.plot,
                        &mut ch.plot_x,
                        left,
                        right,
                        x_left,
                        x_right,
                    );
                }
            }
        }

        let end_idx = {
            let t_end = t_start + window;
            while k + 1 < self.n && self.t[(start + k + 1) % self.cap] <= t_end {
                k += 1;
            }
            if self.n == 1 || t_end <= self.t[start] {
                start
            } else {
                (start + k) % self.cap
            }
        };
        for c in 0..self.nch {
            if channels[c].connected {
                let v = self.mapped_sample(c, end_idx, digital_thr);
                let ch = &mut channels[c];
                ch.samples.push(v);
                push_plot(&mut ch.plot, &mut ch.plot_x, 1.0, v);
            }
        }

        PlotBuffer { channels, n }
    }

    fn mapped_sample(&self, ch: usize, idx: usize, digital_thr: Option<f64>) -> f64 {
        let val = self.ch[ch][idx];
        match digital_thr {
            Some(thr) => {
                let eff_thr = if self.digital_quantized { 0.5 } else { thr };
                if val >= eff_thr { 1.0 } else { 0.0 }
            }
            None => val,
        }
    }

    /// Fit the signal to a 10-by-10 screen. The expanded window passes its own
    /// division counts to [`Self::auto_scale_for`].
    pub fn auto_scale(&self, ch: usize) -> Option<AutoScaleResult> {
        self.auto_scale_for(ch, 10.0, 10.0)
    }

    /// Automatically measures the channel signal and calculates the ideal Volt/Div,
    /// Volt Pos (vertical offset), and Time/Div to fit the waveform on screen.
    /// `h_divs` is the visible time divisions and `v_divs` the visible rows in
    /// this channel's track. About 2.5 cycles span `h_divs`, and the amplitude
    /// spans about 80% of `v_divs`.
    pub fn auto_scale_for(&self, ch: usize, h_divs: f64, v_divs: f64) -> Option<AutoScaleResult> {
        let h_divs = if h_divs.is_finite() {
            h_divs.max(1e-3)
        } else {
            10.0
        };
        let v_divs = if v_divs.is_finite() {
            v_divs.max(1e-3)
        } else {
            10.0
        };
        if ch >= self.nch || self.n < 2 || !self.connected.get(ch).copied().unwrap_or(false) {
            return None;
        }
        let start = if self.n < self.cap { 0 } else { self.i };
        let mut min_v = f64::INFINITY;
        let mut max_v = f64::NEG_INFINITY;
        for k in 0..self.n {
            let idx = (start + k) % self.cap;
            let v = self.ch[ch][idx];
            if v < min_v {
                min_v = v;
            }
            if v > max_v {
                max_v = v;
            }
        }
        let ampli = max_v - min_v;

        // If DC signal (no significant AC swing)
        if ampli <= 1e-6 {
            let (volt_div, volt_pos) = fit_volt_div(max_v, max_v, v_divs);
            return Some(AutoScaleResult {
                volt_div,
                volt_pos,
                time_div: None,
            });
        }

        let (volt_div, volt_pos) = fit_volt_div(min_v, max_v, v_divs);
        let mid = volt_pos;

        // Period measurement using hysteresis around mid
        let hyst = (ampli * 0.1).max(1e-6);
        let mut below = false;
        let mut last_rise = 0.0;
        let mut total_period = 0.0;
        let mut n_edges = 0;

        for k in 0..self.n {
            let idx = (start + k) % self.cap;
            let v = self.ch[ch][idx];
            let t = self.t[idx];
            if v > mid + hyst {
                if below {
                    if last_rise > 0.0 {
                        let dt = t - last_rise;
                        if dt > 1e-12 {
                            total_period += dt;
                            n_edges += 1;
                        }
                    }
                    last_rise = t;
                    below = false;
                }
            } else if v < mid - hyst {
                below = true;
            }
        }

        let time_div = if n_edges > 0 {
            let avg_period = total_period / n_edges as f64;
            if avg_period > 1e-12 {
                // Show ~2.5 full cycles across the visible horizontal divisions.
                let raw_time_div = avg_period * 2.5 / h_divs;
                Some(snap_closest_step(raw_time_div, &SCOPE_TIME_DIV_STEPS))
            } else {
                None
            }
        } else {
            // Fallback: check real-time freq meter if available
            let f = self.freq_meters.get(ch).map(|m| m.freq).unwrap_or(0.0);
            if f > 1e-6 {
                let period = 1.0 / f;
                let raw_time_div = period * 2.5 / h_divs;
                Some(snap_closest_step(raw_time_div, &SCOPE_TIME_DIV_STEPS))
            } else {
                None
            }
        };

        Some(AutoScaleResult {
            volt_div,
            volt_pos,
            time_div,
        })
    }

    /// Automatically measures all connected channels and calculates per-channel
    /// Volt/Div, Volt Pos, and the optimal global Time/Div based on the lowest
    /// detected frequency (longest period).
    pub fn auto_scale_all(&self) -> AutoScaleAllResult {
        self.auto_scale_all_for(10.0, 10.0)
    }

    /// Same as [`Self::auto_scale_all`] for a window of `h_divs` by `v_divs`.
    pub fn auto_scale_all_for(&self, h_divs: f64, v_divs: f64) -> AutoScaleAllResult {
        let h_divs = if h_divs.is_finite() {
            h_divs.max(1e-3)
        } else {
            10.0
        };
        let mut results = Vec::with_capacity(self.nch);
        let mut max_period: Option<f64> = None;

        for ch in 0..self.nch {
            if let Some(res) = self.auto_scale_for(ch, h_divs, v_divs) {
                if let Some(td) = res.time_div {
                    let est_period = td * h_divs / 2.5;
                    match max_period {
                        Some(cur_max) => {
                            if est_period > cur_max {
                                max_period = Some(est_period);
                            }
                        }
                        None => {
                            max_period = Some(est_period);
                        }
                    }
                }
                results.push(Some(res));
            } else {
                results.push(None);
            }
        }

        let time_div =
            max_period.map(|p| snap_closest_step(p * 2.5 / h_divs, &SCOPE_TIME_DIV_STEPS));

        AutoScaleAllResult {
            channels: results,
            time_div,
        }
    }
}

fn format_vcd_timescale(time_step_ps: u64) -> String {
    if time_step_ps % 1_000_000 == 0 {
        format!("{}us", time_step_ps / 1_000_000)
    } else if time_step_ps % 1_000 == 0 {
        format!("{}ns", time_step_ps / 1_000)
    } else {
        format!("{time_step_ps}ps")
    }
}

fn sanitize_vcd_name(raw: &str, fallback_idx: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return format!("Ch{fallback_idx}");
    }
    let mut out = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        if ch.is_ascii_graphic() && ch != '$' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        format!("Ch{fallback_idx}")
    } else {
        out
    }
}

/// Definition of a virtual oscilloscope attached to one or more schematic wires
/// and rendered in the multi-oscilloscope overlay.
#[derive(Clone, Debug, PartialEq)]
pub struct WireScope {
    pub id: String,
    pub name: String,
    pub wire_ids: Vec<String>,
    pub time_div: f64,
    pub time_pos: f64,
}

/// Auto-fit a common `(volt_div, volt_pos)` across all connected channels in
/// `buf` so signals of arbitrary amplitude are legible without manual controls.
pub fn fit_scope_buffer(buf: &PlotBuffer, v_divs: f64) -> ([f64; 4], [f64; 4]) {
    let mut min_v = f64::INFINITY;
    let mut max_v = f64::NEG_INFINITY;
    for ch in buf.channels.iter().take(SCOPE_CHANNELS) {
        if !ch.connected {
            continue;
        }
        let samples = if !ch.plot.is_empty() {
            &ch.plot
        } else {
            &ch.samples
        };
        for &v in samples {
            if v.is_finite() {
                min_v = min_v.min(v);
                max_v = max_v.max(v);
            }
        }
    }
    if !min_v.is_finite() || !max_v.is_finite() {
        return ([1.0; 4], [0.0; 4]);
    }
    let (vd, vp) = fit_volt_div(min_v, max_v, v_divs);
    ([vd; 4], [vp; 4])
}

#[derive(Clone, Debug, Default)]
pub struct InstrumentState {
    pub meters: FxHashMap<String, MeterStats>,
    pub freq: FxHashMap<String, FreqMeterState>,
    pub scopes: FxHashMap<String, ScopeSampler>,
    pub wire_scopes: FxHashMap<String, ScopeSampler>,
    pub las: FxHashMap<String, ScopeSampler>,
    /// Instrument ids whose sampler was blanked by `blank_channel` since the
    /// last canvas sync.
    pub blanked_ids: Vec<String>,
}

impl InstrumentState {
    pub fn clear(&mut self) {
        self.meters.clear();
        self.freq.clear();
        self.scopes.clear();
        self.wire_scopes.clear();
        self.las.clear();
        self.blanked_ids.clear();
    }

    pub fn first_scope(&self) -> Option<&ScopeSampler> {
        self.scopes.values().next()
    }

    pub fn first_la(&self) -> Option<&ScopeSampler> {
        self.las.values().next()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReadingView {
    pub text: String,
    pub max_text: String,
    pub avg_text: String,
    pub extra: String,
    pub high: bool,
    pub low: bool,
    pub hz_text: String,
}

pub fn format_reading(value: f64, unit: &str) -> String {
    if value.abs() < 1e-12 {
        return format!("0{unit}");
    }
    crate::units::format_si_compact_precision(value, unit, 2)
}

pub fn format_hz(freq: f64) -> String {
    if freq <= 0.0 {
        return "--Hz".into();
    }
    crate::units::format_si_compact_precision(freq, "Hz", 2)
}

pub fn probe_reading(volt: f64, threshold: f64) -> ReadingView {
    let high = volt > threshold;
    let low = volt < -threshold;
    ReadingView {
        text: format_reading(volt, "V"),
        max_text: String::new(),
        avg_text: String::new(),
        extra: String::new(),
        high,
        low,
        hz_text: String::new(),
    }
}

pub fn meter_reading(stats: &MeterStats, rms: bool, unit: &str) -> ReadingView {
    let shown = stats.display_value(rms);
    let text = format_reading(shown, unit);
    let hz_text = if rms {
        format_hz(stats.freq)
    } else {
        String::new()
    };
    let max_val = format_reading(stats.max, unit);
    let avg_val = format_reading(stats.avg(), unit);
    let max_text = format!("MAX {max_val}");
    let avg_text = format!("AVG {avg_val}");
    let extra = if rms {
        format!(
            "MAX {}\nAVG {}\nRMS {}\n{}",
            format_reading(stats.max, unit),
            format_reading(stats.avg(), unit),
            format_reading(stats.rms(), unit),
            format_hz(stats.freq)
        )
    } else {
        format!(
            "MAX {}\nAVG {}",
            format_reading(stats.max, unit),
            format_reading(stats.avg(), unit)
        )
    };
    ReadingView {
        text,
        max_text,
        avg_text,
        extra,
        high: false,
        low: false,
        hz_text,
    }
}

pub fn freq_reading(state: &FreqMeterState) -> ReadingView {
    ReadingView {
        text: format_hz(state.freq),
        max_text: String::new(),
        avg_text: String::new(),
        extra: String::new(),
        high: false,
        low: false,
        hz_text: String::new(),
    }
}

struct ColumnAccum {
    lo: f64,
    hi: f64,
    exit: f64,
    reversals: u32,
    count: usize,
    dir: i8,
    events: Vec<(f64, f64)>,
}

impl ColumnAccum {
    fn new(enter: f64) -> Self {
        Self {
            lo: enter,
            hi: enter,
            exit: enter,
            reversals: 0,
            count: 0,
            dir: 0,
            events: Vec::new(),
        }
    }

    fn push(&mut self, t: f64, v: f64) {
        if v < self.lo {
            self.lo = v;
        }
        if v > self.hi {
            self.hi = v;
        }
        let dv = v - self.exit;
        if dv.abs() > REVERSAL_EPS {
            let dir: i8 = if dv > 0.0 { 1 } else { -1 };
            if self.dir != 0 && dir != self.dir {
                self.reversals += 1;
            }
            self.dir = dir;
        }
        self.exit = v;
        self.count += 1;
        if self.events.len() < MAX_PLOT_EVENTS {
            self.events.push((t, v));
        }
    }

    fn overflow(&self) -> bool {
        self.count > MAX_PLOT_EVENTS
    }
}

fn push_plot(ys: &mut Vec<f64>, xs: &mut Vec<f64>, x: f64, y: f64) {
    let x = x.clamp(0.0, 1.0);
    if let (Some(ly), Some(lx)) = (ys.last().copied(), xs.last().copied()) {
        if (x - lx).abs() <= 1e-12 && (y - ly).abs() <= PLOT_EPS {
            return;
        }
    }
    ys.push(y);
    xs.push(x);
}

/// Vertical edge: hold the previous level up to `x`, then step.
fn emit_step(ys: &mut Vec<f64>, xs: &mut Vec<f64>, x: f64, y: f64) {
    let x = x.clamp(0.0, 1.0);
    if let (Some(ly), Some(lx)) = (ys.last().copied(), xs.last().copied()) {
        if (y - ly).abs() > PLOT_EPS && x > lx + 1e-12 {
            ys.push(ly);
            xs.push(x);
        }
    }
    push_plot(ys, xs, x, y);
}

/// Min/max block for a column that reversed too often to draw each edge.
/// The outline is the left side, the top, the right side, and the bottom.
/// The bottom steps back to `x0`, then returns to `x1` so the next column
/// still continues at the right edge.
fn emit_band(ys: &mut Vec<f64>, xs: &mut Vec<f64>, x0: f64, x1: f64, lo: f64, hi: f64, exit: f64) {
    push_plot(ys, xs, x0, lo);
    push_plot(ys, xs, x0, hi);
    push_plot(ys, xs, x1, hi);
    push_plot(ys, xs, x1, lo);
    push_plot(ys, xs, x0, lo);
    push_plot(ys, xs, x1, lo);
    push_plot(ys, xs, x1, exit);
}

fn finish_column(
    acc: &ColumnAccum,
    ys: &mut Vec<f64>,
    xs: &mut Vec<f64>,
    left: f64,
    right: f64,
    x0: f64,
    x1: f64,
) {
    // Many samples and no turn: one segment to the next column. A step has a
    // handful of samples and is drawn at the sample time instead.
    let smooth = acc.reversals == 0 && (acc.overflow() || acc.count > STEP_EVENT_LIMIT);
    if smooth {
        return;
    }
    if acc.overflow() {
        emit_band(ys, xs, x0, x1, acc.lo, acc.hi, acc.exit);
        return;
    }
    let dt = right - left;
    for &(t, v) in &acc.events {
        let frac = if dt > 1e-18 {
            ((t - left) / dt).clamp(0.0, 1.0)
        } else {
            1.0
        };
        emit_step(ys, xs, x0 + frac * (x1 - x0), v);
    }
}

pub fn empty_scope_traces() -> PlotBuffer {
    PlotBuffer {
        channels: SCOPE_COLORS
            .iter()
            .map(|c| Channel {
                color: (*c).into(),
                samples: vec![],
                plot: Vec::new(),
                plot_x: Vec::new(),
                connected: false,
            })
            .collect(),
        n: 0,
    }
}

pub fn empty_la_traces() -> PlotBuffer {
    PlotBuffer {
        channels: LA_COLORS
            .iter()
            .map(|c| Channel {
                color: (*c).into(),
                samples: vec![],
                plot: Vec::new(),
                plot_x: Vec::new(),
                connected: false,
            })
            .collect(),
        n: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meter_avg_and_rms() {
        let mut s = MeterStats::default();
        s.sample(3.0, true, 0.0);
        s.sample(-3.0, true, 0.001);
        s.sample(3.0, true, 0.002);
        assert!((s.avg() - 3.0).abs() < 1e-12);
        assert!((s.rms() - 3.0).abs() < 1e-12);
    }

    #[test]
    fn scope_trigger_centres_edge() {
        let mut s = ScopeSampler::scope();
        for i in 0..200 {
            let t = i as f64 * 1e-6;
            let v = if i < 100 { 0.0 } else { 5.0 };
            s.push(
                t,
                &[v, 0.0, 0.0, 0.0],
                &[true, false, false, false],
                0,
                2.5,
                true,
                0.1,
            );
        }
        // 50 µs window centred on the 100 µs edge.
        let buf = s.traces(5e-6, 0.0, 0, 2.5, &SCOPE_COLORS, None);
        assert_eq!(buf.channels.len(), 4);
        assert_eq!(buf.channels[0].samples.len(), DISPLAY_N);
        assert!(buf.channels[0].connected);
        assert!(!buf.channels[1].connected);
        let mid = buf.channels[0].samples[DISPLAY_N / 2];
        assert!(mid > 2.0, "trigger centre {mid}");

        // Negative trigger (-1) indicates free-running mode without centering
        let buf_free = s.traces(5e-6, 0.0, -1, 2.5, &SCOPE_COLORS, None);
        assert_eq!(buf_free.channels.len(), 4);
        assert_eq!(buf_free.channels[0].samples.len(), DISPLAY_N);

        // Historical time_pos panning test: go back 150 µs into history
        let buf_history = s.traces(5e-6, 150e-6, -1, 2.5, &SCOPE_COLORS, None);
        assert_eq!(buf_history.channels.len(), 4);
        assert_eq!(buf_history.channels[0].samples.len(), DISPLAY_N);
        // At t = 200µs - 150µs = 50µs, v was 0.0
        assert_eq!(buf_history.channels[0].samples[DISPLAY_N / 2], 0.0);
    }

    #[test]
    fn wider_window_reaches_further_back() {
        assert_eq!(display_columns(10.0), DISPLAY_N);
        assert_eq!(scope_h_divs(0.0), 10.0);
        assert_eq!(scope_h_divs(SCOPE_DIV_PX * 10.0), 10.0);
        assert_eq!(scope_v_divs_per_track(SCOPE_DIV_PX * 10.0, 1), 10.0);
        assert_eq!(scope_v_divs_per_track(SCOPE_DIV_PX * 10.0, 2), 10.0);
        assert_eq!(scope_v_divs_per_track(SCOPE_DIV_PX * 10.0, 4), 10.0);
        assert_eq!(scope_v_divs_per_track(SCOPE_DIV_PX * 20.0, 2), 20.0);
        assert_eq!(la_h_divs(1000.0, 800.0), 10.0);
        assert_eq!(la_h_divs(1600.0, 800.0), 16.0);

        let mut s = ScopeSampler::scope();
        // 30 ms of history. The pulse is 15 ms before the end.
        for i in 0..=300 {
            let t = i as f64 * 1e-4;
            let v = if (t - 0.015).abs() < 5e-4 { 5.0 } else { 0.0 };
            s.push(
                t,
                &[v, 0.0, 0.0, 0.0],
                &[true, false, false, false],
                -1,
                0.0,
                true,
                0.1,
            );
        }
        let narrow = s.traces_with_count(1e-3, 0.0, -1, 0.0, &SCOPE_COLORS, None, 64, 10.0);
        let wide = s.traces_with_count(1e-3, 0.0, -1, 0.0, &SCOPE_COLORS, None, 128, 20.0);
        let high = |buf: &PlotBuffer| buf.channels[0].samples.iter().any(|&v| v > 4.0);
        assert!(
            !high(&narrow),
            "a 10 ms window ending at 30 ms starts at 20 ms"
        );
        assert!(high(&wide), "a 20 ms window includes the pulse at 15 ms");
    }

    #[test]
    fn scope_auto_scale_sine_wave() {
        let mut s = ScopeSampler::scope();
        let freq = 1000.0; // 1 kHz -> 1 ms period
        for i in 0..1000 {
            let t = i as f64 * 10e-6; // 10 µs step -> 10 ms total (10 cycles)
            let v = 2.5 + 2.0 * (2.0 * std::f64::consts::PI * freq * t).sin(); // 0.5V .. 4.5V swing (4Vpp), mid = 2.5V
            s.push(
                t,
                &[v, 0.0, 0.0, 0.0],
                &[true, false, false, false],
                0,
                2.5,
                true,
                0.1,
            );
        }

        let res = s
            .auto_scale(0)
            .expect("auto scale should succeed on active sine wave");
        assert!(
            (res.volt_pos - 2.5).abs() < 0.1,
            "volt_pos should center near 2.5V, got {}",
            res.volt_pos
        );
        assert!(
            res.volt_div >= 0.5 && res.volt_div <= 1.0,
            "volt_div should be reasonable for 4Vpp, got {}",
            res.volt_div
        );
        let td = res.time_div.expect("periodic wave should have time_div");
        assert!(
            td >= 1e-4 && td <= 1e-3,
            "time_div should fit ~1ms period, got {}",
            td
        );

        // Unconnected channel should return None
        assert_eq!(s.auto_scale(1), None);
    }

    #[test]
    fn scope_square_hold_not_ramp() {
        let mut s = ScopeSampler::scope();
        // Sparse 1 kHz square: two updates per period, the same recording
        // pattern analog change-detect uses. Linear interpolation of those
        // points is a triangle; a scope must hold.
        for cycle in 0..20 {
            let t0 = cycle as f64 * 1e-3;
            s.push(
                t0,
                &[5.0, 0.0, 0.0, 0.0],
                &[true, false, false, false],
                -1,
                0.0,
                true,
                0.1,
            );
            s.push(
                t0 + 0.5e-3,
                &[0.0, 0.0, 0.0, 0.0],
                &[true, false, false, false],
                -1,
                0.0,
                true,
                0.1,
            );
        }
        let buf = s.traces(1e-3, 0.0, -1, 2.5, &SCOPE_COLORS, None);
        let ch = &buf.channels[0].samples;
        let high = ch.iter().filter(|&&v| v > 4.5).count();
        let low = ch.iter().filter(|&&v| v < 0.5).count();
        let mid = ch.iter().filter(|&&v| v > 1.0 && v < 4.0).count();
        assert!(high > 80, "high rail samples {high}");
        assert!(low > 80, "low rail samples {low}");
        assert!(
            mid < 20,
            "square display must not ramp through mid-scale, got {mid}"
        );
        let stroked = buf.channels[0]
            .plot
            .iter()
            .filter(|&&v| v > 1.0 && v < 4.0)
            .count();
        assert!(
            stroked < 20,
            "square stroke must hold, not ramp, got {stroked} mid vertices"
        );
    }

    #[test]
    fn scope_narrow_pulses_stay_when_the_grid_shifts() {
        let mut s = ScopeSampler::scope();
        // 2 µs pulses every 80 µs. A 1 ms window drawn as 64 columns is about
        // 16 µs wide, so a uniform sample at the column edge misses the pulse.
        let period = 80e-6;
        let pulse_at = 20e-6;
        let pulse_w = 2e-6;
        let cycles = 30;
        for i in 0..cycles {
            let t0 = i as f64 * period;
            s.push(
                t0,
                &[0.0, 0.0, 0.0, 0.0],
                &[true, false, false, false],
                -1,
                0.0,
                true,
                0.1,
            );
            s.push(
                t0 + pulse_at,
                &[5.0, 0.0, 0.0, 0.0],
                &[true, false, false, false],
                -1,
                0.0,
                true,
                0.1,
            );
            s.push(
                t0 + pulse_at + pulse_w,
                &[0.0, 0.0, 0.0, 0.0],
                &[true, false, false, false],
                -1,
                0.0,
                true,
                0.1,
            );
        }
        let t_last = cycles as f64 * period;
        s.push(
            t_last,
            &[0.0, 0.0, 0.0, 0.0],
            &[true, false, false, false],
            -1,
            0.0,
            true,
            0.1,
        );

        let n = 64;
        let window = 1e-3;
        let time_div = window / 10.0;
        let phase = 5e-6;
        let a = s.traces_with_count(time_div, 0.0, -1, 0.0, &SCOPE_COLORS, None, n, 10.0);
        let b = s.traces_with_count(time_div, phase, -1, 0.0, &SCOPE_COLORS, None, n, 10.0);

        fn high_runs(ys: &[f64]) -> usize {
            let mut runs = 0;
            let mut prev = false;
            for &y in ys {
                let high = y > 4.0;
                if high && !prev {
                    runs += 1;
                }
                prev = high;
            }
            runs
        }

        fn pulses_in(t_end: f64) -> usize {
            let t_start = t_end - 1e-3;
            (0..30)
                .filter(|&i| {
                    let rise = i as f64 * 80e-6 + 20e-6;
                    let fall = rise + 2e-6;
                    rise > t_start + 1e-6 && fall < t_end - 1e-6
                })
                .count()
        }

        let drawn_a = high_runs(&a.channels[0].plot);
        let drawn_b = high_runs(&b.channels[0].plot);
        let grid_a = high_runs(&a.channels[0].samples);
        let expect_a = pulses_in(t_last);
        let expect_b = pulses_in(t_last - phase);
        assert!(
            drawn_a > grid_a,
            "the stroke should keep pulses the column grid misses: drawn={drawn_a} grid={grid_a}"
        );
        assert_eq!(drawn_a, expect_a, "phase 0 dropped a pulse");
        assert_eq!(drawn_b, expect_b, "a 5 µs shift dropped a pulse");
        assert_eq!(
            a.channels[0].plot.len(),
            a.channels[0].plot_x.len(),
            "plot x and y must stay paired"
        );
        let mut prev_x = -1.0;
        for &x in &a.channels[0].plot_x {
            assert!(
                (0.0..=1.0).contains(&x) && x + 1e-9 >= prev_x,
                "plot x must be ordered, got {x} after {prev_x}"
            );
            prev_x = x;
        }
    }

    #[test]
    fn scope_busy_column_closes_min_and_max() {
        let mut s = ScopeSampler::scope();
        let n = 30;
        for i in 0..n {
            let t = 0.0009 + (i as f64) * (0.0001 / (n - 1) as f64);
            // Start above the later trough, so a flat span at the minimum is the
            // band bottom and not the voltage held across the earlier columns.
            let v = if i < 10 {
                2.0 + i as f64 * 0.3
            } else {
                5.0 - (i - 10) as f64 * 0.25
            };
            s.push(
                t,
                &[v, 0.0, 0.0, 0.0],
                &[true, false, false, false],
                -1,
                0.0,
                true,
                0.1,
            );
        }
        let buf = s.traces_with_count(1e-4, 0.0, -1, 0.0, &SCOPE_COLORS, None, 8, 10.0);
        let ch = &buf.channels[0];
        let hi = ch.plot.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let lo = ch.plot.iter().copied().fold(f64::INFINITY, f64::min);
        assert!(hi > 4.0, "band should reach the peak, got {hi}");
        assert!(lo < 1.0, "band should reach the trough, got {lo}");
        let mut top = false;
        let mut bottom = false;
        for w in ch.plot.windows(2).zip(ch.plot_x.windows(2)) {
            let (ys, xs) = w;
            let flat = (ys[0] - ys[1]).abs() < 1e-9;
            let span = (xs[0] - xs[1]).abs() > 1e-6;
            if flat && span && (ys[0] - hi).abs() < 1e-6 {
                top = true;
            }
            if flat && span && (ys[0] - lo).abs() < 1e-6 {
                assert!(
                    xs[0] > 0.8 && xs[1] > 0.8,
                    "the bottom edge should sit in the busy column, got {} {}",
                    xs[0],
                    xs[1]
                );
                bottom = true;
            }
        }
        assert!(top, "min/max band should stroke the top");
        assert!(bottom, "min/max band should stroke the bottom");
        assert!(
            ch.plot_x.last().copied().unwrap_or(0.0) > 0.9,
            "the band should finish on the right edge"
        );
    }

    #[test]
    fn zoomed_time_pos_keeps_anchor_timestamp_fixed() {
        let mut s = ScopeSampler::scope();
        // Record a ramp from t = 0..=1.0 s with a rising crossing through 0.5 at t = 0.5 s.
        for i in 0..=100 {
            let t = i as f64 * 0.01;
            let v = t;
            s.push(
                t,
                &[v, 0.0, 0.0, 0.0],
                &[true, false, false, false],
                0,
                0.5,
                true,
                0.0,
            );
        }

        let time_at = |time_div: f64, time_pos: f64, trigger: i32, h_divs: f64, frac: f64| {
            let window = time_div * h_divs;
            let t_base = s.window_t_base(window, trigger, 0.5);
            let t_end = t_base - time_pos;
            let t_start = t_end - window;
            t_start + frac * window
        };

        let h_divs = 12.0;
        for &trigger in &[-1, 0] {
            for &anchor in &[0.0, 0.25, 0.5, 0.75, 1.0] {
                let old_td = 0.02; // window = 0.24 s
                let old_tp = 0.05;
                let t_before = time_at(old_td, old_tp, trigger, h_divs, anchor);

                // Zoom in
                let new_td_in = 0.005; // window = 0.06 s
                let tp_in =
                    s.zoomed_time_pos(old_td, new_td_in, old_tp, anchor, trigger, 0.5, h_divs);
                let t_after_in = time_at(new_td_in, tp_in, trigger, h_divs, anchor);
                assert!(
                    (t_after_in - t_before).abs() < 1e-12,
                    "zoom in shifted anchor (trigger={trigger}, anchor={anchor}): {t_before} -> {t_after_in}"
                );

                // Zoom out across the t_last clamp boundary (t_trig + window * 0.5 > t_last = 1.0)
                let new_td_out = 0.2; // window = 2.4 s
                let tp_out =
                    s.zoomed_time_pos(new_td_in, new_td_out, tp_in, anchor, trigger, 0.5, h_divs);
                let t_after_out = time_at(new_td_out, tp_out, trigger, h_divs, anchor);
                assert!(
                    (t_after_out - t_before).abs() < 1e-12,
                    "zoom out shifted anchor (trigger={trigger}, anchor={anchor}): {t_before} -> {t_after_out}"
                );
            }
        }
    }

    #[test]
    fn lazy_ring_buffer_bounds_allocation_and_resizes() {
        let s = ScopeSampler::analyzer_with_capacity(10_000_000);
        assert_eq!(s.len(), 0);
        assert_eq!(s.capacity(), 10_000_000);
        assert_eq!(
            s.allocated_len(),
            0,
            "large buffer_size must not eagerly allocate"
        );

        let mut bounded = ScopeSampler::scope_with_capacity(120);
        for i in 0..300 {
            let t = i as f64 * 1e-6;
            let v = i as f64 * 0.01;
            bounded.push(
                t,
                &[v, 0.0, 0.0, 0.0],
                &[true, false, false, false],
                -1,
                0.0,
                true,
                0.1,
            );
        }
        assert_eq!(bounded.len(), 120);
        assert_eq!(bounded.allocated_len(), 120);
        assert!((bounded.last_values()[0] - 2.99).abs() < 1e-9);
        // Oldest retained sample should be index 180 (t = 180 us, v = 1.80)
        assert!((bounded.sample_at(180e-6)[0] - 1.80).abs() < 1e-9);

        // Shrink capacity and verify newest samples are retained in order.
        bounded.set_capacity(50);
        assert_eq!(bounded.len(), 50);
        assert_eq!(bounded.capacity(), 50);
        assert!((bounded.last_values()[0] - 2.99).abs() < 1e-9);
        assert!((bounded.sample_at(250e-6)[0] - 2.50).abs() < 1e-9);

        // Grow capacity and verify subsequent pushes append cleanly.
        bounded.set_capacity(200);
        assert_eq!(bounded.len(), 50);
        assert_eq!(bounded.capacity(), 200);
        bounded.push(
            300e-6,
            &[3.00, 0.0, 0.0, 0.0],
            &[true, false, false, false],
            -1,
            0.0,
            true,
            0.1,
        );
        assert_eq!(bounded.len(), 51);
        assert!((bounded.last_values()[0] - 3.00).abs() < 1e-9);
    }

    #[test]
    fn export_vcd_writes_timescale_channels_and_transitions() {
        let mut la = ScopeSampler::analyzer_with_capacity(1000);
        let conn = [true, true, false, false, false, false, false, false];
        la.push(
            0.0,
            &[0.0, 5.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            &conn,
            -1,
            0.0,
            true,
            0.1,
        );
        la.push(
            1e-6,
            &[5.0, 5.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            &conn,
            -1,
            0.0,
            true,
            0.1,
        );
        la.push(
            2e-6,
            &[5.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            &conn,
            -1,
            0.0,
            true,
            0.1,
        );
        la.push(
            3e-6,
            &[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            &conn,
            -1,
            0.0,
            true,
            0.1,
        );

        let vcd = la.export_vcd(&["CLK", "", "UNUSED"], 1000, 2.5, 2.5);
        assert!(vcd.contains("$timescale\n   1ns\n$end"), "vcd:\n{vcd}");
        assert!(vcd.contains("$var wire 1 ! CLK $end"), "vcd:\n{vcd}");
        assert!(vcd.contains("$var wire 1 \" Ch1 $end"), "vcd:\n{vcd}");
        assert!(
            !vcd.contains("UNUSED"),
            "disconnected channel must be omitted"
        );
        assert!(vcd.contains("#0\n$dumpvars\n0!\n1\"\n$end"), "vcd:\n{vcd}");
        assert!(vcd.contains("#1000\n1!\n"), "vcd:\n{vcd}");
        assert!(vcd.contains("#2000\n0\"\n"), "vcd:\n{vcd}");
        assert!(vcd.contains("#3000\n0!\n"), "vcd:\n{vcd}");

        let vcd_us = la.export_vcd(&["CLK"], 1_000_000, 2.5, 2.5);
        assert!(vcd_us.contains("$timescale\n   1us\n$end"));
        assert!(vcd_us.contains("#1\n1!\n"));
    }
}
