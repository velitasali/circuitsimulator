//! Shift register with parallel outputs (74164 / 74595).

use super::drawable::Drawable;
use super::props::{PropDef, PropError, PropValue, expect_bool, expect_int};
use super::{CompPin, Component, Stampable};
use crate::canvas::Pin;
use crate::canvas::PinDirection;
use crate::canvas::Point;
use crate::canvas::Rect;
use crate::canvas::draw::{Align, Draw, PaintCtx};
use crate::digital::ShiftRegState;
use crate::elements::Kind;
use crate::matrix::CircMatrix;
use crate::theme::{COMPONENT_BORDER_WIDTH, COMPONENT_FILL_ALPHA};

const MIN_BITS: usize = 1;
const MAX_BITS: usize = 32;

/// Shift register with parallel outputs (optional parallel load and bidirectional shifting).
#[derive(Clone, Debug, PartialEq)]
pub struct ShiftReg {
    pub bits: usize,
    pub parallel_input: bool,
    pub bidirectional: bool,
}

impl crate::canvas::Item {
    pub fn shift_reg(id: impl Into<String>, x: f64, y: f64, bits: usize) -> Self {
        Self::new(
            id,
            x,
            y,
            ShiftReg {
                bits,
                ..ShiftReg::default()
            },
        )
    }
}

impl Default for ShiftReg {
    fn default() -> Self {
        Self {
            bits: 8,
            parallel_input: false,
            bidirectional: false,
        }
    }
}

impl ShiftReg {
    pub const TYPE_ID: &'static str = "ShiftReg";
    pub fn to_element_kind(&self) -> Kind {
        Kind::ShiftReg(ShiftRegState::new_configured(
            "",
            self.bits,
            self.parallel_input,
            self.bidirectional,
        ))
    }

    fn get_bits(&self) -> PropValue {
        PropValue::Int(self.bits as i64)
    }
    fn set_bits(&mut self, v: PropValue) -> Result<(), PropError> {
        self.bits = expect_int("Bits", v)?.clamp(MIN_BITS as i64, MAX_BITS as i64) as usize;
        Ok(())
    }

    fn get_parallel_input(&self) -> PropValue {
        PropValue::Bool(self.parallel_input)
    }
    fn set_parallel_input(&mut self, v: PropValue) -> Result<(), PropError> {
        self.parallel_input = expect_bool("ParallelInput", v)?;
        Ok(())
    }

    fn get_bidirectional(&self) -> PropValue {
        PropValue::Bool(self.bidirectional)
    }
    fn set_bidirectional(&mut self, v: PropValue) -> Result<(), PropError> {
        self.bidirectional = expect_bool("Bidirectional", v)?;
        Ok(())
    }
}

impl Component for ShiftReg {
    fn type_id(&self) -> &'static str {
        Self::TYPE_ID
    }

    const DESCRIPTION: &'static str = "Shift register with parallel outputs.";

    fn props() -> &'static [PropDef<Self>] {
        const BITS: PropDef<ShiftReg> = {
            let mut p = PropDef::int(
                "Bits",
                "Bits",
                MIN_BITS as i64,
                MAX_BITS as i64,
                ShiftReg::get_bits,
                ShiftReg::set_bits,
            )
            .with_info("Register width in bits.");
            p.structural = true;
            p
        };
        const PARALLEL_INPUT: PropDef<ShiftReg> = {
            let mut p = PropDef::bool(
                "ParallelInput",
                "Parallel Input",
                ShiftReg::get_parallel_input,
                ShiftReg::set_parallel_input,
            )
            .with_info("Exposes parallel load (in4) and parallel data input pins (in10..).");
            p.structural = true;
            p
        };
        const BIDIRECTIONAL: PropDef<ShiftReg> = {
            let mut p = PropDef::bool(
                "Bidirectional",
                "Bidirectional",
                ShiftReg::get_bidirectional,
                ShiftReg::set_bidirectional,
            )
            .with_info("Exposes shift-left serial input (in5) and direction select (in6) pins.");
            p.structural = true;
            p
        };
        static PROPS: &[PropDef<ShiftReg>] = &[BITS, PARALLEL_INPUT, BIDIRECTIONAL];
        PROPS
    }

    fn pin_geoms(&self) -> Vec<CompPin> {
        shift_reg_pins("", self.bits, self.parallel_input, self.bidirectional)
            .into_iter()
            .map(CompPin::from)
            .collect()
    }

    fn body(&self) -> Rect {
        let h = (self.bits as f64 * 8.0 + 8.0).max(72.0);
        Rect::new(-16.0, -h / 2.0, 32.0, h)
    }
}

