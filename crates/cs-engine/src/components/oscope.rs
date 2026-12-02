//! 4-channel oscilloscope instrument.

use super::component;
use super::drawable::{
    Drawable, paint_oscope, plot_basic_from_chassis, plot_layout, plot_resize_spec,
};
use super::props::{
    PropDef, PropError, PropValue, expect_bool, expect_float, expect_int, expect_string,
};
use super::{CompPin, Component, PropGroup, ResizeSpec, Stampable};
use crate::canvas::PinDirection;
use crate::canvas::PinGeom;
use crate::canvas::Rect;
use crate::canvas::draw::{Draw, PaintCtx};
use crate::elements::Kind;
use crate::instruments;
use crate::matrix::CircMatrix;

const MIN_IMPED_OHMS: f64 = 1e3;
const MAX_IMPED_OHMS: f64 = 1e12;
const MIN_TEST_TIME_S: f64 = 0.0;
const MAX_TEST_TIME_S: f64 = 1e6;

/// 4-channel oscilloscope instrument.
#[derive(Clone, Debug, PartialEq)]
pub struct Oscope {
    pub basic_x: i32,
    pub basic_y: i32,
    pub buffer_size: i32,
    pub connect_gnd: bool,
    pub input_imped: f64,
    pub test_time: f64,
    pub do_test: bool,
    pub tunnel1: String,
    pub tunnel2: String,
    pub tunnel3: String,
    pub tunnel4: String,
}

impl crate::canvas::Item {
    pub fn oscope(id: impl Into<String>, x: f64, y: f64, connect_gnd: bool) -> Self {
        let mut scope = Oscope::default();
        scope.connect_gnd = connect_gnd;
        Self::new(id, x, y, scope)
    }
}

impl Default for Oscope {
    fn default() -> Self {
        Self {
            basic_x: 135,
            basic_y: 135,
            buffer_size: 600000,
            connect_gnd: true,
            input_imped: 10.0,
            test_time: 0.0,
            do_test: false,
            tunnel1: String::new(),
            tunnel2: String::new(),
            tunnel3: String::new(),
            tunnel4: String::new(),
        }
    }
}

impl Oscope {
    pub const TYPE_ID: &'static str = "Oscope";
    pub fn ch_tunnels(&self) -> Vec<String> {
        vec![
            self.tunnel1.clone(),
            self.tunnel2.clone(),
            self.tunnel3.clone(),
            self.tunnel4.clone(),
        ]
    }

    pub fn to_element_kind(&self) -> Kind {
        Kind::Oscope {
            connect_gnd: self.connect_gnd,
            input_imped: self.input_imped,
            buffer_size: self.buffer_size.clamp(100, 10_000_000) as usize,
            tunnels: [
                self.tunnel1.clone(),
                self.tunnel2.clone(),
                self.tunnel3.clone(),
                self.tunnel4.clone(),
            ],
        }
    }

    fn get_basic_x(&self) -> PropValue {
        PropValue::Int(self.basic_x as i64)
    }
    fn set_basic_x(&mut self, v: PropValue) -> Result<(), PropError> {
        self.basic_x = expect_int("Basic_X", v)?.clamp(10, 10000) as i32;
        Ok(())
    }

    fn get_basic_y(&self) -> PropValue {
        PropValue::Int(self.basic_y as i64)
    }
    fn set_basic_y(&mut self, v: PropValue) -> Result<(), PropError> {
        self.basic_y = expect_int("Basic_Y", v)?.clamp(10, 10000) as i32;
        Ok(())
    }

    fn get_buffer_size(&self) -> PropValue {
        PropValue::Int(self.buffer_size as i64)
    }
    fn set_buffer_size(&mut self, v: PropValue) -> Result<(), PropError> {
        self.buffer_size = expect_int("BufferSize", v)?.clamp(100, 10_000_000) as i32;
        Ok(())
    }

    fn get_connect_gnd(&self) -> PropValue {
        PropValue::Bool(self.connect_gnd)
    }
    fn set_connect_gnd(&mut self, v: PropValue) -> Result<(), PropError> {
        self.connect_gnd = expect_bool("connectGnd", v)?;
        Ok(())
    }

    fn get_input_imped(&self) -> PropValue {
        PropValue::Float(self.input_imped * 1e6)
    }
    fn set_input_imped(&mut self, v: PropValue) -> Result<(), PropError> {
        let ohms = expect_float("InputImped", v)?.clamp(MIN_IMPED_OHMS, MAX_IMPED_OHMS);
        self.input_imped = ohms / 1e6;
        Ok(())
    }

