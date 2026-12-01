//! Electromechanical relay: coil conductance plus contact stamp when active.

use super::component::{PropGroup, resistor_g, stamp_conductance_between};
use super::props::{PropDef, PropError, PropValue, expect_bool, expect_float, expect_int};
use super::{CompPin, Component, Stampable};
use crate::canvas::Rect;
use crate::elements::{Kind, RelayState, SWITCH_CLOSED_ADMIT};
use crate::matrix::CircMatrix;

const MIN_POLES: i64 = 1;
const MAX_POLES: i64 = 8;
const MIN_A: f64 = 0.0;
const MAX_A: f64 = 1e3;
const MIN_L: f64 = 1e-12;
const MAX_L: f64 = 1e6;
const MIN_OHMS: f64 = 1e-12;
const MAX_OHMS: f64 = 1e12;
const DEFAULT_ION: f64 = 0.02;
const DEFAULT_IOFF: f64 = 0.01;
const DEFAULT_L: f64 = 0.1;
const DEFAULT_R: f64 = 100.0;
const DEFAULT_BOUNCE_TIME: f64 = 0.002;
const DEFAULT_BREAKDOWN_V: f64 = 500.0;
const DEFAULT_CONTACT_R: f64 = 0.05;

impl crate::canvas::Item {
    #[allow(clippy::too_many_arguments)]
    pub fn relay(
        id: impl Into<String>,
        x: f64,
        y: f64,
        norm_close: bool,
        double_throw: bool,
        poles: usize,
        i_on: f64,
        i_off: f64,
        active: bool,
    ) -> Self {
        let _ = active;
        Self::relay_with(
            id,
            x,
            y,
            norm_close,
            double_throw,
            poles,
            i_on,
            i_off,
            DEFAULT_L,
            100.0,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn relay_with(
        id: impl Into<String>,
        x: f64,
        y: f64,
        norm_close: bool,
        double_throw: bool,
        poles: usize,
        i_on: f64,
        i_off: f64,
        inductance: f64,
        r_coil: f64,
    ) -> Self {
        Self::new(
            id,
            x,
            y,
            Relay {
                norm_close,
                double_throw,
                poles,
                i_on,
                i_off,
                inductance,
                r_coil,
                bounce_time: DEFAULT_BOUNCE_TIME,
                breakdown_v: DEFAULT_BREAKDOWN_V,
                contact_r: DEFAULT_CONTACT_R,
                active: false,
            },
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Relay {
    pub norm_close: bool,
    pub double_throw: bool,
    pub poles: usize,
    pub i_on: f64,
    pub i_off: f64,
    pub inductance: f64,
    pub r_coil: f64,
    pub bounce_time: f64,
    pub breakdown_v: f64,
    pub contact_r: f64,
    pub active: bool,
}

impl Default for Relay {
    fn default() -> Self {
        Self {
            norm_close: false,
            double_throw: false,
            poles: 1,
            i_on: DEFAULT_ION,
            i_off: DEFAULT_IOFF,
            inductance: DEFAULT_L,
            r_coil: DEFAULT_R,
            bounce_time: DEFAULT_BOUNCE_TIME,
            breakdown_v: DEFAULT_BREAKDOWN_V,
            contact_r: DEFAULT_CONTACT_R,
            active: false,
        }
    }
}

impl Relay {
    pub const TYPE_ID: &'static str = "Relay";
    pub fn new(poles: usize, i_on: f64, i_off: f64) -> Self {
        Self {
            poles: poles.clamp(1, MAX_POLES as usize),
            i_on,
            i_off,
            ..Self::default()
        }
    }

    pub fn to_element_kind(&self) -> Kind {
        Kind::Relay {
            norm_close: self.norm_close,
            double_throw: self.double_throw,
            poles: self.poles.max(1),
            i_on: self.i_on,
            i_off: self.i_off,
            r_coil: self.r_coil,
            inductance: self.inductance,
            coil_i: 0.0,
            active: self.active,
            state: RelayState::new(self.bounce_time, self.breakdown_v, self.contact_r),
        }
    }

    fn get_norm_close(&self) -> PropValue {
        PropValue::Bool(self.norm_close)
    }
    fn set_norm_close(&mut self, v: PropValue) -> Result<(), PropError> {
        self.norm_close = expect_bool("NormClose", v)?;
        Ok(())
    }
    fn get_double_throw(&self) -> PropValue {
        PropValue::Bool(self.double_throw)
    }
    fn set_double_throw(&mut self, v: PropValue) -> Result<(), PropError> {
        self.double_throw = expect_bool("DoubleThrow", v)?;
        Ok(())
    }
    fn get_poles(&self) -> PropValue {
        PropValue::Int(self.poles as i64)
    }
    fn set_poles(&mut self, v: PropValue) -> Result<(), PropError> {
        self.poles = expect_int("Poles", v)?.clamp(MIN_POLES, MAX_POLES) as usize;
        Ok(())
    }
    fn get_ion(&self) -> PropValue {
        PropValue::Float(self.i_on)
    }
    fn set_ion(&mut self, v: PropValue) -> Result<(), PropError> {
        self.i_on = expect_float("IOn", v)?.clamp(MIN_A, MAX_A);
        Ok(())
    }
    fn get_ioff(&self) -> PropValue {
        PropValue::Float(self.i_off)
    }
    fn set_ioff(&mut self, v: PropValue) -> Result<(), PropError> {
        self.i_off = expect_float("IOff", v)?.clamp(MIN_A, MAX_A);
        Ok(())
    }
    fn get_inductance(&self) -> PropValue {
        PropValue::Float(self.inductance)
    }
    fn set_inductance(&mut self, v: PropValue) -> Result<(), PropError> {
        self.inductance = expect_float("Inductance", v)?.clamp(MIN_L, MAX_L);
        Ok(())
    }
    fn get_rcoil(&self) -> PropValue {
        PropValue::Float(self.r_coil)
    }
    fn set_rcoil(&mut self, v: PropValue) -> Result<(), PropError> {
        self.r_coil = expect_float("Rcoil", v)?.clamp(MIN_OHMS, MAX_OHMS);
        Ok(())
    }

    fn get_bounce_time(&self) -> PropValue {
        PropValue::Float(self.bounce_time)
    }
    fn set_bounce_time(&mut self, v: PropValue) -> Result<(), PropError> {
        self.bounce_time = expect_float("BounceTime", v)?.clamp(0.0, 0.05);
        Ok(())
    }

    fn get_breakdown_v(&self) -> PropValue {
        PropValue::Float(self.breakdown_v)
    }
    fn set_breakdown_v(&mut self, v: PropValue) -> Result<(), PropError> {
        self.breakdown_v = expect_float("BreakdownV", v)?.clamp(10.0, 10_000.0);
        Ok(())
    }

    fn get_contact_r(&self) -> PropValue {
        PropValue::Float(self.contact_r)
    }
    fn set_contact_r(&mut self, v: PropValue) -> Result<(), PropError> {
        self.contact_r = expect_float("ContactR", v)?.clamp(1e-4, 10.0);
        Ok(())
    }
}

impl Component for Relay {
    fn type_id(&self) -> &'static str {
        Self::TYPE_ID
    }
    const DESCRIPTION: &'static str = "Electromechanical relay.";
    fn props() -> &'static [PropDef<Self>] {
        const POLES: PropDef<Relay> = {
            let mut p = PropDef::int(
                "Poles",
                "Poles",
                MIN_POLES,
                MAX_POLES,
                Relay::get_poles,
                Relay::set_poles,
            )
            .with_info("Number of poles controlled by this relay.");
            p.structural = true;
            p
        };
        const DT: PropDef<Relay> = {
            let mut p = PropDef::bool(
                "DoubleThrow",
                "Double Throw",
                Relay::get_double_throw,
                Relay::set_double_throw,
            )
            .with_info("Yes: 2 throws per pole (SPDT/DPDT). No: 1 throw per pole (SPST/DPST).");
            p.structural = true;
            p
        };
        static PROPS: &[PropDef<Relay>] = &[
            PropDef::bool(
                "NormClose",
                "Normally Closed",
                Relay::get_norm_close,
                Relay::set_norm_close,
            )
            .with_info("State with relay not active."),
            DT,
            POLES,
            PropDef::float(
                "IOn",
                "Turn-on Current",
                "A",
                MIN_A,
                MAX_A,
                Relay::get_ion,
                Relay::set_ion,
            )
            .with_info("Minimum current that activates the relay."),
            PropDef::float(
                "IOff",
                "Holding Current",
                "A",
                MIN_A,
                MAX_A,
                Relay::get_ioff,
                Relay::set_ioff,
            )
            .with_info("Minimum current that holds the relay active."),
            PropDef::float(
                "Inductance",
                "Inductance",
                "H",
                MIN_L,
                MAX_L,
                Relay::get_inductance,
                Relay::set_inductance,
            )
            .with_info("Coil inductance."),
            PropDef::float(
                "Rcoil",
                "Resistance",
                "Ω",
                MIN_OHMS,
                MAX_OHMS,
                Relay::get_rcoil,
                Relay::set_rcoil,
            )
            .with_info("Coil resistance."),
            PropDef::float(
                "BounceTime",
                "Bounce Time",
                "s",
                0.0,
                0.05,
                Relay::get_bounce_time,
                Relay::set_bounce_time,
            )
            .with_info("Contact bounce duration upon switching."),
            PropDef::float(
                "BreakdownV",
                "Breakdown Voltage",
                "V",
                10.0,
                10_000.0,
                Relay::get_breakdown_v,
                Relay::set_breakdown_v,
            )
            .with_info("Contact dielectric breakdown voltage."),
            PropDef::float(
                "ContactR",
                "Contact Resistance",
                "Ω",
                1e-4,
                10.0,
                Relay::get_contact_r,
                Relay::set_contact_r,
            )
            .with_info("Closed contact series resistance."),
        ];
        PROPS
    }

    fn prop_groups(&self) -> Vec<PropGroup> {
        super::group_rows_by(
            self.prop_rows(),
            &[
                ("Main", &["NormClose", "DoubleThrow", "Poles"]),
                (
                    "Electric",
                    &["IOn", "IOff", "BounceTime", "BreakdownV", "ContactR"],
                ),
                ("Coil", &["Inductance", "Rcoil"]),
            ],
        )
    }
    fn pin_geoms(&self) -> Vec<CompPin> {
        let n = self.poles.max(1);
        let mut pins = Vec::with_capacity(2 + n * if self.double_throw { 3 } else { 2 });
        pins.push(CompPin::new("-lPin", -16.0, 0.0, 180, 4.0));
        pins.push(CompPin::new("-rPin", 16.0, 0.0, 0, 4.0));
        for i in 0..n {
            let y = -16.0 * ((i + 1) as f64);
            pins.push(CompPin::new(
                crate::elements::pins::relay_common_suffix(i),
                -16.0,
                y,
                180,
                4.0,
            ));
            pins.push(CompPin::new(
                crate::elements::pins::relay_throw_suffix(i, 0),
                16.0,
                y,
                0,
                4.0,
            ));
            if self.double_throw {
                pins.push(CompPin::new(
                    crate::elements::pins::relay_throw_suffix(i, 1),
                    16.0,
                    y - 8.0,
                    0,
                    4.0,
                ));
            }
        }
        pins
    }
    fn body(&self) -> Rect {
        let p = self.poles.max(1) as f64;
        let h = 20.0 + 16.0 * p;
        let y = -12.0 - 16.0 * p;
        Rect::new(-12.0, y, 24.0, h)
    }
}

impl Stampable for Relay {
    fn stamp(&self, matrix: &mut CircMatrix, pin_nodes: &[usize], _dt: f64) {
        stamp_conductance_between(matrix, pin_nodes, 0, 1, resistor_g(self.r_coil));
        let pulled = if self.norm_close {
            !self.active
        } else {
            self.active
        };
        let n = self.poles.max(1);
        let mut idx = 2;
        for _ in 0..n {
            let common = idx;
            let throw0 = idx + 1;
            if self.double_throw {
                let throw1 = idx + 2;
                idx += 3;
                let target = if pulled { throw0 } else { throw1 };
                stamp_conductance_between(matrix, pin_nodes, common, target, SWITCH_CLOSED_ADMIT);
            } else {
                idx += 2;
                if pulled {
                    stamp_conductance_between(
                        matrix,
                        pin_nodes,
                        common,
                        throw0,
                        SWITCH_CLOSED_ADMIT,
                    );
                }
            }
        }
    }
}

use super::Drawable;
use crate::canvas::draw::{Draw, PaintCtx};
use crate::theme::COMPONENT_BORDER_WIDTH;

impl Drawable for Relay {
    fn paint(&self, d: &mut dyn Draw, ctx: &PaintCtx) -> bool {
        let poles = self.poles.max(1);
        let p = poles as f64;
        let h = 20.0 + 16.0 * p;
        let y = -12.0 - 16.0 * p;

        d.fill_round_rect(-12.0, y, 24.0, h, 2.0, ctx.pal.body.fade(0.35));
        d.stroke_round_rect(
            -12.0,
            y,
            24.0,
            h,
            2.0,
            ctx.pal.border,
            COMPONENT_BORDER_WIDTH,
        );

        // Switch contacts for each pole: match the closed throw in `Stampable::stamp`.
        let pulled = if self.norm_close {
            !self.active
        } else {
            self.active
        };

        // Dashed mechanical coupling from coil top up to the topmost armature blade.
        let top_sy = -16.0 * p;
        let top_arm_y = if pulled {
            top_sy
        } else if self.double_throw {
            top_sy - 4.0
        } else {
            top_sy - 3.0
        };
        d.polyline(
            &[[0.0, -3.6], [0.0, top_arm_y]],
            ctx.pal.border.fade(0.55),
            0.85,
            true,
        );

        for i in 0..poles {
            let sy = -16.0 * ((i + 1) as f64);
            // Common & throw leads.
            d.line(-12.0, sy, -4.0, sy, ctx.pal.border, COMPONENT_BORDER_WIDTH);
            d.line(6.0, sy, 12.0, sy, ctx.pal.border, COMPONENT_BORDER_WIDTH);
            if self.double_throw {
                d.line(
                    6.0,
                    sy - 8.0,
                    12.0,
                    sy - 8.0,
                    ctx.pal.border,
                    COMPONENT_BORDER_WIDTH,
                );
            }

            // Moving armature lever.
            let tip_y = if pulled {
                sy
            } else if self.double_throw {
                sy - 8.0
            } else {
                sy - 6.0
            };
            d.line(
                -4.0,
                sy,
                6.0,
                tip_y,
                ctx.pal.border,
                COMPONENT_BORDER_WIDTH * 1.2,
            );

            // Contact points.
            for (cx, cy) in [(-4.0, sy), (6.0, sy)] {
                d.fill_circle(cx, cy, 1.25, ctx.pal.body);
                d.stroke_circle(cx, cy, 1.25, ctx.pal.border, 0.85);
            }
            if self.double_throw {
                d.fill_circle(6.0, sy - 8.0, 1.25, ctx.pal.body);
                d.stroke_circle(6.0, sy - 8.0, 1.25, ctx.pal.border, 0.85);
            }
        }

        // IEC relay coil at y = 0 with diagonal winding slash and energized tint.
        d.line(
            -12.0,
            0.0,
            -6.5,
            0.0,
            ctx.pal.border,
            COMPONENT_BORDER_WIDTH,
        );
        d.line(6.5, 0.0, 12.0, 0.0, ctx.pal.border, COMPONENT_BORDER_WIDTH);
        let coil_fill = if self.active {
            ctx.pal.pin_open_high.fade(0.35)
        } else {
            ctx.pal.body.fade(0.75)
        };
        d.fill_round_rect(-6.5, -3.5, 13.0, 7.0, 1.0, coil_fill);
        d.stroke_round_rect(
            -6.5,
            -3.5,
            13.0,
            7.0,
            1.0,
            ctx.pal.border,
            COMPONENT_BORDER_WIDTH,
        );
        d.line(-3.8, 3.4, 3.8, -3.4, ctx.pal.border, 0.9);
        true
    }
}

impl crate::canvas::Scene {
    pub fn add_relay(&mut self, x: f64, y: f64) -> String {
        let id = self.alloc_unique_id("Relay");
        self.items
            .push(crate::canvas::Item::new(&id, x, y, Relay::default()));
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::units::format_si;

    #[test]
    fn default_matches_constructor() {
        let r = Relay::default();
        assert_eq!(r.poles, 1);
        assert!(!r.active);
        assert_eq!(r.get_prop_text("IOn").unwrap(), format_si(DEFAULT_ION, "A"));
        assert_eq!(
            r.get_prop_text("IOff").unwrap(),
            format_si(DEFAULT_IOFF, "A")
        );
        assert_eq!(r.get_prop_text("Rcoil").unwrap(), format_si(DEFAULT_R, "Ω"));
        assert_eq!(r.get_prop_text("NormClose").unwrap(), "false");
    }

    #[test]
    fn coil_stamps_100_ohm() {
        let r = Relay::default();
        let mut m = CircMatrix::new(1);
        m.analyze(&[vec![]]);
        r.stamp(&mut m, &[0, usize::MAX, usize::MAX, usize::MAX], 0.0);
        m.add_coef(0, 1.0);
        let mut v = vec![0.0];
        assert!(m.solve(&mut v));
        assert!((v[0] - 100.0).abs() < 1e-6, "{}", v[0]);
    }

    #[test]
    fn phase6_norm_close_lever_matches_closed_throw() {
        use crate::canvas::Canvas;
        use crate::canvas::draw::{PaintCtx, Palette};
        use crate::components::tests::recorder::{DrawOp, DrawRecorder};

        let empty_canvas = Canvas::empty();
        let pal = Palette::light();
        let ctx = PaintCtx {
            pal: &pal,
            canvas: &empty_canvas,
            scale: 1.0,
            item_id: "RL1",
            on_board: false,
            active_item_id: None,
        };

        let nc_off = Relay {
            norm_close: true,
            active: false,
            ..Relay::default()
        };
        let mut rec_off = DrawRecorder::default();
        nc_off.paint(&mut rec_off, &ctx);
        let has_straight_off = rec_off.ops.iter().any(|op| {
            matches!(op, DrawOp::Line { x0, y0, x1, y1, .. }
                if (*x0 - (-4.0)).abs() < 1e-6 && (*y0 - (-16.0)).abs() < 1e-6
                && (*x1 - 6.0).abs() < 1e-6 && (*y1 - (-16.0)).abs() < 1e-6)
        });
        assert!(
            has_straight_off,
            "NC relay with coil off must draw straight closed lever"
        );

        let nc_on = Relay {
            norm_close: true,
            active: true,
            ..Relay::default()
        };
        let mut rec_on = DrawRecorder::default();
        nc_on.paint(&mut rec_on, &ctx);
        let has_angled_on = rec_on.ops.iter().any(|op| {
            matches!(op, DrawOp::Line { x0, y0, x1, y1, .. }
                if (*x0 - (-4.0)).abs() < 1e-6 && (*y0 - (-16.0)).abs() < 1e-6
                && (*x1 - 6.0).abs() < 1e-6 && (*y1 - (-22.0)).abs() < 1e-6)
        });
        assert!(
            has_angled_on,
            "NC relay with coil energized must draw open angled lever"
        );
    }
}
