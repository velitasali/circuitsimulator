//! ESP32 analog and PWM peripherals for QEMU co-simulation:
//! - LEDC (16-channel PWM controller: 8 high-speed + 8 low-speed)
//! - SENS (SAR ADC1 & ADC2 oneshot conversion)
//! - RTCIO (8-bit DAC1 on GPIO25 & DAC2 on GPIO26 + RTC pad registers)

use crate::digital::{IoPin, PinMode};

/// ESP32 RTCIO module, IOMEM-relative (`0x3FF4_8400 - 0x3FF0_0000`).
pub const ESP32_RTCIO_START: u64 = 0x0004_8400;
pub const ESP32_RTCIO_SIZE: u64 = 0x400;

/// ESP32 SENS module, IOMEM-relative (`0x3FF4_8800 - 0x3FF0_0000`).
pub const ESP32_SENS_START: u64 = 0x0004_8800;
pub const ESP32_SENS_SIZE: u64 = 0x400;

/// ESP32 LEDC module, IOMEM-relative (`0x3FF5_9000 - 0x3FF0_0000`).
pub const ESP32_LEDC_START: u64 = 0x0005_9000;
pub const ESP32_LEDC_SIZE: u64 = 0x1000;

/// ESP32 GPIO matrix output signal indices for LEDC channels (`soc/gpio_sig_map.h`).
pub const ESP32_LEDC_HS_SIG_OUT0: usize = 71;
pub const ESP32_LEDC_HS_SIG_OUT7: usize = 78;
pub const ESP32_LEDC_LS_SIG_OUT0: usize = 79;
pub const ESP32_LEDC_LS_SIG_OUT7: usize = 86;

const LEDC_CHANNEL_COUNT: usize = 16;
const LEDC_TIMER_COUNT: usize = 8;
const LEDC_IRQ_SRC: u8 = 43; // ETS_LEDC_INTR_SOURCE
const LEDC_DEFAULT_APB_HZ: u64 = 80_000_000;
const LEDC_RTC8M_HZ: u64 = 8_000_000;
const LEDC_REF_TICK_HZ: u64 = 1_000_000;
const LEDC_DATE_RESET: u32 = 0x1605_1800;

const ESP32_VDD_V: f64 = 3.3;

/// ESP32 ADC1 channel (0..7) → GPIO pad number (`soc/adc_channel.h`).
const ADC1_CHANNEL_GPIOS: [usize; 8] = [36, 37, 38, 39, 32, 33, 34, 35];
/// ESP32 ADC2 channel (0..9) → GPIO pad number (`soc/adc_channel.h`).
const ADC2_CHANNEL_GPIOS: [usize; 10] = [4, 0, 2, 15, 13, 12, 14, 27, 25, 26];
/// Full-scale reference voltage (V) by 2-bit attenuation (`0dB`, `2.5dB`, `6dB`, `11/12dB`).
const ADC_ATTEN_VMAX: [f64; 4] = [1.1, 1.5, 2.2, 3.3];

/// ESP32 DAC channel (0..1) → GPIO pad number (`soc/dac_channel.h`).
const DAC_CHANNEL_GPIOS: [usize; 2] = [25, 26];

#[derive(Clone, Copy, Debug, Default)]
struct LedcTimer {
    conf_shadow: u32,
    conf_active: u32,
    epoch_ps: u64,
}

impl LedcTimer {
    fn period_ps(
        &self,
        is_low_speed: bool,
        apb_freq: u32,
        slow_clk_apb: bool,
    ) -> Option<(u64, u64)> {
        let res = self.conf_active & 0x1F;
        if res == 0 || res > 20 {
            return None;
        }
        let div_256 = (self.conf_active >> 5) & 0x3_FFFF;
        if div_256 == 0 {
            return None;
        }
        let paused = (self.conf_active & (1 << 23)) != 0;
        let rst = (self.conf_active & (1 << 24)) != 0;
        if paused || rst {
            return None;
        }
        let tick_sel = (self.conf_active & (1 << 25)) != 0;
        let apb_hz = if apb_freq == 0 {
            LEDC_DEFAULT_APB_HZ
        } else {
            u64::from(apb_freq)
        };
        let src_hz = if is_low_speed {
            if tick_sel {
                if slow_clk_apb { apb_hz } else { LEDC_RTC8M_HZ }
            } else {
                LEDC_REF_TICK_HZ
            }
        } else if tick_sel {
            apb_hz
        } else {
            LEDC_REF_TICK_HZ
        };
        let max_ticks = 1u64 << res;
        let num = 1_000_000_000_000u128 * u128::from(max_ticks) * u128::from(div_256);
        let den = 256u128 * u128::from(src_hz);
        let period = (num / den).max(1) as u64;
        Some((period, max_ticks))
    }

