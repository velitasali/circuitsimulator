//! Resistance temperature detector (RTD, e.g. PT100) component.

use super::component::{resistor_g, stamp_two_terminal, two_terminal_pins};
use super::drawable::Drawable;
use super::props::{PropDef, PropError, PropValue, expect_float};
use super::resistor::paint_resistor_body;
use super::{CompPin, Component, Stampable, TwoTerminal};
use crate::canvas::draw::{Draw, PaintCtx};
use crate::canvas::{Point, Rect};
use crate::elements::Kind;
use crate::matrix::CircMatrix;

const MIN_TEMP: f64 = -273.15;
const MAX_TEMP: f64 = 1000.0;
const MIN_R: f64 = 1e-3;
const MAX_R: f64 = 1e9;

impl crate::canvas::Item {
    pub fn rtd(id: impl Into<String>, x: f64, y: f64, resistance: f64, temp_c: f64) -> Self {
        let mut rtd = Rtd::default();
        rtd.temp_c = temp_c;
        rtd.r0 = resistance;
        Self::new(id, x, y, rtd)
    }

    pub fn rtd_with(
        id: impl Into<String>,
        x: f64,
        y: f64,
        temp_c: f64,
        r0: f64,
        alpha: f64,
        dial_step: f64,
    ) -> Self {
        Self::new(
            id,
            x,
            y,
            Rtd {
                temp_c,
                r0,
                alpha,
                dial_step,
            },
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rtd {
    pub temp_c: f64,
    pub r0: f64,
    pub alpha: f64,
    pub dial_step: f64,
}

impl Default for Rtd {
    fn default() -> Self {
        Self {
            temp_c: 25.0,
            r0: 100.0,
            alpha: 0.00385,
            dial_step: 0.0,
        }
    }
}

impl Rtd {
    pub const TYPE_ID: &'static str = "Rtd";

    /// Linear Callendar coefficient from the Alpha property: R = R0 * (1 + α T).
    /// SimulIDE uses a fixed quadratic on top of a similar linear term.
    pub fn resistance_of(temp_c: f64, r0: f64, alpha: f64) -> f64 {
        const B: f64 = -5.775e-7;
        const C: f64 = -4.183e-12;
        let t = temp_c;
        let mut res = r0 * (1.0 + alpha * t + B * t * t);
        if t < 0.0 {
            res += r0 * C * (t - 100.0) * t.powi(3);
        }
        if res.is_finite() && res > 0.0 {
            res.max(1e-12)
        } else {
            r0.max(1e-12)
        }
    }

    pub fn resistance(&self) -> f64 {
        Self::resistance_of(self.temp_c, self.r0, self.alpha)
    }

    pub fn to_element_kind(&self) -> Kind {
        Kind::Rtd {
            resistance: self.resistance(),
            temp_c: self.temp_c,
        }
    }

    fn get_temp(&self) -> PropValue {
        PropValue::Float(self.temp_c)
    }
    fn set_temp(&mut self, v: PropValue) -> Result<(), PropError> {
        self.temp_c = expect_float("Temp", v)?.clamp(MIN_TEMP, MAX_TEMP);
        Ok(())
    }

    fn get_r0(&self) -> PropValue {
        PropValue::Float(self.r0)
    }
    fn set_r0(&mut self, v: PropValue) -> Result<(), PropError> {
        self.r0 = expect_float("R0", v)?.clamp(MIN_R, MAX_R);
        Ok(())
    }

    fn get_alpha(&self) -> PropValue {
        PropValue::Float(self.alpha)
    }
    fn set_alpha(&mut self, v: PropValue) -> Result<(), PropError> {
        self.alpha = expect_float("Alpha", v)?.clamp(0.0, 1.0);
        Ok(())
    }

    fn get_dial_step(&self) -> PropValue {
        PropValue::Float(self.dial_step)
    }
    fn set_dial_step(&mut self, v: PropValue) -> Result<(), PropError> {
        self.dial_step = expect_float("DialStep", v)?.clamp(0.0, 100.0);
        Ok(())
    }
}

impl Component for Rtd {
    fn type_id(&self) -> &'static str {
        Self::TYPE_ID
    }

    const DESCRIPTION: &'static str = "Resistance temperature detector (RTD).";

    fn props() -> &'static [PropDef<Self>] {
        static PROPS: &[PropDef<Rtd>] = &[
            PropDef::float(
                "Temp",
                "Temperature",
                "°C",
                MIN_TEMP,
                MAX_TEMP,
                Rtd::get_temp,
                Rtd::set_temp,
            )
            .with_info("Current temperature."),
            PropDef::float("R0", "R0", "Ω", MIN_R, MAX_R, Rtd::get_r0, Rtd::set_r0)
                .with_info("Resistance at 0 ºC"),
            PropDef::float(
                "Alpha",
                "Alpha",
                "",
                0.0,
                1.0,
                Rtd::get_alpha,
                Rtd::set_alpha,
            )
            .with_info("Temperature coefficient of resistance (alpha) per °C."),
            PropDef::float(
                "DialStep",
                "Dial Step",
                "°C",
                0.0,
                100.0,
                Rtd::get_dial_step,
                Rtd::set_dial_step,
            )
            .with_info("Minimum step when rotating the dial.\n0 to use default."),
        ];
        PROPS
    }

    fn pin_geoms(&self) -> Vec<CompPin> {
        two_terminal_pins(5.0)
    }

    fn body(&self) -> Rect {
        Rect::new(-11.0, -4.5, 22.0, 9.0)
    }

    fn hit_interactive(&self, local: Point) -> bool {
        local.x.abs() <= 12.0 && local.y.abs() <= 8.0
    }

    fn interact_toggle(&mut self, local: Point) -> bool {
        if self.hit_interactive(local) {
            let step = if self.dial_step > 0.0 {
                self.dial_step
            } else {
                1.0
            };
            self.temp_c = (self.temp_c + step).clamp(MIN_TEMP, MAX_TEMP);
            true
        } else {
            false
        }
    }

    fn interact_wheel(&mut self, local: Point, delta: f64) -> bool {
        if local.x.abs() <= 12.0 && local.y.abs() <= 8.0 {
            let step = if self.dial_step > 0.0 {
                self.dial_step
            } else {
                1.0
            };
            let num_steps = if delta.abs() >= 120.0 {
                (delta / 120.0).round()
            } else {
                delta.signum()
            };
            self.temp_c = (self.temp_c + num_steps * step).clamp(MIN_TEMP, MAX_TEMP);
            true
        } else {
            false
        }
    }
}

impl TwoTerminal for Rtd {}

impl Stampable for Rtd {
    fn stamp(&self, matrix: &mut CircMatrix, pin_nodes: &[usize], _dt: f64) {
        stamp_two_terminal(matrix, pin_nodes, resistor_g(self.resistance()), 0.0);
    }
}

impl Drawable for Rtd {
    fn paint(&self, d: &mut dyn Draw, ctx: &PaintCtx) -> bool {
        paint_resistor_body(d, ctx.pal, 1000.0, false);
        true
    }
}

impl crate::canvas::Scene {
    pub fn add_rtd(&mut self, x: f64, y: f64) -> String {
        let id = self.alloc_unique_id("RTD");
        self.items
            .push(crate::canvas::Item::new(&id, x, y, Rtd::default()));
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_rtd() {
        let r = Rtd::default();
        assert_eq!(r.type_id(), "Rtd");
        assert_eq!(r.temp_c, 25.0);
        assert_eq!(r.r0, 100.0);
        assert_eq!(r.alpha, 0.00385);
        assert_eq!(r.dial_step, 0.0);
        assert_eq!(r.pin_geoms().len(), 2);
        assert_eq!(r.body(), Rect::new(-11.0, -4.5, 22.0, 9.0));
        let at_25 = Rtd::resistance_of(25.0, 100.0, 0.00385);
        assert!((r.resistance() - at_25).abs() < 1e-9);
        assert!(at_25 > 100.0);
    }

    #[test]
    fn resistance_is_r0_at_zero_celsius() {
        let res = Rtd::resistance_of(0.0, 100.0, 0.00385);
        assert!((res - 100.0).abs() < 1e-9, "{res}");
    }

    #[test]
    fn dial_step_controls_wheel_and_click() {
        let mut r = Rtd::default();
        r.dial_step = 5.0;
        assert!(r.interact_wheel(Point::new(0.0, 0.0), 120.0));
        assert!((r.temp_c - 30.0).abs() < 1e-9);
        assert!(r.interact_toggle(Point::new(0.0, 0.0)));
        assert!((r.temp_c - 35.0).abs() < 1e-9);
    }
}
