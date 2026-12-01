//! HC-SR04 ultrasonic distance sensor.

use super::props::{PropDef, PropError, PropValue, expect_bool, expect_float};
use super::{CompPin, Component, Stampable};
use crate::canvas::PinDirection;
use crate::canvas::PinGeom;
use crate::canvas::Rect;
use crate::elements::Kind;
use crate::matrix::CircMatrix;

const MIN_DIST_M: f64 = 0.02;
const MAX_DIST_M: f64 = 4.0;

impl crate::canvas::Item {
    pub fn sr04(id: impl Into<String>, x: f64, y: f64, distance: f64, use_slider: bool) -> Self {
        Self::sr04_with(id, x, y, distance, use_slider)
    }

    pub fn sr04_with(
        id: impl Into<String>,
        x: f64,
        y: f64,
        distance: f64,
        use_slider: bool,
    ) -> Self {
        Self::new(
            id,
            x,
            y,
            SR04 {
                distance,
                use_slider,
            },
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SR04 {
    pub distance: f64,
    pub use_slider: bool,
}

impl Default for SR04 {
    fn default() -> Self {
        Self {
            distance: 0.5,
            use_slider: false,
        }
    }
}

impl SR04 {
    pub const TYPE_ID: &'static str = "SR04";
    pub fn to_element_kind(&self) -> Kind {
        Kind::Sr04 {
            distance: self.distance,
            use_slider: self.use_slider,
            trigger_high: false,
            echo_high: false,
            echo: crate::digital::Sr04Echo::default(),
        }
    }

    fn get_distance(&self) -> PropValue {
        PropValue::Float(self.distance)
    }
    fn set_distance(&mut self, v: PropValue) -> Result<(), PropError> {
        self.distance = expect_float("Distance", v)?.clamp(MIN_DIST_M, MAX_DIST_M);
        Ok(())
    }

    fn get_slider(&self) -> PropValue {
        PropValue::Bool(self.use_slider)
    }
    fn set_slider(&mut self, v: PropValue) -> Result<(), PropError> {
        self.use_slider = expect_bool("Slider", v)?;
        Ok(())
    }
}

impl Component for SR04 {
    fn type_id(&self) -> &'static str {
        Self::TYPE_ID
    }

    const DESCRIPTION: &'static str =
        "Ultrasonic distance sensor. Volts equal to meters: 1.5 V = 1.5 m.";

    fn props() -> &'static [PropDef<Self>] {
        static PROPS: &[PropDef<SR04>] = &[
            PropDef::float(
                "Distance",
                "Distance",
                "m",
                MIN_DIST_M,
                MAX_DIST_M,
                SR04::get_distance,
                SR04::set_distance,
            ).with_info("Simulated target distance."),
            PropDef::bool("Slider", "Use slider", SR04::get_slider, SR04::set_slider)
            .with_info("Show a slider to set the simulated distance directly, instead of using the \"In\" pin voltage.")
            .with_info("Show a slider to set the simulated distance directly, instead of using the \"In\" pin voltage.")
            .with_info("Show a slider to set the simulated distance directly, instead of using the \"In\" pin voltage."),
        ];
        PROPS
    }

    fn pin_geoms(&self) -> Vec<CompPin> {
        sr04_pins().iter().map(CompPin::from).collect()
    }

    fn body(&self) -> Rect {
        Rect::new(-80.0, -32.0, 168.0, 72.0)
    }
}

impl crate::canvas::Scene {
    pub fn add_sr04(&mut self, x: f64, y: f64) -> String {
        let id = self.alloc_unique_id("SR04");
        self.items
            .push(crate::canvas::Item::new(&id, x, y, SR04::default()));
        id
    }