impl Stampable for ShiftReg {
    fn stamp(&self, _matrix: &mut CircMatrix, _pin_nodes: &[usize], _dt: f64) {}
}

impl Drawable for ShiftReg {
    fn paint(&self, d: &mut dyn Draw, ctx: &PaintCtx) -> bool {
        let r = self.body();
        d.fill_round_rect(
            r.x,
            r.y,
            r.w,
            r.h,
            2.0,
            ctx.pal.body.fade(COMPONENT_FILL_ALPHA),
        );
        d.stroke_round_rect(
            r.x,
            r.y,
            r.w,
            r.h,
            2.0,
            ctx.pal.border,
            COMPONENT_BORDER_WIDTH,
        );

        let lbl_col = ctx.pal.border.fade(0.8);

        // Top active-low OE inversion bubble and overlined OE label
        let top_y = r.y;
        d.fill_circle(0.0, top_y, 1.6, ctx.pal.body);
        d.stroke_circle(0.0, top_y, 1.6, ctx.pal.border, 0.85);
        d.line(-3.0, top_y + 3.2, 3.0, top_y + 3.2, lbl_col, 0.55);
        d.text(0.0, top_y + 6.4, "OE", 4.6, lbl_col, Align::Center);

        // Left control pin markings (DI, clock edge triangle, overlined Rst)
        if !self.parallel_input {
            d.text(-13.8, -10.3, "DI", 4.6, lbl_col, Align::TopLeft);
            d.stroke_poly(
                &[[-16.0, -2.4], [-12.6, 0.0], [-16.0, 2.4]],
                ctx.pal.border,
                0.85,
                false,
            );
            d.line(-13.8, 5.2, -11.0, 5.2, lbl_col, 0.55);
            d.text(-13.8, 5.8, "R", 4.6, lbl_col, Align::TopLeft);
        }

        // Right output bit indices
        let b = self.bits.max(1);
        let y0 = -(b as f64 * 4.0) + 4.0;
        for i in 0..b {
            let py = y0 + i as f64 * 8.0;
            let idx = i.to_string();
            d.text(13.8, py - 2.6, &idx, 4.4, lbl_col, Align::Right);
        }

        // Rotated chip title centered cleanly below OE and between the side pin labels
        d.push(0.0, 4.0, -90.0, 1.0, 1.0);
        d.text_bold(0.0, 0.0, "SHIFT REG", 5.2, ctx.pal.border, Align::Center);
        d.pop();

        true
    }
}

