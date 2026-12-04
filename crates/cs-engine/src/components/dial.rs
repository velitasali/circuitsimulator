//! Dial: rotary schematic control with value, min, max, and step.

use super::drawable::{Drawable, paint_dial};
use super::prop_links;
use super::props::{PropDef, PropError, PropUpdate, PropValue, expect_bool, expect_float};
use super::{CompPin, Component, ComponentChange, Dialed, Stampable};
use crate::canvas::draw::{Draw, PaintCtx};
use crate::canvas::{Point, Rect};
use crate::elements::Kind;
use crate::matrix::CircMatrix;

const DEFAULT_VAL: f64 = 500.0;
const DEFAULT_MIN: f64 = 0.0;
const DEFAULT_MAX: f64 = 999.0;
const DEFAULT_STEP: f64 = 1.0;

/// Rotary control dial (or linear slider when `slider` is true).
#[derive(Clone, Debug, PartialEq)]
pub struct Dial {
    pub value: f64,
    pub min_val: f64,
    pub max_val: f64,
    pub step: f64,
    pub slider: bool,
}

impl crate::canvas::Item {
    pub fn dial(id: impl Into<String>, x: f64, y: f64, val: f64) -> Self {
        let mut dial = Dial::default();
        dial.value = val;
        Self::new(id, x, y, dial)
    }
}

impl Default for Dial {
    fn default() -> Self {
        Self {
            value: DEFAULT_VAL,
            min_val: DEFAULT_MIN,
            max_val: DEFAULT_MAX,
            step: DEFAULT_STEP,
            slider: false,
        }
    }
}

impl Dial {
    pub const TYPE_ID: &'static str = "Dial";
    pub fn wiper(&self) -> f64 {
        let span = (self.max_val - self.min_val).max(1e-6);
        ((self.value - self.min_val) / span).clamp(0.0, 1.0)
    }

    pub fn new(val: f64) -> Self {
        let mut dial = Self::default();
        dial.value = val;
        dial
    }

    pub fn to_element_kind(&self) -> Kind {
        Kind::Dial {
            value: self.value,
            min_val: self.min_val,
            max_val: self.max_val,
            step: self.step,
        }
    }

    fn get_value(&self) -> PropValue {
        PropValue::Float(self.value)
    }
    fn set_value_prop(&mut self, v: PropValue) -> Result<(), PropError> {
        self.value = expect_float("Value", v)?;
        Ok(())
    }
    fn value_adjusts(dial: &mut Self, _: &PropValue) {
        prop_links::dialed_value(&mut dial.value, dial.min_val, dial.max_val);
    }

    fn get_min_val(&self) -> PropValue {
        PropValue::Float(self.min_val)
    }
    fn set_min_val(&mut self, v: PropValue) -> Result<(), PropError> {
        self.min_val = expect_float("MinVal", v)?;
        Ok(())
    }
    fn min_adjusts(dial: &mut Self, _: &PropValue) {
        prop_links::dialed_min(&mut dial.min_val, dial.max_val, &mut dial.value);
    }

    fn get_max_val(&self) -> PropValue {
        PropValue::Float(self.max_val)
    }
    fn set_max_val(&mut self, v: PropValue) -> Result<(), PropError> {
        self.max_val = expect_float("MaxVal", v)?;
        Ok(())
    }
    fn max_adjusts(dial: &mut Self, _: &PropValue) {
        prop_links::dialed_max(&mut dial.max_val, dial.min_val, &mut dial.value);
    }

    fn get_step(&self) -> PropValue {
        PropValue::Float(self.step)
    }
    fn set_step(&mut self, v: PropValue) -> Result<(), PropError> {
        self.step = expect_float("Step", v)?;
        Ok(())
    }

    fn get_slider(&self) -> PropValue {
        PropValue::Bool(self.slider)
    }
    fn set_slider(&mut self, v: PropValue) -> Result<(), PropError> {
        self.slider = expect_bool("Slider", v)?;
        Ok(())
    }
}

impl Dialed for Dial {
    fn set_value(&mut self, v: f64) -> ComponentChange {
        let lo = self.min_val.min(self.max_val);
        let hi = self.min_val.max(self.max_val);
        self.value = v.clamp(lo, hi);
        ComponentChange::document("")
    }

    fn value(&self) -> f64 {
        self.value
    }

    fn min(&self) -> f64 {
        self.min_val
    }

    fn max(&self) -> f64 {
        self.max_val
    }
}

