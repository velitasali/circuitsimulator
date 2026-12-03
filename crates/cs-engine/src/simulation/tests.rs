//! Circuit simulation unit and integration test suite.

use super::*;
use crate::digital::{BcdToDecState, CounterState, DacState, FunctionState, PinMode};
use crate::elements::pins::seven_segment_die_count;
use crate::elements::{Comp, Kind, LedState};
use crate::subcircuit::SubcSearch;

fn approx(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-6, "{a} != {b}");
}

#[test]
fn re_solve_without_nodes_keeps_circuit_time() {
    let mut c = Circuit::new();
    c.add_resistor("R", 100.0);
    c.solve().unwrap();
    assert!(c.nodes.is_empty());
    c.circ_time = 50_000;
    c.sim_started = true;
    if let Kind::Resistor { resistance } = &mut c.comp_mut("R").unwrap().kind {
        *resistance = 200.0;
    }
    c.re_solve().unwrap();
    assert_eq!(c.circ_time, 50_000);
    assert!(c.sim_started);
    match &c.comp_mut("R").unwrap().kind {
        Kind::Resistor { resistance } => assert!((*resistance - 200.0).abs() < 1e-9),
        other => panic!("expected resistor, got {other:?}"),
    }
}

#[test]
fn fixed_volt_resistor_ground() {
    let mut c = Circuit::new();
    c.add_fixed_volt("Fixed Voltage-1", 5.0)
        .add_resistor("Resistor-2", 1000.0)
        .add_ground("Ground-3")
        .connect("Fixed Voltage-1-outnod", "Resistor-2-lPin")
        .connect("Resistor-2-rPin", "Ground-3-Gnd");
    c.solve().unwrap();
    approx(c.pin_voltage("Fixed Voltage-1-outnod").unwrap(), 5.0);
    approx(c.pin_voltage("Ground-3-Gnd").unwrap(), crate::CERO_DOUB);
    approx(c.resistor_current("Resistor-2").unwrap(), 5.0 / 1000.0);
}

#[test]
fn voltage_divider() {
    let mut c = Circuit::new();
    c.add_fixed_volt("V1", 5.0)
        .add_resistor("R1", 1000.0)
        .add_resistor("R2", 1000.0)
        .add_ground("GND")
        .add_node("Node-5")
        .connect("V1-outnod", "R1-lPin")
        .connect("R1-rPin", "Node-5-0")
        .connect("R2-lPin", "Node-5-1")
        .connect("R2-rPin", "GND-Gnd");
    c.solve().unwrap();
    approx(c.pin_voltage("Node-5-0").unwrap(), 2.5);
    approx(c.resistor_current("R1").unwrap(), 2.5 / 1000.0);
}

#[test]
fn battery_resistor_ground() {
    let mut c = Circuit::new();
    c.add_battery("Battery-1", 5.0, 1e-3)
        .add_resistor("R1", 100.0)
        .add_ground("GND")
        .add_node("Node-4")
        .connect("Battery-1-lPin", "R1-lPin")
        .connect("R1-rPin", "Node-4-0")
        .connect("Battery-1-rPin", "Node-4-1")
        .connect("GND-Gnd", "Node-4-2");
    c.solve().unwrap();
    // + terminal is ~5 V above ground; internal 1 mΩ drops a little.
    let vp = c.pin_voltage("Battery-1-lPin").unwrap();
    let vn = c.pin_voltage("Battery-1-rPin").unwrap();
    approx(vn, crate::CERO_DOUB);
    assert!((vp - 5.0).abs() < 1e-3, "plus terminal {vp}");
    approx(c.resistor_current("R1").unwrap(), vp / 100.0);
}

#[test]
fn series_chain_uses_lu() {
    let mut c = Circuit::new();
    c.add_fixed_volt("V1", 5.0)
        .add_resistor("R1", 1000.0)
        .add_resistor("R2", 1000.0)
        .add_resistor("R3", 1000.0)
        .add_ground("GND")
        .add_node("N1")
        .add_node("N2")
        .connect("V1-outnod", "R1-lPin")
        .connect("R1-rPin", "N1-0")
        .connect("R2-lPin", "N1-1")
        .connect("R2-rPin", "N2-0")
        .connect("R3-lPin", "N2-1")
        .connect("R3-rPin", "GND-Gnd");
    c.solve().unwrap();
    approx(c.pin_voltage("N1-0").unwrap(), 10.0 / 3.0);
    approx(c.pin_voltage("N2-0").unwrap(), 5.0 / 3.0);
    approx(c.pin_voltage("GND-Gnd").unwrap(), crate::CERO_DOUB);
}

#[test]
fn floating_battery_holds_voltage() {
    let mut c = Circuit::new();
    c.add_battery("B1", 5.0, 1e-3)
        .add_resistor("R1", 100.0)
        .connect("B1-lPin", "R1-lPin")
        .connect("B1-rPin", "R1-rPin");
    c.solve().unwrap();
    let vp = c.pin_voltage("B1-lPin").unwrap();
    let vn = c.pin_voltage("B1-rPin").unwrap();
    let g_bat = 1.0 / 1e-3;
    let expected = 5.0 * g_bat / (g_bat + 1.0 / 100.0);
    approx(vp - vn, expected);
}

#[test]
fn floating_charged_capacitor_discharges() {
    let mut c = Circuit::new();
    c.dt = 1e-6;
    c.add_resistor("R1", 100.0).add_capacitor("C1", 10e-6);
    for comp in c.components_mut() {
        if let Kind::Capacitor { volt, .. } = &mut comp.kind {
            *volt = 5.0;
        }
    }
    c.connect("R1-lPin", "C1-lPin")
        .connect("R1-rPin", "C1-rPin");
    c.solve().unwrap();
    let diff = c.pin_voltage("C1-lPin").unwrap() - c.pin_voltage("C1-rPin").unwrap();
    let g_c = 10e-6 / c.dt;
    let ratio = g_c / (g_c + 1.0 / 100.0);
    approx(diff, 5.0 * ratio);

    c.run_ps(1_000_000_000).unwrap();
    let v = c.pin_voltage("C1-lPin").unwrap() - c.pin_voltage("C1-rPin").unwrap();
    let be = 5.0 * ratio.powi(1000);
    approx(v, be);
    let analytic = 5.0 * (-1.0_f64).exp();
    assert!(
        (v - analytic).abs() < 0.01,
        "discharge {v} analytic {analytic}"
    );
}

#[test]
fn floating_stiff_capacitor_led_keeps_reference_and_kcl_currents() {
    // Reproduces fix_me.circ1: 10 mF / 1 µΩ cap charged to 5 V discharging
    // into 100 Ω in parallel with 100 Ω + Yellow LED (2.4 V, 0.6 Ω), no ground.
    let mut c = Circuit::new();
    c.dt = 1e-6;
    c.add_comp(Comp::capacitor_with_esr("C1", 10e-3, 1e-6))
        .add_resistor("R1", 100.0)
        .add_resistor("R2", 100.0)
        .add_led("LED");
    assert!(c.configure_led("LED", 2.4, 0.03, 0.6, false));
    for comp in c.components_mut() {
        if let Kind::Capacitor { volt, .. } = &mut comp.kind {
            *volt = 5.0;
        }
    }
    c.connect("C1-lPin", "R1-lPin")
        .connect("C1-lPin", "R2-lPin")
        .connect("R1-rPin", "LED-lPin")
        .connect("LED-rPin", "C1-rPin")
        .connect("R2-rPin", "C1-rPin");

    c.solve().unwrap();
    for step in 0..20 {
        c.step().unwrap();
        let vl = c.pin_voltage("C1-lPin").unwrap();
        let vr = c.pin_voltage("C1-rPin").unwrap();
        let va = c.pin_voltage("LED-lPin").unwrap();
        assert!(
            vl.abs() < 6.0 && vr.abs() < 6.0 && va.abs() < 6.0,
            "step {step}: floating common-mode voltage drifted: vl={vl}, vr={vr}, va={va}"
        );
        // KCL at Node-1 after update_reactive(): capacitor current leaving lPin
        // must match the sum of currents entering R1 and R2 (~75.8 mA).
        let i_cap = c.current_out_of_pin("C1-lPin").unwrap();
        let i_r1 = c.current_out_of_pin("R1-lPin").unwrap();
        let i_r2 = c.current_out_of_pin("R2-lPin").unwrap();
        assert!(
            (i_cap + i_r1 + i_r2).abs() < 1e-6,
            "step {step}: KCL mismatch: i_cap={i_cap}, i_r1={i_r1}, i_r2={i_r2}"
        );
        assert!(
            (i_cap - 0.0758).abs() < 1e-3,
            "step {step}: expected ~75.8 mA out of C1-lPin, got {i_cap}"
        );
    }

    // Discharge past the 2.4 V LED knee (600 ms) without common-mode drift.
    c.run_ps(600_000_000_000).unwrap();
    let vl = c.pin_voltage("C1-lPin").unwrap();
    let vr = c.pin_voltage("C1-rPin").unwrap();
    assert!(
        vl.abs() < 6.0 && vr.abs() < 6.0,
        "post-knee common-mode drift: vl={vl}, vr={vr}"
    );
    let v_cap = vl - vr;
    assert!(
        v_cap > 2.0 && v_cap < 2.4,
        "capacitor should discharge below 2.4 V knee, got {v_cap}"
    );
    let i_cap = c.current_out_of_pin("C1-lPin").unwrap();
    let i_r2 = c.current_out_of_pin("R2-lPin").unwrap();
    assert!(
        (i_cap + i_r2).abs() < 1e-6,
        "post-knee KCL mismatch: i_cap={i_cap}, i_r2={i_r2}"
    );
}

#[test]
fn inductor_pin_current_matches_series_resistor_during_transient() {
    let mut c = Circuit::new();
    c.dt = 1e-6;
    c.add_fixed_volt("V1", 10.0)
        .add_resistor("R1", 100.0)
        .add_comp(Comp::inductor_with_resistance("L1", 10e-3, 1.0))
        .add_ground("GND")
        .connect("V1-outnod", "R1-lPin")
        .connect("R1-rPin", "L1-lPin")
        .connect("L1-rPin", "GND-Gnd");

    c.solve().unwrap();
    c.step_n(50).unwrap();
    let i_res = c.current_out_of_pin("R1-rPin").unwrap();
    let i_ind = -c.current_out_of_pin("L1-lPin").unwrap();
    assert!(
        (i_res - i_ind).abs() < 1e-6,
        "mid-transient KCL mismatch: i_res={i_res}, i_ind={i_ind}"
    );
}

#[test]
fn two_islands_led_knee_does_not_stall() {
    // capacitor.circ1: a floating RC on the left, and on the right a 1 mF
    // capacitor precharged to 5 V feeding a 100 Ω resistor and a 3.5 V LED.
    // The scope's 10 MΩ to ground makes the right island's 3×3 matrix
    // nonsingular but ill-conditioned. At about 33 ms the old determinant
    // solver flipped the LED every iteration and `NLsteps=20` aborted.
    let mut c = Circuit::new();
    c.dt = 1e-6;
    c.max_nl_steps = 20;
    c.add_resistor("R9", 100.0).add_capacitor("C3", 1e-3);
    c.connect("R9-lPin", "C3-lPin")
        .connect("R9-rPin", "C3-rPin");
    c.add_resistor("R1", 100.0)
        .add_resistor("R4", 100.0)
        .add_capacitor("C6", 1e-3)
        .add_led("LED")
        .add_tunnel("T1", "t1", "T1-pin")
        .add_tunnel("T2", "t2", "T2-pin")
        .add_oscope_full(
            "OSC",
            true,
            10.0,
            ["t1".into(), "t2".into(), String::new(), String::new()],
        );
    assert!(c.configure_led("LED", 3.5, 0.03, 0.1, false));
    for comp in c.components_mut() {
        if let Kind::Capacitor { volt, .. } = &mut comp.kind {
            *volt = 5.0;
        }
    }
    // Net A: cap+, both resistor left pins, scope channel t1.
    // Net B: R1 right, LED anode, scope channel t2.
    // Net C: cap−, R4 right, LED cathode.
    c.connect("C6-lPin", "R1-lPin")
        .connect("C6-lPin", "R4-lPin")
        .connect("C6-lPin", "T1-pin")
        .connect("R1-rPin", "LED-lPin")
        .connect("R1-rPin", "T2-pin")
        .connect("C6-rPin", "R4-rPin")
        .connect("C6-rPin", "LED-rPin");

    c.solve().unwrap();
    c.run_ps(50_000_000_000).unwrap();

    let left = c.pin_voltage("C3-lPin").unwrap() - c.pin_voltage("C3-rPin").unwrap();
    let right = c.pin_voltage("C6-lPin").unwrap() - c.pin_voltage("C6-rPin").unwrap();
    let analytic = 5.0 * (-0.5_f64).exp();
    assert!(
        (left - analytic).abs() < 0.01,
        "left RC {left} analytic {analytic}"
    );
    assert!(
        right < 3.5 && right > 1.0,
        "right cap should be past the LED knee, got {right}"
    );
    let led = c.components().iter().find(|comp| comp.id == "LED").unwrap();
    let Kind::Led { state } = &led.kind else {
        panic!("missing LED");
    };
    assert!(
        state.current.abs() < 1e-4,
        "LED should be off, I={}",
        state.current
    );
}

#[test]
fn rc_charges_toward_source() {
    let mut c = Circuit::new();
    c.dt = 1e-6;
    c.add_fixed_volt("V1", 5.0)
        .add_resistor("R1", 1000.0)
        .add_capacitor("C1", 10e-6)
        .add_ground("GND")
        .connect("V1-outnod", "R1-lPin")
        .connect("R1-rPin", "C1-lPin")
        .connect("C1-rPin", "GND-Gnd");
    c.solve().unwrap();
    // Uncharged: first solve sees Ieq=0, G=C/dt=10 S so the cap is a
    // stiff short and the mid node sits near 0.
    let v0 = c.pin_voltage("C1-lPin").unwrap();
    assert!(v0 < 0.5, "start {v0}");
    c.step_n(10_000).unwrap(); // 10 ms = 1 τ
    let v = c.pin_voltage("C1-lPin").unwrap();
    assert!(
        (v - 5.0 * (1.0 - (-1.0f64).exp())).abs() < 0.15,
        "after 1τ got {v}"
    );
    assert!((c.time - 0.01).abs() < 1e-9);
}

#[test]
fn switch_opens_the_path() {
    let mut c = Circuit::new();
    c.add_fixed_volt("V1", 5.0)
        .add_switch("SW1", true)
        .add_resistor("R1", 1000.0)
        .add_ground("GND")
        .connect("V1-outnod", "SW1-pinP0")
        .connect("SW1-switch0pinN", "R1-lPin")
        .connect("R1-rPin", "GND-Gnd");
    c.solve().unwrap();
    approx(c.resistor_current("R1").unwrap(), 5.0 / 1000.0);
    c.set_switch("SW1", false);
    c.solve().unwrap();
    assert!(c.resistor_current("R1").unwrap().abs() < 1e-9);
}

#[test]
fn diode_forward_drop() {
    let mut c = Circuit::new();
    c.add_fixed_volt("V1", 5.0)
        .add_resistor("R1", 1000.0)
        .add_diode("D1")
        .add_ground("GND")
        .connect("V1-outnod", "R1-lPin")
        .connect("R1-rPin", "D1-lPin")
        .connect("D1-rPin", "GND-Gnd");
    c.solve().unwrap();
    let vf = c.pin_voltage("D1-lPin").unwrap();
    assert!(vf > 0.4 && vf < 0.9, "Vf {vf}");
    let i = c.resistor_current("R1").unwrap();
    assert!((i - (5.0 - vf) / 1000.0).abs() < 1e-6);
}

#[test]
fn diode_blocks_reverse() {
    let mut c = Circuit::new();
    c.add_fixed_volt("V1", 5.0)
        .add_resistor("R1", 1000.0)
        .add_diode("D1")
        .add_ground("GND")
        .connect("V1-outnod", "R1-lPin")
        .connect("R1-rPin", "D1-rPin")
        .connect("D1-lPin", "GND-Gnd");
    c.solve().unwrap();
    assert!(c.resistor_current("R1").unwrap().abs() < 1e-6);
}

#[test]
fn led_conducts_above_threshold() {
    let mut c = Circuit::new();
    c.add_fixed_volt("V1", 5.0)
        .add_resistor("R1", 330.0)
        .add_led("LED1")
        .add_ground("GND")
        .connect("V1-outnod", "R1-lPin")
        .connect("R1-rPin", "LED1-lPin")
        .connect("LED1-rPin", "GND-Gnd");
    c.solve().unwrap();
    let vf = c.pin_voltage("LED1-lPin").unwrap();
    assert!((vf - 2.4).abs() < 0.05, "LED Vf {vf}");
    let i = c.resistor_current("R1").unwrap();
    assert!((i - (5.0 - vf) / 330.0).abs() < 1e-5);

    // Current polarities: conventional current flows V1 (+) -> R1 -> LED1 -> GND
    let i_v1 = c.current_out_of_pin("V1-outnod").unwrap();
    let i_r1_in = c.current_out_of_pin("R1-lPin").unwrap();
    let i_r1_out = c.current_out_of_pin("R1-rPin").unwrap();
    let i_led_anode = c.current_out_of_pin("LED1-lPin").unwrap();
    let i_led_cathode = c.current_out_of_pin("LED1-rPin").unwrap();
    let i_gnd = c.current_out_of_pin("GND-Gnd").unwrap();

    assert!(i_v1 > 0.0, "V1 outnod should supply positive outflow");
    assert!(
        i_r1_in < 0.0,
        "R1 lPin should have inflow (negative current out of pin)"
    );
    assert!(
        i_r1_out > 0.0,
        "R1 rPin should have outflow (positive current out of pin)"
    );
    assert!(
        i_led_anode < 0.0,
        "LED1 anode should have inflow (negative current out of pin)"
    );
    assert!(
        i_led_cathode > 0.0,
        "LED1 cathode should have outflow (positive current out of pin)"
    );
    assert!(
        i_gnd < 0.0,
        "GND should sink current (negative current out of pin)"
    );
    assert!(
        (i_gnd.abs() - i_v1).abs() < 1e-4,
        "GND current magnitude {i_gnd} must match V1 outflow {i_v1}"
    );
}

#[test]
fn ground_current_zero_at_idle() {
    let mut c = Circuit::new();
    c.add_ground("GND1");
    c.add_ground("GND2");
    c.connect("GND1-Gnd", "GND2-Gnd");
    c.solve().unwrap();
    let i_gnd = c.current_out_of_pin("GND1-Gnd").unwrap();
    assert!(
        i_gnd.abs() < 1e-9,
        "Idle ground pin current should be ~0 A, got {i_gnd}"
    );
}

#[test]
fn wavegen_audioout_ground_current_conservation() {
    let mut c = Circuit::new();
    // 5V unipolar WaveGen into 8 ohm AudioOut to Ground
    c.add_wave_gen("WG1", "Sine", 1000.0, 2.5, 2.5, 0.5, 0.0, 100, false, false);
    c.add_audio_out("Audio1", 8.0);
    c.add_ground("GND");
    c.connect("WG1-outnod", "Audio1-lPin");
    c.connect("Audio1-rPin", "GND-Gnd");

    c.circ_time = 250_000_000; // quarter period (peak output, 250 us)
    c.solve().unwrap();

    let i_wg = c.current_out_of_pin("WG1-outnod").expect("WG1 current");
    let i_spk_pos = c.current_out_of_pin("Audio1-lPin").expect("Audio1 lPin");
    let i_spk_neg = c.current_out_of_pin("Audio1-rPin").expect("Audio1 rPin");
    let i_gnd = c.current_out_of_pin("GND-Gnd").expect("GND current");

    assert!(i_wg > 0.0, "WaveGen should supply positive current");
    assert!(
        (i_spk_pos + i_wg).abs() < 1e-4,
        "AudioOut (+) pin should have inflow equal to WaveGen outflow: i_spk_pos={i_spk_pos}, i_wg={i_wg}"
    );
    assert!(
        (i_spk_neg - i_wg).abs() < 1e-4,
        "AudioOut (-) pin should have outflow equal to WaveGen outflow: i_spk_neg={i_spk_neg}, i_wg={i_wg}"
    );
    assert!(
        (i_gnd + i_wg).abs() < 1e-4,
        "GND pin should sink current equal to WaveGen outflow: i_gnd={i_gnd}, i_wg={i_wg}"
    );
}

#[test]
fn wavegen_bipolar_floating_current_polarity() {
    let mut c = Circuit::new();
    c.add_wave_gen("WG1", "Sine", 1000.0, 5.0, 0.0, 0.5, 0.0, 100, true, true);
    c.add_resistor("R1", 1000.0);
    c.add_ground("GND");
    c.connect("WG1-outnod", "R1-lPin");
    c.connect("R1-rPin", "WG1-gndnod");
    c.connect("WG1-gndnod", "GND-Gnd");

    c.circ_time = 250_000_000; // peak voltage (250 us)
    c.solve().unwrap();

    let i_out = c.current_out_of_pin("WG1-outnod").expect("outnod current");
    let i_gndnod = c.current_out_of_pin("WG1-gndnod").expect("gndnod current");
    let i_r_in = c.current_out_of_pin("R1-lPin").expect("R1 lPin current");
    let i_r_out = c.current_out_of_pin("R1-rPin").expect("R1 rPin current");

    assert!(
        i_out > 0.0,
        "Floating WaveGen outnod should supply positive current, got {i_out}"
    );
    assert!(
        i_gndnod < 0.0,
        "Floating WaveGen gndnod should sink current (negative current out of pin), got {i_gndnod}"
    );
    assert!(
        (i_out + i_gndnod).abs() < 1e-4,
        "Floating WaveGen pins must balance: outnod={i_out}, gndnod={i_gndnod}"
    );
    assert!(
        (i_out - i_r_out).abs() < 1e-4,
        "R1 outflow must match outnod: R1={i_r_out}, WG={i_out}"
    );
    assert!(
        (i_r_in + i_out).abs() < 1e-4,
        "R1 inflow must match outnod: R1={i_r_in}, WG={i_out}"
    );
}

#[test]
fn switch_current_closed_and_open() {
    let mut c = Circuit::new();
    c.add_fixed_volt("V1", 5.0);
    c.add_switch("SW1", true);
    c.add_resistor("R1", 1000.0);
    c.add_ground("GND");
    c.connect("V1-outnod", "SW1-pinP0");
    c.connect("SW1-switch0pinN", "R1-lPin");
    c.connect("R1-rPin", "GND-Gnd");
    c.solve().unwrap();

    let i_sw_in = c.current_out_of_pin("SW1-pinP0").expect("SW1 pinP0");
    let i_sw_out = c
        .current_out_of_pin("SW1-switch0pinN")
        .expect("SW1 switch0pinN");

    assert!(
        (i_sw_in + 0.005).abs() < 1e-4,
        "SW1 pinP0 should have inflow of 5mA, got {i_sw_in}"
    );
    assert!(
        (i_sw_out - 0.005).abs() < 1e-4,
        "SW1 switch0pinN should have outflow of 5mA, got {i_sw_out}"
    );

    // Open the switch
    c.set_switch("SW1", false);
    c.solve().unwrap();
    let i_sw_in_open = c.current_out_of_pin("SW1-pinP0").expect("SW1 pinP0 open");
    let i_sw_out_open = c
        .current_out_of_pin("SW1-switch0pinN")
        .expect("SW1 switch0pinN open");
    assert_eq!(i_sw_in_open, 0.0);
    assert_eq!(i_sw_out_open, 0.0);
}

#[test]
fn potentiometer_pin_currents_satisfy_kcl() {
    let mut c = Circuit::new();
    c.add_fixed_volt("V1", 10.0);
    c.add_potentiometer("POT1", 10_000.0, 0.5);
    c.add_ground("GND");
    c.connect("V1-outnod", "POT1-PinA");
    c.connect("POT1-PinB", "GND-Gnd");
    c.solve().unwrap();

    let i_a = c.current_out_of_pin("POT1-PinA").expect("PinA");
    let i_b = c.current_out_of_pin("POT1-PinB").expect("PinB");
    let i_m = c.current_out_of_pin("POT1-PinM").expect("PinM");

    assert!(
        (i_a + 0.001).abs() < 1e-5,
        "POT1 PinA should have 1mA inflow, got {i_a}"
    );
    assert!(
        (i_b - 0.001).abs() < 1e-5,
        "POT1 PinB should have 1mA outflow, got {i_b}"
    );
    assert!(
        i_m.abs() < 1e-9,
        "POT1 unconnected wiper should have 0A current, got {i_m}"
    );
    assert!(
        (i_a + i_b + i_m).abs() < 1e-6,
        "KCL must hold on potentiometer pins: sum={}",
        i_a + i_b + i_m
    );
}

#[test]
fn grounded_led_conducts_without_cathode_wire() {
    let mut c = Circuit::new();
    c.add_fixed_volt("V1", 5.0)
        .add_resistor("R1", 330.0)
        .add_led("LED1")
        .connect("V1-outnod", "R1-lPin")
        .connect("R1-rPin", "LED1-lPin");
    assert!(c.configure_led("LED1", 2.4, 0.03, 0.6, true));
    c.solve().unwrap();
    let vf = c.pin_voltage("LED1-lPin").unwrap();
    assert!((vf - 2.4).abs() < 0.05, "grounded LED Vf {vf}");
    let i = c.resistor_current("R1").unwrap();
    assert!((i - (5.0 - vf) / 330.0).abs() < 1e-5);
    assert!(c.pin_voltage("LED1-rPin").is_none());
}

#[test]
fn npn_saturates_with_base_drive() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VCC", 5.0)
        .add_resistor("RC", 1000.0)
        .add_resistor("RB", 10_000.0)
        .add_bjt("Q1", false)
        .add_ground("GND")
        .connect("VCC-outnod", "RC-lPin")
        .connect("RC-rPin", "Q1-collector")
        .connect("VCC-outnod", "RB-lPin")
        .connect("RB-rPin", "Q1-base")
        .connect("Q1-emiter", "GND-Gnd");
    c.solve().unwrap();
    let vc = c.pin_voltage("Q1-collector").unwrap();
    assert!(vc < 0.4, "saturated Vc {vc}");
    let ic = c.resistor_current("RC").unwrap();
    assert!(ic > 4e-3 && ic < 6e-3, "Ic {ic}");
}

#[test]
fn npn_cuts_off_with_base_at_ground() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VCC", 5.0)
        .add_resistor("RC", 1000.0)
        .add_resistor("RB", 10_000.0)
        .add_bjt("Q1", false)
        .add_ground("GND")
        .connect("VCC-outnod", "RC-lPin")
        .connect("RC-rPin", "Q1-collector")
        .connect("RB-lPin", "GND-Gnd")
        .connect("RB-rPin", "Q1-base")
        .connect("Q1-emiter", "GND-Gnd");
    c.solve().unwrap();
    let vc = c.pin_voltage("Q1-collector").unwrap();
    assert!((vc - 5.0).abs() < 0.05, "cutoff Vc {vc}");
    assert!(c.resistor_current("RC").unwrap().abs() < 1e-5);
}