    fn counter_value(
        &self,
        is_low_speed: bool,
        now: u64,
        apb_freq: u32,
        slow_clk_apb: bool,
    ) -> u32 {
        let Some((period_ps, max_ticks)) = self.period_ps(is_low_speed, apb_freq, slow_clk_apb)
        else {
            return 0;
        };
        let elapsed = now.saturating_sub(self.epoch_ps) % period_ps;
        let ticks = (u128::from(elapsed) * u128::from(max_ticks)) / u128::from(period_ps);
        (ticks as u32) & 0xF_FFFF
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct LedcChannel {
    conf0_shadow: u32,
    conf0_active: u32,
    hpoint_shadow: u32,
    hpoint_active: u32,
    duty_shadow: u32,
    duty_active: u32,
    conf1: u32,
    fade_steps_left: u32,
    fade_cycle: u32,
    fade_scale: u32,
    fade_inc: bool,
    fade_last_period: u64,
}

impl LedcChannel {
    fn timer_sel(&self) -> usize {
        (self.conf0_active & 0x3) as usize
    }

    fn sig_out_en(&self) -> bool {
        (self.conf0_active & (1 << 2)) != 0
    }

    fn idle_lv(&self) -> bool {
        (self.conf0_active & (1 << 3)) != 0
    }
}

/// ESP32 LEDC (LED PWM Controller) peripheral.
///
/// Generates PWM edges on the circuit event queue (`next_due` / `sync_pins`)
/// without extra QEMU IPC, short-circuits 0%/100%/idle channels to zero events,
/// and coalesces channels sharing a timer phase onto identical edge timestamps.
#[derive(Clone, Debug)]
pub struct Esp32Ledc {
    pub mem_start: u64,
    channels: [LedcChannel; LEDC_CHANNEL_COUNT],
    timers: [LedcTimer; LEDC_TIMER_COUNT],
    int_raw: u32,
    int_ena: u32,
    conf: u32,
    irq_level: u8,
    /// GPIO pad `0..40` → `Some((ledc_channel 0..16, output_invert))`.
    gpio_route: [Option<(u8, bool)>; 40],
    /// Bitmask of GPIO pads currently routed to an LEDC channel (fast idle check).
    routed_mask: u64,
    /// Earliest scheduled PWM toggle or fade step deadline across routed channels.
    cached_next_due: Option<u64>,
}

impl Esp32Ledc {
    pub fn new(mem_start: u64) -> Self {
        Self {
            mem_start,
            channels: [LedcChannel::default(); LEDC_CHANNEL_COUNT],
            timers: [LedcTimer::default(); LEDC_TIMER_COUNT],
            int_raw: 0,
            int_ena: 0,
            conf: 0,
            irq_level: 0,
            gpio_route: [None; 40],
            routed_mask: 0,
            cached_next_due: None,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new(self.mem_start);
    }

    #[inline]
    pub fn next_due(&self) -> Option<u64> {
        self.cached_next_due
    }

    #[inline]
    pub fn remain(&self, now: u64) -> Option<u64> {
        self.cached_next_due.map(|t| t.saturating_sub(now).max(1))
    }

    #[inline]
    pub fn is_gpio_routed(&self, gpio: usize) -> bool {
        gpio < 40 && (self.routed_mask & (1u64 << gpio)) != 0
    }

    pub fn route_gpio(&mut self, gpio: usize, channel: u8, invert: bool) {
        if gpio >= 40 || usize::from(channel) >= LEDC_CHANNEL_COUNT {
            return;
        }
        self.gpio_route[gpio] = Some((channel, invert));
        self.routed_mask |= 1u64 << gpio;
    }

    pub fn unroute_gpio(&mut self, gpio: usize) -> bool {
        if gpio >= 40 || (self.routed_mask & (1u64 << gpio)) == 0 {
            return false;
        }
        self.gpio_route[gpio] = None;
        self.routed_mask &= !(1u64 << gpio);
        if self.routed_mask == 0 {
            self.cached_next_due = None;
        }
        true
    }

    pub fn read(&self, offset: u64, now: u64, apb_freq: u32) -> u32 {
        if offset < 0x140 {
            let ch = (offset / 0x14) as usize;
            let reg = offset % 0x14;
            if ch < LEDC_CHANNEL_COUNT {
                let c = &self.channels[ch];
                return match reg {
                    0x00 => c.conf0_shadow & !(1 << 4),
                    0x04 => c.hpoint_shadow,
                    0x08 => c.duty_shadow,
                    0x0C => c.conf1,
                    0x10 => c.duty_active,
                    _ => 0,
                };
            }
        } else if offset < 0x180 {
            let tm = ((offset - 0x140) / 0x08) as usize;
            let reg = (offset - 0x140) % 0x08;
            if tm < LEDC_TIMER_COUNT {
                let t = &self.timers[tm];
                return match reg {
                    0x00 => t.conf_shadow & !(1 << 26),
                    0x04 => t.counter_value(tm >= 4, now, apb_freq, (self.conf & 1) != 0),
                    _ => 0,
                };
            }
        }
        match offset {
            0x180 => self.int_raw,
            0x184 => self.int_raw & self.int_ena,
            0x188 => self.int_ena,
            0x18C => 0,
            0x190 => self.conf,
            0x1FC => LEDC_DATE_RESET,
            _ => 0,
        }
    }

    /// Handle an MMIO write. Returns `(pins_dirty, Option<(irq_src, irq_level)>)`.
    pub fn write(
        &mut self,
        offset: u64,
        value: u32,
        now: u64,
        apb_freq: u32,
        gpio_pad: &[Option<usize>; 40],
        pins: &mut [IoPin],
    ) -> (bool, Option<(u8, u8)>) {
        if offset < 0x140 {
            let ch = (offset / 0x14) as usize;
            let reg = offset % 0x14;
            if ch < LEDC_CHANNEL_COUNT {
                let is_ls = ch >= 8;
                match reg {
                    0x00 => {
                        let ls_update = is_ls && (value & (1 << 4)) != 0;
                        let clean = value & !(1 << 4);
                        self.channels[ch].conf0_shadow = clean;
                        if !is_ls {
                            self.channels[ch].conf0_active = clean;
                        } else if ls_update {
                            self.channels[ch].conf0_active = clean;
                            self.channels[ch].hpoint_active = self.channels[ch].hpoint_shadow;
                        }
                    }
                    0x04 => {
                        let v = value & 0xF_FFFF;
                        self.channels[ch].hpoint_shadow = v;
                        if !is_ls {
                            self.channels[ch].hpoint_active = v;
                        }
                    }
                    0x08 => {
                        self.channels[ch].duty_shadow = value & 0x01FF_FFFF;
                    }
                    0x0C => {
                        let start = (value & (1 << 31)) != 0;
                        self.channels[ch].conf1 = value & !(1 << 31);
                        if start {
                            self.start_duty_update(ch, now, apb_freq);
                        }
                    }
                    _ => {}
                }
            }
        } else if offset < 0x180 {
            let tm = ((offset - 0x140) / 0x08) as usize;
            let reg = (offset - 0x140) % 0x08;
            if tm < LEDC_TIMER_COUNT && reg == 0x00 {
                let is_ls = tm >= 4;
                let ls_update = is_ls && (value & (1 << 26)) != 0;
                let clean = value & !(1 << 26);
                let prev_active = self.timers[tm].conf_active;
                self.timers[tm].conf_shadow = clean;
                if !is_ls || ls_update {
                    let was_running = self.timers[tm]
                        .period_ps(is_ls, apb_freq, (self.conf & 1) != 0)
                        .is_some();
                    self.timers[tm].conf_active = clean;
                    let was_rst = (prev_active & (1 << 24)) != 0;
                    let now_rst = (clean & (1 << 24)) != 0;
                    let now_running = self.timers[tm]
                        .period_ps(is_ls, apb_freq, (self.conf & 1) != 0)
                        .is_some();
                    if now_rst || (was_rst && !now_rst) || (!was_running && now_running) {
                        self.timers[tm].epoch_ps = now;
                    }
                }
            }
        } else {
            match offset {
                0x188 => self.int_ena = value & 0x00FF_FFFF,
                0x18C => self.int_raw &= !value,
                0x190 => self.conf = value & 1,
                _ => {}
            }
        }
        let dirty = self.sync_pins(now, apb_freq, gpio_pad, pins);
        let irq = self.update_irq();
        (dirty, irq)
    }

    fn start_duty_update(&mut self, ch: usize, now: u64, apb_freq: u32) {
        let conf1 = self.channels[ch].conf1;
        let duty_scale = conf1 & 0x3FF;
        let duty_cycle = (conf1 >> 10) & 0x3FF;
        let duty_num = (conf1 >> 20) & 0x3FF;
        let duty_inc = (conf1 & (1 << 30)) != 0;

        self.channels[ch].duty_active = self.channels[ch].duty_shadow;
        if ch >= 8 {
            self.channels[ch].hpoint_active = self.channels[ch].hpoint_shadow;
        }

        let tm_idx = (if ch < 8 { 0 } else { 4 }) + self.channels[ch].timer_sel();
        let period_info = self.timers[tm_idx].period_ps(ch >= 8, apb_freq, (self.conf & 1) != 0);

        if duty_num > 0 && duty_scale > 0 && duty_cycle > 0 && period_info.is_some() {
            let (period_ps, _) = period_info.unwrap();
            let elapsed = now.saturating_sub(self.timers[tm_idx].epoch_ps);
            self.channels[ch].fade_steps_left = duty_num;
            self.channels[ch].fade_cycle = duty_cycle;
            self.channels[ch].fade_scale = duty_scale;
            self.channels[ch].fade_inc = duty_inc;
            self.channels[ch].fade_last_period = elapsed / period_ps;
            // Keep duty_start set while a multi-step fade is actively running.
            self.channels[ch].conf1 |= 1 << 31;
        } else {
            // Immediate non-fade duty update (including `duty_scale == 0`, which
            // ESP-IDF `ledc_update_duty` always uses): self-clear `duty_start`
            // immediately and signal `duty_chng_end`.
            self.channels[ch].fade_steps_left = 0;
            self.channels[ch].conf1 &= !(1 << 31);
            self.int_raw |= 1 << (8 + ch);
        }
    }

    fn advance_fade(&mut self, ch: usize, now: u64, apb_freq: u32) -> Option<u64> {
        let steps_left = self.channels[ch].fade_steps_left;
        if steps_left == 0 {
            return None;
        }
        let tm_idx = (if ch < 8 { 0 } else { 4 }) + self.channels[ch].timer_sel();
        let Some((period_ps, max_ticks)) =
            self.timers[tm_idx].period_ps(ch >= 8, apb_freq, (self.conf & 1) != 0)
        else {
            self.channels[ch].fade_steps_left = 0;
            self.channels[ch].conf1 &= !(1 << 31);
            self.int_raw |= 1 << (8 + ch);
            return None;
        };
        let elapsed = now.saturating_sub(self.timers[tm_idx].epoch_ps);
        let cur_period = elapsed / period_ps;
        let cycle = u64::from(self.channels[ch].fade_cycle.max(1));
        let delta_periods = cur_period.saturating_sub(self.channels[ch].fade_last_period);
        let steps_due = (delta_periods / cycle).min(u64::from(steps_left)) as u32;
        if steps_due > 0 {
            let step_val = (self.channels[ch].fade_scale << 4).saturating_mul(steps_due);
            let max_duty = ((max_ticks as u32) << 4).min(0x01FF_FFFF);
            if self.channels[ch].fade_inc {
                self.channels[ch].duty_active = self.channels[ch]
                    .duty_active
                    .saturating_add(step_val)
                    .min(max_duty);
            } else {
                self.channels[ch].duty_active =
                    self.channels[ch].duty_active.saturating_sub(step_val);
            }
            self.channels[ch].fade_steps_left -= steps_due;
            self.channels[ch].fade_last_period = self.channels[ch]
                .fade_last_period
                .saturating_add(u64::from(steps_due) * cycle);
            if self.channels[ch].fade_steps_left == 0 {
                self.channels[ch].conf1 &= !(1 << 31);
                self.int_raw |= 1 << (8 + ch);
                return None;
            }
        }
        let next_fade_period = self.channels[ch].fade_last_period.saturating_add(cycle);
        Some(
            self.timers[tm_idx]
                .epoch_ps
                .saturating_add(next_fade_period.saturating_mul(period_ps)),
        )
    }

    fn eval_channel(&self, ch: usize, now: u64, apb_freq: u32) -> (bool, Option<u64>) {
        let c = &self.channels[ch];
        if !c.sig_out_en() {
            return (c.idle_lv(), None);
        }
        let tm_idx = (if ch < 8 { 0 } else { 4 }) + c.timer_sel();
        let timer = &self.timers[tm_idx];
        let Some((period_ps, max_ticks)) = timer.period_ps(ch >= 8, apb_freq, (self.conf & 1) != 0)
        else {
            return (c.idle_lv(), None);
        };
        let duty_int = u64::from((c.duty_active >> 4) & 0x1F_FFFF);
        if duty_int == 0 {
            return (false, None);
        }
        if duty_int >= max_ticks {
            return (true, None);
        }
        let hpoint = u64::from(c.hpoint_active) & (max_ticks - 1);
        let lpoint = (hpoint + duty_int) % max_ticks;
        let t_rise = ((u128::from(hpoint) * u128::from(period_ps)) / u128::from(max_ticks)) as u64;
        let mut t_fall =
            ((u128::from(lpoint) * u128::from(period_ps)) / u128::from(max_ticks)) as u64;
        if t_fall == t_rise {
            t_fall = (t_rise + 1) % period_ps;
        }
        let elapsed = now.saturating_sub(timer.epoch_ps);
        let phase = elapsed % period_ps;
        let period_start = now - phase;
        let high = if t_rise < t_fall {
            phase >= t_rise && phase < t_fall
        } else {
            phase >= t_rise || phase < t_fall
        };
        let next_rise = if phase < t_rise {
            period_start.saturating_add(t_rise)
        } else {
            period_start
                .saturating_add(period_ps)
                .saturating_add(t_rise)
        };
        let next_fall = if phase < t_fall {
            period_start.saturating_add(t_fall)
        } else {
            period_start
                .saturating_add(period_ps)
                .saturating_add(t_fall)
        };
        (high, Some(next_rise.min(next_fall)))
    }

    /// Evaluate all routed LEDC channels at `now`, update their GPIO pins, and
    /// refresh `cached_next_due`. Returns `true` if any pin mode or output state changed.
    pub fn sync_pins(
        &mut self,
        now: u64,
        apb_freq: u32,
        gpio_pad: &[Option<usize>; 40],
        pins: &mut [IoPin],
    ) -> bool {
        let mut mask = self.routed_mask;
        if mask == 0 {
            self.cached_next_due = None;
            return false;
        }
        let mut dirty = false;
        let mut earliest: Option<u64> = None;
        let mut fade_checked = 0u16;

        while mask != 0 {
            let gpio = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            let Some((ch_u8, inv)) = self.gpio_route[gpio] else {
                continue;
            };
            let ch = usize::from(ch_u8);
            if (fade_checked & (1u16 << ch)) == 0 {
                fade_checked |= 1u16 << ch;
                if let Some(fade_due) = self.advance_fade(ch, now, apb_freq) {
                    earliest = Some(earliest.map_or(fade_due, |e| e.min(fade_due)));
                }
            }
            let (level, next_edge) = self.eval_channel(ch, now, apb_freq);
            if let Some(edge) = next_edge {
                earliest = Some(earliest.map_or(edge, |e| e.min(edge)));
            }
            if let Some(pin_idx) = gpio_pad[gpio] {
                let out = level ^ inv;
                let pin = &mut pins[pin_idx];
                if pin.mode != PinMode::Output || pin.get_out_state() != out {
                    pin.set_pin_mode(PinMode::Output);
                    pin.set_out_state(out);
                    dirty = true;
                }
            }
        }
        self.cached_next_due = earliest;
        dirty
    }

    /// Advance PWM edges / fades if due at or before `until`.
    /// Returns `(pins_dirty, Option<(irq_src, irq_level)>)`.
    pub fn advance(
        &mut self,
        until: u64,
        apb_freq: u32,
        gpio_pad: &[Option<usize>; 40],
        pins: &mut [IoPin],
    ) -> (bool, Option<(u8, u8)>) {
        if self.cached_next_due.is_none_or(|due| due > until) {
            return (false, None);
        }
        let dirty = self.sync_pins(until, apb_freq, gpio_pad, pins);
        let irq = self.update_irq();
        (dirty, irq)
    }

    fn update_irq(&mut self) -> Option<(u8, u8)> {
        let level = u8::from((self.int_raw & self.int_ena) != 0);
        if self.irq_level != level {
            self.irq_level = level;
            Some((LEDC_IRQ_SRC, level))
        } else {
            None
        }
    }
}

/// ESP32 SENS peripheral (`0x3FF4_8800`): SAR ADC1 (8ch) & ADC2 (10ch) oneshot conversion.
///
/// Conversions complete immediately on the `MEASx_START_SAR` 0→1 edge so
/// firmware never busy-waits over cross-process IPC.
#[derive(Clone, Debug)]
pub struct Esp32Sens {
    pub mem_start: u64,
    regs: [u32; 256],
}

impl Esp32Sens {
    pub fn new(mem_start: u64) -> Self {
        let mut regs = [0u32; 256];
        // Hardware reset defaults from `soc/sens_reg.h`.
        regs[0x00 / 4] = (3 << 16) | (1 << 18) | (9 << 8) | 2; // SAR_READ_CTRL
        regs[0x08 / 4] = (10 << 16) | 10; // SAR_MEAS_WAIT1
        regs[0x0C / 4] = (2 << 20) | 10; // SAR_MEAS_WAIT2
        regs[0x10 / 4] = (7 << 24) | (7 << 16) | (3 << 12) | (3 << 8) | (8 << 4) | 0xF; // SAR_MEAS_CTRL
        regs[0x2C / 4] = 0x0000_000F; // SAR_START_FORCE (12-bit default)
        regs[0x34 / 4] = 0xFFFF_FFFF; // SAR_ATTEN1 (11 dB default)
        regs[0x38 / 4] = 0xFFFF_FFFF; // SAR_ATTEN2 (11 dB default)
        regs[0x90 / 4] = (3 << 16) | (1 << 18) | (9 << 8) | 2; // SAR_READ_CTRL2
        regs[0x9C / 4] = (1 << 24) | (1 << 25); // SAR_DAC_CTRL2 (cw_en1/2 reset=1)
        regs[0xA0 / 4] = 0x0000_0003; // SAR_MEAS_CTRL2
        regs[0xFC / 4] = 0x0160_5180; // SARDATE
        Self { mem_start, regs }
    }

    pub fn reset(&mut self) {
        *self = Self::new(self.mem_start);
    }

    pub fn read(&self, offset: u64) -> u32 {
        let idx = (offset / 4) as usize;
        if idx >= self.regs.len() {
            return 0;
        }
        match offset {
            // SENS_SAR_SLAVE_ADDR1_REG: `meas_status` [29:22] must read 0 (idle).
            0x3C => self.regs[idx] & !(0xFF << 22),
            _ => self.regs[idx],
        }
    }

    pub fn write(
        &mut self,
        offset: u64,
        value: u32,
        gpio_pad: &[Option<usize>; 40],
        pins: &[IoPin],
    ) {
        let idx = (offset / 4) as usize;
        if idx >= self.regs.len() {
            return;
        }
        match offset {
            0x3C => {
                // Preserve RO meas_status bits as 0.
                self.regs[idx] = value & !(0xFF << 22);
            }
            0x54 => self.write_meas_start(0, value, gpio_pad, pins),
            0x94 => self.write_meas_start(1, value, gpio_pad, pins),
            _ => self.regs[idx] = value,
        }
    }

    fn write_meas_start(
        &mut self,
        unit: usize,
        value: u32,
        gpio_pad: &[Option<usize>; 40],
        pins: &[IoPin],
    ) {
        let reg_idx = if unit == 0 { 0x54 / 4 } else { 0x94 / 4 };
        let old = self.regs[reg_idx];
        let ctrl = value & !0x1_FFFF;
        let mut ro = old & 0x1_FFFF;

        let start = (value & (1 << 17)) != 0;
        let old_start = (old & (1 << 17)) != 0;
        let start_force = (value & (1 << 18)) != 0;

        if !start {
            ro &= !(1 << 16);
        } else if start_force && !old_start {
            let en_pad = (value >> 19) & 0xFFF;
            let code = if en_pad != 0 {
                let ch = en_pad.trailing_zeros() as usize;
                self.sample_channel(unit, ch, gpio_pad, pins)
            } else {
                0
            };
            ro = (1 << 16) | (code & 0xFFFF);
        }
        self.regs[reg_idx] = ctrl | ro;
    }

    fn sample_channel(
        &self,
        unit: usize,
        ch: usize,
        gpio_pad: &[Option<usize>; 40],
        pins: &[IoPin],
    ) -> u32 {
        let gpio = if unit == 0 {
            ADC1_CHANNEL_GPIOS.get(ch).copied()
        } else {
            ADC2_CHANNEL_GPIOS.get(ch).copied()
        };
        let volt = gpio
            .and_then(|g| gpio_pad[g])
            .and_then(|idx| pins.get(idx))
            .map(|p| p.get_voltage())
            .unwrap_or(0.0);

        let (read_ctrl, atten_reg, inv_bit) = if unit == 0 {
            (self.regs[0x00 / 4], self.regs[0x34 / 4], 28u32)
        } else {
            (self.regs[0x90 / 4], self.regs[0x38 / 4], 29u32)
        };
        let bw_sel = (read_ctrl >> 16) & 0x3;
        let bits = 9 + bw_sel;
        let max_code = (1u32 << bits) - 1;
        let atten = if ch < 16 {
            ((atten_reg >> (ch * 2)) & 0x3) as usize
        } else {
            3
        };
        let vmax = ADC_ATTEN_VMAX[atten];
        let ratio = (volt / vmax).clamp(0.0, 1.0);
        let mut code = (ratio * f64::from(max_code)).round() as u32;
        let data_inv = (read_ctrl & (1 << inv_bit)) != 0;
        if !data_inv {
            code = max_code.saturating_sub(code);
        }
        code
    }
}

/// Pin update requested by an `RTC_IO_PAD_DACx_REG` write.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DacPinUpdate {
    /// Drive the DAC GPIO pin at an analog voltage (`0.0..=3.3 V`).
    Drive { gpio: usize, voltage: f64 },
    /// Release the DAC GPIO pin back to normal GPIO control.
    Release { gpio: usize },
}

/// ESP32 RTCIO peripheral (`0x3FF4_8400`): DAC1 (GPIO25) & DAC2 (GPIO26) + RTC pad registers.
#[derive(Clone, Debug)]
pub struct Esp32RtcIo {
    pub mem_start: u64,
    regs: [u32; 256],
    dac_active: [bool; 2],
}

impl Esp32RtcIo {
    pub fn new(mem_start: u64) -> Self {
        let mut regs = [0u32; 256];
        // Hardware reset default: driver strength drv = 2 on PAD_DAC1/2.
        regs[0x84 / 4] = 2 << 30;
        regs[0x88 / 4] = 2 << 30;
        Self {
            mem_start,
            regs,
            dac_active: [false; 2],
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new(self.mem_start);
    }

    #[inline]
    pub fn is_dac_gpio_active(&self, gpio: usize) -> bool {
        (gpio == DAC_CHANNEL_GPIOS[0] && self.dac_active[0])
            || (gpio == DAC_CHANNEL_GPIOS[1] && self.dac_active[1])
    }

    pub fn read(&self, offset: u64) -> u32 {
        let idx = (offset / 4) as usize;
        if idx >= self.regs.len() {
            return 0;
        }
        self.regs[idx]
    }

    pub fn write(&mut self, offset: u64, value: u32) -> Option<DacPinUpdate> {
        let idx = (offset / 4) as usize;
        if idx >= self.regs.len() {
            return None;
        }
        match offset {
            0x04 => self.regs[0x00 / 4] |= value,
            0x08 => self.regs[0x00 / 4] &= !value,
            0x10 => self.regs[0x0C / 4] |= value,
            0x14 => self.regs[0x0C / 4] &= !value,
            0x1C => self.regs[0x18 / 4] |= value,
            0x20 => self.regs[0x18 / 4] &= !value,
            0x84 | 0x88 => {
                self.regs[idx] = value;
                let ch = usize::from(offset == 0x88);
                let xpd_force = (value & (1 << 10)) != 0;
                let xpd_dac = (value & (1 << 18)) != 0;
                let enabled = xpd_force && xpd_dac;
                let gpio = DAC_CHANNEL_GPIOS[ch];
                if enabled {
                    self.dac_active[ch] = true;
                    let code = (value >> 19) & 0xFF;
                    let voltage = ESP32_VDD_V * (f64::from(code) / 255.0);
                    return Some(DacPinUpdate::Drive { gpio, voltage });
                } else if self.dac_active[ch] {
                    self.dac_active[ch] = false;
                    return Some(DacPinUpdate::Release { gpio });
                }
            }
            _ => self.regs[idx] = value,
        }
        None
    }
}