    fn get_test_time(&self) -> PropValue {
        PropValue::Float(self.test_time)
    }
    fn set_test_time(&mut self, v: PropValue) -> Result<(), PropError> {
        self.test_time = expect_float("TestTime", v)?.clamp(MIN_TEST_TIME_S, MAX_TEST_TIME_S);
        Ok(())
    }

    fn get_do_test(&self) -> PropValue {
        PropValue::Bool(self.do_test)
    }
    fn set_do_test(&mut self, v: PropValue) -> Result<(), PropError> {
        self.do_test = expect_bool("DoTest", v)?;
        Ok(())
    }

    fn get_tunnel1(&self) -> PropValue {
        PropValue::String(self.tunnel1.clone())
    }
    fn set_tunnel1(&mut self, v: PropValue) -> Result<(), PropError> {
        self.tunnel1 = expect_string("Tunnel1", v)?;
        Ok(())
    }

    fn get_tunnel2(&self) -> PropValue {
        PropValue::String(self.tunnel2.clone())
    }
    fn set_tunnel2(&mut self, v: PropValue) -> Result<(), PropError> {
        self.tunnel2 = expect_string("Tunnel2", v)?;
        Ok(())
    }

    fn get_tunnel3(&self) -> PropValue {
        PropValue::String(self.tunnel3.clone())
    }
    fn set_tunnel3(&mut self, v: PropValue) -> Result<(), PropError> {
        self.tunnel3 = expect_string("Tunnel3", v)?;
        Ok(())
    }

    fn get_tunnel4(&self) -> PropValue {
        PropValue::String(self.tunnel4.clone())
    }
    fn set_tunnel4(&mut self, v: PropValue) -> Result<(), PropError> {
        self.tunnel4 = expect_string("Tunnel4", v)?;
        Ok(())
    }
}

impl Component for Oscope {
    fn type_id(&self) -> &'static str {
        Self::TYPE_ID
    }

    const DESCRIPTION: &'static str = "Oscilloscope instrument.";

    fn props() -> &'static [PropDef<Self>] {
        const BASIC_X: PropDef<Oscope> = {
            let mut p = PropDef::int(
                "Basic_X",
                "Screen Width",
                10,
                10000,
                Oscope::get_basic_x,
                Oscope::set_basic_x,
            )
            .with_info("Width of the on-canvas display screen.");
            p.structural = true;
            p
        };
        const BASIC_Y: PropDef<Oscope> = {
            let mut p = PropDef::int(
                "Basic_Y",
                "Screen Height",
                10,
                10000,
                Oscope::get_basic_y,
                Oscope::set_basic_y,
            )
            .with_info("Height of the on-canvas display screen.");
            p.structural = true;
            p
        };
        const TEST_TIME: PropDef<Oscope> = {
            let mut p = PropDef::float(
                "TestTime",
                "Test Time",
                "s",
                MIN_TEST_TIME_S,
                MAX_TEST_TIME_S,
                Oscope::get_test_time,
                Oscope::set_test_time,
            )
            .with_info("Automated test acquisition window duration.");
            p.show_by_default = false;
            p
        };
        const DO_TEST: PropDef<Oscope> = {
            let mut p = PropDef::bool(
                "DoTest",
                "Do Test",
                Oscope::get_do_test,
                Oscope::set_do_test,
            )
            .with_info("Perform automated test verification.");
            p.show_by_default = false;
            p
        };

        const CONNECT_GND: PropDef<Oscope> = {
            let mut p = PropDef::bool(
                "connectGnd",
                "Connect to ground",
                Oscope::get_connect_gnd,
                Oscope::set_connect_gnd,
            )
            .with_info(
                "If yes, reference channels to ground internally and hide the GND pin.\nAny wire already connected to GND will be deleted.",
            );
            p.structural = true;
            p
        };

        static PROPS: &[PropDef<Oscope>] = &[
            BASIC_X,
            BASIC_Y,
            PropDef::int(
                "BufferSize",
                "Buffer Size",
                100,
                10_000_000,
                Oscope::get_buffer_size,
                Oscope::set_buffer_size,
            ).with_info("Sample buffer depth in points."),
            CONNECT_GND,
            PropDef::float(
                "InputImped",
                "Impedance",
                "Ω",
                MIN_IMPED_OHMS,
                MAX_IMPED_OHMS,
                Oscope::get_input_imped,
                Oscope::set_input_imped,
            ).with_info("Input impedance of each channel pin."),
            TEST_TIME,
            DO_TEST,
            PropDef::string(
                "Tunnel1",
                "Channel 1",
                Oscope::get_tunnel1,
                Oscope::set_tunnel1,
            ).with_info("Name of the tunnel to connect to Channel 1 wirelessly. Leave empty to use direct probe pin."),
            PropDef::string(
                "Tunnel2",
                "Channel 2",
                Oscope::get_tunnel2,
                Oscope::set_tunnel2,
            ).with_info("Name of the tunnel to connect to Channel 2 wirelessly. Leave empty to use direct probe pin."),
            PropDef::string(
                "Tunnel3",
                "Channel 3",
                Oscope::get_tunnel3,
                Oscope::set_tunnel3,
            ).with_info("Name of the tunnel to connect to Channel 3 wirelessly. Leave empty to use direct probe pin."),
            PropDef::string(
                "Tunnel4",
                "Channel 4",
                Oscope::get_tunnel4,
                Oscope::set_tunnel4,
            ).with_info("Name of the tunnel to connect to Channel 4 wirelessly. Leave empty to use direct probe pin."),
        ];
        PROPS
    }

    fn pin_geoms(&self) -> Vec<CompPin> {
        let pins = if self.connect_gnd {
            &OSCOPE_PINS[..4]
        } else {
            &OSCOPE_PINS[..]
        };
        pins.iter().map(CompPin::from).collect()
    }

    fn body(&self) -> Rect {
        plot_layout(self.basic_x, self.basic_y).chassis
    }

    fn resize_spec(&self) -> Option<ResizeSpec> {
        Some(plot_resize_spec(self.basic_x, self.basic_y))
    }

    fn apply_resize(&mut self, w: f64, h: f64) -> bool {
        let (nx, ny) = plot_basic_from_chassis(w, h);
        if self.basic_x == nx && self.basic_y == ny {
            return false;
        }
        self.basic_x = nx;
        self.basic_y = ny;
        true
    }

    fn prop_groups(&self) -> Vec<PropGroup> {
        super::group_rows_by(
            self.prop_rows(),
            &[
                (
                    "Main",
                    &[
                        "Basic_X",
                        "Basic_Y",
                        "BufferSize",
                        "connectGnd",
                        "InputImped",
                    ],
                ),
                ("Tunnels", &["Tunnel1", "Tunnel2", "Tunnel3", "Tunnel4"]),
            ],
        )
    }
}