#[test]
fn nmos_conducts_with_gate_high() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VDD", 5.0)
        .add_fixed_volt("VG", 5.0)
        .add_resistor("RD", 1000.0)
        .add_mosfet("M1", false, false)
        .add_ground("GND")
        .connect("VDD-outnod", "RD-lPin")
        .connect("RD-rPin", "M1-Dren")
        .connect("VG-outnod", "M1-Gate")
        .connect("M1-Sour", "GND-Gnd");
    c.solve().unwrap();
    let vd = c.pin_voltage("M1-Dren").unwrap();
    assert!(vd < 0.2, "on Vd {vd}");
    let i = c.resistor_current("RD").unwrap();
    assert!((i - 5.0 / 1000.0).abs() < 5e-4, "Id {i}");
}

#[test]
fn nmos_off_with_gate_low() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VDD", 5.0)
        .add_resistor("RD", 1000.0)
        .add_mosfet("M1", false, false)
        .add_ground("GND")
        .connect("VDD-outnod", "RD-lPin")
        .connect("RD-rPin", "M1-Dren")
        .connect("M1-Gate", "GND-Gnd")
        .connect("M1-Sour", "GND-Gnd");
    c.solve().unwrap();
    let vd = c.pin_voltage("M1-Dren").unwrap();
    assert!((vd - 5.0).abs() < 0.05, "off Vd {vd}");
    assert!(c.resistor_current("RD").unwrap().abs() < 1e-5);
}

#[test]
fn opamp_open_loop_rails_high() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VP", 5.0)
        .add_opamp("OA1")
        .add_resistor("R1", 1000.0)
        .add_ground("GND")
        .connect("VP-outnod", "OA1-inputNinv")
        .connect("OA1-inputInv", "GND-Gnd")
        .connect("OA1-output", "R1-lPin")
        .connect("R1-rPin", "GND-Gnd");
    c.solve().unwrap();
    let vo = c.pin_voltage("OA1-output").unwrap();
    assert!((vo - 5.0).abs() < 0.01, "open-loop high {vo}");
    let i = c.resistor_current("R1").unwrap();
    assert!((i - 5.0 / 1000.0).abs() < 1e-4, "I {i}");
}

#[test]
fn opamp_open_loop_rails_low() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VN", 5.0)
        .add_opamp("OA1")
        .add_resistor("R1", 1000.0)
        .add_ground("GND")
        .connect("VN-outnod", "OA1-inputInv")
        .connect("OA1-inputNinv", "GND-Gnd")
        .connect("OA1-output", "R1-lPin")
        .connect("R1-rPin", "GND-Gnd");
    c.solve().unwrap();
    let vo = c.pin_voltage("OA1-output").unwrap();
    assert!(vo.abs() < 0.01, "open-loop low {vo}");
}

#[test]
fn opamp_voltage_follower() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VIN", 2.5)
        .add_opamp("OA1")
        .add_ground("GND")
        .connect("VIN-outnod", "OA1-inputNinv")
        .connect("OA1-output", "OA1-inputInv")
        .connect("GND-Gnd", "OA1-powerNeg");
    c.solve().unwrap();
    let vo = c.pin_voltage("OA1-output").unwrap();
    assert!((vo - 2.5).abs() < 0.02, "follower {vo}");
}

#[test]
fn opamp_inverting_amplifier() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VIN", 0.2)
        .add_opamp("OA1")
        .add_resistor("RIN", 1000.0)
        .add_resistor("RF", 10_000.0)
        .add_ground("GND");
    assert!(c.configure_opamp("OA1", 1000.0, crate::LOW_IMP, 5.0, -5.0, false));
    c.connect("VIN-outnod", "RIN-lPin")
        .connect("RIN-rPin", "OA1-inputInv")
        .connect("OA1-output", "RF-lPin")
        .connect("RF-rPin", "OA1-inputInv")
        .connect("OA1-inputNinv", "GND-Gnd");
    c.solve().unwrap();
    let vo = c.pin_voltage("OA1-output").unwrap();
    assert!((vo + 2.0).abs() < 0.05, "inverting {vo}");
}

#[test]
fn opamp_power_pins_set_the_rails() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VCC", 3.0)
        .add_fixed_volt("VIN", 2.5)
        .add_opamp("OA1")
        .add_ground("GND");
    assert!(c.configure_opamp("OA1", 1000.0, crate::LOW_IMP, 5.0, 0.0, true));
    c.connect("VIN-outnod", "OA1-inputNinv")
        .connect("OA1-output", "OA1-inputInv")
        .connect("VCC-outnod", "OA1-powerPos")
        .connect("GND-Gnd", "OA1-powerNeg");
    c.solve().unwrap();
    let vo = c.pin_voltage("OA1-output").unwrap();
    // 2.5 V in, rails at 3 V / 0 V — follower stays at 2.5 V.
    assert!((vo - 2.5).abs() < 0.02, "follower with supplies {vo}");
}

#[test]
fn jfet_idss_with_gate_at_source() {
    // Drain at 12 V through 100 Ω, source and gate at 0. Vgs = 0, sat
    // if Vds > |Vp|. Id ≈ Idss (1 + Vds/λ) ≈ 50 mA.
    let mut c = Circuit::new();
    c.add_fixed_volt("VDD", 12.0)
        .add_resistor("RD", 100.0)
        .add_jfet("J1")
        .add_ground("GND")
        .connect("VDD-outnod", "RD-lPin")
        .connect("RD-rPin", "J1-Dren")
        .connect("J1-Sour", "GND-Gnd")
        .connect("J1-Gate", "GND-Gnd");
    c.solve().unwrap();
    let i = c.resistor_current("RD").unwrap();
    assert!(i > 0.048 && i < 0.055, "Idss {i}");
    let vd = c.pin_voltage("J1-Dren").unwrap();
    assert!(vd > 6.0 && vd < 8.0, "Vd {vd}");
}

#[test]
fn jfet_cutoff_with_gate_below_vp() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VDD", 5.0)
        .add_fixed_volt("VG", -5.0)
        .add_resistor("RD", 1000.0)
        .add_jfet("J1")
        .add_ground("GND")
        .connect("VDD-outnod", "RD-lPin")
        .connect("RD-rPin", "J1-Dren")
        .connect("VG-outnod", "J1-Gate")
        .connect("J1-Sour", "GND-Gnd");
    c.solve().unwrap();
    let vd = c.pin_voltage("J1-Dren").unwrap();
    assert!((vd - 5.0).abs() < 0.05, "cutoff Vd {vd}");
    assert!(c.resistor_current("RD").unwrap().abs() < 1e-5);
}

#[test]
fn jfet_swaps_source_when_drain_is_lower() {
    // Physical drain grounded, physical source at 12 V through 100 Ω,
    // gate at ground so Vgs = 0 vs the virtual source (the drain).
    let mut c = Circuit::new();
    c.add_fixed_volt("VS", 12.0)
        .add_resistor("RS", 100.0)
        .add_jfet("J1")
        .add_ground("GND")
        .connect("VS-outnod", "RS-lPin")
        .connect("RS-rPin", "J1-Sour")
        .connect("J1-Dren", "GND-Gnd")
        .connect("J1-Gate", "GND-Gnd");
    c.solve().unwrap();
    let i = c.resistor_current("RS").unwrap();
    assert!(i > 0.048 && i < 0.055, "reverse-channel Idss {i}");
}

#[test]
fn comparator_high_when_plus_above_minus() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VP", 5.0)
        .add_comparator("CMP1")
        .add_resistor("RL", 10_000.0)
        .add_ground("GND")
        .connect("VP-outnod", "CMP1-in0")
        .connect("CMP1-in1", "GND-Gnd")
        .connect("CMP1-out", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    c.solve().unwrap();
    let vo = c.pin_voltage("CMP1-out").unwrap();
    // Thevenin 5 V / 40 Ω into 10 kΩ.
    let expect = 5.0 * 10_000.0 / (10_000.0 + 40.0);
    assert!((vo - expect).abs() < 0.01, "comparator high {vo}");
}

#[test]
fn comparator_low_when_plus_below_minus() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VN", 5.0)
        .add_comparator("CMP1")
        .add_resistor("RL", 10_000.0)
        .add_ground("GND")
        .connect("VN-outnod", "CMP1-in1")
        .connect("CMP1-in0", "GND-Gnd")
        .connect("CMP1-out", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    c.solve().unwrap();
    let vo = c.pin_voltage("CMP1-out").unwrap();
    assert!(vo.abs() < 0.01, "comparator low {vo}");
}

#[test]
fn comparator_inverted() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VP", 5.0)
        .add_comparator("CMP1")
        .add_resistor("RL", 10_000.0)
        .add_ground("GND");
    assert!(c.configure_comparator("CMP1", 5.0, 0.0, 40.0, true, false));
    c.connect("VP-outnod", "CMP1-in0")
        .connect("CMP1-in1", "GND-Gnd")
        .connect("CMP1-out", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    c.solve().unwrap();
    let vo = c.pin_voltage("CMP1-out").unwrap();
    assert!(vo.abs() < 0.01, "inverted high-in {vo}");
}

#[test]
fn comparator_open_collector_pullup() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VP", 5.0)
        .add_fixed_volt("VCC", 5.0)
        .add_comparator("CMP1")
        .add_resistor("RU", 1000.0)
        .add_ground("GND");
    assert!(c.configure_comparator("CMP1", 5.0, 0.0, 40.0, false, true));
    c.connect("VP-outnod", "CMP1-in0")
        .connect("CMP1-in1", "GND-Gnd")
        .connect("VCC-outnod", "RU-lPin")
        .connect("RU-rPin", "CMP1-out");
    c.solve().unwrap();
    let vo = c.pin_voltage("CMP1-out").unwrap();
    assert!((vo - 5.0).abs() < 0.05, "OC high {vo}");
}

#[test]
fn volt_reg_holds_1_2_from_12v() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VIN", 12.0)
        .add_volt_reg("VR1")
        .add_resistor("RL", 100.0)
        .add_ground("GND")
        .connect("VIN-outnod", "VR1-input")
        .connect("VR1-output", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd")
        .connect("VR1-ref", "GND-Gnd");
    c.solve().unwrap();
    let vo = c.pin_voltage("VR1-output").unwrap();
    assert!((vo - 1.2).abs() < 0.02, "regulated {vo}");
    let i = c.resistor_current("RL").unwrap();
    assert!((i - 1.2 / 100.0).abs() < 5e-4, "Iload {i}");
}

#[test]
fn volt_reg_dropout_when_headroom_under_0_7() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VIN", 1.5)
        .add_volt_reg("VR1")
        .add_resistor("RL", 100.0)
        .add_ground("GND")
        .connect("VIN-outnod", "VR1-input")
        .connect("VR1-output", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd")
        .connect("VR1-ref", "GND-Gnd");
    c.solve().unwrap();
    let vo = c.pin_voltage("VR1-output").unwrap();
    // Vin 1.5, target 1.2, delta 0.3 < 0.7 → Vout ≈ Vin − 0.7 = 0.8.
    assert!((vo - 0.8).abs() < 0.05, "dropout {vo}");
}

#[test]
fn volt_reg_output_is_ref_plus_vref() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VIN", 12.0)
        .add_fixed_volt("VREF", 2.0)
        .add_volt_reg("VR1")
        .add_resistor("RL", 100.0)
        .add_ground("GND")
        .connect("VIN-outnod", "VR1-input")
        .connect("VR1-output", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd")
        .connect("VREF-outnod", "VR1-ref");
    c.solve().unwrap();
    let vo = c.pin_voltage("VR1-output").unwrap();
    assert!((vo - 3.2).abs() < 0.02, "ref+1.2 {vo}");
}

#[test]
fn volt_reg_custom_voltage() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VIN", 12.0)
        .add_volt_reg("VR1")
        .add_resistor("RL", 200.0)
        .add_ground("GND");
    assert!(c.configure_volt_reg("VR1", 5.0));
    c.connect("VIN-outnod", "VR1-input")
        .connect("VR1-output", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd")
        .connect("VR1-ref", "GND-Gnd");
    c.solve().unwrap();
    let vo = c.pin_voltage("VR1-output").unwrap();
    assert!((vo - 5.0).abs() < 0.05, "5 V out {vo}");
}

#[test]
fn voltmeter_reads_divider() {
    let mut c = Circuit::new();
    c.add_fixed_volt("V1", 5.0)
        .add_resistor("R1", 1000.0)
        .add_resistor("R2", 1000.0)
        .add_voltmeter("VM1", false)
        .add_ground("GND")
        .connect("V1-outnod", "R1-lPin")
        .connect("R1-rPin", "R2-lPin")
        .connect("R2-rPin", "GND-Gnd")
        .connect("VM1-lPin", "R2-lPin")
        .connect("VM1-rPin", "GND-Gnd");
    c.solve().unwrap();
    let stats = c.instruments.meters.get("VM1").expect("voltmeter stats");
    assert!(
        (stats.value - 2.5).abs() < 0.02,
        "voltmeter {0}",
        stats.value
    );
}

#[test]
fn ammeter_reads_series_current() {
    let mut c = Circuit::new();
    c.add_fixed_volt("V1", 5.0)
        .add_ammeter("AM1", false)
        .add_resistor("R1", 1000.0)
        .add_ground("GND")
        .connect("V1-outnod", "AM1-lPin")
        .connect("AM1-rPin", "R1-lPin")
        .connect("R1-rPin", "GND-Gnd");
    c.solve().unwrap();
    let stats = c.instruments.meters.get("AM1").expect("ammeter stats");
    assert!(
        (stats.value - 0.005).abs() < 2e-4,
        "ammeter {0}",
        stats.value
    );
}

#[test]
fn probe_reads_node_voltage() {
    let mut c = Circuit::new();
    c.add_fixed_volt("V1", 5.0)
        .add_resistor("R1", 1000.0)
        .add_probe("PR1")
        .add_ground("GND")
        .connect("V1-outnod", "R1-lPin")
        .connect("R1-rPin", "GND-Gnd")
        .connect("PR1-inpin", "R1-lPin");
    c.solve().unwrap();
    approx(c.pin_voltage("PR1-inpin").unwrap(), 5.0);
}

#[test]
fn oscope_samples_dc_and_rc() {
    let mut c = Circuit::new();
    c.dt = 1e-6;
    c.add_fixed_volt("V1", 5.0)
        .add_resistor("R1", 1000.0)
        .add_capacitor("C1", 10e-6)
        .add_oscope("OSC1")
        .add_ground("GND")
        .connect("V1-outnod", "R1-lPin")
        .connect("R1-rPin", "C1-lPin")
        .connect("C1-rPin", "GND-Gnd")
        .connect("OSC1-Pin0", "C1-lPin")
        .connect("OSC1-PinG", "GND-Gnd");
    c.solve().unwrap();
    c.step_n(2_000).unwrap();
    let s = c.instruments.scopes.get("OSC1").expect("oscope sampler");
    let last = s.last_values();
    assert!(last[0] > 0.5, "cap voltage sampled {0}", last[0]);
    let buf = s.traces(1e-3, 0.0, -1, 0.0, &crate::instruments::SCOPE_COLORS, None);
    assert_eq!(buf.channels.len(), 4);
    assert!(buf.channels[0].samples.iter().any(|v| *v > 0.4));
}

fn logic_high(v: f64) -> bool {
    v > 4.0
}
fn logic_low(v: f64) -> bool {
    v.abs() < 0.2
}

#[test]
fn and_gate_high_only_when_both_high() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VA", 5.0)
        .add_fixed_volt("VB", 5.0)
        .add_and("AND1", 2)
        .add_resistor("RL", 10_000.0)
        .add_ground("GND")
        .connect("VA-outnod", "AND1-in0")
        .connect("VB-outnod", "AND1-in1")
        .connect("AND1-out", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    c.solve().unwrap();
    assert!(logic_high(c.pin_voltage("AND1-out").unwrap()));

    let mut c = Circuit::new();
    c.add_fixed_volt("VA", 5.0)
        .add_and("AND1", 2)
        .add_resistor("RL", 10_000.0)
        .add_ground("GND")
        .connect("VA-outnod", "AND1-in0")
        .connect("AND1-in1", "GND-Gnd")
        .connect("AND1-out", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    c.solve().unwrap();
    assert!(logic_low(c.pin_voltage("AND1-out").unwrap()));
}

#[test]
fn nand_inverts_and() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VA", 5.0)
        .add_fixed_volt("VB", 5.0)
        .add_nand("G1", 2)
        .add_resistor("RL", 10_000.0)
        .add_ground("GND")
        .connect("VA-outnod", "G1-in0")
        .connect("VB-outnod", "G1-in1")
        .connect("G1-out", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    c.solve().unwrap();
    assert!(logic_low(c.pin_voltage("G1-out").unwrap()));
}

#[test]
fn or_xor_inverter() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VA", 5.0)
        .add_or("OR1", 2)
        .add_xor("XOR1", 2)
        .add_inverter("INV1")
        .add_resistor("R1", 10_000.0)
        .add_resistor("R2", 10_000.0)
        .add_resistor("R3", 10_000.0)
        .add_ground("GND")
        .connect("VA-outnod", "OR1-in0")
        .connect("OR1-in1", "GND-Gnd")
        .connect("OR1-out", "R1-lPin")
        .connect("R1-rPin", "GND-Gnd")
        .connect("VA-outnod", "XOR1-in0")
        .connect("XOR1-in1", "GND-Gnd")
        .connect("XOR1-out", "R2-lPin")
        .connect("R2-rPin", "GND-Gnd")
        .connect("VA-outnod", "INV1-in0")
        .connect("INV1-out", "R3-lPin")
        .connect("R3-rPin", "GND-Gnd");
    c.solve().unwrap();
    assert!(logic_high(c.pin_voltage("OR1-out").unwrap()));
    assert!(logic_high(c.pin_voltage("XOR1-out").unwrap()));
    assert!(logic_low(c.pin_voltage("INV1-out").unwrap()));
}

#[test]
fn gate_delay_holds_output_until_tpd() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VA", 5.0)
        .add_fixed_volt("VB", 5.0)
        .add_and("AND1", 2)
        .add_resistor("RL", 10_000.0)
        .add_ground("GND")
        .connect("VA-outnod", "AND1-in0")
        .connect("VB-outnod", "AND1-in1")
        .connect("AND1-out", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    assert!(c.set_prop_delay("AND1", 100e-9));
    c.run_ps(50_000).unwrap();
    assert!(
        logic_low(c.pin_voltage("AND1-out").unwrap()),
        "still delayed at 50 ns"
    );
    c.run_ps(60_000).unwrap();
    assert!(logic_high(c.pin_voltage("AND1-out").unwrap()));
}

#[test]
fn flipflop_d_takes_d_on_rising_clock() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VCC", 5.0)
        .add_flipflop_d("FF1")
        .add_resistor("RQ", 10_000.0)
        .add_resistor("RQN", 10_000.0)
        .add_ground("GND")
        .connect("VCC-outnod", "FF1-in0") // D
        .connect("VCC-outnod", "FF1-in1") // S (active low, so high = inactive)
        .connect("VCC-outnod", "FF1-in2") // R inactive
        .connect("FF1-out0", "RQ-lPin")
        .connect("RQ-rPin", "GND-Gnd")
        .connect("FF1-out1", "RQN-lPin")
        .connect("RQN-rPin", "GND-Gnd");
    c.solve().unwrap();
    // Clock low: Q stays at q0=false.
    assert!(logic_low(c.pin_voltage("FF1-out0").unwrap()));
    c.connect("VCC-outnod", "FF1-in3"); // rising clock
    c.solve().unwrap();
    assert!(logic_high(c.pin_voltage("FF1-out0").unwrap()));
    assert!(logic_low(c.pin_voltage("FF1-out1").unwrap()));
}

#[test]
fn flipflop_jk_toggles_when_jk_high() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VCC", 5.0)
        .add_flipflop_jk("FF1")
        .add_resistor("RQ", 10_000.0)
        .add_ground("GND")
        .connect("VCC-outnod", "FF1-in0") // J
        .connect("VCC-outnod", "FF1-in1") // K
        .connect("VCC-outnod", "FF1-in2") // S inactive
        .connect("VCC-outnod", "FF1-in3") // R inactive
        .connect("FF1-out0", "RQ-lPin")
        .connect("RQ-rPin", "GND-Gnd");
    c.solve().unwrap();
    let q0 = c.pin_voltage("FF1-out0").unwrap();
    assert!(logic_low(q0));
    c.connect("VCC-outnod", "FF1-in4");
    c.solve().unwrap();
    assert!(logic_high(c.pin_voltage("FF1-out0").unwrap()));
}