impl Component for Dial {
    fn type_id(&self) -> &'static str {
        Self::TYPE_ID
    }

    const DESCRIPTION: &'static str = "Rotary control dial.";

    fn props() -> &'static [PropDef<Self>] {
        const VALUE_UPDATES: &[PropUpdate<Dial>] = &[PropUpdate::always(Dial::value_adjusts)];
        const MIN_UPDATES: &[PropUpdate<Dial>] = &[PropUpdate::always(Dial::min_adjusts)];
        const MAX_UPDATES: &[PropUpdate<Dial>] = &[PropUpdate::always(Dial::max_adjusts)];
        static PROPS: &[PropDef<Dial>] = &[
            PropDef::float(
                "Value",
                "Value",
                "",
                -1e12,
                1e12,
                Dial::get_value,
                Dial::set_value_prop,
            )
            .updates(VALUE_UPDATES)
            .with_info("Output value."),
            PropDef::float(
                "MinVal",
                "Minimum",
                "",
                -1e12,
                1e12,
                Dial::get_min_val,
                Dial::set_min_val,
            )
            .updates(MIN_UPDATES)
            .with_info("Value with dial at the left end."),
            PropDef::float(
                "MaxVal",
                "Maximum",
                "",
                -1e12,
                1e12,
                Dial::get_max_val,
                Dial::set_max_val,
            )
            .updates(MAX_UPDATES)
            .with_info("Value with dial at the right end."),
            PropDef::float(
                "Step",
                "Step",
                "",
                1e-6,
                1e6,
                Dial::get_step,
                Dial::set_step,
            )
            .with_info("Step increment per dial tick or scroll."),
            PropDef::bool("Slider", "Slider", Dial::get_slider, Dial::set_slider)
                .with_info("Display as a linear slider instead of a rotary dial."),
        ];
        PROPS
    }

    fn pin_geoms(&self) -> Vec<CompPin> {
        Vec::new()
    }

    fn body(&self) -> Rect {
        if self.slider {
            Rect::new(-12.0, -18.0, 24.0, 12.0)
        } else {
            Rect::new(-16.0, -16.0, 32.0, 32.0)
        }
    }

    fn hit_interactive(&self, local: Point) -> bool {
        self.body().contains_point(local)
    }

    fn interact_toggle(&mut self, _local: Point) -> bool {
        let mut v = self.value + self.step;
        if v > self.max_val {
            v = self.min_val;
        }
        self.value = v;
        true
    }

    fn interact_wheel(&mut self, local: crate::canvas::Point, delta: f64) -> bool {
        let hit = if self.slider {
            self.body().contains_point(local)
        } else {
            local.x.hypot(local.y) <= 14.0
        };
        if hit {
            let step_size = if self.step > 0.0 {
                self.step
            } else {
                (self.max_val - self.min_val) / 40.0
            };
            let num_steps = if delta.abs() >= 120.0 {
                (delta / 120.0).round()
            } else {
                delta.signum()
            };
            self.value = (self.value + num_steps * step_size).clamp(self.min_val, self.max_val);
            true
        } else {
            false
        }
    }
}

impl crate::canvas::Scene {
    pub fn add_dial(&mut self, x: f64, y: f64) -> String {
        let id = self.alloc_unique_id("Dial");
        self.items
            .push(crate::canvas::Item::new(&id, x, y, Dial::default()));
        id
    }

    pub fn set_dial_val(&mut self, uid: &str, val: f64) -> bool {
        if let Some(item) = self.item_by_id_mut(uid) {
            match &mut item.kind {
                crate::components::Part::Dial(p) => {
                    p.value = val.clamp(p.min_val, p.max_val);
                    return true;
                }
                crate::components::Part::VoltSource(p) => {
                    p.value = val.clamp(p.min_value, p.max_value);
                    return true;
                }
                crate::components::Part::CurrSource(p) => {
                    p.value = val.clamp(p.min_value, p.max_value);
                    return true;
                }
                crate::components::Part::VarResistor(p) => {
                    p.resistance = val.clamp(p.min_r.min(p.max_r), p.min_r.max(p.max_r));
                    return true;
                }
                crate::components::Part::VarCapacitor(p) => {
                    p.capacitance = val.clamp(p.min_c.min(p.max_c), p.min_c.max(p.max_c));
                    return true;
                }
                crate::components::Part::VarInductor(p) => {
                    p.inductance = val.clamp(p.min_l.min(p.max_l), p.min_l.max(p.max_l));
                    return true;
                }
                _ => {}
            }
        }
        false
    }
}