impl Stampable for Oscope {
    fn stamp(&self, matrix: &mut CircMatrix, pin_nodes: &[usize], _dt: f64) {
        let admit = instruments::plot_input_admit(self.input_imped);
        let n = matrix.n();
        if self.connect_gnd {
            for i in 0..4 {
                if let Some(a) = component::pin_node(pin_nodes, i, n) {
                    matrix.add_matrix(a, a, admit);
                }
            }
        } else if let Some(b) = component::pin_node(pin_nodes, 4, n) {
            for i in 0..4 {
                if let Some(a) = component::pin_node(pin_nodes, i, n)
                    && a != b
                {
                    matrix.add_matrix(a, a, admit);
                    matrix.add_matrix(b, b, admit);
                    matrix.add_matrix(a, b, -admit);
                    matrix.add_matrix(b, a, -admit);
                }
            }
        }
    }
}

impl Drawable for Oscope {
    fn paint(&self, d: &mut dyn Draw, ctx: &PaintCtx) -> bool {
        let tunnels = [
            self.tunnel1.as_str(),
            self.tunnel2.as_str(),
            self.tunnel3.as_str(),
            self.tunnel4.as_str(),
        ];
        let freq_owned: Vec<String> = ctx
            .canvas
            .readings()
            .get(ctx.item_id)
            .map(|r| r.text.split(';').map(str::to_string).collect())
            .unwrap_or_default();
        let freqs: Vec<&str> = freq_owned.iter().map(String::as_str).collect();
        let live = ctx.canvas.live_scope_traces(ctx.item_id);
        paint_oscope(
            d,
            ctx.pal,
            self.basic_x,
            self.basic_y,
            &tunnels,
            &freqs,
            live.as_ref(),
            &ctx.canvas.scope_volt_div(),
            &ctx.canvas.scope_volt_pos(),
            ctx.canvas.scope_tracks(),
            &ctx.canvas.scope_hidden(),
            !self.connect_gnd,
            ctx.scale,
        );
        true
    }
}