#[test]
fn mcu_pin_drives_and_reads() {
    let mut c = Circuit::new();
    c.add_mcu_pin("MCU1")
        .add_resistor("RL", 10_000.0)
        .add_ground("GND")
        .connect("MCU1-pin", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    c.solve().unwrap();
    assert!(c.mcu_pin_set_mode("MCU1", PinMode::Output));
    assert!(c.mcu_pin_drive("MCU1", true));
    c.update().unwrap();
    assert!(logic_high(c.pin_voltage("MCU1-pin").unwrap()));
    assert_eq!(c.mcu_pin_read("MCU1"), Some(true));
    assert!(c.mcu_pin_drive("MCU1", false));
    c.update().unwrap();
    assert!(logic_low(c.pin_voltage("MCU1-pin").unwrap()));
    assert_eq!(c.mcu_pin_read("MCU1"), Some(false));
}

#[test]
fn comparator_delay_then_rise() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VP", 5.0)
        .add_comparator("CMP1")
        .add_resistor("RL", 10_000.0)
        .add_ground("GND")
        .connect("VP-outnod", "CMP1-in0")
        .connect("CMP1-in1", "GND-Gnd")
        .connect("CMP1-out", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    assert!(c.set_prop_delay("CMP1", 80e-9));
    c.run_ps(40_000).unwrap();
    assert!(
        logic_low(c.pin_voltage("CMP1-out").unwrap()),
        "comparator still delayed"
    );
    c.run_ps(50_000).unwrap();
    assert!(logic_high(c.pin_voltage("CMP1-out").unwrap()));
}

#[test]
fn tunnels_union_named_nets() {
    let mut c = Circuit::new();
    c.add_fixed_volt("V1", 5.0)
        .add_resistor("R1", 1000.0)
        .add_ground("GND")
        .add_tunnel("T1", "rail", "T1-pin")
        .add_tunnel("T2", "rail", "T2-pin")
        .connect("V1-outnod", "T1-pin")
        .connect("T2-pin", "R1-lPin")
        .connect("R1-rPin", "GND-Gnd");
    c.solve().unwrap();
    approx(c.pin_voltage("T1-pin").unwrap(), 5.0);
    approx(c.pin_voltage("T2-pin").unwrap(), 5.0);
    approx(c.resistor_current("R1").unwrap(), 5.0 / 1000.0);
}

const VDIV_SRC: &str = r#"<circuit version="2.0.0" >
<item itemtype="Package" CircId="Package-1" label="DIP" width="4" height="4" Pins="Pin; type=; xpos=-8; ypos=8; angle=180; length=8; space=0; id=in; label=in&#xa;Pin; type=; xpos=40; ypos=8; angle=0; length=8; space=0; id=out; label=out&#xa;Pin; type=; xpos=16; ypos=40; angle=270; length=8; space=0; id=gnd; label=gnd" SubcType="None" />
<item itemtype="Resistor" CircId="Resistor-1" Resistance="1 kΩ" />
<item itemtype="Resistor" CircId="Resistor-2" Resistance="1 kΩ" />
<item itemtype="Tunnel" CircId="Tunnel-1" Name="in" />
<item itemtype="Tunnel" CircId="Tunnel-2" Name="out" />
<item itemtype="Tunnel" CircId="Tunnel-3" Name="gnd" />
<item itemtype="Connector" uid="connector-1" startpinid="Tunnel-1-pin" endpinid="Resistor-1-lPin" />
<item itemtype="Connector" uid="connector-2" startpinid="Resistor-1-rPin" endpinid="Resistor-2-lPin" />
<item itemtype="Connector" uid="connector-3" startpinid="Resistor-1-rPin" endpinid="Tunnel-2-pin" />
<item itemtype="Connector" uid="connector-4" startpinid="Resistor-2-rPin" endpinid="Tunnel-3-pin" />
</circuit>
"#;

const VDIV_PARENT: &str = r#"<circuit version="2.0.0" >
<item itemtype="Fixed Voltage" CircId="Fixed Voltage-1" Voltage="5 V" />
<item itemtype="Subcircuit" CircId="vdiv-1" />
<item itemtype="Ground" CircId="Ground-1" />
<item itemtype="Connector" uid="connector-1" startpinid="Fixed Voltage-1-outnod" endpinid="vdiv-1-in" />
<item itemtype="Connector" uid="connector-2" startpinid="vdiv-1-gnd" endpinid="Ground-1-Gnd" />
</circuit>
"#;

#[test]
fn subcircuit_divider_from_memory() {
    let search = crate::subcircuit::SubcSearch::default().with_memory("vdiv", VDIV_SRC);
    let mut c = Circuit::from_circ1_with(VDIV_PARENT, &search).unwrap();
    assert!(
        !c.skipped().iter().any(|s| s.starts_with("Subcircuit")),
        "skipped {:?}",
        c.skipped()
    );
    c.solve().unwrap();
    approx(c.pin_voltage("vdiv-1-in").unwrap(), 5.0);
    approx(c.pin_voltage("vdiv-1-out").unwrap(), 2.5);
    approx(c.pin_voltage("vdiv-1-gnd").unwrap(), crate::CERO_DOUB);
}

#[test]
fn test_unit_and_gate_truth() {
    let mut c = Circuit::new();
    c.add_and("AND1", 2)
        .add_test_unit("TU1")
        .add_resistor("RL", 10_000.0)
        .add_ground("GND");
    assert!(c.configure_test_unit("TU1", "A,B", "Y", 100e-9, &[0, 0, 0, 1]));
    c.connect("TU1-out0", "AND1-in0")
        .connect("TU1-out1", "AND1-in1")
        .connect("AND1-out", "TU1-in0")
        .connect("AND1-out", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    let results = c.run_batch().unwrap();
    assert_eq!(results.len(), 1);
    assert!(results[0].ok, "AND truth {:?}", results);
}

#[test]
fn test_unit_wrong_truth_fails() {
    let mut c = Circuit::new();
    c.add_and("AND1", 2)
        .add_test_unit("TU1")
        .add_resistor("RL", 10_000.0)
        .add_ground("GND");
    assert!(c.configure_test_unit("TU1", "A,B", "Y", 100e-9, &[1, 1, 1, 1]));
    c.connect("TU1-out0", "AND1-in0")
        .connect("TU1-out1", "AND1-in1")
        .connect("AND1-out", "TU1-in0")
        .connect("AND1-out", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    let results = c.run_batch().unwrap();
    assert_eq!(results.len(), 1);
    assert!(!results[0].ok);
}

const PIC14_MCU: &str = r#"
<mcu core="Pic14" data="256" prog="64" progword="2" inst_cycle="4" freq="4000000">
  <regblock start="0" end="0x4F" streg="STATUS">
    <register name="INDF" addr="0x00" reset="0"/>
    <register name="PCL" addr="0x02" reset="0"/>
    <register name="STATUS" addr="0x03" reset="00011000" bits="C,DC,Z,PD,TO,RP0|R0,RP1|R1,IRP"/>
    <register name="FSR" addr="0x04" reset="0"/>
    <register name="PORTA" addr="0x05" reset="0"/>
    <register name="PCLATH" addr="0x0A" reset="0" mask="00011111"/>
  </regblock>
  <regblock start="0x80" end="0x8F">
    <mapped addr="0x80" mapto="0x00"/>
    <mapped addr="0x82" mapto="0x02"/>
    <mapped addr="0x83" mapto="0x03"/>
    <mapped addr="0x84" mapto="0x04"/>
    <register name="OPTION" addr="0x81" reset="11111111"/>
    <register name="TRISA" addr="0x85" reset="11111111"/>
    <mapped addr="0x8A" mapto="0x0A"/>
  </regblock>
  <datablock start="0x0C" end="0x4F"/>
  <port name="PORTA" pins="5" outreg="PORTA" dirreg="!TRISA"/>
</mcu>
"#;

#[test]
fn pic14_drives_porta0_through_resistor() {
    let mut dev = cs_mcu::Device::from_xml("PIC14-1", PIC14_MCU).unwrap();
    // BSF STATUS,RP0; CLRF TRISA; BCF STATUS,RP0; MOVLW 1; MOVWF PORTA; GOTO 5
    dev.load_words(&[0x1683, 0x0185, 0x1283, 0x3001, 0x0085, 0x2805]);
    let mut c = Circuit::new();
    c.add_mcu("PIC14-1", dev)
        .add_resistor("RL", 10_000.0)
        .add_ground("GND")
        .connect("PIC14-1-PORTA0", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    c.solve().unwrap();
    // MCU has not started; pin is still an input.
    assert!(
        c.pin_voltage("PIC14-1-PORTA0").unwrap() < 1.0,
        "idle input should not drive the load"
    );
    // 6 instructions, 1 µs each (GOTO is 2 cycles) → 8 µs is enough.
    c.run_ps(10_000_000).unwrap();
    assert!(
        logic_high(c.pin_voltage("PIC14-1-PORTA0").unwrap()),
        "PORTA0 should be driven high, got {}",
        c.pin_voltage("PIC14-1-PORTA0").unwrap()
    );
    let mcu = c.components.iter().find(|x| x.id == "PIC14-1").unwrap();
    if let Kind::Mcu(m) = &mcu.kind {
        assert_eq!(m.device.w(), 1);
        let pin = m
            .device
            .gpio_pins()
            .find(|p| p.name.ends_with("PORTA0"))
            .unwrap();
        assert!(pin.is_out);
        assert!(pin.out_state);
    } else {
        panic!("expected Kind::Mcu");
    }
    let snap = c.mcu_snap();
    assert_eq!(snap.id, "PIC14-1");
    assert!(snap.has_status);
    assert_eq!(snap.ram[0x05], 1, "PORTA in monitor dump");
    assert_eq!(snap.pc, 5);
    assert!(c.poke_mcu_ram(0x20, 0xAB));
    assert_eq!(c.mcu_snap().ram[0x20], 0xAB);
}

const AVR_MCU: &str = r#"
<mcu core="AVR" data="256" prog="64" progword="2" inst_cycle="1" freq="1000000">
  <datablock start="0" end="0x1F"/>
  <regblock start="0x20" end="0x5F" streg="SREG">
    <register name="PINB" addr="0x36" reset="0"/>
    <register name="DDRB" addr="0x37" reset="0"/>
    <register name="PORTB" addr="0x38" reset="0"/>
    <register name="SPL" addr="0x5D" reset="0"/>
    <register name="SPH" addr="0x5E" reset="0"/>
    <register name="SREG" addr="0x5F" reset="0" bits="C,Z,N,V,S,H,T,I"/>
  </regblock>
  <datablock start="0x60" end="0xFF"/>
  <stack spreg="SPL,SPH" increment="post-dec"/>
  <port name="PORTB" pins="8" outreg="PORTB" dirreg="DDRB" inreg="PINB"/>
</mcu>
"#;

#[test]
fn avr_drives_portb0_through_resistor() {
    let mut dev = cs_mcu::Device::from_xml("AVR-1", AVR_MCU).unwrap();
    // LDI r16,1; OUT DDRB,r16; LDI r16,1; OUT PORTB,r16; RJMP -1
    let ldi_1 = 0xE001u16;
    let out_ddrb = 0xBB07; // OUT 0x17, r16
    let out_portb = 0xBB08; // OUT 0x18, r16
    let rjmp_self = 0xCFFF;
    dev.load_words(&[ldi_1, out_ddrb, ldi_1, out_portb, rjmp_self]);
    let mut c = Circuit::new();
    c.add_mcu("AVR-1", dev)
        .add_resistor("RL", 10_000.0)
        .add_ground("GND")
        .connect("AVR-1-PORTB0", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    c.solve().unwrap();
    assert!(
        c.pin_voltage("AVR-1-PORTB0").unwrap() < 1.0,
        "idle input should not drive the load"
    );
    c.run_ps(10_000_000).unwrap();
    assert!(
        logic_high(c.pin_voltage("AVR-1-PORTB0").unwrap()),
        "PORTB0 should be driven high, got {}",
        c.pin_voltage("AVR-1-PORTB0").unwrap()
    );
    let mcu = c.components.iter().find(|x| x.id == "AVR-1").unwrap();
    if let Kind::Mcu(m) = &mcu.kind {
        let pin = m
            .device
            .gpio_pins()
            .find(|p| p.name.ends_with("PORTB0"))
            .unwrap();
        assert!(pin.is_out);
        assert!(pin.out_state);
    } else {
        panic!("expected Kind::Mcu");
    }
}

const I51_MCU: &str = r#"
<mcu core="8051" data="256" prog="256" progword="1" inst_cycle="12" cpu_cycle="6" freq="12000000">
  <datablock start="0" end="0x7F"/>
  <regblock start="0x80" end="0xFF" streg="PSW">
    <register name="SP" addr="0x81" reset="00000111"/>
    <register name="P1" addr="0x90" reset="11111111"/>
    <register name="PSW" addr="0xD0" reset="0" bits="P,0,OV,RS0,RS1,F0,AC,Cy"/>
    <register name="ACC" addr="0xE0" reset="0"/>
  </regblock>
  <stack spreg="SP" increment="pre-inc"/>
  <port name="PORT1" pins="8" outreg="P1"/>
</mcu>
"#;

#[test]
fn i51_drives_p1_0_through_resistor() {
    let mut dev = cs_mcu::Device::from_xml("I51-1", I51_MCU).unwrap();
    // MOV P1, #0x01; SJMP $
    dev.load_words(&[0x75, 0x90, 0x01, 0x80, 0xFE]);
    let mut c = Circuit::new();
    c.add_mcu("I51-1", dev)
        .add_resistor("RL", 10_000.0)
        .add_ground("GND")
        .connect("I51-1-PORT10", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    c.solve().unwrap();
    c.run_ps(10_000_000).unwrap();
    assert!(
        logic_high(c.pin_voltage("I51-1-PORT10").unwrap()),
        "P1.0 should be driven high, got {}",
        c.pin_voltage("I51-1-PORT10").unwrap()
    );
    let mcu = c.components.iter().find(|x| x.id == "I51-1").unwrap();
    if let Kind::Mcu(m) = &mcu.kind {
        let pin = m
            .device
            .gpio_pins()
            .find(|p| p.name.ends_with("PORT10"))
            .unwrap();
        assert!(pin.is_out);
        assert!(pin.out_state);
    } else {
        panic!("expected Kind::Mcu");
    }
}

#[test]
fn i51_movx_xram_in_circuit() {
    let mut dev = cs_mcu::Device::from_xml("I51-1", I51_MCU).unwrap();
    // MOV A,#0x3C; MOV R0,#0x20; MOVX @R0,A; SJMP $
    // I51_MCU has no DPTR; @R0 is enough.
    dev.load_words(&[0x74, 0x3C, 0x78, 0x20, 0xF2, 0x80, 0xFE]);
    let mut c = Circuit::new();
    c.add_mcu("I51-1", dev)
        .add_resistor("RL", 10_000.0)
        .add_ground("GND")
        .connect("I51-1-PORT10", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    c.solve().unwrap();
    c.run_ps(20_000_000).unwrap();
    let mcu = c.components.iter().find(|x| x.id == "I51-1").unwrap();
    if let Kind::Mcu(m) = &mcu.kind {
        assert_eq!(m.device.xram()[0x20], 0x3C);
        assert_eq!(m.device.w(), 0x3C);
    } else {
        panic!("expected Kind::Mcu");
    }
}

const MCS65_MCU: &str = r#"
<mcu core="6502" data="16" prog="65536" progword="1" inst_cycle="1" freq="1000000">
  <regblock start="0" end="0">
    <register name="P1" addr="0x00" reset="0"/>
  </regblock>
  <port name="PORT1" pins="1" outreg="P1"/>
  <progblock>
    <progval addr="0xFFFC" value="0"/>
    <progval addr="0xFFFD" value="0"/>
  </progblock>
</mcu>
"#;

#[test]
fn mcs65_lda_imm_in_circuit() {
    let mut dev = cs_mcu::Device::from_xml("MCS65-1", MCS65_MCU).unwrap();
    dev.load_words(&[0xA9, 0x55]); // LDA #$55
    let mut c = Circuit::new();
    c.add_mcu("MCS65-1", dev)
        .add_resistor("RL", 10_000.0)
        .add_ground("GND")
        .connect("MCS65-1-PORT10", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    c.solve().unwrap();
    c.run_ps(80_000_000).unwrap();
    let mcu = c.components.iter().find(|x| x.id == "MCS65-1").unwrap();
    if let Kind::Mcu(m) = &mcu.kind {
        assert_eq!(m.device.w(), 0x55);
    } else {
        panic!("expected Kind::Mcu");
    }
}

const Z80_MCU: &str = r#"
<mcu core="Z80" data="16" prog="65536" progword="1" inst_cycle="1" freq="1000000">
  <regblock start="0" end="0">
    <register name="P1" addr="0x00" reset="0"/>
  </regblock>
  <port name="PORT1" pins="1" outreg="P1"/>
</mcu>
"#;

#[test]
fn z80_ld_a_imm_in_circuit() {
    let mut dev = cs_mcu::Device::from_xml("Z80-1", Z80_MCU).unwrap();
    dev.load_words(&[0x3E, 0x55]); // LD A,0x55
    let mut c = Circuit::new();
    c.add_mcu("Z80-1", dev)
        .add_resistor("RL", 10_000.0)
        .add_ground("GND")
        .connect("Z80-1-PORT10", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    c.solve().unwrap();
    c.run_ps(80_000_000).unwrap();
    let mcu = c.components.iter().find(|x| x.id == "Z80-1").unwrap();
    if let Kind::Mcu(m) = &mcu.kind {
        assert_eq!(m.device.w(), 0x55);
    } else {
        panic!("expected Kind::Mcu");
    }
}

const MCS65_BUS_MCU: &str = r#"
<mcu core="6502" data="1" prog="65536" progword="1" inst_cycle="1" freq="1000000">
  <progblock>
    <progval addr="0xFFFC" value="0"/>
    <progval addr="0xFFFD" value="0"/>
  </progblock>
  <ioport name="PORTA" pins="16"/>
  <ioport name="PORTD" pins="8"/>
  <ioport name="CPORT0" pins="RW,P0,P1,P2,SYNC,IRQ,NMI,RDY,SO"/>
</mcu>
"#;

#[test]
fn mcs65_sta_drives_data_bus() {
    let mut dev = cs_mcu::Device::from_xml("MCS65-1", MCS65_BUS_MCU).unwrap();
    // LDA #$55; STA $10; JMP $
    dev.load_words(&[0xA9, 0x55, 0x85, 0x10, 0x4C, 0x04, 0x00]);
    let mut c = Circuit::new();
    c.add_mcu("MCS65-1", dev)
        .add_resistor("RL", 10_000.0)
        .add_ground("GND")
        .connect("MCS65-1-CPORT0RW", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    c.solve().unwrap();
    c.run_ps(80_000_000).unwrap();
    let mcu = c.components.iter().find(|x| x.id == "MCS65-1").unwrap();
    if let Kind::Mcu(m) = &mcu.kind {
        assert_eq!(m.device.w(), 0x55);
        let rw = m.device.gpio_pins().find(|p| p.label == "RW").unwrap();
        assert!(rw.is_out, "RW stays an output");
        assert!(rw.out_state, "idle read after JMP $");
        let a0 = m
            .device
            .gpio_pins()
            .find(|p| p.name.ends_with("PORTA0"))
            .unwrap();
        assert!(a0.is_out, "PORTA is the address bus");
    } else {
        panic!("expected Kind::Mcu");
    }
    let v = c.pin_voltage("MCS65-1-CPORT0RW").unwrap();
    assert!(v > 2.5, "RW high (read) should drive the load, got {v}");
}

const Z80_BUS_MCU: &str = r#"
<mcu core="Z80" data="1" prog="65536" progword="1" inst_cycle="1" freq="1000000">
  <ioport name="PORTA" pins="16"/>
  <ioport name="PORTD" pins="8"/>
  <ioport name="CPORT0" pins="M1,MREQ,IORQ,RD,WR,RFSH,HALT,WAIT,INT,NMI,BUSRQ,BUSAK,RESET"/>
</mcu>
"#;

#[test]
fn z80_mreq_exists_on_netlist() {
    let mut dev = cs_mcu::Device::from_xml("Z80-1", Z80_BUS_MCU).unwrap();
    dev.load_words(&[0x3E, 0x55]); // LD A,0x55
    let mut c = Circuit::new();
    c.add_mcu("Z80-1", dev)
        .add_resistor("RL", 10_000.0)
        .add_ground("GND")
        .connect("Z80-1-CPORT0MREQ", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    c.solve().unwrap();
    c.run_ps(80_000_000).unwrap();
    let mcu = c.components.iter().find(|x| x.id == "Z80-1").unwrap();
    if let Kind::Mcu(m) = &mcu.kind {
        assert_eq!(m.device.w(), 0x55);
        let mreq = m.device.gpio_pins().find(|p| p.label == "MREQ").unwrap();
        assert!(mreq.is_out, "MREQ stays an output");
    } else {
        panic!("expected Kind::Mcu");
    }
    assert!(
        c.pin_voltage("Z80-1-CPORT0MREQ").is_some(),
        "MREQ is on the analog netlist"
    );
}

#[test]
fn esp32_gpio_w1ts_drives_load() {
    use crate::qemu::{ESP32_GPIO_START, QemuComp};
    use cs_qemu::SimAction;
    let mut c = Circuit::new();
    c.add_qemu_esp32("Esp32-1")
        .add_resistor("RL", 10_000.0)
        .add_ground("GND")
        .connect("Esp32-1-G00", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    c.solve().unwrap();
    assert!(
        c.pin_voltage("Esp32-1-G00").unwrap() < 1.0,
        "idle GPIO is an input"
    );
    {
        let q = c.qemu_mut("Esp32-1").unwrap();
        q.post(SimAction::Write, ESP32_GPIO_START + 0x24, 1, 1);
        q.process_pending();
        q.post(SimAction::Write, ESP32_GPIO_START + 0x08, 1, 1);
        q.process_pending();
    }
    // `solve()` would `reset_device_stamps`; `run_ps` restamps without wiping GPIO.
    c.run_ps(1).unwrap();
    let v = c.pin_voltage("Esp32-1-G00").unwrap();
    assert!(v > 2.5, "GPIO0 should be driven high, got {v}");
    let q = c.components.iter().find(|x| x.id == "Esp32-1").unwrap();
    if let Kind::QemuDevice(q) = &q.kind {
        assert_eq!(q.pins[0].mode, PinMode::Output);
        assert!(q.pins[0].get_out_state());
    } else {
        panic!("expected Kind::QemuDevice");
    }
    let _ = QemuComp::esp32("x");
}

#[test]
fn stm32_odr_drives_pa0() {
    use crate::qemu::STM32_GPIOA_START;
    use cs_qemu::SimAction;
    let mut c = Circuit::new();
    c.add_qemu_stm32("STM32-1", 1)
        .add_resistor("RL", 10_000.0)
        .add_ground("GND")
        .connect("STM32-1-PA0", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    c.solve().unwrap();
    {
        let q = c.qemu_mut("STM32-1").unwrap();
        // CRL: pin 0 MODE=11 CNF=00 → 0x3 (50 MHz push-pull output)
        q.post(SimAction::Write, STM32_GPIOA_START, 0x3, 1);
        q.process_pending();
        q.post(SimAction::Write, STM32_GPIOA_START + 0x0C, 1, 1);
        q.process_pending();
    }
    c.run_ps(1).unwrap();
    let v = c.pin_voltage("STM32-1-PA0").unwrap();
    assert!(v > 2.5, "PA0 should be driven high, got {v}");
}

#[test]
fn script_cpu_drives_out_pin() {
    use crate::script::ScriptCpu;
    let mut cpu = ScriptCpu::new("Script-1");
    cpu.pins.push(crate::digital::IoPin::input("Script-1-OUT"));
    cpu.set_script(
        r#"
            void reset() {
                IoPin@ p = component.getPin("OUT");
                p.setPinMode(3);
                p.setOutState(true);
            }
            "#,
    );
    let mut c = Circuit::new();
    c.add_script_cpu("Script-1", cpu)
        .add_resistor("RL", 10_000.0)
        .add_ground("GND")
        .connect("Script-1-OUT", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    c.solve().unwrap();
    let v = c.pin_voltage("Script-1-OUT").unwrap();
    assert!(v > 4.0, "script pin should be driven high, got {v}");
}

#[test]
fn sim1_scripted_mcu_xml_usart_spi_twi() {
    let xml = r#"
<mcu core="scripted" script="cpu.as" data="256" prog="64" inst_cycle="1" freq="16000000">
  <ioport name="P" pins="TX,RX,MOSI,MISO,SCK,SS,SDA,SCL"/>
  <usart name="UART0" number="0">
    <trunit type="tx" pin="TX"/>
    <trunit type="rx" pin="RX"/>
  </usart>
  <spi name="SPI0" pins="MOSI,MISO,SCK,SS"/>
  <twi name="TWI0" pins="SDA,SCL"/>
</mcu>
"#;
    let as_src = r#"
            void reset() {
                UART0.setBaudRate(1000000);
                UART0.setDataBits(8);
                UART0.sendByte(0x01);
                SPI0.setMode(1);
                TWI0.setAddress(0x42);
            }
        "#;
    let search = SubcSearch::default()
        .with_memory_mcu("scriptuart", xml)
        .with_memory_script("cpu.as", as_src);
    let src = r#"<circuit version="2.0.0" >
<item itemtype="MCU" CircId="scriptuart-1" Frequency="16 MHz" />
<item itemtype="Resistor" CircId="Resistor-1" Resistance="10 kΩ" />
<item itemtype="Ground" CircId="Ground-1" />
<item itemtype="Connector" uid="c1" startpinid="scriptuart-1-PTX" endpinid="Resistor-1-lPin" />
<item itemtype="Connector" uid="c2" startpinid="Resistor-1-rPin" endpinid="Ground-1-Gnd" />
</circuit>
"#;
    let mut c = Circuit::from_circ1_with(src, &search).unwrap();
    assert!(
        c.skipped().is_empty(),
        "scripted MCU skipped: {:?}",
        c.skipped()
    );
    match &c.components()[0].kind {
        Kind::ScriptCpu(s) => {
            assert_eq!(s.usarts.len(), 1);
            assert_eq!(s.spis.len(), 1);
            assert_eq!(s.twis.len(), 1);
        }
        other => panic!("expected ScriptCpu, got {other:?}"),
    }
    c.solve().unwrap();
    match &c.components()[0].kind {
        Kind::ScriptCpu(s) => {
            assert_eq!(s.spis[0].module.mode, crate::digital::SpiMode::Master);
            assert_eq!(s.twis[0].module.address, 0x42);
        }
        _ => panic!("expected ScriptCpu after solve"),
    }
    let v = c.pin_voltage("scriptuart-1-PTX").expect("TX pin");
    assert!(v < 1.0, "UART start bit should be low, got {v}");
}

#[test]
fn sim1_mcu_from_memory_pgm() {
    let search = SubcSearch::default().with_memory_mcu("pic14test", PIC14_MCU);
    let src = r#"<circuit version="2.0.0" >
<item itemtype="MCU" CircId="pic14test-1" Frequency="4 MHz" savePGM="true" pgm="5763,389,4739,12289,133,10245," />
<item itemtype="Resistor" CircId="Resistor-1" Resistance="10 kΩ" />
<item itemtype="Ground" CircId="Ground-1" />
<item itemtype="Connector" uid="c1" startpinid="pic14test-1-PORTA0" endpinid="Resistor-1-lPin" />
<item itemtype="Connector" uid="c2" startpinid="Resistor-1-rPin" endpinid="Ground-1-Gnd" />
</circuit>
"#;
    let mut c = Circuit::from_circ1_with(src, &search).unwrap();
    assert!(
        !c.skipped().iter().any(|s| s.starts_with("MCU")),
        "skipped {:?}",
        c.skipped()
    );
    let mcu = c.components.iter().find(|x| x.id == "pic14test-1").unwrap();
    if let Kind::Mcu(m) = &mcu.kind {
        assert!((m.device.freq - 4e6).abs() < 1.0);
        assert_eq!(m.device.flash_word(0), Some(0x1683));
        assert_eq!(m.device.flash_word(4), Some(0x0085));
    } else {
        panic!("expected Kind::Mcu");
    }
    c.solve().unwrap();
    c.run_ps(10_000_000).unwrap();
    assert!(
        logic_high(c.pin_voltage("pic14test-1-PORTA0").unwrap()),
        "PORTA0 should be driven high, got {}",
        c.pin_voltage("pic14test-1-PORTA0").unwrap()
    );
}

#[test]
fn sim1_mcu_missing_is_skipped() {
    let src = r#"<circuit version="2.0.0" >
<item itemtype="MCU" CircId="nope-1" />
</circuit>
"#;
    let c = Circuit::from_circ1(src).unwrap();
    assert!(
        c.skipped().iter().any(|s| s.starts_with("MCU:nope-1")),
        "skipped {:?}",
        c.skipped()
    );
    assert_eq!(c.component_count(), 0);
}

#[test]
fn sim1_mcu_hex_from_circuit_dir() {
    let dir = std::env::temp_dir().join(format!("cs-mcu-sim1-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("pic14test")).unwrap();
    std::fs::write(dir.join("pic14test").join("pic14test.mcu"), PIC14_MCU).unwrap();
    let words = [0x1683u16, 0x0185, 0x1283, 0x3001, 0x0085, 0x2805];
    std::fs::write(dir.join("porta.hex"), cs_mcu::encode_hex(0, &words, 16)).unwrap();
    let sim1 = r#"<circuit version="2.0.0" >
<item itemtype="MCU" CircId="pic14test-1" Frequency="4 MHz" Program="porta.hex" Auto_Load="true" />
<item itemtype="Resistor" CircId="Resistor-1" Resistance="10 kΩ" />
<item itemtype="Ground" CircId="Ground-1" />
<item itemtype="Connector" uid="c1" startpinid="pic14test-1-PORTA0" endpinid="Resistor-1-lPin" />
<item itemtype="Connector" uid="c2" startpinid="Resistor-1-rPin" endpinid="Ground-1-Gnd" />
</circuit>
"#;
    let path = dir.join("porta.sim1");
    std::fs::write(&path, sim1).unwrap();
    let mut c = Circuit::load_circuit_path(&path).unwrap();
    assert!(
        !c.skipped().iter().any(|s| s.starts_with("MCU")),
        "skipped {:?}",
        c.skipped()
    );
    c.solve().unwrap();
    c.run_ps(10_000_000).unwrap();
    assert!(
        logic_high(c.pin_voltage("pic14test-1-PORTA0").unwrap()),
        "PORTA0 should be driven high, got {}",
        c.pin_voltage("pic14test-1-PORTA0").unwrap()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sim1_mcu_from_catalog_xml() {
    let dir = std::env::temp_dir().join(format!("cs-circ-mcu-cat-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("AVR")).unwrap();
    std::fs::write(
        dir.join("avr.xml"),
        r#"<itemlib>
            <itemset category="AVR" type="MCU">
                <item name="tiny13" data="AVR/tiny13" />
            </itemset>
            </itemlib>"#,
    )
    .unwrap();
    std::fs::write(dir.join("AVR").join("tiny13.mcu"), PIC14_MCU).unwrap();
    let mut catalog = crate::catalog::Catalog::new();
    catalog.load_dir(&dir);
    let src = r#"<circuit version="2.0.0" >
<item itemtype="MCU" CircId="tiny13-1" Frequency="4 MHz" />
</circuit>
"#;
    let search = SubcSearch::default().with_catalog(catalog);
    let c = Circuit::from_circ1_with(src, &search).unwrap();
    assert!(
        !c.skipped().iter().any(|s| s.starts_with("MCU")),
        "skipped {:?}",
        c.skipped()
    );
    let mcu = c.components.iter().find(|x| x.id == "tiny13-1").unwrap();
    match &mcu.kind {
        Kind::Mcu(m) => assert_eq!(m.device.gpio_pins().count(), 5),
        _ => panic!("expected Kind::Mcu"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn function_output_drives_load_in_one_solve() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VA", 5.0)
        .add_comp(Comp {
            id: "F1".into(),
            kind: Kind::Function(FunctionState::new("F1", 1, "A")),
        })
        .add_comp(Comp {
            id: "F2".into(),
            kind: Kind::Function(FunctionState::new("F2", 1, "A")),
        })
        .add_resistor("R1", 10_000.0)
        .add_resistor("R2", 10_000.0)
        .add_ground("GND")
        .connect("VA-outnod", "F1-in0")
        .connect("F1-out0", "F2-in0")
        .connect("F1-out0", "R1-lPin")
        .connect("R2-lPin", "F2-out0")
        .connect("R1-rPin", "GND-Gnd")
        .connect("R2-rPin", "GND-Gnd");
    c.solve().unwrap();
    assert!(logic_high(c.pin_voltage("F1-out0").unwrap()));
    assert!(
        logic_high(c.pin_voltage("F2-out0").unwrap()),
        "second stage must restamp inside the same solve"
    );
}

#[test]
fn dac_full_scale_drives_output_node() {
    let mut c = Circuit::new();
    let dac = DacState::new("DAC", 8, 5.0);
    c.add_fixed_volt("VA", 5.0)
        .add_comp(Comp {
            id: "DAC".into(),
            kind: Kind::Dac(dac),
        })
        .add_resistor("RL", 10_000.0)
        .add_ground("GND")
        .connect("DAC-out0", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    for i in 0..8 {
        c.connect("VA-outnod", format!("DAC-in{i}"));
    }
    c.solve().unwrap();
    let v = c.pin_voltage("DAC-out0").unwrap();
    assert!((v - 5.0).abs() < 1e-3, "dac out {v}");
}

#[test]
fn counter_terminal_count_drives_load() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VA", 5.0)
        .add_comp(Comp {
            id: "CNT".into(),
            kind: Kind::Counter(CounterState::new("CNT", 1, 1)),
        })
        .add_resistor("RL", 10_000.0)
        .add_ground("GND")
        .connect("CNT-out0", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    c.solve().unwrap();
    assert!(logic_low(c.pin_voltage("CNT-out0").unwrap()));
    c.connect("VA-outnod", "CNT-in0");
    c.solve().unwrap();
    assert!(logic_high(c.pin_voltage("CNT-out0").unwrap()));
}

#[test]
fn clock_square_wave_toggles_each_half_period() {
    let mut c = Circuit::new();
    c.add_comp(Comp {
        id: "CLK".into(),
        kind: Kind::Clock {
            voltage: 5.0,
            freq_khz: 1.0,
            state: false,
        },
    })
    .add_resistor("RL", 10_000.0)
    .add_ground("GND")
    .connect("CLK-outnod", "RL-lPin")
    .connect("RL-rPin", "GND-Gnd");
    assert!(c.has_time_sources());
    c.solve().unwrap();
    assert!(logic_low(c.pin_voltage("CLK-outnod").unwrap()));
    // 1 kHz: period 1 ms, first edge at 0.5 ms. The level is derived from time,
    // so the first half stays low.
    c.run_ps(500_000_000).unwrap();
    assert!(logic_high(c.pin_voltage("CLK-outnod").unwrap()));
    c.run_ps(500_000_000).unwrap();
    assert!(logic_low(c.pin_voltage("CLK-outnod").unwrap()));
}

fn relay_kind(
    r_coil: f64,
    i_on: f64,
    i_off: f64,
    norm_close: bool,
    double_throw: bool,
    poles: usize,
) -> Kind {
    Kind::Relay {
        norm_close,
        double_throw,
        poles,
        i_on,
        i_off,
        r_coil,
        inductance: 0.0,
        coil_i: 0.0,
        active: false,
        state: Default::default(),
    }
}

#[test]
fn relay_pulls_in_from_coil_current_and_holds() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VC", 1.0)
        .add_fixed_volt("VS", 5.0)
        .add_comp(Comp {
            id: "RY".into(),
            kind: relay_kind(50.0, 0.02, 0.01, false, false, 1),
        })
        .add_resistor("RL", 1_000.0)
        .add_ground("GND")
        .connect("VC-outnod", "RY-lPin")
        .connect("RY-rPin", "GND-Gnd")
        .connect("VS-outnod", "RY-c1")
        .connect("RY-c2", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    // 1 V / 50 Ω = 20 mA, which is i_on. A 100 Ω coil would stay open.
    c.solve().unwrap();
    let closed = c.pin_voltage("RL-lPin").unwrap();
    assert!(closed > 4.5, "contact should close, got {closed}");

    if let Kind::FixedVolt { voltage } = &mut c.comp_mut("VC").unwrap().kind {
        *voltage = 0.75;
    }
    // 0.75 V / 50 Ω = 15 mA, between i_off and i_on.
    c.re_solve().unwrap();
    let held = c.pin_voltage("RL-lPin").unwrap();
    assert!(held > 4.5, "hysteresis should hold the contact, got {held}");

    if let Kind::FixedVolt { voltage } = &mut c.comp_mut("VC").unwrap().kind {
        *voltage = 0.2;
    }
    c.re_solve().unwrap();
    let open = c.pin_voltage("RL-lPin").unwrap();
    assert!(open.abs() < 0.05, "contact should drop out, got {open}");
}

#[test]
fn relay_inductance_delays_pull_in_until_the_coil_current_rises() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VC", 5.0)
        .add_fixed_volt("VS", 5.0)
        .add_comp(Comp {
            id: "RY".into(),
            kind: Kind::Relay {
                norm_close: false,
                double_throw: false,
                poles: 1,
                i_on: 0.02,
                i_off: 0.01,
                r_coil: 100.0,
                inductance: 0.1,
                coil_i: 0.0,
                active: false,
                state: Default::default(),
            },
        })
        .add_resistor("RL", 1_000.0)
        .add_ground("GND")
        .connect("VC-outnod", "RY-lPin")
        .connect("RY-rPin", "GND-Gnd")
        .connect("VS-outnod", "RY-c1")
        .connect("RY-c2", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    c.solve().unwrap();
    assert!(
        c.pin_voltage("RL-lPin").unwrap().abs() < 0.05,
        "a 0.1 H coil should not pull in on the first DC solve"
    );
    // tau = L/R = 1 ms. 20 mA is about half a time constant of the 50 mA steady current.
    c.run_ps(2_000_000_000).unwrap();
    let closed = c.pin_voltage("RL-lPin").unwrap();
    assert!(
        closed > 4.5,
        "coil current should pull in by 2 ms, got {closed}"
    );
}

#[test]
fn relay_normally_closed_and_second_pole() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VS", 5.0)
        .add_comp(Comp {
            id: "RY".into(),
            kind: relay_kind(100.0, 0.02, 0.01, true, false, 2),
        })
        .add_resistor("RL0", 1_000.0)
        .add_resistor("RL1", 1_000.0)
        .add_ground("GND")
        .connect("VS-outnod", "RY-c1")
        .connect("VS-outnod", "RY-c1p1")
        .connect("RY-c2", "RL0-lPin")
        .connect("RY-c2p1", "RL1-lPin")
        .connect("RL0-rPin", "GND-Gnd")
        .connect("RL1-rPin", "GND-Gnd");
    c.solve().unwrap();
    assert!(c.pin_voltage("RL0-lPin").unwrap() > 4.5);
    assert!(c.pin_voltage("RL1-lPin").unwrap() > 4.5);

    c.add_fixed_volt("VC", 5.0)
        .connect("VC-outnod", "RY-lPin")
        .connect("RY-rPin", "GND-Gnd");
    c.solve().unwrap();
    assert!(
        c.pin_voltage("RL0-lPin").unwrap().abs() < 0.05,
        "coil current should open a normally-closed contact"
    );
    assert!(c.pin_voltage("RL1-lPin").unwrap().abs() < 0.05);
}

#[test]
fn relay_double_throw_swaps_contacts() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VS", 5.0)
        .add_comp(Comp {
            id: "RY".into(),
            kind: relay_kind(100.0, 0.02, 0.01, false, true, 1),
        })
        .add_resistor("RNO", 1_000.0)
        .add_resistor("RNC", 1_000.0)
        .add_ground("GND")
        .connect("VS-outnod", "RY-c1")
        .connect("RY-c2", "RNO-lPin")
        .connect("RY-c3", "RNC-lPin")
        .connect("RNO-rPin", "GND-Gnd")
        .connect("RNC-rPin", "GND-Gnd");
    c.solve().unwrap();
    assert!(c.pin_voltage("RNO-lPin").unwrap().abs() < 0.05);
    assert!(c.pin_voltage("RNC-lPin").unwrap() > 4.5);

    c.add_fixed_volt("VC", 5.0)
        .connect("VC-outnod", "RY-lPin")
        .connect("RY-rPin", "GND-Gnd");
    c.solve().unwrap();
    assert!(c.pin_voltage("RNO-lPin").unwrap() > 4.5);
    assert!(c.pin_voltage("RNC-lPin").unwrap().abs() < 0.05);
}

#[test]
fn csource_scales_control_voltage_and_current() {
    let mut voltage = Circuit::new();
    voltage
        .add_fixed_volt("VCTRL", 1.5)
        .add_comp(Comp {
            id: "CS".into(),
            kind: Kind::Csource {
                control_pins: true,
                curr_source: false,
                curr_control: false,
                gain: 2.0,
                volt: 9.0,
                current: 1.0,
                ctrl: 0.0,
                sense_ohms: 1.0,
            },
        })
        .add_resistor("RL", 1_000.0)
        .add_ground("GND")
        .connect("VCTRL-outnod", "CS-cpPin")
        .connect("CS-cmPin", "GND-Gnd")
        .connect("CS-s2Pin", "GND-Gnd")
        .connect("CS-s1Pin", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    voltage.solve().unwrap();
    let v = voltage.pin_voltage("CS-s1Pin").unwrap();
    assert!((v - 3.0).abs() < 1e-3, "vcvs out {v}");

    let mut current = Circuit::new();
    current
        .add_fixed_volt("VCTRL", 2.0)
        .add_comp(Comp {
            id: "CS".into(),
            kind: Kind::Csource {
                control_pins: true,
                curr_source: true,
                curr_control: false,
                gain: 0.01,
                volt: 0.0,
                current: 1.0,
                ctrl: 0.0,
                sense_ohms: 1.0,
            },
        })
        .add_resistor("RL", 100.0)
        .add_ground("GND")
        .connect("VCTRL-outnod", "CS-cpPin")
        .connect("CS-cmPin", "GND-Gnd")
        .connect("CS-s2Pin", "GND-Gnd")
        .connect("CS-s1Pin", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    current.solve().unwrap();
    let v = current.pin_voltage("CS-s1Pin").unwrap();
    assert!(
        (v - 2.0).abs() < 1e-3,
        "vccs into 100 Ω should be 2 V, got {v}"
    );

    let mut fixed = Circuit::new();
    fixed
        .add_comp(Comp {
            id: "CS".into(),
            kind: Kind::Csource {
                control_pins: false,
                curr_source: false,
                curr_control: false,
                gain: 10.0,
                volt: 3.3,
                current: 1.0,
                ctrl: 0.0,
                sense_ohms: 1.0,
            },
        })
        .add_resistor("RL", 1_000.0)
        .add_ground("GND")
        .connect("CS-s2Pin", "GND-Gnd")
        .connect("CS-s1Pin", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    fixed.solve().unwrap();
    let v = fixed.pin_voltage("CS-s1Pin").unwrap();
    assert!((v - 3.3).abs() < 1e-3, "fixed source {v}");
}

#[test]
fn csource_current_control_uses_sense_branch() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VCTRL", 5.0)
        .add_resistor("RS", 4.0)
        .add_comp(Comp {
            id: "CS".into(),
            kind: Kind::Csource {
                control_pins: true,
                curr_source: true,
                curr_control: true,
                gain: 0.1,
                volt: 0.0,
                current: 0.0,
                ctrl: 0.0,
                sense_ohms: 1.0,
            },
        })
        .add_resistor("RL", 10.0)
        .add_ground("GND")
        .connect("VCTRL-outnod", "RS-lPin")
        .connect("RS-rPin", "CS-cpPin")
        .connect("CS-cmPin", "GND-Gnd")
        .connect("CS-s2Pin", "GND-Gnd")
        .connect("CS-s1Pin", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    c.solve().unwrap();
    // 5 V across 4 Ω + 1 Ω sense is 1 A. Gain 0.1 A/A into 10 Ω is 1 V.
    let v = c.pin_voltage("CS-s1Pin").unwrap();
    assert!((v - 1.0).abs() < 1e-2, "cccs out {v}");
}

fn rgb_kind() -> Kind {
    Kind::RgbLed {
        common_anode: false,
        leds: [
            LedState::configured(2.4, 0.6, 0.03, false),
            LedState::configured(2.4, 0.6, 0.03, false),
            LedState::configured(2.4, 0.6, 0.03, false),
        ],
    }
}

#[test]
fn led_arrays_stay_dark_until_forward_biased() {
    let mut idle = Circuit::new();
    idle.add_comp(Comp {
        id: "RGB".into(),
        kind: rgb_kind(),
    })
    .add_resistor("R", 10_000.0)
    .add_ground("GND")
    .connect("RGB-cPin", "GND-Gnd")
    .connect("RGB-rPin", "R-lPin")
    .connect("R-rPin", "GND-Gnd");
    idle.solve().unwrap();
    let v = idle.pin_voltage("RGB-rPin").unwrap();
    assert!(v.abs() < 0.05, "unpowered rgb pin injected {v} V");

    let mut forward = Circuit::new();
    forward
        .add_fixed_volt("V", 5.0)
        .add_resistor("R", 220.0)
        .add_comp(Comp {
            id: "RGB".into(),
            kind: rgb_kind(),
        })
        .add_ground("GND")
        .connect("V-outnod", "R-lPin")
        .connect("R-rPin", "RGB-rPin")
        .connect("RGB-cPin", "GND-Gnd");
    forward.solve().unwrap();
    let v = forward.pin_voltage("RGB-rPin").unwrap();
    assert!(
        (2.2..2.8).contains(&v),
        "forward drop should sit near 2.4 V, got {v}"
    );

    let mut bar = Circuit::new();
    bar.add_fixed_volt("V", 5.0)
        .add_resistor("R", 220.0)
        .add_comp(Comp {
            id: "BAR".into(),
            kind: Kind::LedBar {
                segments: 2,
                grounded: true,
                leds: LedState::dies(2, 2.4, 0.6, 0.03, true),
            },
        })
        .add_ground("GND")
        .connect("V-outnod", "R-lPin")
        .connect("R-rPin", "BAR-lPin0")
        .connect("BAR-lPin1", "GND-Gnd");
    bar.solve().unwrap();
    let von = bar.pin_voltage("BAR-lPin0").unwrap();
    let voff = bar.pin_voltage("BAR-lPin1").unwrap();
    assert!((2.2..2.8).contains(&von), "bar segment {von}");
    assert!(voff.abs() < 0.05, "undriven bar segment {voff}");

    let mut seg = Circuit::new();
    seg.add_fixed_volt("V", 5.0)
        .add_resistor("R", 220.0)
        .add_comp(Comp {
            id: "SS".into(),
            kind: Kind::SevenSegment {
                common_anode: false,
                num_displays: 1,
                leds: LedState::dies(seven_segment_die_count(1), 2.4, 0.6, 0.02, false),
            },
        })
        .add_ground("GND")
        .connect("V-outnod", "R-lPin")
        .connect("R-rPin", "SS-a")
        .connect("SS-com", "GND-Gnd")
        .connect("SS-pin_b", "GND-Gnd");
    seg.solve().unwrap();
    let va = seg.pin_voltage("SS-a").unwrap();
    let vb = seg.pin_voltage("SS-pin_b").unwrap();
    assert!((2.2..2.8).contains(&va), "alias segment {va}");
    assert!(vb.abs() < 0.05, "undriven canonical segment {vb}");
}

#[test]
fn stepper_angle_follows_energized_coil() {
    let mut c = Circuit::new();
    c.add_fixed_volt("V", 5.0)
        .add_comp(Comp {
            id: "M".into(),
            kind: Kind::Stepper {
                bipolar: false,
                steps: 32,
                resistance: 100.0,
                angle: 0.0,
                state: Default::default(),
            },
        })
        .add_ground("GND")
        .connect("M-PinA1", "GND-Gnd")
        .connect("M-PinA2", "GND-Gnd")
        .connect("M-PinB2", "GND-Gnd")
        .connect("M-PinCo", "GND-Gnd")
        .connect("V-outnod", "M-PinB1");
    c.solve().unwrap();
    let angle = |c: &Circuit| match c.comp("M").unwrap().kind {
        Kind::Stepper { angle, .. } => angle,
        _ => panic!("stepper"),
    };
    assert!(angle(&c).abs() < 1e-6);
    c.run_ps(1_000_000_000).unwrap();
    let mid = angle(&c);
    assert!(
        (1.5..4.0).contains(&mid),
        "1 ms should move part of one step, got {mid}"
    );
    c.run_ps(50_000_000_000).unwrap();
    let settled = angle(&c);
    assert!(
        (10.0..12.5).contains(&settled),
        "B coil should settle one step (11.25°), got {settled}"
    );
}

#[test]
fn lamp_filament_warms_from_cold_resistance() {
    let mut c = Circuit::new();
    c.add_fixed_volt("V", 12.0)
        .add_comp(Comp {
            id: "L".into(),
            kind: Kind::Lamp {
                voltage: 12.0,
                power: 2.4,
                r_cold: 5.0,
                resistance: 5.0,
                heat: 0.0,
                tau: 0.02,
            },
        })
        .add_ground("GND")
        .connect("V-outnod", "L-lPin")
        .connect("L-rPin", "GND-Gnd");
    c.solve().unwrap();
    let resistance = |c: &Circuit| match c.comp("L").unwrap().kind {
        Kind::Lamp { resistance, .. } => resistance,
        _ => panic!("lamp"),
    };
    assert!((resistance(&c) - 5.0).abs() < 1e-6);
    c.dt = 1e-3;
    c.run_ps(200_000_000_000).unwrap();
    let hot = resistance(&c);
    assert!(
        (50.0..65.0).contains(&hot),
        "hot resistance should approach V²/P = 60 Ω, got {hot}"
    );
    c.re_solve().unwrap();
    let i = c.current_out_of_pin("L-lPin").unwrap().abs();
    assert!(i < 0.4, "warm filament current {i}");
}

fn set_volt(c: &mut Circuit, id: &str, volts: f64) {
    if let Kind::FixedVolt { voltage } = &mut c.comp_mut(id).unwrap().kind {
        *voltage = volts;
    }
}

#[test]
fn pcd8544_spi_byte_lands_in_ram() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VR", 5.0)
        .add_fixed_volt("VC", 0.0)
        .add_fixed_volt("VD", 5.0)
        .add_fixed_volt("VS", 0.0)
        .add_fixed_volt("VK", 0.0)
        .add_comp(Comp::pcd8544("LCD", 50, 4))
        .connect("VR-outnod", "LCD-PinRst")
        .connect("VC-outnod", "LCD-PinCs")
        .connect("VD-outnod", "LCD-PinDc")
        .connect("VS-outnod", "LCD-PinSi")
        .connect("VK-outnod", "LCD-PinScl");
    c.solve().unwrap();
    let byte = 0xA5u8;
    for i in (0..8).rev() {
        set_volt(&mut c, "VS", if byte & (1 << i) == 0 { 0.0 } else { 5.0 });
        c.re_solve().unwrap();
        set_volt(&mut c, "VK", 5.0);
        c.re_solve().unwrap();
        set_volt(&mut c, "VK", 0.0);
        c.re_solve().unwrap();
    }
    match &c.comp("LCD").unwrap().kind {
        Kind::Pcd8544(p) => assert_eq!(p.ram[0][0], 0xA5),
        _ => panic!("pcd8544"),
    }
}

#[test]
fn ks0108_parallel_write_lands_in_left_ram() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VR", 5.0)
        .add_fixed_volt("VC1", 5.0)
        .add_fixed_volt("VC2", 0.0)
        .add_fixed_volt("VRW", 0.0)
        .add_fixed_volt("VD", 5.0)
        .add_fixed_volt("VE", 0.0)
        .add_comp(Comp::ks0108("GL", 128, 64))
        .connect("VR-outnod", "GL-PinRst")
        .connect("VC1-outnod", "GL-PinCs1")
        .connect("VC2-outnod", "GL-PinCs2")
        .connect("VRW-outnod", "GL-PinRW")
        .connect("VD-outnod", "GL-PinDC")
        .connect("VE-outnod", "GL-PinEn");
    let byte = 0xA5u8;
    for bit in 0..8 {
        let id = format!("D{bit}");
        c.add_fixed_volt(&id, if byte & (1 << bit) == 0 { 0.0 } else { 5.0 });
        c.connect(format!("{id}-outnod"), format!("GL-dataPin{bit}"));
    }
    c.solve().unwrap();
    set_volt(&mut c, "VE", 5.0);
    c.re_solve().unwrap();
    set_volt(&mut c, "VE", 0.0);
    c.re_solve().unwrap();
    match &c.comp("GL").unwrap().kind {
        Kind::Ks0108(k) => assert_eq!(k.left_ram[0][0], 0xA5),
        _ => panic!("ks0108"),
    }
}

fn i2c_start(c: &mut Circuit) {
    c.solve().unwrap();
    c.re_solve().unwrap();
    set_volt(c, "VSDA", 0.0);
    c.re_solve().unwrap();
}

fn i2c_bit(c: &mut Circuit, one: bool) {
    set_volt(c, "VSCL", 0.0);
    c.re_solve().unwrap();
    set_volt(c, "VSDA", if one { 5.0 } else { 0.0 });
    c.re_solve().unwrap();
    set_volt(c, "VSCL", 5.0);
    c.re_solve().unwrap();
}

fn i2c_byte(c: &mut Circuit, byte: u8, sda_pin: &str) -> f64 {
    for i in (0..8).rev() {
        i2c_bit(c, byte & (1 << i) != 0);
    }
    set_volt(c, "VSCL", 0.0);
    set_volt(c, "VSDA", 5.0);
    c.re_solve().unwrap();
    let ack = c.pin_voltage(sda_pin).unwrap();
    set_volt(c, "VSCL", 5.0);
    c.re_solve().unwrap();
    ack
}

fn i2c_stop(c: &mut Circuit) {
    set_volt(c, "VSCL", 0.0);
    set_volt(c, "VSDA", 0.0);
    c.re_solve().unwrap();
    set_volt(c, "VSCL", 5.0);
    c.re_solve().unwrap();
    set_volt(c, "VSDA", 5.0);
    c.re_solve().unwrap();
}

#[test]
fn aip31068_i2c_writes_a_character_and_acks() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VSCL", 5.0)
        .add_fixed_volt("VSDA", 5.0)
        .add_resistor("RP", 4_700.0)
        .add_comp(Comp::aip31068("LCD", 2, 16))
        .connect("VSCL-outnod", "LCD-PinSCL")
        .connect("VSDA-outnod", "RP-lPin")
        .connect("RP-rPin", "LCD-PinSDA");
    i2c_start(&mut c);
    let ack = i2c_byte(&mut c, 0x7C, "LCD-PinSDA");
    assert!(ack < 0.25, "address ack should pull SDA, got {ack}");
    let _ = i2c_byte(&mut c, 0x40, "LCD-PinSDA");
    let _ = i2c_byte(&mut c, b'A', "LCD-PinSDA");
    i2c_stop(&mut c);
    match &c.comp("LCD").unwrap().kind {
        Kind::Aip31068(a) => assert_eq!(a.hd44780.ddram[0], b'A'),
        _ => panic!("aip31068"),
    }
}

#[test]
fn sh1107_i2c_writes_a_ram_byte() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VSCL", 5.0)
        .add_fixed_volt("VSDA", 5.0)
        .add_resistor("RP", 4_700.0)
        .add_comp(Comp::sh1107("OLED", 128, 128))
        .connect("VSCL-outnod", "OLED-PinSck")
        .connect("VSDA-outnod", "RP-lPin")
        .connect("RP-rPin", "OLED-PinSda");
    i2c_start(&mut c);
    let ack = i2c_byte(&mut c, 0x78, "OLED-PinSda");
    assert!(ack < 0.25, "address ack should pull SDA, got {ack}");
    let _ = i2c_byte(&mut c, 0x40, "OLED-PinSda");
    let _ = i2c_byte(&mut c, 0xA5, "OLED-PinSda");
    i2c_stop(&mut c);
    match &c.comp("OLED").unwrap().kind {
        Kind::Sh1107(s) => assert_eq!(s.ddram[32][0], 0xA5),
        _ => panic!("sh1107"),
    }
}

#[test]
fn i2c_to_parallel_write_drives_the_port_pins() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VSCL", 5.0)
        .add_fixed_volt("VSDA", 5.0)
        .add_resistor("RP", 4_700.0)
        .add_resistor("R0", 10_000.0)
        .add_resistor("R4", 10_000.0)
        .add_ground("GND")
        .add_comp(Comp {
            id: "IO".to_string(),
            kind: Kind::I2CToParallel(crate::digital::I2CToParallelState::new("IO", 0x50)),
        })
        .connect("VSCL-outnod", "IO-in1")
        .connect("VSDA-outnod", "RP-lPin")
        .connect("RP-rPin", "IO-in0")
        .connect("IO-out0", "R0-lPin")
        .connect("R0-rPin", "GND-Gnd")
        .connect("IO-out4", "R4-lPin")
        .connect("R4-rPin", "GND-Gnd");
    i2c_start(&mut c);
    let ack = i2c_byte(&mut c, 0xA0, "IO-in0");
    assert!(ack < 0.25, "address ack should pull SDA, got {ack}");
    let _ = i2c_byte(&mut c, 0x0F, "IO-in0");
    i2c_stop(&mut c);
    let low = c.pin_voltage("IO-out4").unwrap();
    let high = c.pin_voltage("IO-out0").unwrap();
    let latch = match &c.comp("IO").unwrap().kind {
        Kind::I2CToParallel(p) => p.out_latch,
        _ => 0,
    };
    assert_eq!(latch, 0x0F, "written byte should land in the port latch");
    assert!(low < 0.5, "bit 4 should be driven low, got {low}");
    assert!(high > 4.0, "bit 0 should be driven high, got {high}");
}

#[test]
fn max72xx_latches_a_digit_and_ws2812_stores_a_pixel() {
    let mut mx = Circuit::new();
    mx.add_fixed_volt("VD", 0.0)
        .add_fixed_volt("VK", 0.0)
        .add_fixed_volt("VC", 5.0)
        .add_comp(Comp::max72xx("MX", 1, "Yellow"))
        .add_ground("GND")
        .connect("VD-outnod", "MX-din")
        .connect("VK-outnod", "MX-clk")
        .connect("VC-outnod", "MX-cs")
        .connect("MX-gnd", "GND-Gnd");
    mx.solve().unwrap();
    set_volt(&mut mx, "VC", 0.0);
    mx.re_solve().unwrap();
    let word = 0x01A5u16;
    for i in (0..16).rev() {
        set_volt(&mut mx, "VD", if word & (1 << i) == 0 { 0.0 } else { 5.0 });
        mx.re_solve().unwrap();
        set_volt(&mut mx, "VK", 5.0);
        mx.re_solve().unwrap();
        set_volt(&mut mx, "VK", 0.0);
        mx.re_solve().unwrap();
    }
    set_volt(&mut mx, "VC", 5.0);
    mx.re_solve().unwrap();
    match &mx.comp("MX").unwrap().kind {
        Kind::Max72xx { fb, .. } => {
            assert_eq!(fb.digits[0][0], 0xA5);
            assert!(fb.hex().starts_with("A5"));
        }
        _ => panic!("max72xx"),
    }

    let mut px = Circuit::new();
    px.add_fixed_volt("VD", 0.0)
        .add_resistor("RL", 10_000.0)
        .add_comp(Comp::ws2812("PX", 1, 1, 1, 50_000, 400, 850, 850, 400))
        .add_ground("GND")
        .connect("VD-outnod", "PX-din")
        .connect("PX-gnd", "GND-Gnd")
        .connect("PX-dout", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    px.run_ps(1).unwrap();
    let bits = [false; 8].into_iter().chain([true; 8]).chain([false; 8]);
    for bit in bits {
        set_volt(&mut px, "VD", 5.0);
        px.update().unwrap();
        px.circ_time += if bit { 800_000 } else { 400_000 };
        set_volt(&mut px, "VD", 0.0);
        px.update().unwrap();
        px.circ_time += if bit { 400_000 } else { 850_000 };
    }
    // Bit 25 rising edge validates bit 24's low period and latches pixel 0.
    set_volt(&mut px, "VD", 5.0);
    px.update().unwrap();
    match &px.comp("PX").unwrap().kind {
        Kind::Ws2812 { fb, .. } => assert_eq!(fb.pixels[0], [255, 0, 0]),
        _ => panic!("ws2812"),
    }
    px.circ_time += 800_000;
    set_volt(&mut px, "VD", 0.0);
    px.update().unwrap();
    // Reset latches the final pending forwarded bit into DOUT and resets bit_index.
    px.run_ps(60_000_000).unwrap();
    assert!(
        px.pin_voltage("PX-dout").unwrap() > 4.0,
        "forwarded 1 should drive DOUT"
    );
    match &px.comp("PX").unwrap().kind {
        Kind::Ws2812 { fb, .. } => {
            assert_eq!(fb.bit_index, 0);
            assert_eq!(fb.pixels[0], [255, 0, 0]);
        }
        _ => panic!("ws2812"),
    }
}

#[test]
fn sr04_echo_width_follows_slider_and_in_pin() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VCC", 5.0)
        .add_fixed_volt("VT", 0.0)
        .add_fixed_volt("VI", 0.10)
        .add_resistor("RL", 10_000.0)
        .add_comp(Comp::sr04("SR", 0.5, true))
        .add_ground("GND")
        .connect("VCC-outnod", "SR-vccpin")
        .connect("VT-outnod", "SR-trigpin")
        .connect("VI-outnod", "SR-inpin")
        .connect("SR-gndpin", "GND-Gnd")
        .connect("SR-outpin", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    c.run_ps(1).unwrap();
    set_volt(&mut c, "VT", 5.0);
    c.update().unwrap();
    assert!(c.pin_voltage("SR-outpin").unwrap() > 4.5);
    let half = (0.5_f64 / 343.0 * 1e12).round() as u64;
    c.run_ps(half).unwrap();
    assert!(c.pin_voltage("SR-outpin").unwrap() > 4.5, "echo still high");
    c.run_ps(half.saturating_mul(3)).unwrap();
    assert!(c.pin_voltage("SR-outpin").unwrap() < 0.1, "echo should end");

    if let Kind::Sr04 { use_slider, .. } = &mut c.comp_mut("SR").unwrap().kind {
        *use_slider = false;
    }
    set_volt(&mut c, "VT", 0.0);
    c.update().unwrap();
    set_volt(&mut c, "VT", 5.0);
    c.update().unwrap();
    let short = (0.1_f64 / 343.0 * 1e12).round() as u64;
    c.run_ps(short).unwrap();
    assert!(c.pin_voltage("SR-outpin").unwrap() > 4.5);
    c.run_ps(short.saturating_mul(3)).unwrap();
    assert!(c.pin_voltage("SR-outpin").unwrap() < 0.1);
}

#[test]
fn dht22_drives_the_sensirion_frame() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VH", 5.0)
        .add_resistor("RP", 4_700.0)
        .add_comp(Comp::dht22("DH", "DHT22", 22.5, 68.5))
        .connect("VH-outnod", "RP-lPin")
        .connect("RP-rPin", "DH-inPin");
    c.run_ps(1).unwrap();
    set_volt(&mut c, "VH", 0.0);
    c.update().unwrap();
    c.run_ps(1_500_000_000).unwrap();
    set_volt(&mut c, "VH", 5.0);
    c.update().unwrap();
    match &c.comp("DH").unwrap().kind {
        Kind::Dht22 { link, .. } => {
            assert_eq!(link.frame, crate::digital::dht_frame("DHT22", 22.5, 68.5));
        }
        _ => panic!("dht"),
    }
    c.run_ps(40_000_000).unwrap();
    assert!(
        c.pin_voltage("DH-inPin").unwrap() < 0.2,
        "response starts low"
    );
    c.run_ps(20_000_000_000).unwrap();
    match &c.comp("DH").unwrap().kind {
        Kind::Dht22 { pin_driven, .. } => assert!(!pin_driven),
        _ => panic!("dht"),
    }
    assert!(c.pin_voltage("DH-inPin").unwrap() > 4.0);
}

#[test]
fn ds18b20_presence_and_scratchpad_follow_the_one_wire() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VH", 5.0)
        .add_resistor("RP", 4_700.0)
        .add_comp(Comp::ds18b20("OW", "28FF2B450000", 22.0))
        .connect("VH-outnod", "RP-lPin")
        .connect("RP-rPin", "OW-inPin");
    c.run_ps(1).unwrap();

    let hold = |c: &mut Circuit, ps: u64| {
        set_volt(c, "VH", 0.0);
        c.update().unwrap();
        c.run_ps(ps).unwrap();
    };
    let release = |c: &mut Circuit| {
        set_volt(c, "VH", 5.0);
        c.update().unwrap();
    };
    hold(&mut c, 500_000_000);
    release(&mut c);
    c.run_ps(40_000_000).unwrap();
    assert!(c.pin_voltage("OW-inPin").unwrap() < 0.2, "presence pulse");
    c.run_ps(120_000_000).unwrap();
    assert!(c.pin_voltage("OW-inPin").unwrap() > 4.0);

    let write = |c: &mut Circuit, one: bool| {
        hold(c, if one { 5_000_000 } else { 60_000_000 });
        release(c);
        c.run_ps(10_000_000).unwrap();
    };
    for byte in [0xCCu8, 0xBE] {
        for bit in 0..8 {
            write(&mut c, byte & (1 << bit) != 0);
        }
    }
    match &c.comp("OW").unwrap().kind {
        Kind::Ds18b20 { wire, .. } => {
            assert_eq!(wire.scratch[0], 0x60);
            assert_eq!(wire.scratch[1], 0x01);
        }
        _ => panic!("ds18"),
    }
    let mut raw = 0u16;
    for i in 0..16 {
        hold(&mut c, 2_000_000);
        release(&mut c);
        if c.pin_voltage("OW-inPin").unwrap() > 2.0 {
            raw |= 1 << i;
        }
        c.run_ps(60_000_000).unwrap();
    }
    assert_eq!(raw, 0x0160);
}

#[test]
fn ds1621_tout_tracks_the_thresholds() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VDD", 5.0)
        .add_resistor("RL", 10_000.0)
        .add_comp(Comp::ds1621("TS", 22.5))
        .add_ground("GND")
        .connect("VDD-outnod", "TS-PinVdd")
        .connect("TS-PinGnd", "GND-Gnd")
        .connect("TS-outPin0", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    c.solve().unwrap();
    assert!(c.pin_voltage("TS-outPin0").unwrap() < 0.1);
    if let Kind::Ds1621 { temp, .. } = &mut c.comp_mut("TS").unwrap().kind {
        *temp = 31.0;
    }
    c.re_solve().unwrap();
    assert!(c.pin_voltage("TS-outPin0").unwrap() > 4.5);
    if let Kind::Ds1621 { temp, .. } = &mut c.comp_mut("TS").unwrap().kind {
        *temp = 9.0;
    }
    c.re_solve().unwrap();
    assert!(c.pin_voltage("TS-outPin0").unwrap() < 0.1);
}

#[test]
fn ds1307_sqw_toggles_at_its_frequency() {
    let mut c = Circuit::new();
    c.add_resistor("RL", 10_000.0)
        .add_comp(Comp::ds1307("RTC", true))
        .add_ground("GND")
        .connect("RTC-PinSQW", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    if let Kind::Ds1307 {
        sqw_freq,
        sqw_enabled,
        bus,
        ..
    } = &mut c.comp_mut("RTC").unwrap().kind
    {
        *sqw_freq = 1_000.0;
        *sqw_enabled = true;
        assert!(!bus.seeded);
    }
    c.run_ps(1).unwrap();
    assert!(c.pin_voltage("RTC-PinSQW").unwrap() < 0.1);
    match &c.comp("RTC").unwrap().kind {
        Kind::Ds1307 { bus, .. } => assert!(bus.seeded),
        _ => panic!("rtc"),
    }
    c.run_ps(500_000_000).unwrap();
    assert!(c.pin_voltage("RTC-PinSQW").unwrap() > 4.5);
    c.run_ps(500_000_000).unwrap();
    assert!(c.pin_voltage("RTC-PinSQW").unwrap() < 0.1);
}

#[test]
fn esp01_answers_at_with_ok() {
    let mut c = Circuit::new();
    c.add_fixed_volt("VRX", 5.0)
        .add_resistor("RR", 4_700.0)
        .add_resistor("RT", 10_000.0)
        .add_comp(Comp::esp01("ESP", 500_000, false))
        .add_ground("GND")
        .connect("VRX-outnod", "RR-lPin")
        .connect("RR-rPin", "ESP-pin1")
        .connect("ESP-pin0", "RT-lPin")
        .connect("RT-rPin", "GND-Gnd");
    c.run_ps(1).unwrap();
    let idle = c.pin_voltage("ESP-pin0").unwrap();
    assert!((idle - 3.3).abs() < 0.05, "TX idles high, got {idle}");
    let bit = 2_000_000u64;
    for byte in [b'A', b'T', b'\r', b'\n'] {
        set_volt(&mut c, "VRX", 0.0);
        c.update().unwrap();
        for i in 0..8 {
            let one = byte & (1 << i) != 0;
            set_volt(&mut c, "VRX", if one { 5.0 } else { 0.0 });
            c.update().unwrap();
            c.run_ps(if i == 0 { bit + bit / 2 } else { bit }).unwrap();
        }
        set_volt(&mut c, "VRX", 5.0);
        c.update().unwrap();
        c.run_ps(bit).unwrap();
    }
    assert!(c.pin_voltage("ESP-pin0").unwrap() < 0.2, "OK start bit");
    let mut seen = 0u8;
    for i in 0..8 {
        c.run_ps(bit).unwrap();
        if c.pin_voltage("ESP-pin0").unwrap() > 2.0 {
            seen |= 1 << i;
        }
    }
    assert_eq!(seen, b'O');
}

#[test]
fn bcd_to_dec_output_enable_blanks_the_selected_line() {
    fn decoder(active_low: bool) -> Circuit {
        let mut c = Circuit::new();
        c.add_comp(Comp {
            id: "U1".into(),
            kind: Kind::BcdToDec(BcdToDecState::new("U1", false, active_low)),
        })
        .add_resistor("RL", 10_000.0)
        .add_ground("GND")
        .connect("U1-out0", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
        c
    }

    let mut enabled = decoder(false);
    enabled.solve().unwrap();
    assert!(
        logic_high(enabled.pin_voltage("U1-out0").unwrap()),
        "unconnected OE stays enabled"
    );
    enabled
        .add_fixed_volt("OE", 5.0)
        .connect("OE-outnod", "U1-in4");
    enabled.solve().unwrap();
    assert!(logic_low(enabled.pin_voltage("U1-out0").unwrap()));

    let mut active_low = decoder(true);
    active_low.solve().unwrap();
    assert!(
        logic_low(active_low.pin_voltage("U1-out0").unwrap()),
        "active-low selected output rests low"
    );
    active_low
        .add_fixed_volt("OE", 5.0)
        .connect("OE-outnod", "U1-in4");
    active_low.solve().unwrap();
    assert!(
        logic_high(active_low.pin_voltage("U1-out0").unwrap()),
        "blanked active-low outputs rest high"
    );
}

#[test]
fn header_and_socket_rows_pass_voltage_and_stay_apart() {
    for (id, kind) in [
        ("H", Kind::Header { pins_count: 2 }),
        ("S", Kind::Socket { pins_count: 2 }),
    ] {
        let mut c = Circuit::new();
        c.add_comp(Comp {
            id: id.into(),
            kind,
        })
        .add_fixed_volt("VA", 5.0)
        .add_fixed_volt("VB", 3.0)
        .add_ground("GND")
        .connect("VA-outnod", format!("{id}-pin0"))
        .connect("VB-outnod", format!("{id}-pin1"))
        .add_resistor("R0", 1_000.0)
        .connect(format!("{id}-pin2"), "R0-lPin")
        .connect("R0-rPin", "GND-Gnd")
        .add_resistor("R1", 1_000.0)
        .connect(format!("{id}-pin3"), "R1-lPin")
        .connect("R1-rPin", "GND-Gnd");
        c.solve().unwrap();
        approx(c.pin_voltage(&format!("{id}-pin2")).unwrap(), 5.0);
        approx(c.pin_voltage(&format!("{id}-pin3")).unwrap(), 3.0);
    }
}

#[test]
fn bus_trunk_is_one_spine_and_lines_stay_apart() {
    let mut c = Circuit::new();
    c.add_comp(Comp {
        id: "B".into(),
        kind: Kind::Bus { width: 2 },
    })
    .add_fixed_volt("VLINE", 5.0)
    .add_fixed_volt("VTRUNK", 2.0)
    .add_ground("GND")
    .connect("VLINE-outnod", "B-ePin1")
    .connect("VTRUNK-outnod", "B-ePin0")
    .add_resistor("RL", 1_000.0)
    .connect("B-ePin2", "RL-lPin")
    .connect("RL-rPin", "GND-Gnd")
    .add_resistor("RT", 1_000.0)
    .connect("B-busPinI", "RT-lPin")
    .connect("RT-rPin", "GND-Gnd");
    c.solve().unwrap();
    approx(c.pin_voltage("B-ePin1").unwrap(), 5.0);
    approx(c.pin_voltage("B-ePin2").unwrap(), 0.0);
    approx(c.pin_voltage("B-ePin0").unwrap(), 2.0);
    approx(c.pin_voltage("B-busPinI").unwrap(), 2.0);
}

#[test]
fn chained_buses_share_overlapping_lines_only() {
    let mut c = Circuit::new();
    c.add_comp(Comp {
        id: "A".into(),
        kind: Kind::Bus { width: 2 },
    })
    .add_comp(Comp {
        id: "B".into(),
        kind: Kind::Bus { width: 2 },
    })
    .add_comp(Comp {
        id: "C".into(),
        kind: Kind::Bus { width: 1 },
    })
    .add_fixed_volt("V0", 5.0)
    .add_fixed_volt("V1", 3.0)
    .add_ground("GND")
    .connect("A-busPinI", "B-ePin0")
    .connect("B-busPinI", "C-ePin0")
    .connect("V0-outnod", "A-ePin1")
    .connect("V1-outnod", "A-ePin2")
    .add_resistor("R1", 1_000.0)
    .connect("C-ePin1", "R1-lPin")
    .connect("R1-rPin", "GND-Gnd")
    .add_resistor("R2", 1_000.0)
    .connect("B-ePin2", "R2-lPin")
    .connect("R2-rPin", "GND-Gnd");
    c.solve().unwrap();
    approx(c.pin_voltage("B-ePin1").unwrap(), 5.0);
    approx(c.pin_voltage("C-ePin1").unwrap(), 5.0);
    approx(c.pin_voltage("A-ePin2").unwrap(), 3.0);
    approx(c.pin_voltage("B-ePin2").unwrap(), 3.0);
    assert!(c.pin_voltage("C-ePin2").is_none());
    approx(c.pin_voltage("A-ePin0").unwrap(), 0.0);
    approx(c.pin_voltage("C-busPinI").unwrap(), 0.0);
}

#[test]
fn named_net_regroup_keeps_voltage_stamps_and_other_channels() {
    let mut c = Circuit::new();
    c.add_fixed_volt("V1", 5.0)
        .add_resistor("R1", 1_000.0)
        .add_fixed_volt("V2", 2.0)
        .add_resistor("R2", 1_000.0)
        .add_ground("GND")
        .add_voltmeter("VM1", false)
        .add_voltmeter("VM2", false)
        .add_oscope("Scope1")
        .add_tunnel("T1", "SIG", "T1-pin")
        .add_tunnel("Tm", "SIG", "Tm-pin")
        .add_tunnel("T2", "OTHER", "T2-pin")
        .add_flipflop_d("FF1")
        .connect("V1-outnod", "R1-lPin")
        .connect("R1-rPin", "GND-Gnd")
        .connect("V2-outnod", "R2-lPin")
        .connect("R2-rPin", "GND-Gnd")
        .connect("VM1-lPin", "V1-outnod")
        .connect("VM1-rPin", "GND-Gnd")
        .connect("VM2-lPin", "Tm-pin")
        .connect("VM2-rPin", "GND-Gnd")
        .connect("V1-outnod", "T1-pin")
        .connect("V2-outnod", "T2-pin");
    c.solve().unwrap();
    approx(c.pin_voltage("R1-lPin").unwrap(), 5.0);
    approx(c.pin_voltage("VM2-lPin").unwrap(), 5.0);
    let vm1_n = c.instruments.meters.get("VM1").unwrap().n;
    let vm2_n = c.instruments.meters.get("VM2").unwrap().n;
    assert!(vm1_n > 0 && vm2_n > 0);

    if let Kind::FlipFlop(ff) = &mut c.comp_mut("FF1").unwrap().kind {
        assert!(!ff.q0);
        ff.q.set_out_state(true);
    }
    {
        let scope = c.instruments.scopes.get_mut("Scope1").unwrap();
        // Two changes, so the earlier one stays readable after the next sample
        // extends the last stamp.
        scope.push(
            0.001,
            &[1.0, 2.0, 0.0, 0.0],
            &[true, true, false, false],
            -1,
            0.0,
            true,
            0.1,
        );
        scope.push(
            0.002,
            &[1.5, 2.5, 0.0, 0.0],
            &[true, true, false, false],
            -1,
            0.0,
            true,
            0.1,
        );
    }

    let joined = Kind::Oscope {
        connect_gnd: true,
        input_imped: 10.0,
        buffer_size: crate::instruments::SCOPE_DEFAULT_BUFFER_SIZE,
        tunnels: [
            "SIG".to_string(),
            String::new(),
            String::new(),
            String::new(),
        ],
    };
    assert!(c.update_component_kind("Scope1", &joined));
    approx(c.pin_voltage("R1-lPin").unwrap(), 5.0);
    let scope = c.instruments.scopes.get("Scope1").unwrap();
    let kept = scope.sample_at(0.002);
    assert_eq!(
        (scope.connected.clone(), kept),
        (vec![false, true, false, false], vec![0.0, 2.5, 0.0, 0.0]),
        "channel 1 should be wiped and channel 2 kept"
    );
    assert_eq!(c.instruments.meters.get("VM1").unwrap().n, vm1_n);
    assert_eq!(c.instruments.meters.get("VM2").unwrap().n, vm2_n);
    if let Kind::FlipFlop(ff) = &c.comp("FF1").unwrap().kind {
        assert!(ff.q.get_out_state());
    }

    // The new sample is later than the kept history. `re_solve` reads `time`.
    c.time = 0.003;
    c.re_solve().unwrap();
    approx(c.pin_voltage("R1-lPin").unwrap(), 5.0);
    if let Kind::FlipFlop(ff) = &c.comp("FF1").unwrap().kind {
        assert!(
            ff.q.get_out_state(),
            "regroup must not re-init the flip-flop"
        );
    }
    let scope = c.instruments.scopes.get("Scope1").unwrap();
    let traced = scope.sample_at(0.002);
    approx(traced[0], 0.0);
    approx(traced[1], 2.0);
    let latest = scope.last_values();
    approx(latest[0], 5.0);
    approx(latest[1], 0.0);
    assert!(scope.connected[0]);
    assert!(!scope.connected[1]);

    let missing = Kind::Oscope {
        connect_gnd: true,
        input_imped: 10.0,
        buffer_size: crate::instruments::SCOPE_DEFAULT_BUFFER_SIZE,
        tunnels: [
            "NOWHERE".to_string(),
            String::new(),
            String::new(),
            String::new(),
        ],
    };
    assert!(c.update_component_kind("Scope1", &missing));
    c.time = 0.004;
    c.re_solve().unwrap();
    assert!(
        !c.instruments.scopes.get("Scope1").unwrap().connected[0],
        "a tunnel name with no partner is an open channel"
    );
    if let Kind::FlipFlop(ff) = &c.comp("FF1").unwrap().kind {
        assert!(ff.q.get_out_state());
    }

    let moved = Kind::Tunnel {
        name: "OTHER".to_string(),
        pin_id: String::new(),
    };
    let vm1_before_move = c.instruments.meters.get("VM1").unwrap().n;
    assert!(c.update_component_kind("Tm", &moved));
    assert_eq!(
        c.instruments.meters.get("VM2").unwrap().n,
        0,
        "VM2 left SIG for OTHER"
    );
    assert_eq!(c.instruments.meters.get("VM1").unwrap().n, vm1_before_move);
    approx(c.pin_voltage("R1-lPin").unwrap(), 5.0);
    approx(c.pin_voltage("R2-lPin").unwrap(), 2.0);
    approx(c.pin_voltage("VM2-lPin").unwrap(), 2.0);
    c.time = 0.005;
    c.re_solve().unwrap();
    approx(c.pin_voltage("VM2-lPin").unwrap(), 2.0);
    approx(c.pin_voltage("R1-lPin").unwrap(), 5.0);
    if let Kind::FlipFlop(ff) = &c.comp("FF1").unwrap().kind {
        assert!(ff.q.get_out_state());
    }
}

#[test]
fn test_serial_term_tx_and_rx_loopback() {
    let _guard = serial::test_lock();
    let mut c = Circuit::new();
    c.add_serial_term("Term1", 9600);
    // Loopback wire: Term1-tx -> Term1-rx
    c.connect("Term1-tx", "Term1-rx");

    c.solve().unwrap();
    let tx_v = c.pin_voltage("Term1-tx").expect("Term1-tx voltage");
    assert!(tx_v > 4.5, "UART TX should idle high near 5V, got {tx_v}");
    assert!(c.current_out_of_pin("Term1-tx").is_some());
    assert!(c.current_out_of_pin("Term1-rx").is_some());

    // Clear previous logs
    serial::clear("Term1:Terminal");
    serial::clear("Term1");

    // Send 'A' from the terminal
    serial::send_text("Term1:Terminal", "A");

    // Run for 12 bit times at 9600 baud (~1.25 ms)
    c.run_ps(1_300_000_000).unwrap();

    let out = serial::out_text("Term1:Terminal");
    assert!(
        out.contains('A'),
        "Expected 'A' in terminal output, got: {out:?}"
    );
}

#[test]
fn test_serial_port_tx_and_rx_loopback() {
    let _guard = serial::test_lock();
    let mut c = Circuit::new();
    c.add_serial_port("SP1", "COM1", 19200);
    // Loopback wire: SP1-tx -> SP1-rx
    c.connect("SP1-tx", "SP1-rx");

    c.solve().unwrap();
    let tx_v = c.pin_voltage("SP1-tx").expect("SP1-tx voltage");
    assert!(tx_v > 4.5, "UART TX should idle high near 5V, got {tx_v}");
    assert!(c.current_out_of_pin("SP1-tx").is_some());
    assert!(c.current_out_of_pin("SP1-rx").is_some());

    // Clear previous logs
    serial::clear("SP1:Serial");
    serial::clear("SP1");

    // Send 'OK' from the serial monitor
    serial::send_text("SP1:Serial", "OK");

    // Run for 25 bit times at 19200 baud (~1.3 ms)
    c.run_ps(1_500_000_000).unwrap();

    let out = serial::out_text("SP1:Serial");
    assert!(
        out.contains("OK"),
        "Expected 'OK' in serial monitor output, got: {out:?}"
    );
}

#[test]
fn test_sd_card_in_circuit_spi_cmd0() {
    let mut c = Circuit::new();
    c.add_ground("GND").add_sdcard("SD1", "");
    assert!(c.set_component_memory_bytes("SD1", &[0xAA, 0xBB, 0xCC, 0xDD]));
    assert!(c.set_component_memory_byte("SD1", 4, 0xEE));
    let mem = c.component_memory_bytes("SD1").expect("SD1 memory");
    assert_eq!(&mem[..5], &[0xAA, 0xBB, 0xCC, 0xDD, 0xEE]);

    // Controllable sources for CS, SCK, MOSI
    c.add_fixed_volt("V_CS", 5.0)
        .add_fixed_volt("V_CK", 0.0)
        .add_fixed_volt("V_DI", 5.0)
        .add_fixed_volt("V_PU", 3.3)
        .add_resistor("R_PU", 10_000.0)
        .connect("V_CS-outnod", "SD1-PinCS")
        .connect("V_CK-outnod", "SD1-PinCK")
        .connect("V_DI-outnod", "SD1-PinDI")
        .connect("V_PU-outnod", "R_PU-lPin")
        .connect("R_PU-rPin", "SD1-PinDO");

    c.solve().unwrap();
    let do_v = c.pin_voltage("SD1-PinDO").unwrap();
    assert!(
        do_v > 3.0,
        "PinDO should be pulled up near 3.3V, got {do_v}"
    );

    // Select card: CS = 0V
    set_volt(&mut c, "V_CS", 0.0);
    c.re_solve().unwrap();

    let spi_bit = |c: &mut Circuit, di: bool| -> bool {
        set_volt(c, "V_DI", if di { 3.3 } else { 0.0 });
        set_volt(c, "V_CK", 3.3);
        c.re_solve().unwrap();
        let sample = c.pin_voltage("SD1-PinDO").unwrap() > 2.0;
        set_volt(c, "V_CK", 0.0);
        c.re_solve().unwrap();
        sample
    };

    let spi_byte = |c: &mut Circuit, b: u8| -> u8 {
        let mut rx = 0u8;
        for i in 0..8 {
            let di = (b & (0x80 >> i)) != 0;
            if spi_bit(c, di) {
                rx |= 0x80 >> i;
            }
        }
        rx
    };

    // Send CMD0: 0x40, 0x00, 0x00, 0x00, 0x00, 0x95
    spi_byte(&mut c, 0x40);
    spi_byte(&mut c, 0x00);
    spi_byte(&mut c, 0x00);
    spi_byte(&mut c, 0x00);
    spi_byte(&mut c, 0x00);
    spi_byte(&mut c, 0x95);

    // Read turnaround byte
    let turn = spi_byte(&mut c, 0xFF);
    assert_eq!(turn, 0xFF);

    // Read R1 response byte: 0x01 (in idle state)
    let r1 = spi_byte(&mut c, 0xFF);
    assert_eq!(
        r1, 0x01,
        "Expected R1=0x01 (in idle state), got: 0x{r1:02X}"
    );
    assert!(c.current_out_of_pin("SD1-PinDO").is_some());
}

#[test]
fn test_tft_display_in_circuit_spi() {
    let mut c = Circuit::new();
    c.add_ground("GND")
        .add_tft_display("TFT1", "ILI9341", 10, 10, 1.0, false);

    // Control sources: CS, DC, CK, DI, RS
    c.add_fixed_volt("V_CS", 5.0)
        .add_fixed_volt("V_DC", 0.0)
        .add_fixed_volt("V_CK", 0.0)
        .add_fixed_volt("V_DI", 0.0)
        .add_fixed_volt("V_RS", 5.0)
        .connect("V_CS-outnod", "TFT1-PinCS")
        .connect("V_DC-outnod", "TFT1-PinDC")
        .connect("V_CK-outnod", "TFT1-PinCK")
        .connect("V_DI-outnod", "TFT1-PinDI")
        .connect("V_RS-outnod", "TFT1-PinRS");

    c.solve().unwrap();

    // Select TFT: CS = 0V
    set_volt(&mut c, "V_CS", 0.0);
    c.re_solve().unwrap();

    let send_byte = |c: &mut Circuit, dc: bool, b: u8| {
        set_volt(c, "V_DC", if dc { 3.3 } else { 0.0 });
        for i in 0..8 {
            let di = (b & (0x80 >> i)) != 0;
            set_volt(c, "V_DI", if di { 3.3 } else { 0.0 });
            set_volt(c, "V_CK", 3.3);
            c.re_solve().unwrap();
            set_volt(c, "V_CK", 0.0);
            c.re_solve().unwrap();
        }
    };

    // CASET (0x2A): cols 2..2
    send_byte(&mut c, false, 0x2A);
    send_byte(&mut c, true, 0x00);
    send_byte(&mut c, true, 2);
    send_byte(&mut c, true, 0x00);
    send_byte(&mut c, true, 2);

    // RASET (0x2B): rows 3..3
    send_byte(&mut c, false, 0x2B);
    send_byte(&mut c, true, 0x00);
    send_byte(&mut c, true, 3);
    send_byte(&mut c, true, 0x00);
    send_byte(&mut c, true, 3);

    // RAMWR (0x2C): 1 pixel Red (0xF800)
    send_byte(&mut c, false, 0x2C);
    send_byte(&mut c, true, 0xF8);
    send_byte(&mut c, true, 0x00);

    // Verify pixel in TFT element framebuffer
    match &c.comp("TFT1").unwrap().kind {
        Kind::TftDisplay { tft, .. } => {
            let idx = 3 * 10 + 2;
            assert_eq!(
                tft.fb[idx], 0xF800,
                "Pixel at (2, 3) should be Red (0xF800)"
            );
        }
        _ => panic!("Expected Kind::TftDisplay"),
    }
}

#[test]
fn test_pcf8833_in_circuit_spi() {
    let mut c = Circuit::new();
    c.add_ground("GND").add_pcf8833("LCD1", 10, 10);

    // Control sources: CS, CLK, DATA, RESET
    c.add_fixed_volt("V_CS", 5.0)
        .add_fixed_volt("V_CK", 0.0)
        .add_fixed_volt("V_DI", 0.0)
        .add_fixed_volt("V_RS", 5.0)
        .connect("V_CS-outnod", "LCD1-PinCS")
        .connect("V_CK-outnod", "LCD1-PinCLK")
        .connect("V_DI-outnod", "LCD1-PinDATA")
        .connect("V_RS-outnod", "LCD1-PinRESET");

    c.solve().unwrap();

    // Select LCD: CS = 0V
    set_volt(&mut c, "V_CS", 0.0);
    c.re_solve().unwrap();

    let send_9bit = |c: &mut Circuit, dc: bool, byte: u8| {
        // Bit 0: D/C
        set_volt(c, "V_DI", if dc { 3.3 } else { 0.0 });
        set_volt(c, "V_CK", 3.3);
        c.re_solve().unwrap();
        set_volt(c, "V_CK", 0.0);
        c.re_solve().unwrap();

        // Bits 1..8: data
        for i in 0..8 {
            let di = (byte & (0x80 >> i)) != 0;
            set_volt(c, "V_DI", if di { 3.3 } else { 0.0 });
            set_volt(c, "V_CK", 3.3);
            c.re_solve().unwrap();
            set_volt(c, "V_CK", 0.0);
            c.re_solve().unwrap();
        }
    };

    // CASET (0x2A): col 4..4
    send_9bit(&mut c, false, 0x2A);
    send_9bit(&mut c, true, 4);
    send_9bit(&mut c, true, 4);

    // RASET (0x2B): row 7..7
    send_9bit(&mut c, false, 0x2B);
    send_9bit(&mut c, true, 7);
    send_9bit(&mut c, true, 7);

    // RAMWR (0x2C): 1 pixel Green (0x07E0)
    send_9bit(&mut c, false, 0x2C);
    send_9bit(&mut c, true, 0x07);
    send_9bit(&mut c, true, 0xE0);

    // Verify pixel in PCF8833 element framebuffer
    match &c.comp("LCD1").unwrap().kind {
        Kind::Pcf8833Display { pcf, .. } => {
            let idx = 7 * 10 + 4;
            assert_eq!(
                pcf.tft.fb[idx], 0x07E0,
                "Pixel at (4, 7) should be Green (0x07E0)"
            );
        }
        _ => panic!("Expected Kind::Pcf8833Display"),
    }
}

#[test]
fn diac_breakback_voltage_hold_and_turn_off() {
    // Vbo = 30 V, Breakback = 10 V => V_on = 20 V, Ron = 500 Ω, I_hold = 10 mA.
    let mut c = Circuit::new();
    let mut d = Comp::diac("D1");
    if let Kind::Diac { ref mut state } = d.kind {
        state.v_breakover = 30.0;
        state.breakback_v = 10.0;
        state.res_on = 500.0;
        state.hold_curr = 0.01;
    }
    c.add_fixed_volt("VIN", 40.0)
        .add_comp(d)
        .add_resistor("RL", 500.0)
        .add_ground("GND")
        .connect("VIN-outnod", "D1-lPin")
        .connect("D1-rPin", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");

    c.solve().unwrap();
    c.step().unwrap();
    // Conducting: I = (40 - 20) / (500 + 500) = 20 mA, Vout = 10.0 V, V_diac = 30.0 V
    let v_out = c.pin_voltage("RL-lPin").unwrap();
    assert!(
        (v_out - 10.0).abs() < 0.1,
        "expected Vout=10V with V_on=20V, got {v_out}"
    );

    // Lower supply below breakover (28 V): I = (28 - 20) / 1000 = 8 mA < 10 mA -> extinguishes!
    set_volt(&mut c, "VIN", 28.0);
    c.step().unwrap();
    let v_off = c.pin_voltage("RL-lPin").unwrap();
    assert!(
        v_off.abs() < 0.05,
        "DIAC should turn off when current drops below I_hold, got {v_off}"
    );

    // Trigger again at +40 V, then reverse polarity to -10 V -> must turn off on reversal.
    set_volt(&mut c, "VIN", 40.0);
    c.step().unwrap();
    assert!((c.pin_voltage("RL-lPin").unwrap() - 10.0).abs() < 0.1);
    set_volt(&mut c, "VIN", -10.0);
    c.step().unwrap();
    assert!(
        c.pin_voltage("RL-lPin").unwrap().abs() < 0.05,
        "DIAC should extinguish on current reversal"
    );
}

#[test]
fn ws2812_t0l_t1l_timing_and_final_bit_reset_latch() {
    let mut px = Circuit::new();
    px.add_fixed_volt("VD", 0.0)
        .add_comp(Comp::ws2812("PX", 1, 1, 1, 50_000, 400, 850, 850, 400))
        .add_ground("GND")
        .connect("VD-outnod", "PX-din")
        .connect("PX-gnd", "GND-Gnd");
    px.run_ps(1).unwrap();

    // 1. Too-short low pulse (150 ns < T0L/2 = 425 ns, < T1L/2 = 200 ns): frame rejected.
    let green_bits = [true; 8].into_iter().chain([false; 16]);
    for bit in green_bits {
        set_volt(&mut px, "VD", 5.0);
        px.update().unwrap();
        px.circ_time += if bit { 800_000 } else { 400_000 };
        set_volt(&mut px, "VD", 0.0);
        px.update().unwrap();
        px.circ_time += 150_000;
    }
    px.run_ps(60_000_000).unwrap();
    match &px.comp("PX").unwrap().kind {
        Kind::Ws2812 { fb, .. } => assert_eq!(fb.pixels[0], [0, 0, 0]),
        _ => panic!("ws2812"),
    }

    // 2. Valid T0L/T1L low pulses with NO 25th pulse: final bit (blue LSB = 1) latches on reset.
    let mut blue_lsb = [false; 24];
    blue_lsb[23] = true;
    for bit in blue_lsb {
        set_volt(&mut px, "VD", 5.0);
        px.update().unwrap();
        px.circ_time += if bit { 800_000 } else { 400_000 };
        set_volt(&mut px, "VD", 0.0);
        px.update().unwrap();
        px.circ_time += if bit { 400_000 } else { 850_000 };
    }
    px.run_ps(60_000_000).unwrap();
    match &px.comp("PX").unwrap().kind {
        Kind::Ws2812 { fb, .. } => {
            assert_eq!(fb.pixels[0], [0, 0, 1]);
            assert_eq!(fb.bit_index, 0);
        }
        _ => panic!("ws2812"),
    }
}

#[test]
fn keypad_diodes_unidirectional_conduction_and_dir() {
    let run_case = |diodes: bool, dir: bool, drive_row: bool| -> f64 {
        let mut c = Circuit::new();
        let mut kp = Comp::keypad("KP", 2, 2, "1234", diodes, dir);
        if let Kind::KeyPad {
            ref mut pressed, ..
        } = kp.kind
        {
            *pressed = Some((0, 0)); // Row 0 = Pin0, Col 0 = Pin2
        }
        c.add_fixed_volt("V", 5.0)
            .add_resistor("RL", 1000.0)
            .add_ground("GND")
            .add_comp(kp);
        if drive_row {
            c.connect("V-outnod", "KP-Pin0")
                .connect("KP-Pin2", "RL-lPin")
                .connect("RL-rPin", "GND-Gnd");
        } else {
            c.connect("V-outnod", "KP-Pin2")
                .connect("KP-Pin0", "RL-lPin")
                .connect("RL-rPin", "GND-Gnd");
        }
        c.solve().unwrap();
        c.pin_voltage("RL-lPin").unwrap()
    };

    // Without diodes: conducts both ways (~5 V).
    assert!(run_case(false, false, true) > 4.9);
    assert!(run_case(false, false, false) > 4.9);

    // Diodes enabled, dir=false (row -> col): conducts row->col (~4.3 V), blocks col->row (~0 V).
    let fwd_rc = run_case(true, false, true);
    let rev_rc = run_case(true, false, false);
    assert!(
        fwd_rc > 3.8 && fwd_rc < 4.7,
        "row->col forward diode should drop ~0.6-0.8V, got {fwd_rc}"
    );
    assert!(
        rev_rc < 0.05,
        "row->col diode should block col->row, got {rev_rc}"
    );

    // Diodes enabled, dir=true (col -> row): blocks row->col (~0 V), conducts col->row (~4.3 V).
    let rev_cr = run_case(true, true, true);
    let fwd_cr = run_case(true, true, false);
    assert!(
        rev_cr < 0.05,
        "col->row diode should block row->col, got {rev_cr}"
    );
    assert!(
        fwd_cr > 3.8 && fwd_cr < 4.7,
        "col->row forward diode should drop ~0.6-0.8V, got {fwd_cr}"
    );
}

#[test]
fn serial_port_and_term_variable_data_bits_and_stop_bits_loopback() {
    use crate::serial;

    let _guard = serial::test_lock();

    // Helper: connect SP-tx -> ST-rx and send bytes through SP, read decoded bytes from ST.
    let loopback = |tag: &str,
                    tx_data_bits: usize,
                    tx_stop_bits: usize,
                    rx_data_bits: usize,
                    rx_stop_bits: usize,
                    payload: &[u8]|
     -> Vec<u8> {
        let tx_id = format!("SP_{tag}");
        let rx_id = format!("ST_{tag}");
        serial::ensure_session(&tx_id);
        serial::ensure_session(&rx_id);
        serial::clear(&tx_id);
        serial::clear(&rx_id);
        let _ = serial::take_send(&tx_id);

        let mut c = Circuit::new();
        c.add_comp(Comp::serial_port_with(
            &tx_id,
            "",
            115_200,
            tx_data_bits,
            tx_stop_bits,
        ))
        .add_comp(Comp::serial_term_with(
            &rx_id,
            115_200,
            rx_data_bits,
            rx_stop_bits,
        ))
        .connect(format!("{tx_id}-tx"), format!("{rx_id}-rx"));

        c.run_ps(1).unwrap();
        for &b in payload {
            serial::send_value(&tx_id, &b.to_string());
        }
        // 115200 baud => ~8.68 us/bit; 13 bits/frame * 4 bytes < 1 ms. Run 2 ms.
        c.run_ps(2_000_000_000).unwrap();
        serial::out_text(&rx_id)
            .chars()
            .map(|ch| ch as u8)
            .collect()
    };

    // 5-bit, 1 stop bit: high bits above bit 4 are masked off (0xFF -> 0x1F, 0x15 -> 0x15).
    assert_eq!(loopback("5n1", 5, 1, 5, 1, &[0x15, 0xFF]), vec![0x15, 0x1F]);

    // 7-bit, 2 stop bits: back-to-back ASCII bytes (0xC1 masked to 7 bits = 0x41 'A').
    assert_eq!(
        loopback("7n2", 7, 2, 7, 2, &[b'H', 0xC1, b'!']),
        vec![b'H', b'A', b'!']
    );

    // 9-bit, 1 stop bit: full 8-bit payload survives 9-bit frame loopback.
    assert_eq!(loopback("9n1", 9, 1, 9, 1, &[0xA5, 0x5A]), vec![0xA5, 0x5A]);

    // Framing mismatch: TX sends 1 stop bit back-to-back, RX expects 2 stop bits ->
    // first byte's 2nd stop bit collides with second byte's low start bit and is rejected.
    let mismatched = loopback("mismatch", 8, 1, 8, 2, &[0x55, 0xAA]);
    assert_ne!(
        mismatched,
        vec![0x55, 0xAA],
        "1-stop TX into 2-stop RX should not decode back-to-back bytes cleanly"
    );
}

#[test]
fn pcd8544_spi_contrast_bias_and_paint_change() {
    let mut canvas = crate::canvas::Canvas::new();
    let id = canvas.scene_mut().add_pcd8544(0.0, 0.0);
    let vr = canvas.scene_mut().add_fixed_volt(-80.0, -40.0, 5.0);
    let vc = canvas.scene_mut().add_fixed_volt(-80.0, -20.0, 0.0);
    let vd = canvas.scene_mut().add_fixed_volt(-80.0, 0.0, 0.0);
    let vs = canvas.scene_mut().add_fixed_volt(-80.0, 20.0, 0.0);
    let vk = canvas.scene_mut().add_fixed_volt(-80.0, 40.0, 0.0);
    for (a, b) in [
        (format!("{vr}-outnod"), format!("{id}-PinRst")),
        (format!("{vc}-outnod"), format!("{id}-PinCs")),
        (format!("{vd}-outnod"), format!("{id}-PinDc")),
        (format!("{vs}-outnod"), format!("{id}-PinSi")),
        (format!("{vk}-outnod"), format!("{id}-PinScl")),
    ] {
        let ap = canvas.scene().pin_scene(&a).unwrap();
        let bp = canvas.scene().pin_scene(&b).unwrap();
        canvas.scene_mut().connect_pins(&a, ap, &b, bp);
    }

    canvas.power_on();

    let send_spi = |canvas: &mut crate::canvas::Canvas, dc: bool, byte: u8| {
        if let Some(c) = canvas.running_circuit_mut() {
            set_volt(c, &vd, if dc { 5.0 } else { 0.0 });
            c.re_solve().unwrap();
            for i in (0..8).rev() {
                set_volt(c, &vs, if byte & (1 << i) == 0 { 0.0 } else { 5.0 });
                c.re_solve().unwrap();
                set_volt(c, &vk, 5.0);
                c.re_solve().unwrap();
                set_volt(c, &vk, 0.0);
                c.re_solve().unwrap();
            }
        }
        canvas.tick();
    };

    // Extended instruction set (H=1): set Bias = 6 (0x16) and Contrast = 18 (0x80 | 18 = 0x92).
    send_spi(&mut canvas, false, 0x21);
    send_spi(&mut canvas, false, 0x16);
    send_spi(&mut canvas, false, 0x92);
    // Basic instruction set (H=0), normal display mode (0x0C), write solid pixel column 0xFF.
    send_spi(&mut canvas, false, 0x20);
    send_spi(&mut canvas, false, 0x0C);
    send_spi(&mut canvas, true, 0xFF);

    let reading_low = canvas.readings().get(&id).cloned().expect("reading");
    assert_eq!(reading_low.extra, "18,6");
    let (fg_low, bg_low) = crate::components::pcd8544_colors(18, 6);

    // Raise contrast via SPI to 110 (0x80 | 110 = 0xEE) and Bias = 4 (0x14).
    send_spi(&mut canvas, false, 0x21);
    send_spi(&mut canvas, false, 0x14);
    send_spi(&mut canvas, false, 0xEE);
    send_spi(&mut canvas, false, 0x20);

    let reading_high = canvas.readings().get(&id).cloned().expect("reading");
    assert_eq!(reading_high.extra, "110,4");
    let (fg_high, bg_high) = crate::components::pcd8544_colors(110, 4);

    // Higher contrast produces noticeably darker foreground and overdrive-darkened glass.
    assert!(fg_high.r < fg_low.r && fg_high.g < fg_low.g);
    assert!(bg_high.r < bg_low.r && bg_high.g < bg_low.g);

    // Stopping simulation does not overwrite the scene component's configured properties.
    canvas.power_off();
    match &canvas.scene().item_by_id(&id).unwrap().kind {
        crate::components::Part::Pcd8544(p) => {
            assert_eq!(p.contrast, 50);
            assert_eq!(p.bias, 4);
        }
        _ => panic!("expected Pcd8544"),
    }
}

#[test]
fn phase2_comparator_live_out_high_stays_in_matrix() {
    use crate::components::Comparator;
    let mut c = Circuit::new();
    c.add_fixed_volt("VP", 5.0)
        .add_fixed_volt("VN", 1.0)
        .add_comparator("CMP")
        .add_resistor("RL", 10_000.0)
        .add_ground("GND")
        .connect("VP-outnod", "CMP-in0")
        .connect("VN-outnod", "CMP-in1")
        .connect("CMP-out", "RL-lPin")
        .connect("RL-rPin", "GND-Gnd");
    c.solve().unwrap();
    let v_before = c.pin_voltage("CMP-out").unwrap();
    assert!(v_before > 4.5, "expected ~5V before edit, got {v_before}");

    let mut part = Comparator::default();
    part.out_high = 9.0;
    assert!(c.update_component_kind("CMP", &part.to_element_kind()));
    c.re_solve().unwrap();
    let v_after = c.pin_voltage("CMP-out").unwrap();
    assert!(
        (v_after - 9.0).abs() < 0.2,
        "expected ~9V after live OutHigh edit, got {v_after}"
    );
}

#[test]
fn phase2_mcu_live_edit_keeps_node_indices_following_nets() {
    use crate::mcu::McuComp;
    let xml = r#"
<mcu core="Pic14" data="256" prog="64" progword="2" inst_cycle="4" freq="4000000">
  <regblock start="0" end="0x4F" streg="STATUS">
    <register name="INDF" addr="0x00" reset="0"/>
    <register name="PCL" addr="0x02" reset="0"/>
    <register name="STATUS" addr="0x03" reset="00011000" bits="C,DC,Z,PD,TO,RP0|R0,RP1|R1,IRP"/>
    <register name="PORTA" addr="0x05" reset="0"/>
    <register name="TRISA" addr="0x85" reset="0xFF"/>
  </regblock>
  <port name="PORTA" pins="2" outreg="PORTA" inreg="PORTA" dirreg="!TRISA" />
</mcu>
"#;
    let dev = cs_mcu::Device::from_xml("U1", xml).unwrap();
    let mcu = McuComp::from_device(dev);
    let pin_id = mcu.pins[0].id.clone();

    let mut c = Circuit::new();
    c.add_comp(crate::elements::Comp {
        id: "U1".into(),
        kind: Kind::Mcu(mcu.clone()),
    });
    c.add_fixed_volt("VIN", 5.0).connect("VIN-outnod", &pin_id);
    c.solve().unwrap();

    // Live edit with a fresh canvas clone (which has empty node_indices).
    let mut edited = mcu;
    edited.device.force_freq(8_000_000.0);
    assert!(c.update_component_kind("U1", &Kind::Mcu(edited)));
    c.re_solve().unwrap();

    let Kind::Mcu(running) = &c.comp("U1").unwrap().kind else {
        panic!("expected MCU");
    };
    assert_eq!(running.device.freq, 8_000_000.0);
    assert!(
        running.node_indices[0].is_some(),
        "live MCU edit must refresh node_indices"
    );
    assert!(
        running.pins[0].inp_state(),
        "MCU input pin must keep reading the 5V net"
    );
}

#[test]
fn phase2_sd_ds18b20_tft_live_adopt_runtime() {
    // SD card: new file path loads new sectors while same path keeps written sectors.
    let dir = std::env::temp_dir();
    let img_a = dir.join(format!("cs_sd_a_{}.bin", std::process::id()));
    let img_b = dir.join(format!("cs_sd_b_{}.bin", std::process::id()));
    std::fs::write(&img_a, vec![0xAAu8; 512]).unwrap();
    std::fs::write(&img_b, vec![0x55u8; 512]).unwrap();

    let mut prev_spi = crate::digital::SdCardSpi::new(img_a.to_string_lossy());
    prev_spi.spi_mode = true;
    prev_spi.write_sector(0, &[0xCCu8; 512]);
    let prev_sd = Kind::SdCard {
        file: img_a.to_string_lossy().into_owned(),
        card_inserted: true,
        spi: prev_spi,
    };

    let mut same_file = Kind::SdCard {
        file: img_a.to_string_lossy().into_owned(),
        card_inserted: true,
        spi: crate::digital::SdCardSpi::new(img_a.to_string_lossy()),
    };
    same_file.adopt_runtime(&prev_sd);
    if let Kind::SdCard { spi, .. } = &same_file {
        assert_eq!(spi.memory[0], 0xCC);
    }

    let mut new_file = Kind::SdCard {
        file: img_b.to_string_lossy().into_owned(),
        card_inserted: true,
        spi: crate::digital::SdCardSpi::new(img_b.to_string_lossy()),
    };
    new_file.adopt_runtime(&prev_sd);
    if let Kind::SdCard { spi, .. } = &new_file {
        assert_eq!(spi.memory[0], 0x55, "new SD file image must be kept");
        assert!(spi.spi_mode, "protocol state must be adopted");
    }
    let _ = std::fs::remove_file(&img_a);
    let _ = std::fs::remove_file(&img_b);

    // DS18B20: ROM property updates OwLink on live edit.
    let prev_ow = Kind::Ds18b20 {
        rom: "28FF2B450000".into(),
        temp: 22.0,
        dq_low: false,
        wire: crate::digital::OwLink::with_rom("28FF2B450000"),
    };
    let mut next_ow = Kind::Ds18b20 {
        rom: "281122334455".into(),
        temp: 25.0,
        dq_low: false,
        wire: crate::digital::OwLink::with_rom("281122334455"),
    };
    next_ow.adopt_runtime(&prev_ow);
    if let Kind::Ds18b20 { wire, .. } = &next_ow {
        assert_eq!(&wire.rom[..6], &[0x28, 0x11, 0x22, 0x33, 0x44, 0x55]);
    }

    // TFT: BGR toggle sticks and bumps dirty_seq.
    let mut prev_tft_state = crate::digital::TftState::new(16, 16, false);
    prev_tft_state.fb[0] = 0xF800;
    let prev_seq = prev_tft_state.dirty_seq;
    let prev_tft = Kind::TftDisplay {
        controller: "ILI9341".into(),
        width: 16,
        height: 16,
        scale: 1.0,
        bgr: false,
        tft: prev_tft_state,
    };
    let mut next_tft = Kind::TftDisplay {
        controller: "ILI9341".into(),
        width: 16,
        height: 16,
        scale: 1.0,
        bgr: true,
        tft: crate::digital::TftState::new(16, 16, true),
    };
    next_tft.adopt_runtime(&prev_tft);
    if let Kind::TftDisplay { tft, .. } = &next_tft {
        assert!(tft.bgr, "live BGR edit must stick");
        assert_eq!(tft.fb[0], 0xF800, "framebuffer must survive");
        assert_ne!(tft.dirty_seq, prev_seq, "dirty_seq must bump");
    }
}

#[test]
fn phase2_transformer_center_tap_is_structural_and_drops_ct_net() {
    use crate::canvas::Canvas;
    use crate::components::{Component, Transformer};
    let props = Transformer::props();
    assert!(
        props
            .iter()
            .find(|p| p.id == "CenterTap")
            .unwrap()
            .structural
    );
    assert!(
        props
            .iter()
            .find(|p| p.id == "AuxSecondary")
            .unwrap()
            .structural
    );

    let mut canvas = Canvas::new();
    let tr = canvas.scene_mut().add_transformer(0.0, 0.0);
    let r = canvas.scene_mut().add_resistor(80.0, 0.0, 1000.0);
    canvas.set_prop_bool_for(&tr, "CenterTap".into(), true);
    let ct_id = format!("{tr}-ct");
    let r_id = format!("{r}-lPin");
    let ct_pt = crate::canvas::Point::new(16.0, 12.0);
    let r_pt = crate::canvas::Point::new(64.0, 0.0);
    canvas.scene_mut().connect_pins(&ct_id, ct_pt, &r_id, r_pt);
    canvas.power_on();
    assert!(
        canvas
            .running_circuit()
            .unwrap()
            .pin_voltage(&ct_id)
            .is_some()
    );
    canvas.set_prop_bool_for(&tr, "CenterTap".into(), false);
    assert!(
        canvas
            .running_circuit()
            .unwrap()
            .pin_voltage(&ct_id)
            .is_none(),
        "disabling CenterTap must drop the -ct net"
    );
}

#[test]
fn phase3_transformer_center_tap_plus_aux_ramps_and_dc_uses_copper_r() {
    use crate::elements::{Comp, TransformerState};
    let mut state = TransformerState::new(1.0, 1.0, 0.99, 1.0, 1.0);
    state.center_tap = true;
    state.aux_secondary = true;
    state.inductance3 = 1.0;
    state.r_coil3 = 1.0;

    let mut c = Circuit::new();
    c.dt = 1e-4;
    c.add_fixed_volt("VP", 10.0)
        .add_comp(Comp {
            id: "TR".into(),
            kind: Kind::Transformer { state },
        })
        .add_resistor("RAUX", 10.0)
        .add_ground("G1")
        .add_ground("G2")
        .add_ground("G3")
        .connect("VP-outnod", "TR-p1")
        .connect("TR-p2", "G1-Gnd")
        .connect("TR-ct", "G2-Gnd")
        .connect("TR-a1", "RAUX-lPin")
        .connect("RAUX-rPin", "G3-Gnd")
        .connect("TR-a2", "G3-Gnd");
    c.solve().unwrap();
    for _ in 0..5 {
        c.step().unwrap();
    }
    let Kind::Transformer { state: after } = &c.comp("TR").unwrap().kind else {
        panic!("expected Transformer");
    };
    assert!(
        after.i4.abs() > 1e-4,
        "4-winding auxiliary current i4 must integrate across steps, got {}",
        after.i4
    );

    // DC sweep uses copper resistance (r_coil1 = 1 Ω) rather than L/dt.
    let mut dc = Circuit::new();
    let mut st2 = TransformerState::new(1.0, 1.0, 0.99, 1.0, 1.0);
    st2.center_tap = false;
    dc.add_fixed_volt("V1", 10.0)
        .add_resistor("RS", 9.0)
        .add_comp(Comp {
            id: "TR".into(),
            kind: Kind::Transformer { state: st2 },
        })
        .add_ground("G")
        .connect("V1-outnod", "RS-lPin")
        .connect("RS-rPin", "TR-p1")
        .connect("TR-p2", "G-Gnd");
    let res = dc
        .dc_sweep(&crate::simulation::DcSweepParams {
            primary_source: "V1".into(),
            primary_start: 10.0,
            primary_stop: 10.0,
            primary_step: 1.0,
            secondary_source: None,
            secondary_start: 0.0,
            secondary_stop: 0.0,
            secondary_step: 1.0,
            probe_pin: "TR-p1".into(),
        })
        .unwrap();
    let v_dc = res.curves[0].points[0].v_probe;
    assert!(
        (v_dc - 1.0).abs() < 0.05,
        "DC divider with 9Ω + 1Ω copper should be ~1V, got {v_dc}"
    );
}

#[test]
fn phase3_scr_stays_off_after_holding_current_dropout() {
    let mut c = Circuit::new();
    c.dt = 5e-6;
    c.add_fixed_volt("VSUP", 12.0)
        .add_fixed_volt("VG", 2.0)
        .add_scr("S1")
        .add_resistor("RL", 100.0)
        .add_ground("G")
        .connect("VSUP-outnod", "RL-lPin")
        .connect("RL-rPin", "S1-aPin")
        .connect("S1-kPin", "G-Gnd")
        .connect("VG-outnod", "S1-gPin");
    c.solve().unwrap();
    c.step().unwrap();
    assert!(
        c.pin_voltage("S1-aPin").unwrap() < 1.5,
        "SCR should conduct"
    );

    // Remove gate and increase load to 2 kΩ -> on-state current ~5.65 mA < 8.2 mA hold.
    for comp in c.components_mut() {
        if comp.id == "VG" {
            if let Kind::FixedVolt { voltage } = &mut comp.kind {
                *voltage = 0.0;
            }
        }
        if comp.id == "RL" {
            if let Kind::Resistor { resistance } = &mut comp.kind {
                *resistance = 2000.0;
            }
        }
    }
    for _ in 0..5 {
        c.step().unwrap();
        let va = c.pin_voltage("S1-aPin").unwrap();
        assert!(
            va > 11.5,
            "SCR must stay off after holding-current dropout without chattering, got va={va}"
        );
    }
}

#[test]
fn phase3_mosfet_high_threshold_and_jfet_pchannel_vp() {
    use crate::components::{Component, Jfet, PropValue};
    use crate::elements::{JfetState, MosfetState};

    for vth in [10.0, 12.0, 50.0] {
        let mut m = MosfetState::n_enhancement();
        m.set_threshold(vth);
        assert!(m.k_rdson > 0.0 && m.k_rdson.is_finite());
        let _ = m.volt_changed(5.0, 0.0, vth + 2.0);
        assert!(m.current.is_finite() && m.admit.is_finite());
        assert!(
            m.admit * 5.0 - m.current > 0.0,
            "drain current must stay positive for Vth={vth}"
        );
    }

    let mut jp = JfetState::new();
    jp.set_p_channel(true);
    jp.set_vp(3.0);
    let _ = jp.volt_changed(0.0, 5.0, 5.0); // Vgs = 0 -> saturated at Idss
    assert!(
        jp.admit * 5.0 > 0.04,
        "P-channel JFET with Vp=+3V must conduct at Vgs=0, admit={}",
        jp.admit
    );

    let mut jpart = Jfet::default();
    assert!(jpart.set_prop("Vp", PropValue::Float(0.0)).is_err());
}

#[test]
fn phase3_servo_does_not_double_integrate_with_reactive_lamp() {
    use crate::elements::{Comp, ServoState};
    let mut c = Circuit::new();
    c.dt = 1e-3;
    c.add_fixed_volt("VCC", 5.0)
        .add_ground("G")
        .add_comp(Comp {
            id: "L1".into(),
            kind: crate::components::Lamp::default().to_element_kind(),
        })
        .add_comp(Comp {
            id: "SV".into(),
            kind: Kind::Servo {
                speed: 0.2,
                min_pulse: 1000.0,
                max_pulse: 2000.0,
                pos: 0.0,
                target_pos: 60.0,
                pulse_start_ps: 0,
                sig_high: false,
                state: ServoState::default(),
            },
        })
        .connect("VCC-outnod", "L1-lPin")
        .connect("L1-rPin", "G-Gnd")
        .connect("VCC-outnod", "SV-PinV+")
        .connect("SV-PinGnd", "G-Gnd");
    assert!(c.has_reactive());
    c.solve().unwrap();
    // Advance 0.1 s (half of 0.2 s/60°): horn should be near 30°, not 60°.
    for _ in 0..100 {
        c.step().unwrap();
    }
    let Kind::Servo { pos, .. } = c.comp("SV").unwrap().kind else {
        panic!("expected Servo");
    };
    assert!(
        (pos - 30.0).abs() < 2.0,
        "Servo with reactive lamp must advance ~30 deg in 0.1s (not double-integrate), got {pos}"
    );
}

#[test]
fn phase4_function_i_vars_and_16_inputs() {
    use crate::digital::FunctionState;

    let mut f = FunctionState::new("F1", 2, "I0 | I1");
    f.inputs[0].get_inp_state(0.0);
    f.inputs[1].get_inp_state(0.0);
    f.eval();
    assert!(!f.output.get_out_state());

    f.inputs[1].get_inp_state(5.0);
    f.eval();
    assert!(f.output.get_out_state(), "I0 | I1 must be high when I1=1");

    // 12-input expression referencing I11 and I0
    let mut f12 = FunctionState::new("F12", 12, "I11 & !I0");
    assert_eq!(f12.inputs.len(), 12);
    f12.inputs[0].get_inp_state(0.0);
    f12.inputs[11].get_inp_state(5.0);
    f12.eval();
    assert!(f12.output.get_out_state());
    f12.inputs[0].get_inp_state(5.0);
    f12.eval();
    assert!(!f12.output.get_out_state());

    // Legacy A..H aliases continue to work
    let mut fa = FunctionState::new("FA", 2, "A & B");
    fa.inputs[0].get_inp_state(5.0);
    fa.inputs[1].get_inp_state(5.0);
    fa.eval();
    assert!(fa.output.get_out_state());
}

#[test]
fn phase4_dec_to_bcd_d1_through_d9() {
    use crate::digital::DecToBcdState;

    let mut dec = DecToBcdState::new("D1", false, false);
    dec.ei.get_inp_state(0.0);
    let read_bcd = |d: &DecToBcdState| -> u8 {
        d.outputs
            .iter()
            .enumerate()
            .fold(0u8, |acc, (i, p)| acc | (u8::from(p.get_out_state()) << i))
    };

    dec.eval();
    assert_eq!(read_bcd(&dec), 0, "all inputs low must encode 0");

    // D1 is in0 -> must encode 1
    dec.inputs[0].get_inp_state(5.0);
    dec.eval();
    assert_eq!(read_bcd(&dec), 1, "D1 must encode 1");

    // D9 is in8 -> must encode 9
    dec.inputs[8].get_inp_state(5.0);
    dec.eval();
    assert_eq!(read_bcd(&dec), 9, "D9 must encode 9");
}

#[test]
fn phase4_counter_bincounter_shiftreg_release_reset_no_phantom_edge() {
    use crate::digital::{BinCounterState, CounterState, ShiftRegState};

    // Counter: clock stays high while reset is released -> must stay 0
    let mut cnt = CounterState::new("C1", 4, 15);
    cnt.enable.get_inp_state(5.0);
    cnt.clock.get_inp_state(5.0);
    cnt.reset.get_inp_state(5.0);
    cnt.eval();
    assert_eq!(cnt.count, 0);
    cnt.reset.get_inp_state(0.0);
    cnt.eval();
    assert_eq!(
        cnt.count, 0,
        "releasing reset with clock high must not count"
    );

    // BinCounter: clock stays low (active falling edge) while reset is released -> must stay 0
    let mut bc = BinCounterState::new("BC1", true);
    bc.clk_a.get_inp_state(5.0);
    bc.r0_1.get_inp_state(5.0);
    bc.r0_2.get_inp_state(5.0);
    bc.eval();
    bc.clk_a.get_inp_state(0.0);
    bc.eval();
    assert_eq!(bc.count, 0);
    bc.r0_1.get_inp_state(0.0);
    bc.r0_2.get_inp_state(0.0);
    bc.eval();
    assert_eq!(
        bc.count, 0,
        "releasing BinCounter reset with clock low must not count"
    );

    // ShiftReg: clock high while active-low MR is asserted, then MR released -> must not shift
    let mut sr = ShiftRegState::new("SR1", 8);
    sr.ser_in.get_inp_state(5.0);
    sr.oe.get_inp_state(0.0);
    sr.clk_shift.get_inp_state(5.0);
    sr.master_reset.get_inp_state(0.0);
    sr.eval();
    assert_eq!(sr.shift_reg, 0);
    sr.master_reset.get_inp_state(5.0);
    sr.eval();
    assert_eq!(
        sr.shift_reg, 0,
        "releasing ShiftReg MR with clock high must not shift"
    );
}

#[test]
fn phase4_tristate_gate_and_latch_oe_and_one_input_gates() {
    use crate::digital::{GateState, LatchState, Trigger};

    // Tristate gate OE toggle with unchanged data bit must set stamp_changed (OE is active-low)
    let mut g = GateState::buffer("G1");
    g.set_tristate(true);
    let g_oe = g.oe.as_ref().unwrap().id.clone();
    let _ = g.volt_changed(&|id| if id == g_oe { 0.0 } else { 5.0 }, 0);
    assert!(!g.output.is_state_z());
    // Now disable OE (5 V) while data stays high (5 V): data bit unchanged, but OE changed!
    let u1 = g.volt_changed(&|id| if id == g_oe { 5.0 } else { 5.0 }, 1_000_000);
    assert!(
        u1.stamp_changed,
        "tristate gate OE change must set stamp_changed"
    );
    assert!(g.output.is_state_z());
    let (z_v, z_g) = g.output.norton();
    assert!(
        z_g < 1e-6 && z_v.abs() < 1e-9,
        "Hi-Z output must have near-zero admittance and 0 V, got ({z_v}, {z_g})"
    );

    // Tristate latch OE toggle with unchanged data must set stamp_changed (OE is active-low)
    let mut l = LatchState::new("L1", 2);
    l.clocked.trigger = Trigger::None;
    l.tristate = true;
    let l_oe = l.oe.id.clone();
    let _ = l.volt_changed(&|id| if id == l_oe { 0.0 } else { 5.0 }, 0);
    assert!(!l.outputs[0].is_state_z());
    let lu1 = l.volt_changed(&|id| if id == l_oe { 5.0 } else { 5.0 }, 1_000_000);
    assert!(
        lu1.stamp_changed,
        "tristate latch OE change must set stamp_changed"
    );
    assert!(l.outputs[0].is_state_z());

    // 1-input OR and XOR with inverted inputs must honor width 1
    let mut or1 = GateState::or("OR1", 1);
    assert_eq!(or1.inputs.len(), 1);
    or1.inputs[0].set_inverted(true);
    let _ = or1.volt_changed(&|_| 5.0, 0);
    assert!(
        !or1.output.get_out_state(),
        "1-input inverted OR with 5V must be low"
    );

    let mut xor1 = GateState::xor("XOR1", 1);
    assert_eq!(xor1.inputs.len(), 1);
    xor1.inputs[0].set_inverted(true);
    let _ = xor1.volt_changed(&|_| 5.0, 0);
    assert!(
        !xor1.output.get_out_state(),
        "1-input inverted XOR with 5V must be low"
    );
}

#[test]
fn phase4_flipflop_trigger_none_omits_clock_pin() {
    use crate::components::{Component, FlipFlop, PropValue};
    use crate::digital::Trigger;

    let prop = FlipFlop::props()
        .iter()
        .find(|p| p.id == "Trigger")
        .unwrap();
    assert!(prop.structural, "FlipFlop Trigger must be structural");

    let mut ff = FlipFlop::default();
    assert_eq!(ff.pin_geoms().len(), 6);
    ff.set_prop("Trigger", PropValue::Enum("None".into()))
        .unwrap();
    assert_eq!(ff.trigger, Trigger::None);
    assert_eq!(ff.pin_geoms().len(), 5, "Trigger=None must omit clock pin");
    assert!(ff.pin_geoms().iter().all(|p| p.suffix != "-in3"));
}

#[test]
fn phase4_memory_tristate_write_contention_and_16bit_width() {
    use crate::digital::MemoryState;
    use crate::elements::Comp;

    // 1. RAM with CS high is high-Z (pulled down to 0 V by external resistor, not driven)
    let mut c = Circuit::new();
    let mut ram = MemoryState::new("M1", 4, 8, false);
    ram.data[0] = 0xFF;
    c.add_fixed_volt("VCC", 5.0)
        .add_ground("G")
        .add_resistor("RPD", 10_000.0)
        .add_comp(Comp {
            id: "M1".into(),
            kind: Kind::Memory(ram),
        })
        .connect("VCC-outnod", "M1-Pin_Cs") // CS high -> disabled
        .connect("G-Gnd", "M1-Pin_outEnable")
        .connect("VCC-outnod", "M1-Pin_We")
        .connect("M1-out0", "RPD-lPin")
        .connect("RPD-rPin", "G-Gnd");
    c.solve().unwrap();
    let v_d0 = c.pin_voltage("M1-out0").unwrap();
    assert!(
        v_d0.abs() < 0.01,
        "RAM with CS high must be Hi-Z, got {v_d0} V"
    );

    // 2. Writing via 40-ohm external driver after a read (previously driving 0 V) flips stored bit
    let mut cw = Circuit::new();
    let mut ram_w = MemoryState::new("MW", 2, 8, false);
    ram_w.data[0] = 0x00;
    cw.add_fixed_volt("VCC", 5.0)
        .add_fixed_volt("WE", 5.0)
        .add_ground("G")
        .add_resistor("RDRV", 40.0) // 40-ohm logic driver pulling D0 high
        .add_comp(Comp {
            id: "MW".into(),
            kind: Kind::Memory(ram_w),
        })
        .connect("G-Gnd", "MW-Pin_Cs")
        .connect("G-Gnd", "MW-Pin_outEnable")
        .connect("WE-outnod", "MW-Pin_We")
        .connect("G-Gnd", "MW-in0")
        .connect("G-Gnd", "MW-in1")
        .connect("VCC-outnod", "RDRV-lPin")
        .connect("RDRV-rPin", "MW-out0");
    cw.solve().unwrap();
    // First in read mode: MW drives D0=0 against 40-ohm driver -> ~2.5 V
    let v_read = cw.pin_voltage("MW-out0").unwrap();
    assert!(
        (v_read - 2.5).abs() < 0.2,
        "expected contested read ~2.5 V, got {v_read}"
    );

    // Now assert WE low: MW must release D0 to Hi-Z, letting bus rise to 5 V, and store bit 0 = 1!
    cw.update_component_kind("WE", &Kind::FixedVolt { voltage: 0.0 });
    cw.re_solve().unwrap();
    let stored = cw.component_memory_bytes("MW").unwrap()[0];
    assert_eq!(
        stored & 1,
        1,
        "RAM write must release drivers and store 1, got {stored:#x}"
    );

    // 3. 16-bit DataBits reads and writes bit 15 without shift panic
    let mut m16 = MemoryState::new("M16", 4, 16, false);
    m16.cs.get_inp_state(0.0);
    m16.oe.get_inp_state(5.0);
    m16.we.get_inp_state(0.0);
    for (i, p) in m16.data_pins.iter_mut().enumerate() {
        p.get_inp_state(if i == 0 || i == 15 { 5.0 } else { 0.0 });
    }
    m16.eval();
    m16.we.get_inp_state(5.0);
    m16.oe.get_inp_state(0.0);
    m16.eval();
    assert!(m16.data_pins[0].get_out_state());
    assert!(m16.data_pins[15].get_out_state());
    assert!(!m16.data_pins[7].get_out_state());
}

#[test]
fn phase4_i2c_ram_ack_write_read_and_address_straps() {
    use crate::digital::{I2CRamState, I2CToParallelState};

    let i2c_clock_bit = |r: &mut I2CRamState, bit: bool| -> bool {
        r.scl.get_inp_state(0.0);
        r.sda.get_inp_state(if bit { 5.0 } else { 0.0 });
        r.tick();
        r.scl.get_inp_state(5.0);
        r.tick();
        // Open-collector SDA driven low by slave when out_volt < 1.0 && admit > 1e-3
        let (v, g) = r.sda.norton();
        let slave_low = g > 1e-3 && v < 1.0;
        r.scl.get_inp_state(0.0);
        r.tick();
        slave_low
    };
    let i2c_start = |r: &mut I2CRamState| {
        r.scl.get_inp_state(5.0);
        r.sda.get_inp_state(5.0);
        r.tick();
        r.sda.get_inp_state(0.0);
        r.tick();
        r.scl.get_inp_state(0.0);
        r.tick();
    };
    let i2c_stop = |r: &mut I2CRamState| {
        r.scl.get_inp_state(0.0);
        r.sda.get_inp_state(0.0);
        r.tick();
        r.scl.get_inp_state(5.0);
        r.tick();
        r.sda.get_inp_state(5.0);
        r.tick();
    };
    let i2c_send_byte = |r: &mut I2CRamState, byte: u8| -> bool {
        for i in (0..8).rev() {
            let _ = i2c_clock_bit(r, ((byte >> i) & 1) != 0);
        }
        // 9th clock: release SDA high and observe slave ACK (slave pulls low)
        i2c_clock_bit(r, true)
    };
    let i2c_read_byte = |r: &mut I2CRamState, ack_master: bool| -> u8 {
        let mut out = 0u8;
        for i in (0..8).rev() {
            let slave_low = i2c_clock_bit(r, true);
            if !slave_low {
                out |= 1 << i;
            }
        }
        let _ = i2c_clock_bit(r, !ack_master);
        out
    };

    // 256-byte EEPROM at base 0x50 with A0=1 strap -> effective address 0x51
    let mut ram = I2CRamState::new("EE", 256, 0x50);
    ram.addr_pins[0].get_inp_state(5.0); // A0 = 1
    ram.addr_pins[1].get_inp_state(0.0);
    ram.addr_pins[2].get_inp_state(0.0);

    // Address 0x50 must NACK when strapped to 0x51
    i2c_start(&mut ram);
    assert!(
        !i2c_send_byte(&mut ram, 0x50 << 1),
        "wrong address 0x50 must NACK"
    );
    i2c_stop(&mut ram);

    // Write 0xA5 at memory address 0x10 on slave 0x51
    i2c_start(&mut ram);
    assert!(
        i2c_send_byte(&mut ram, 0x51 << 1),
        "strapped address 0x51 must ACK"
    );
    assert!(i2c_send_byte(&mut ram, 0x10), "mem addr 0x10 must ACK");
    assert!(i2c_send_byte(&mut ram, 0xA5), "data 0xA5 must ACK");
    i2c_stop(&mut ram);
    assert_eq!(ram.data[0x10], 0xA5);

    // Read back from 0x10 via dummy write + repeated start read
    i2c_start(&mut ram);
    assert!(i2c_send_byte(&mut ram, 0x51 << 1));
    assert!(i2c_send_byte(&mut ram, 0x10));
    i2c_start(&mut ram);
    assert!(i2c_send_byte(&mut ram, (0x51 << 1) | 1));
    let got = i2c_read_byte(&mut ram, false);
    i2c_stop(&mut ram);
    assert_eq!(got, 0xA5, "I2C readback at 0x10 must return 0xA5");

    // 64 KB EEPROM uses 2-byte memory address (>255)
    let mut big = I2CRamState::new("EE64", 65536, 0x50);
    i2c_start(&mut big);
    assert!(i2c_send_byte(&mut big, 0x50 << 1));
    assert!(i2c_send_byte(&mut big, 0x01)); // high addr byte
    assert!(i2c_send_byte(&mut big, 0x23)); // low addr byte -> 0x0123
    assert!(i2c_send_byte(&mut big, 0x5A));
    i2c_stop(&mut big);
    assert_eq!(big.data[0x0123], 0x5A);

    // I2CToParallel strap pins A0..A2 modify base address
    let mut io = I2CToParallelState::new("IO", 0x20);
    io.addr_pins[0].get_inp_state(5.0);
    io.addr_pins[1].get_inp_state(0.0);
    io.addr_pins[2].get_inp_state(5.0);
    assert_eq!(io.effective_address(), 0x25);
}

#[test]
fn phase4_one_bit_adc_dac_and_ws2812_geometry() {
    use crate::components::{Component, PropValue, Ws2812};
    use crate::digital::{AdcState, DacState};

    let mut adc = AdcState::new("A1", 1, 5.0, 0.0);
    assert_eq!(adc.outputs.len(), 1);
    adc.oe.get_inp_state(5.0);
    adc.convert(2.6);
    assert!(
        adc.outputs[0].get_out_state(),
        "1-bit ADC of 2.6V in 5V must be 1"
    );
    adc.convert(2.4);
    assert!(
        !adc.outputs[0].get_out_state(),
        "1-bit ADC of 2.4V in 5V must be 0"
    );

    let mut dac = DacState::new("D1", 1, 5.0);
    assert_eq!(dac.inputs.len(), 1);
    dac.inputs[0].get_inp_state(5.0);
    dac.eval();
    assert!(
        (dac.vout - 5.0).abs() < 1e-6,
        "1-bit DAC of 1 must be 5.0V, got {}",
        dac.vout
    );

    let mut ws = Ws2812::default();
    ws.set_prop("Count", PropValue::Int(8)).unwrap();
    assert_eq!((ws.count, ws.rows, ws.cols), (8, 1, 8));
    ws.set_prop("Rows", PropValue::Int(2)).unwrap();
    assert_eq!((ws.count, ws.rows, ws.cols), (16, 2, 8));
    ws.set_prop("Cols", PropValue::Int(4)).unwrap();
    assert_eq!((ws.count, ws.rows, ws.cols), (8, 2, 4));
}

#[test]
fn phase4_memory_image_persist_and_live_load() {
    use crate::canvas::Canvas;
    use crate::components::{DynamicMemory, Memory};

    let mut canvas = Canvas::new();
    let mem_id = canvas.scene.add_memory(0.0, 0.0);
    let dram_id = canvas.scene.add_dynamic_memory(100.0, 0.0);
    let i2c_id = canvas.scene.add_i2c_ram(200.0, 0.0);

    // DRAM capacity matches state (8 addr bits -> 2^(8*2) = 65536 bytes)
    let dram_info = canvas.memory_item_info(&dram_id).unwrap();
    assert_eq!(dram_info.data.len(), 1 << 16);

    // Save/load roundtrip preserves Memory image via hidden persistent Mem prop
    let dir = std::env::temp_dir().join("cs_phase4_mem_test");
    let _ = std::fs::create_dir_all(&dir);
    let data_file = dir.join("img.bin");
    std::fs::write(&data_file, [0xDE, 0xAD, 0xBE, 0xEF]).unwrap();

    // Load while stopped into empty Vec -> must grow and store bytes
    canvas.load_item_data_file(&mem_id, data_file.to_str().unwrap());
    assert_eq!(
        &canvas.get_memory_bytes(&mem_id).unwrap()[..4],
        &[0xDE, 0xAD, 0xBE, 0xEF]
    );

    let saved = canvas.scene.to_circ1();
    let loaded = crate::canvas::Scene::from_circ1(&saved).unwrap();
    let m_part = match &loaded.item_by_id(&mem_id).unwrap().kind {
        crate::components::Part::Memory(m) => m,
        other => panic!("expected Memory, got {other:?}"),
    };
    assert_eq!(&m_part.data[..4], &[0xDE, 0xAD, 0xBE, 0xEF]);

    // Load while running -> reaches solver immediately and survives power_off
    canvas.power_on();
    let data_file2 = dir.join("img2.bin");
    std::fs::write(&data_file2, [0x11, 0x22, 0x33, 0x44]).unwrap();
    canvas.load_item_data_file(&i2c_id, data_file2.to_str().unwrap());
    assert_eq!(
        &canvas.get_memory_bytes(&i2c_id).unwrap()[..4],
        &[0x11, 0x22, 0x33, 0x44]
    );
    canvas.power_off();
    assert_eq!(
        &canvas.get_memory_bytes(&i2c_id).unwrap()[..4],
        &[0x11, 0x22, 0x33, 0x44],
        "live-loaded memory image must survive power_off"
    );

    // Keep unused imports clean
    let _ = (Memory::TYPE_ID, DynamicMemory::TYPE_ID);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn phase5_dht22_sign_and_ds1621_halves_and_address_pins() {
    use crate::digital::dht_frame;

    // DHT22 -10.1°C must use sign-magnitude: 0x8065 (bit 15 = sign, 101 = 0x65)
    let frame = dht_frame("DHT22", -10.1, 50.0);
    let b2 = ((frame >> 16) & 0xFF) as u8;
    let b3 = ((frame >> 8) & 0xFF) as u8;
    assert_eq!(
        (b2, b3),
        (0x80, 0x65),
        "DHT22 -10.1°C must encode as 0x8065"
    );

    // DHT11 stays clamped at 0°C
    let f11 = dht_frame("DHT11", -5.0, 40.0);
    assert_eq!(((f11 >> 16) & 0xFF) as u8, 0x00);

    // DS1621 -0.5°C must read back 0xFF80, and inPin2=A0 / inPin4=A2 (datasheet order)
    let mut c = Circuit::new();
    c.add_fixed_volt("VSCL", 5.0)
        .add_fixed_volt("VSDA", 5.0)
        .add_fixed_volt("VA0", 5.0) // wired to inPin2 (pin 7 = A0)
        .add_ground("G")
        .add_resistor("RSDA", 10_000.0)
        .add_comp(Comp::ds1621("T1", -0.5))
        .connect("VSCL-outnod", "T1-inPin1")
        .connect("VSDA-outnod", "RSDA-lPin")
        .connect("RSDA-rPin", "T1-inPin0")
        .connect("VA0-outnod", "T1-inPin2")
        .connect("G-Gnd", "T1-inPin3")
        .connect("G-Gnd", "T1-inPin4")
        .connect("G-Gnd", "T1-PinGnd");

    // Address 0x49 (0x48 | A0=1): read temperature register (0xAA -> 0xFF, 0xAB -> 0x80)
    let read_i2c = |c: &mut Circuit, ack_master: bool| -> u8 {
        let mut out = 0u8;
        for i in (0..8).rev() {
            set_volt(c, "VSCL", 0.0);
            set_volt(c, "VSDA", 5.0);
            c.re_solve().unwrap();
            set_volt(c, "VSCL", 5.0);
            c.re_solve().unwrap();
            if c.pin_voltage("T1-inPin0").unwrap() > 2.5 {
                out |= 1 << i;
            }
        }
        i2c_bit(c, !ack_master);
        out
    };
    i2c_start(&mut c);
    let ack = i2c_byte(&mut c, (0x49 << 1) | 1, "T1-inPin0");
    assert!(
        ack < 0.5,
        "DS1621 with inPin2=A0 high must ACK 0x49, got {ack}"
    );
    let msb = read_i2c(&mut c, true);
    let lsb = read_i2c(&mut c, false);
    i2c_stop(&mut c);
    assert_eq!(
        ((msb as u16) << 8) | (lsb as u16),
        0xFF80,
        "DS1621 -0.5°C must be 0xFF80"
    );
}

#[test]
fn phase5_ssd1306_sh1107_hd44780_size_scan_and_ks0108() {
    use crate::components::{Aip31068, Component, Hd44780, PropValue, Sh1107, Ssd1306};
    use crate::digital::{Ks0108State, Sh1107State};

    // SSD1306 clamps height 128 -> 64 and width 200 -> 128; Width is structural
    let w_prop = Ssd1306::props().iter().find(|p| p.id == "Width").unwrap();
    assert!(w_prop.structural, "SSD1306 Width must be structural");
    let mut ssd = Ssd1306::default();
    ssd.set_prop("Height", PropValue::Int(128)).unwrap();
    ssd.set_prop("Width", PropValue::Int(200)).unwrap();
    assert_eq!(ssd.height, 64);
    assert_eq!(ssd.width, 128);

    // SH1107 clamps to controller limits and applies scan/offset/start-line in hex_bitmap
    let mut sh_part = Sh1107::default();
    sh_part.set_prop("Width", PropValue::Int(500)).unwrap();
    sh_part.set_prop("Height", PropValue::Int(500)).unwrap();
    assert_eq!((sh_part.width, sh_part.height), (128, 128));

    let mut sh = Sh1107State::new("SH", 128, 64, 0x3C, false, 100.0);
    sh.process_command(0xAF); // display on
    sh.write_data(0x01); // pixel at (x=0, y=0)
    let normal_hex = sh.hex_bitmap();
    sh.process_command(0xC8); // COM scan inverted
    let inv_hex = sh.hex_bitmap();
    assert_ne!(
        normal_hex, inv_hex,
        "SH1107 COM scan flip must change hex_bitmap"
    );
    sh.process_command(0xC0);
    sh.process_command(0xD3);
    sh.parameter(8); // display offset 8 lines
    let off_hex = sh.hex_bitmap();
    assert_ne!(
        normal_hex, off_hex,
        "SH1107 display offset must change hex_bitmap"
    );

    // HD44780 and AIP31068 clamp Cols to 8..=20
    let mut lcd = Hd44780::default();
    lcd.set_prop("Cols", PropValue::Int(4)).unwrap();
    assert_eq!(lcd.cols, 8);
    let mut aip = Aip31068::default();
    aip.set_prop("Cols", PropValue::Int(40)).unwrap();
    assert_eq!(aip.cols, 20);

    // KS0108 start line rotates bitmap and CS active-low/high polarity is exact
    let mut ks = Ks0108State::new("KS", false);
    ks.process_command(0x3F, true, true);
    ks.write_data(0x01, true, false); // row 0 col 0
    let b0 = ks.hex_bitmap();
    ks.process_command(0xC8, true, false); // start line = 8
    let b8 = ks.hex_bitmap();
    assert_ne!(b0, b8, "KS0108 start line must rotate hex_bitmap");

    // Active-high CS: both pins low must NOT write either half
    let mut ks_hi = Ks0108State::new("KS_HI", false);
    ks_hi.pin_rst.get_inp_state(5.0);
    ks_hi.pin_rw.get_inp_state(0.0);
    ks_hi.pin_dc.get_inp_state(5.0);
    ks_hi.pin_cs1.get_inp_state(0.0);
    ks_hi.pin_cs2.get_inp_state(0.0);
    ks_hi.data_pins[0].get_inp_state(5.0);
    ks_hi.pin_en.get_inp_state(5.0);
    ks_hi.step(0);
    ks_hi.pin_en.get_inp_state(0.0);
    ks_hi.step(1);
    assert_eq!(ks_hi.left_ram[0][0], 0);
    assert_eq!(ks_hi.right_ram[0][0], 0);

    // Active-low CS: both pins low must write BOTH halves
    let mut ks_lo = Ks0108State::new("KS_LO", true);
    ks_lo.pin_rst.get_inp_state(5.0);
    ks_lo.pin_rw.get_inp_state(0.0);
    ks_lo.pin_dc.get_inp_state(5.0);
    ks_lo.pin_cs1.get_inp_state(0.0);
    ks_lo.pin_cs2.get_inp_state(0.0);
    ks_lo.data_pins[0].get_inp_state(5.0);
    ks_lo.pin_en.get_inp_state(5.0);
    ks_lo.step(0);
    ks_lo.pin_en.get_inp_state(0.0);
    ks_lo.step(1);
    assert_eq!(ks_lo.left_ram[0][0], 1);
    assert_eq!(ks_lo.right_ram[0][0], 1);
}

#[test]
fn phase5_tft_madctl_colmod_ds1307_sqw_ky023_and_sr04() {
    use crate::canvas::{Canvas, Point, Wire};
    use crate::components::{Component, DS1307, KY023};
    use crate::digital::TftState;

    // TFT MADCTL (0x36) updates bgr + bumps dirty_seq, COLMOD (0x3A) handles 18-bit RGB666
    let mut tft = TftState::new(16, 16, false);
    let send = |t: &mut TftState, dc: bool, b: u8| {
        for i in 0..8 {
            let di = (b & (0x80 >> i)) != 0;
            t.step(false, dc, true, di, true);
            t.step(false, dc, false, di, true);
        }
    };
    let seq0 = tft.dirty_seq;
    send(&mut tft, false, 0x36); // MADCTL
    send(&mut tft, true, 0x08); // BGR = 1
    assert!(tft.bgr);
    assert_ne!(tft.dirty_seq, seq0);

    send(&mut tft, false, 0x3A); // COLMOD
    send(&mut tft, true, 0x06); // 18-bit RGB666 (3 bytes/pixel)
    send(&mut tft, false, 0x2C); // RAMWR
    send(&mut tft, true, 0xF8);
    send(&mut tft, true, 0x00);
    send(&mut tft, true, 0x00);
    assert_eq!(tft.fb[0], 0xF800);

    // DS1307 SQW stays off until SQWE (bit 4 of reg 7) is set
    let Kind::Ds1307 { sqw_enabled, .. } = DS1307::default().to_element_kind() else {
        panic!("expected Ds1307");
    };
    assert!(
        !sqw_enabled,
        "DS1307 SQW must start disabled until SQWE is written"
    );

    // KY-023 uses one smooth scale without cliff at abs==1
    let mut joy = KY023::default();
    assert!(joy.interact_press(Point::new(13.0, -8.0)));
    assert!(
        (joy.stick_x - 25.0).abs() < 1e-3,
        "full throw must reach +25, got {}",
        joy.stick_x
    );
    let mut cj = Circuit::new();
    cj.add_ground("G")
        .add_resistor("RX", 1e7)
        .add_ky023("J", 0.5, 0.0, false)
        .connect("J-vrx", "RX-lPin")
        .connect("RX-rPin", "G-Gnd");
    cj.solve().unwrap();
    let v_half = cj.pin_voltage("J-vrx").unwrap();
    assert!(
        (v_half - 2.55).abs() < 0.05,
        "stick_x=0.5 must be ~2.55V (no cliff), got {v_half}"
    );

    // HC-SR04 without slider publishes active In-pin distance in readings
    let mut canvas = Canvas::new();
    let vin = canvas.scene_mut().add_fixed_volt(0.0, 0.0, 1.25);
    let sr = canvas.scene_mut().add_sr04(200.0, 0.0);
    canvas.scene_mut().add_saved_wire(Wire::from_saved(
        "w1",
        format!("{vin}-outnod"),
        format!("{sr}-inpin"),
        vec![Point::new(0.0, 0.0), Point::new(112.0, -24.0)],
    ));
    canvas.power_on();
    let txt = canvas
        .readings()
        .get(&sr)
        .map(|r| r.text.as_str())
        .unwrap_or("");
    assert_eq!(txt, "125.0 cm", "SR04 reading must reflect In-pin voltage");
}

#[test]
fn phase5_esp32_gpio_bank1_and_iomux_pullup_and_matrix() {
    use crate::qemu::periph::ESP32_IOMUX_START;
    use crate::qemu::{ESP32_GPIO_START, QemuComp};

    let mut q = QemuComp::esp32("ESP1");
    // Enable GPIO32 (bit 0) and attempt GPIO34 (bit 2, input-only) via GPIO_ENABLE1 (0x2C)
    q.esp32_write_for_test(ESP32_GPIO_START + 0x2C, 0x05);
    // Drive GPIO32 high via GPIO_OUT1_W1TS (0x14)
    q.esp32_write_for_test(ESP32_GPIO_START + 0x14, 0x01);

    let p32 = q.pin_by_suffix("G32").expect("GPIO32 pin");
    assert!(
        (p32.out_volt() - 3.3).abs() < 0.2,
        "GPIO32 must drive high (~3.3V), got {}",
        p32.out_volt()
    );
    let p34 = q.pin_by_suffix("G34").expect("GPIO34 pin");
    assert_eq!(
        p34.mode,
        crate::digital::PinMode::Input,
        "GPIO34 must remain input-only"
    );

    // Feed high into GPIO32 and verify GPIO_IN1 (0x40) bit 0 reads 1
    q.set_pin_input_for_test("G32", 3.3);
    let in1 = q.esp32_read_for_test(ESP32_GPIO_START + 0x40);
    assert_eq!(in1 & 1, 1, "GPIO_IN1 bit 0 must reflect GPIO32");

    // IOMUX FUN_WPU (bit 8) on GPIO4 (offset 0x48) enables pull-up on G04
    q.esp32_iomux_write_for_test(ESP32_IOMUX_START + 0x48, 1 << 8);
    assert!(
        q.pin_by_suffix("G04").expect("G04").has_pullup(),
        "IOMUX FUN_WPU must enable pull-up"
    );

    // GPIO matrix FUNC_OUT_SEL_CFG for GPIO16 (0x530 + 16*4) -> signal 14 (UART0 TX)
    q.esp32_write_for_test(ESP32_GPIO_START + 0x530 + 16 * 4, 14);
    assert_eq!(q.usart_tx_pin_name(0).as_deref(), Some("ESP1-G16"));
}

#[test]
fn phase6_scope_falling_edge_filter_la_hysteresis_and_subcircuit_pin_dir() {
    use crate::canvas::PinDirection;
    use crate::digital::{IoPin, PinMode};
    use crate::elements::{Comp, Kind};
    use crate::instruments::ScopeSampler;

    // 1. ScopeSampler rising vs falling trigger edge
    let mut s = ScopeSampler::scope();
    let conn = [true, false, false, false];
    // Rising crossing at t = 0.002 s, falling crossing at t = 0.006 s
    s.push(0.000, &[0.0, 0.0, 0.0, 0.0], &conn, -1, 0.0, true, 0.1);
    s.push(0.002, &[5.0, 0.0, 0.0, 0.0], &conn, -1, 0.0, true, 0.1);
    s.push(0.006, &[0.0, 0.0, 0.0, 0.0], &conn, -1, 0.0, true, 0.1);
    s.push(0.010, &[0.0, 0.0, 0.0, 0.0], &conn, -1, 0.0, true, 0.1);

    let base_rise = s.window_t_base_edge(0.004, 0, 2.5, true);
    let base_fall = s.window_t_base_edge(0.004, 0, 2.5, false);
    assert!(
        (base_rise - 0.004).abs() < 1e-6,
        "rising edge at 2ms + 2ms half-window = 4ms, got {base_rise}"
    );
    assert!(
        (base_fall - 0.008).abs() < 1e-6,
        "falling edge at 6ms + 2ms half-window = 8ms, got {base_fall}"
    );

    // 2. Scope filter suppresses small ripple below threshold in frequency counter,
    //    while passing the same ripple when filter is below the swing.
    let run_ripple = |filter_v: f64| -> f64 {
        let mut c = Circuit::new();
        c.scope_filter = filter_v;
        c.add_ground("G")
            .add_fixed_volt("V", 2.0)
            .add_oscope("S")
            .connect("V-outnod", "S-Pin0");
        c.solve().unwrap();
        for step in 0..20 {
            let v = if step % 2 == 0 { 2.0 } else { 2.4 }; // 0.4 V ripple
            c.update_component_kind("V", &Kind::FixedVolt { voltage: v });
            c.re_solve().unwrap();
            c.run_ps(1_000_000_000).unwrap();
        }
        c.instruments.scopes["S"].freq_meters[0].freq
    };
    let freq_hi_filt = run_ripple(1.0);
    let freq_lo_filt = run_ripple(0.1);
    assert_eq!(
        freq_hi_filt, 0.0,
        "0.4V ripple must be filtered out when scope_filter=1.0V, got {freq_hi_filt}"
    );
    assert!(
        freq_lo_filt > 100.0,
        "0.4V ripple must be counted when scope_filter=0.1V, got {freq_lo_filt}"
    );

    // 3. Logic analyzer uses push_digital with separate rise (3.5 V) and fall (1.5 V) hysteresis
    let mut c_la = Circuit::new();
    c_la.la_threshold_r = 3.5;
    c_la.la_threshold_f = 1.5;
    c_la.add_fixed_volt("V", 0.0)
        .add_lanalizer("LA")
        .connect("V-outnod", "LA-Pin0");
    c_la.solve().unwrap();
    let la_bit = |c: &Circuit| c.instruments.las["LA"].last_values()[0];
    assert_eq!(la_bit(&c_la), 0.0);

    // Rise to 2.5 V (< 3.5 V): stays LOW
    c_la.update_component_kind("V", &Kind::FixedVolt { voltage: 2.5 });
    c_la.re_solve().unwrap();
    c_la.run_ps(1_000_000).unwrap();
    assert_eq!(la_bit(&c_la), 0.0, "2.5V must stay low below rise=3.5V");

    // Rise to 4.0 V (>= 3.5 V): goes HIGH
    c_la.update_component_kind("V", &Kind::FixedVolt { voltage: 4.0 });
    c_la.re_solve().unwrap();
    c_la.run_ps(1_000_000).unwrap();
    assert_eq!(la_bit(&c_la), 1.0, "4.0V must go high above rise=3.5V");

    // Drop to 2.5 V (> 1.5 V): stays HIGH due to hysteresis
    c_la.update_component_kind("V", &Kind::FixedVolt { voltage: 2.5 });
    c_la.re_solve().unwrap();
    c_la.run_ps(1_000_000).unwrap();
    assert_eq!(la_bit(&c_la), 1.0, "2.5V must stay high above fall=1.5V");

    // Drop to 1.0 V (<= 1.5 V): goes LOW
    c_la.update_component_kind("V", &Kind::FixedVolt { voltage: 1.0 });
    c_la.re_solve().unwrap();
    c_la.run_ps(1_000_000).unwrap();
    assert_eq!(la_bit(&c_la), 0.0, "1.0V must go low below fall=1.5V");

    // 4. Subcircuit package pin resolves direction through its own inner MCU pin,
    //    ignoring unrelated external MCU pins wired to the same net.
    let mut c_sub = Circuit::new();
    c_sub.add_comp(Comp::tunnel("Sub-1-D0", "Sub-1-D0", "Sub-1-D0"));
    c_sub.add_comp(Comp::tunnel("1@T0", "Sub-1-D0", "1@T0-pin"));
    let inner_pin = IoPin::input("1@McuPin-1-pin");
    c_sub.add_comp(Comp {
        id: "1@McuPin-1".into(),
        kind: Kind::McuPin(crate::digital::McuPinState { pin: inner_pin }),
    });
    let ext_pin = IoPin::output("ExtMcu-1-pin");
    c_sub.add_comp(Comp {
        id: "ExtMcu-1".into(),
        kind: Kind::McuPin(crate::digital::McuPinState { pin: ext_pin }),
    });
    c_sub
        .connect("1@T0-pin", "1@McuPin-1-pin")
        .connect("Sub-1-D0", "ExtMcu-1-pin");
    c_sub.solve().unwrap();

    assert_eq!(
        c_sub.pin_direction("Sub-1-D0"),
        Some(PinDirection::In),
        "package pin direction must follow inner MCU pin, not external MCU pin"
    );

    // Flip inner MCU pin to Output -> package pin updates to Out
    for comp in &mut c_sub.components {
        if comp.id == "1@McuPin-1" {
            if let Kind::McuPin(p) = &mut comp.kind {
                p.pin.set_pin_mode(PinMode::Output);
            }
        }
    }
    assert_eq!(
        c_sub.pin_direction("Sub-1-D0"),
        Some(PinDirection::Out),
        "package pin direction must reflect updated inner pinMode"
    );
}

#[test]
fn floating_battery_voltage_divider_anchors_negative_terminal() {
    // Reproduces a floating 10 V battery driving a 2-resistor and 4-resistor
    // voltage divider with no Ground component: 0 V should anchor to the
    // battery's negative terminal (rPin) instead of an arbitrary DFS node.
    let mut c = Circuit::new();
    c.add_resistor("Resistor-1", 10_000.0)
        .add_resistor("Resistor-2", 10_000.0)
        .add_resistor("Resistor-3", 10_000.0)
        .add_resistor("Resistor-4", 10_000.0)
        .add_resistor("Resistor-5", 10_000.0)
        .add_resistor("Resistor-6", 10_000.0)
        .add_battery("Battery-1", 10.0, 1e-3)
        .add_node("Node-5")
        .add_node("Node-6")
        .connect("Resistor-4-lPin", "Resistor-1-rPin")
        .connect("Resistor-3-lPin", "Resistor-2-rPin")
        .connect("Resistor-5-lPin", "Resistor-3-rPin")
        .connect("Resistor-6-lPin", "Resistor-5-rPin")
        .connect("Resistor-1-lPin", "Node-5-0")
        .connect("Resistor-4-rPin", "Node-6-0")
        .connect("Battery-1-lPin", "Node-5-1")
        .connect("Node-5-2", "Resistor-2-lPin")
        .connect("Battery-1-rPin", "Node-6-1")
        .connect("Node-6-2", "Resistor-6-rPin");
    c.solve().unwrap();

    let v = |pin: &str| c.pin_voltage(pin).unwrap();
    assert!((v("Battery-1-rPin") - 0.0).abs() < 1e-6);
    assert!((v("Battery-1-lPin") - 10.0).abs() < 1e-4);
    assert!((v("Resistor-1-rPin") - 5.0).abs() < 1e-4);
    assert!((v("Resistor-2-rPin") - 7.5).abs() < 1e-4);
    assert!((v("Resistor-3-rPin") - 5.0).abs() < 1e-4);
    assert!((v("Resistor-5-rPin") - 2.5).abs() < 1e-4);
}

#[test]
fn floating_series_batteries_anchor_bottom_negative_terminal() {
    let mut c = Circuit::new();
    c.add_battery("B1", 6.0, 1e-3)
        .add_battery("B2", 4.0, 1e-3)
        .add_resistor("R1", 1_000.0)
        .connect("B1-rPin", "B2-lPin")
        .connect("B1-lPin", "R1-lPin")
        .connect("B2-rPin", "R1-rPin");
    c.solve().unwrap();

    let v = |pin: &str| c.pin_voltage(pin).unwrap();
    assert!((v("B2-rPin") - 0.0).abs() < 1e-6);
    assert!((v("B2-lPin") - 4.0).abs() < 1e-3);
    assert!((v("B1-lPin") - 10.0).abs() < 1e-3);
}

#[test]
fn floating_reference_priority_respects_explicit_ground_and_instrument_gnd() {
    // 1. Explicit Ground on battery '+' must never be overridden.
    let mut c_gnd = Circuit::new();
    c_gnd
        .add_battery("B1", 10.0, 1e-3)
        .add_resistor("R1", 1_000.0)
        .add_ground("G1")
        .connect("B1-lPin", "G1-Gnd")
        .connect("B1-lPin", "R1-lPin")
        .connect("B1-rPin", "R1-rPin");
    c_gnd.solve().unwrap();
    assert!((c_gnd.pin_voltage("B1-lPin").unwrap() - 0.0).abs() < 1e-6);
    assert!((c_gnd.pin_voltage("B1-rPin").unwrap() - (-10.0)).abs() < 1e-3);

    // 2. Floating Oscope ground clip on the divider midpoint takes priority over battery '-'.
    let mut c_scope = Circuit::new();
    c_scope
        .add_battery("B1", 10.0, 1e-3)
        .add_resistor("R1", 1_000.0)
        .add_resistor("R2", 1_000.0)
        .add_oscope_with("OS1", false)
        .connect("B1-lPin", "R1-lPin")
        .connect("R1-rPin", "R2-lPin")
        .connect("R2-rPin", "B1-rPin")
        .connect("R1-rPin", "OS1-PinG")
        .connect("B1-lPin", "OS1-Pin0");
    c_scope.solve().unwrap();
    assert!((c_scope.pin_voltage("R1-rPin").unwrap() - 0.0).abs() < 1e-6);
    assert!((c_scope.pin_voltage("B1-lPin").unwrap() - 5.0).abs() < 1e-3);
    assert!((c_scope.pin_voltage("B1-rPin").unwrap() - (-5.0)).abs() < 1e-3);

    // 3. Battery '-' takes priority over a Voltmeter '-' probing an upper resistor.
    let mut c_vm = Circuit::new();
    c_vm.add_battery("B1", 10.0, 1e-3)
        .add_resistor("R1", 1_000.0)
        .add_resistor("R2", 1_000.0)
        .add_voltmeter("VM1", false)
        .connect("B1-lPin", "R1-lPin")
        .connect("R1-rPin", "R2-lPin")
        .connect("R2-rPin", "B1-rPin")
        .connect("R1-lPin", "VM1-lPin")
        .connect("R1-rPin", "VM1-rPin");
    c_vm.solve().unwrap();
    assert!((c_vm.pin_voltage("B1-rPin").unwrap() - 0.0).abs() < 1e-6);
    assert!((c_vm.pin_voltage("R1-rPin").unwrap() - 5.0).abs() < 1e-3);
    assert!((c_vm.pin_voltage("B1-lPin").unwrap() - 10.0).abs() < 1e-3);
}

#[test]
fn floating_center_tapped_transformer_anchors_center_tap() {
    let mut c = Circuit::new();
    c.add_fixed_volt("V1", 10.0)
        .add_ground("G1")
        .add_center_tapped_transformer("T1", 10e-3, 10e-3, 0.99, 1.0, 1.0)
        .add_resistor("RL1", 1_000.0)
        .add_resistor("RL2", 1_000.0)
        .connect("V1-outnod", "T1-p1")
        .connect("G1-Gnd", "T1-p2")
        .connect("T1-s1", "RL1-lPin")
        .connect("RL1-rPin", "T1-ct")
        .connect("T1-ct", "RL2-lPin")
        .connect("RL2-rPin", "T1-s2");
    c.step().unwrap();

    let v_ct = c.pin_voltage("T1-ct").unwrap();
    let v_s1 = c.pin_voltage("T1-s1").unwrap();
    let v_s2 = c.pin_voltage("T1-s2").unwrap();
    assert!(
        v_ct.abs() < 1e-3,
        "center tap should anchor near 0 V, got {v_ct}"
    );
    assert!(v_s1.abs() > 1.0, "secondary should be driven, got {v_s1}");
    assert!(
        (v_s1 + v_s2).abs() < 1e-3,
        "secondary rails should be symmetric around CT: s1={v_s1}, s2={v_s2}"
    );
}

#[test]
fn floating_charged_capacitor_anchors_negative_plate() {
    // Positive InitVolt: rPin anchors at 0 V, lPin starts near +5 V.
    let mut c_pos = Circuit::new();
    c_pos.dt = 1e-6;
    c_pos
        .add_resistor("R1", 10_000.0)
        .add_resistor("R2", 10_000.0)
        .add_capacitor("C1", 100e-6);
    for comp in c_pos.components_mut() {
        if let Kind::Capacitor { volt, .. } = &mut comp.kind {
            *volt = 5.0;
        }
    }
    c_pos
        .connect("C1-lPin", "R1-lPin")
        .connect("R1-rPin", "R2-lPin")
        .connect("R2-rPin", "C1-rPin");
    c_pos.solve().unwrap();

    assert!(c_pos.pin_voltage("C1-rPin").unwrap().abs() < 1e-6);
    assert!((c_pos.pin_voltage("C1-lPin").unwrap() - 5.0).abs() < 1e-2);
    assert!((c_pos.pin_voltage("R1-rPin").unwrap() - 2.5).abs() < 1e-2);

    // Negative InitVolt: rPin still anchors at 0 V so lPin reflects -5 V.
    let mut c_neg = Circuit::new();
    c_neg.dt = 1e-6;
    c_neg
        .add_resistor("R1", 10_000.0)
        .add_capacitor("C1", 100e-6);
    for comp in c_neg.components_mut() {
        if let Kind::Capacitor { volt, .. } = &mut comp.kind {
            *volt = -5.0;
        }
    }
    c_neg
        .connect("C1-lPin", "R1-lPin")
        .connect("R1-rPin", "C1-rPin");
    c_neg.solve().unwrap();

    assert!(c_neg.pin_voltage("C1-rPin").unwrap().abs() < 1e-6);
    assert!((c_neg.pin_voltage("C1-lPin").unwrap() - (-5.0)).abs() < 1e-2);
}