impl Stampable for Dial {
    fn stamp(&self, _matrix: &mut CircMatrix, _pin_nodes: &[usize], _dt: f64) {
        // Dial is a user-interaction schematic control, not an electrical element.
    }
}

impl Drawable for Dial {
    fn paint(&self, d: &mut dyn Draw, ctx: &PaintCtx) -> bool {
        if self.slider {
            let cy = -12.0;
            let norm = self.wiper();
            let track_x = -10.0;
            let track_w = 20.0;
            let hx = track_x + norm * track_w;

            // Recessed housing + track groove
            d.fill_round_rect(-12.0, cy - 5.5, 24.0, 11.0, 2.5, ctx.pal.body.fade(0.45));
            d.stroke_round_rect(
                -12.0,
                cy - 5.5,
                24.0,
                11.0,
                2.5,
                ctx.pal.border.fade(0.65),
                0.75,
            );
            d.fill_round_rect(
                track_x,
                cy - 1.4,
                track_w,
                2.8,
                1.4,
                ctx.pal.border.fade(0.28),
            );
            if norm > 0.01 {
                d.fill_round_rect(
                    track_x,
                    cy - 1.4,
                    (hx - track_x).max(2.8),
                    2.8,
                    1.4,
                    ctx.pal.pin_open_high.fade(0.75),
                );
            }

            // Sliding thumb cap with grip line
            d.fill_round_rect(hx - 2.3, cy - 4.0, 4.6, 8.0, 1.3, ctx.pal.body);
            d.stroke_round_rect(hx - 2.3, cy - 4.0, 4.6, 8.0, 1.3, ctx.pal.border, 0.85);
            d.line(hx, cy - 1.9, hx, cy + 1.9, ctx.pal.border.fade(0.55), 0.6);
        } else {
            paint_dial(d, ctx.pal, self.value, self.min_val, self.max_val);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dial_defaults_and_props() {
        let mut dial = Dial::default();
        assert_eq!(dial.type_id(), "Dial");
        assert_eq!(dial.get_prop_text("Value").unwrap(), "500");
        assert_eq!(dial.get_prop_text("MinVal").unwrap(), "0");
        assert_eq!(dial.get_prop_text("MaxVal").unwrap(), "999");
        assert_eq!(dial.get_prop_text("Step").unwrap(), "1");

        dial.set_prop_text("Value", "42").unwrap();
        assert_eq!(dial.value, 42.0);
        dial.set_prop_text("MinVal", "10").unwrap();
        assert_eq!(dial.min_val, 10.0);
        dial.set_prop_text("MaxVal", "200").unwrap();
        assert_eq!(dial.max_val, 200.0);
        dial.set_prop_text("Step", "5").unwrap();
        assert_eq!(dial.step, 5.0);

        dial.set_prop_text("MaxVal", "20").unwrap();
        assert_eq!(dial.max_val, 20.0);
        assert_eq!(dial.value, 20.0);
        dial.set_prop_text("Value", "80").unwrap();
        assert_eq!(dial.value, 20.0);
        dial.set_prop_text("MinVal", "40").unwrap();
        assert_eq!(dial.min_val, 20.0);
        assert_eq!(dial.value, 20.0);
    }

    #[test]
    fn dial_dialed_interaction() {
        let mut dial = Dial::default();
        let change = dial.set_value(55.0);
        assert!(change.saved);
        assert_eq!(dial.value(), 55.0);

        // Clamping to [min, max]
        dial.set_value(1500.0);
        assert_eq!(dial.value(), 999.0);
        dial.set_value(-10.0);
        assert_eq!(dial.value(), 0.0);
    }

    #[test]
    fn dial_body_and_element_kind() {
        let dial = Dial::default();
        assert_eq!(dial.body(), Rect::new(-16.0, -16.0, 32.0, 32.0));
        assert_eq!(dial.pin_geoms().len(), 0);
        match dial.to_element_kind() {
            Kind::Dial {
                value,
                min_val,
                max_val,
                step,
            } => {
                assert_eq!(value, 500.0);
                assert_eq!(min_val, 0.0);
                assert_eq!(max_val, 999.0);
                assert_eq!(step, 1.0);
            }
            other => panic!("expected Kind::Dial, got {other:?}"),
        }
    }
}