impl crate::canvas::Scene {
    pub fn add_shift_reg(&mut self, x: f64, y: f64) -> String {
        let id = self.alloc_unique_id("ShiftReg");
        self.items
            .push(crate::canvas::Item::new(&id, x, y, ShiftReg::default()));
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_shift_reg() {
        let s = ShiftReg::default();
        assert_eq!(s.type_id(), "ShiftReg");
        assert_eq!(s.bits, 8);
        // DI, clk, rst, oe + 8 outputs = 12 pins
        assert_eq!(s.pin_geoms().len(), 12);
        assert_eq!(s.body(), Rect::new(-16.0, -36.0, 32.0, 72.0));
    }

    #[test]
    fn change_bits() {
        let mut s = ShiftReg::default();
        s.set_prop("Bits", PropValue::Int(16)).unwrap();
        assert_eq!(s.bits, 16);
        // 4 control + 16 outputs = 20 pins
        assert_eq!(s.pin_geoms().len(), 20);
    }
}

fn shift_reg_pins(id: &str, bits: usize, parallel_in: bool, bidirectional: bool) -> Vec<Pin> {
    let b = bits.max(1);
    let mut pins = Vec::with_capacity(b * 2 + 7);
    // Left DI pos 3
    pins.push(Pin {
        direction: Some(PinDirection::In),
        id: format!("{id}-in0"),
        item_id: id.to_string(),
        local: Point::new(-24.0, -8.0),
        angle: 180,
        length: 8.0,
        is_bus: false,
        label: "DI".into(),
        unused: false,
    });
    // Left Clock pos 5
    pins.push(Pin {
        direction: Some(PinDirection::In),
        id: format!("{id}-in1"),
        item_id: id.to_string(),
        local: Point::new(-24.0, 0.0),
        angle: 180,
        length: 8.0,
        is_bus: false,
        label: ">".into(),
        unused: false,
    });
    // Left Reset pos 7 (active low)
    pins.push(Pin {
        direction: Some(PinDirection::In),
        id: format!("{id}-in2"),
        item_id: id.to_string(),
        local: Point::new(-24.0, 8.0),
        angle: 180,
        length: 8.0,
        is_bus: false,
        label: "Rst".into(),
        unused: false,
    });
    // Top OE pin (active low): anchored dynamically to the chip's top edge
    // so the stem always meets the top border with zero interior protrusion.
    let body_h = (b as f64 * 8.0 + 8.0).max(72.0);
    let top_y = -body_h * 0.5;
    pins.push(Pin {
        direction: Some(PinDirection::In),
        id: format!("{id}-in3"),
        item_id: id.to_string(),
        local: Point::new(0.0, top_y - 8.0),
        angle: 90,
        length: 8.0,
        is_bus: false,
        label: "OE".into(),
        unused: false,
    });
    if parallel_in {
        pins.push(Pin {
            direction: Some(PinDirection::In),
            id: format!("{id}-in4"),
            item_id: id.to_string(),
            local: Point::new(-24.0, 16.0),
            angle: 180,
            length: 8.0,
            is_bus: false,
            label: "LD".into(),
            unused: false,
        });
        let y0 = -((b as f64) * 4.0) + 4.0;
        for i in 0..b {
            pins.push(Pin {
                direction: Some(PinDirection::In),
                id: format!("{id}-in{}", 10 + i),
                item_id: id.to_string(),
                local: Point::new(-24.0, y0 + (i as f64) * 8.0),
                angle: 180,
                length: 8.0,
                is_bus: false,
                label: format!("D{i}"),
                unused: false,
            });
        }
    }
    if bidirectional {
        pins.push(Pin {
            direction: Some(PinDirection::In),
            id: format!("{id}-in5"),
            item_id: id.to_string(),
            local: Point::new(-24.0, 24.0),
            angle: 180,
            length: 8.0,
            is_bus: false,
            label: "DSL".into(),
            unused: false,
        });
        pins.push(Pin {
            direction: Some(PinDirection::In),
            id: format!("{id}-in6"),
            item_id: id.to_string(),
            local: Point::new(-24.0, 32.0),
            angle: 180,
            length: 8.0,
            is_bus: false,
            label: "Dir".into(),
            unused: false,
        });
    }
    // Right outputs: Q0..Q(b-1)
    let y0 = -((b as f64) * 4.0) + 4.0;
    for i in 0..b {
        pins.push(Pin {
            direction: Some(PinDirection::Out),
            id: format!("{id}-out{i}"),
            item_id: id.to_string(),
            local: Point::new(24.0, y0 + (i as f64) * 8.0),
            angle: 0,
            length: 8.0,
            is_bus: false,
            label: format!("{i}"),
            unused: false,
        });
    }
    pins
}