    pub fn set_sr04_distance(&mut self, uid: &str, dist: f64) -> bool {
        if let Some(item) = self.item_by_id_mut(uid) {
            if let crate::components::Part::SR04(p) = &mut item.kind {
                p.distance = dist.clamp(0.02, 4.0);
                return true;
            }
        }
        false
    }
}

impl Stampable for SR04 {
    fn stamp(&self, _matrix: &mut CircMatrix, _pin_nodes: &[usize], _dt: f64) {}
}

use crate::canvas::draw::{Align, Draw, PaintCtx};
use crate::theme::{COMPONENT_BORDER_WIDTH, COMPONENT_FILL_ALPHA};

impl super::drawable::Drawable for SR04 {
    fn paint(&self, d: &mut dyn Draw, ctx: &PaintCtx) -> bool {
        // Outer PCB Board (168x72: x in [-80, 88], y in [-32, 40])
        d.fill_round_rect(
            -80.0,
            -32.0,
            168.0,
            72.0,
            4.0,
            ctx.pal.body.fade(COMPONENT_FILL_ALPHA),
        );
        d.stroke_round_rect(
            -80.0,
            -32.0,
            168.0,
            72.0,
            4.0,
            ctx.pal.border,
            COMPONENT_BORDER_WIDTH,
        );

        // PCB corner mounting holes (top-left reserved for the -inpin label)
        for (mx, my) in [(82.0, -26.0), (-74.0, 34.0), (82.0, 34.0)] {
            d.fill_circle(mx, my, 2.1, ctx.pal.border.fade(0.14));
            d.stroke_circle(mx, my, 2.1, ctx.pal.border.fade(0.55), 0.7);
        }
        d.text(
            -76.5,
            -26.4,
            "IN",
            4.8,
            ctx.pal.border.fade(0.65),
            Align::TopLeft,
        );

        // Header Title & classic horizontal 4 MHz crystal silhouette
        d.text_bold(4.0, -24.0, "HC-SR04", 7.5, ctx.pal.border, Align::Center);
        d.fill_round_rect(-7.5, -15.5, 23.0, 6.4, 3.2, ctx.pal.border.fade(0.10));
        d.stroke_round_rect(-7.5, -15.5, 23.0, 6.4, 3.2, ctx.pal.border.fade(0.45), 0.7);

        // Recessed Distance Readout (reflects active In-pin distance when running without slider)
        let reading_text = ctx
            .canvas
            .readings()
            .get(ctx.item_id)
            .map(|r| r.text.as_str())
            .filter(|s| !s.is_empty());
        let fallback;
        let dist_str = match reading_text {
            Some(t) => t,
            None => {
                fallback = format!("{:.1} cm", self.distance * 100.0);
                &fallback
            }
        };
        d.fill_round_rect(-17.0, -5.0, 42.0, 15.0, 2.5, ctx.pal.border.fade(0.07));
        d.stroke_round_rect(-17.0, -5.0, 42.0, 15.0, 2.5, ctx.pal.border.fade(0.32), 0.7);
        d.text_bold(4.0, 2.6, dist_str, 8.2, ctx.pal.border, Align::Center);

        // Twin ultrasonic transducer barrels (T & R) with metallic mesh grille
        let cy = 3.5;
        let r_outer = 20.5;
        let r_inner = 17.0;
        let mesh_col = ctx.pal.border.fade(0.16);
        for (cx, lbl) in [(-44.0, "T"), (52.0, "R")] {
            d.fill_circle(cx, cy, r_outer, ctx.pal.body.fade(0.85));
            d.stroke_circle(
                cx,
                cy,
                r_outer,
                ctx.pal.border,
                COMPONENT_BORDER_WIDTH * 1.1,
            );
            d.stroke_circle(cx, cy, r_inner, ctx.pal.border.fade(0.45), 0.75);

            // Acoustic mesh cross-hatch lines clipped mathematically to r_inner
            for offset in [-10.0_f64, -5.0, 0.0, 5.0, 10.0] {
                let half = (r_inner * r_inner - offset * offset).max(0.0).sqrt();
                d.line(
                    cx - half,
                    cy + offset,
                    cx + half,
                    cy + offset,
                    mesh_col,
                    0.55,
                );
                d.line(
                    cx + offset,
                    cy - half,
                    cx + offset,
                    cy + half,
                    mesh_col,
                    0.55,
                );
            }

            // Center acoustic cone cap + T/R badge
            d.fill_circle(cx, cy, 6.8, ctx.pal.body.fade(0.92));
            d.stroke_circle(cx, cy, 6.8, ctx.pal.border.fade(0.45), 0.75);
            d.text_bold(cx, cy, lbl, 9.0, ctx.pal.border, Align::Center);
        }

        // Interactive Distance Adjustment Slider (or clean bottom pin silkscreen when hidden)
        if self.use_slider {
            let track_x = -34.0;
            let track_w = 76.0;
            let frac = ((self.distance - 0.02) / 3.98).clamp(0.0, 1.0);
            let hx = track_x + frac * track_w;

            // Recessed track + active fill
            d.fill_round_rect(track_x, 29.5, track_w, 3.0, 1.5, ctx.pal.border.fade(0.22));
            if frac > 0.01 {
                d.fill_round_rect(
                    track_x,
                    29.5,
                    (hx - track_x).max(3.0),
                    3.0,
                    1.5,
                    ctx.pal.pin_open_high.fade(0.75),
                );
            }

            // Crisp ringed slider handle
            d.fill_circle(hx, 31.0, 3.8, ctx.pal.body);
            d.stroke_circle(hx, 31.0, 3.8, ctx.pal.border, 0.95);
            d.fill_circle(hx, 31.0, 1.7, ctx.pal.pin_open_high);
        } else {
            let pin_lbl_col = ctx.pal.border.fade(0.6);
            for (px, lbl) in [(-8.0, "V"), (0.0, "T"), (8.0, "E"), (16.0, "G")] {
                d.text(px, 34.5, lbl, 4.8, pin_lbl_col, Align::Center);
            }
        }

        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_sr04() {
        let s = SR04::default();
        assert_eq!(s.type_id(), "SR04");
        assert_eq!(s.distance, 0.5);
        assert!(!s.use_slider);
        assert_eq!(s.pin_geoms().len(), 5);
    }
}

const SR04_PINS: [PinGeom; 5] = [
    PinGeom {
        suffix: "-inpin",
        x: -88.0,
        y: -24.0,
        angle: 180,
        length: 8.0,
        direction: Some(PinDirection::In),
    },
    PinGeom {
        suffix: "-vccpin",
        x: -8.0,
        y: 48.0,
        angle: 270,
        length: 8.0,
        direction: None,
    },
    PinGeom {
        suffix: "-trigpin",
        x: 0.0,
        y: 48.0,
        angle: 270,
        length: 8.0,
        direction: None,
    },
    PinGeom {
        suffix: "-outpin",
        x: 8.0,
        y: 48.0,
        angle: 270,
        length: 8.0,
        direction: None,
    },
    PinGeom {
        suffix: "-gndpin",
        x: 16.0,
        y: 48.0,
        angle: 270,
        length: 8.0,
        direction: None,
    },
];

fn sr04_pins() -> &'static [PinGeom] {
    &SR04_PINS
}