impl crate::canvas::Scene {
    pub fn add_oscope(&mut self, x: f64, y: f64) -> String {
        let id = self.alloc_unique_id("Oscope");
        self.items
            .push(crate::canvas::Item::new(&id, x, y, Oscope::default()));
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_oscope() {
        let mut osc = Oscope::default();
        assert_eq!(osc.type_id(), "Oscope");
        assert!(osc.connect_gnd);
        assert_eq!(osc.pin_geoms().len(), 4);
        assert!(osc.pin_geoms().iter().all(|p| p.suffix != "-PinG"));
        let ch = osc.set_prop("connectGnd", PropValue::Bool(false)).unwrap();
        assert!(ch.structural);
        assert_eq!(osc.pin_geoms().len(), 5);
        assert!(osc.pin_geoms().iter().any(|p| p.suffix == "-PinG"));
        assert_eq!(osc.input_imped, 10.0);
        assert_eq!(osc.buffer_size, 600000);
    }

    #[test]
    fn oscope_element_kind() {
        let osc = Oscope::default();
        match osc.to_element_kind() {
            Kind::Oscope {
                connect_gnd,
                input_imped,
                buffer_size,
                tunnels,
            } => {
                assert!(connect_gnd);
                assert_eq!(input_imped, 10.0);
                assert_eq!(buffer_size, 600000);
                assert_eq!(tunnels.len(), 4);
            }
            other => panic!("expected Kind::Oscope, got {other:?}"),
        }
    }

    #[test]
    fn oscope_basic_xy_resizes_body_and_hides_test_tab() {
        let mut osc = Oscope::default();
        assert_eq!(osc.body(), Rect::new(-80.0, -72.0, 213.0, 144.0));

        let ch_x = osc.set_prop("Basic_X", PropValue::Int(235)).unwrap();
        let ch_y = osc.set_prop("Basic_Y", PropValue::Int(235)).unwrap();
        assert!(ch_x.structural);
        assert!(ch_y.structural);
        assert_eq!(osc.body(), Rect::new(-80.0, -122.0, 313.0, 244.0));

        let groups = osc.prop_groups();
        let names: Vec<&str> = groups.iter().map(|g| g.name).collect();
        assert_eq!(names, vec!["Main", "Tunnels"]);
        assert!(
            groups
                .iter()
                .flat_map(|g| g.rows.iter())
                .all(|r| r.name != "TestTime" && r.name != "DoTest")
        );
        osc.set_prop("TestTime", PropValue::Float(1.5)).unwrap();
        osc.set_prop("DoTest", PropValue::Bool(true)).unwrap();
        assert_eq!(osc.get_prop("TestTime"), Some(PropValue::Float(1.5)));
        assert_eq!(osc.get_prop("DoTest"), Some(PropValue::Bool(true)));
    }

    #[test]
    fn oscope_stampable_uses_gnd_pin_reference_without_shunting_ping() {
        let mut osc = Oscope::default();
        osc.input_imped = 0.01; // 10 kΩ -> 1e-4 S

        // connect_gnd = false: Pin0 on node 0, PinG on node 1, others unwired
        osc.connect_gnd = false;
        let mut m = CircMatrix::new(2);
        m.analyze(&[vec![1], vec![0]]);
        osc.stamp(&mut m, &[0, usize::MAX, usize::MAX, usize::MAX, 1], 1e-6);
        m.add_matrix(0, 0, 1e6);
        m.add_coef(0, 10.0 * 1e6);
        m.add_matrix(1, 1, 1e-4); // 10 kΩ to 0 V
        let mut v = vec![0.0; 2];
        assert!(m.solve(&mut v));
        // Equal 10 kΩ divider between node 0 (10 V) and 0 V through node 1 -> V(1) = 5 V
        assert!((v[0] - 10.0).abs() < 1e-3);
        assert!((v[1] - 5.0).abs() < 1e-3, "got v[1]={}", v[1]);

        // connect_gnd = true: Pin0 shunts to internal 0 V ground
        osc.connect_gnd = true;
        let mut m2 = CircMatrix::new(1);
        m2.analyze(&[vec![]]);
        osc.stamp(&mut m2, &[0, usize::MAX, usize::MAX, usize::MAX], 1e-6);
        m2.add_coef(0, 1e-3); // 1 mA into 10 kΩ -> 10 V
        let mut v2 = vec![0.0];
        assert!(m2.solve(&mut v2));
        assert!((v2[0] - 10.0).abs() < 1e-3, "got v2[0]={}", v2[0]);
    }
}

const OSCOPE_PINS: [PinGeom; 5] = [
    PinGeom {
        suffix: "-Pin0",
        x: -88.0,
        y: -48.0,
        angle: 180,
        length: 8.0,
        direction: Some(PinDirection::In),
    },
    PinGeom {
        suffix: "-Pin1",
        x: -88.0,
        y: -16.0,
        angle: 180,
        length: 8.0,
        direction: Some(PinDirection::In),
    },
    PinGeom {
        suffix: "-Pin2",
        x: -88.0,
        y: 16.0,
        angle: 180,
        length: 8.0,
        direction: Some(PinDirection::In),
    },
    PinGeom {
        suffix: "-Pin3",
        x: -88.0,
        y: 48.0,
        angle: 180,
        length: 8.0,
        direction: Some(PinDirection::In),
    },
    PinGeom {
        suffix: "-PinG",
        x: -88.0,
        y: 64.0,
        angle: 180,
        length: 8.0,
        direction: None,
    },
];
