use crate::canvas::draw::{Align, Color, Draw, PaintCtx, Palette, parse_hex};
use crate::canvas::geom::{Point, Rect};
use crate::canvas::pin::Pin;
use crate::canvas::scene::{Item, LabelAxisX, LabelAxisY};
use crate::canvas::wire::Wire;
use crate::canvas::{LinkMode, Scene};
use crate::theme::{BUS_WIRE_WIDTH, COMPONENT_BORDER_WIDTH, WIRE_WIDTH};

pub fn paint_scene(d: &mut dyn Draw, ctx: &PaintCtx<'_>) {
    let sr = ctx.canvas.viewport().scene_rect();
    d.fill_rect(sr.x, sr.y, sr.w, sr.h, ctx.pal.canvas);
    if ctx.canvas.show_grid() {
        paint_grid(d, sr, ctx.scale, ctx.pal.grid);
    }
    let scene = ctx.canvas.scene();
    if let Some(pkg_uid) = ctx.canvas.board_layout_pkg() {
        let connected_pins = rustc_hash::FxHashSet::default();
        if let Some(pkg) = scene.item_by_id(pkg_uid) {
            paint_item(d, ctx, scene, pkg, &connected_pins);
        }
        for it in scene.items() {
            if it.id == pkg_uid || !ctx.canvas.is_item_visible_in_board_layout(it) {
                continue;
            }
            paint_item(d, ctx, scene, it, &connected_pins);
        }
        paint_board_layout_overlay(d, ctx, scene);
        return;
    }
    let connected_pins = scene.connected_pins_set();
    for it in scene.items() {
        if it.is_board_layer() {
            paint_item(d, ctx, scene, it, &connected_pins);
            if ctx.canvas.show_component_rect() {
                paint_component_rect(d, ctx, it);
            }
        }
    }
    for w in scene.wires() {
        paint_wire(d, ctx, w);
    }
    for it in scene.items() {
        if !it.is_board_layer() {
            paint_item(d, ctx, scene, it, &connected_pins);
            if ctx.canvas.show_component_rect() {
                paint_component_rect(d, ctx, it);
            }
        }
    }
    for w in scene.wires() {
        paint_wire_chevrons(d, ctx, w);
    }
    for w in scene.wires() {
        paint_wire_meter(d, ctx, w);
    }
    paint_linking_overlay(d, ctx, scene);
    paint_label_detent_overlay(d, ctx, scene);
}

pub fn paint_label_detent_overlay(d: &mut dyn Draw, ctx: &PaintCtx<'_>, scene: &Scene) {
    let Some(guides) = ctx.canvas.active_label_guides() else {
        return;
    };
    let Some(it) = scene.items().get(guides.index) else {
        return;
    };
    let body = it.body_rect();
    let clearance = it.label_clearance_rect();
    let cx = body.x + body.w * 0.5;
    let cy = body.y + body.h * 0.5;
    let (ax, ay) = if guides.is_val {
        it.val_pos()
    } else {
        it.label_pos()
    };
    let lbox = it.label_local_box(guides.is_val, Point::new(ax, ay));
    let accent = ctx.pal.band;

    d.push(it.x, it.y, it.rotation, it.hflip as f64, it.vflip as f64);

    if let Some(x_axis) = guides.x {
        let (gx, alpha) = match x_axis {
            LabelAxisX::Center => (cx, 0.55),
            LabelAxisX::LeftMargin => (
                clearance.left(),
                if guides.y == Some(LabelAxisY::Center) {
                    0.35
                } else {
                    0.45
                },
            ),
            LabelAxisX::RightMargin => (
                clearance.right(),
                if guides.y == Some(LabelAxisY::Center) {
                    0.35
                } else {
                    0.45
                },
            ),
        };
        let y0 = clearance.top().min(lbox.top() - 3.0);
        let y1 = clearance.bottom().max(lbox.bottom() + 3.0);
        d.polyline(&[[gx, y0], [gx, y1]], accent.fade(alpha), 0.8, true);
    }

    if let Some(y_axis) = guides.y {
        let (gy, alpha) = match y_axis {
            LabelAxisY::Center => (cy, 0.55),
            LabelAxisY::TopMargin => (
                clearance.top(),
                if guides.x == Some(LabelAxisX::Center) {
                    0.35
                } else {
                    0.45
                },
            ),
            LabelAxisY::BottomMargin => (
                clearance.bottom(),
                if guides.x == Some(LabelAxisX::Center) {
                    0.35
                } else {
                    0.45
                },
            ),
        };
        let x0 = clearance.left().min(lbox.left() - 3.0);
        let x1 = clearance.right().max(lbox.right() + 3.0);
        d.polyline(&[[x0, gy], [x1, gy]], accent.fade(alpha), 0.8, true);
    }

    let cardinal_dot = match (guides.x, guides.y) {
        (Some(LabelAxisX::Center), Some(LabelAxisY::TopMargin)) => Some((cx, clearance.top())),
        (Some(LabelAxisX::Center), Some(LabelAxisY::BottomMargin)) => {
            Some((cx, clearance.bottom()))
        }
        (Some(LabelAxisX::LeftMargin), Some(LabelAxisY::Center)) => Some((clearance.left(), cy)),
        (Some(LabelAxisX::RightMargin), Some(LabelAxisY::Center)) => Some((clearance.right(), cy)),
        _ => None,
    };
    if let Some((dx, dy)) = cardinal_dot {
        d.fill_circle(dx, dy, 1.8, accent.fade(0.85));
    }

    d.pop();
}

pub fn paint_resize_handles_overlay(d: &mut dyn Draw, ctx: &PaintCtx<'_>, scene: &Scene) {
    let Some(index) = ctx.canvas.selected_resizable_index() else {
        return;
    };
    let Some(it) = scene.items().get(index) else {
        return;
    };
    let Some(spec) = it.kind.resize_spec() else {
        return;
    };
    let scale = ctx.scale.max(0.1);
    let accent = ctx.pal.band;
    let fill_idle = ctx.pal.canvas;
    let active_corner = ctx
        .canvas
        .active_resize_handle()
        .filter(|(idx, _)| *idx == index)
        .map(|(_, corner)| corner);

    let r = spec.rect;
    let outline_w = (1.0 / scale).clamp(0.4, 3.0);
    let handle_size = (7.0 / scale).clamp(2.5, 18.0);
    let half = handle_size * 0.5;
    let handle_stroke = (1.25 / scale).clamp(0.5, 3.5);
    let corner_radius = (1.5 / scale).clamp(0.4, 4.0);
    let circle_radius = (3.5 / scale).clamp(1.5, 9.0);

    d.push(it.x, it.y, it.rotation, it.hflip as f64, it.vflip as f64);
    if spec.show_frame {
        d.stroke_rect(r.x, r.y, r.w, r.h, accent.fade(0.75), outline_w);
    }

    for &corner in spec.corners {
        let pt = spec.handle_local_pos(corner, scale);
        let is_active = active_corner == Some(corner);
        let (fill, stroke) = if is_active {
            (accent, fill_idle)
        } else {
            (fill_idle, accent)
        };
        if spec.show_frame {
            d.fill_round_rect(
                pt.x - half,
                pt.y - half,
                handle_size,
                handle_size,
                corner_radius,
                fill,
            );
            d.stroke_round_rect(
                pt.x - half,
                pt.y - half,
                handle_size,
                handle_size,
                corner_radius,
                stroke,
                handle_stroke,
            );
        } else {
            d.fill_circle(pt.x, pt.y, circle_radius, fill);
            d.stroke_circle(pt.x, pt.y, circle_radius, stroke, handle_stroke);
        }
    }

    d.pop();
}

pub fn paint_board_layout_overlay(d: &mut dyn Draw, ctx: &PaintCtx<'_>, scene: &Scene) {
    let Some(pkg_uid) = ctx.canvas.board_layout_pkg() else {
        return;
    };
    let Some(pkg_rect) = ctx.canvas.board_layout_pkg_rect() else {
        return;
    };
    let accent = ctx.pal.link_highlight;
    let pad = 3.0;
    let pts = [
        [pkg_rect.x - pad, pkg_rect.y - pad],
        [pkg_rect.x + pkg_rect.w + pad, pkg_rect.y - pad],
        [pkg_rect.x + pkg_rect.w + pad, pkg_rect.y + pkg_rect.h + pad],
        [pkg_rect.x - pad, pkg_rect.y + pkg_rect.h + pad],
        [pkg_rect.x - pad, pkg_rect.y - pad],
    ];
    d.polyline(&pts, accent, 1.5, true);

    for it in scene.items() {
        if it.id == pkg_uid || !ctx.canvas.is_item_mounted_in_board_layout(it) {
            continue;
        }
        let r = it.hit_rect();
        d.stroke_round_rect(r.x - 1.5, r.y - 1.5, r.w + 3.0, r.h + 3.0, 2.5, accent, 1.2);
    }
}

pub fn paint_linking_overlay(d: &mut dyn Draw, ctx: &PaintCtx<'_>, scene: &Scene) {
    let Some(mode) = ctx.canvas.link_mode() else {
        return;
    };
    let dashed_rect = |d: &mut dyn Draw, r: Rect, pad: f64, color: Color, width: f64| {
        let x0 = r.x - pad;
        let y0 = r.y - pad;
        let x1 = r.x + r.w + pad;
        let y1 = r.y + r.h + pad;
        let pts = [[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]];
        d.polyline(&pts, color, width, true);
    };
    match mode {
        LinkMode::Component(src_id) => {
            let Some(src_item) = scene.item_by_id(src_id) else {
                return;
            };
            let sr = src_item.hit_rect();
            let scx = sr.x + sr.w * 0.5;
            let scy = sr.y + sr.h * 0.5;
            let accent = ctx.pal.link_highlight;

            for (idx, target_id) in src_item.links.iter().enumerate() {
                let Some(target) = scene.item_by_id(target_id) else {
                    continue;
                };
                let tr = target.hit_rect();
                let tcx = tr.x + tr.w * 0.5;
                let tcy = tr.y + tr.h * 0.5;
                d.polyline(&[[scx, scy], [tcx, tcy]], accent.fade(0.65), 1.2, true);
                d.fill_round_rect(
                    tr.x - 2.0,
                    tr.y - 2.0,
                    tr.w + 4.0,
                    tr.h + 4.0,
                    3.0,
                    accent.fade(0.22),
                );
                d.stroke_round_rect(
                    tr.x - 2.0,
                    tr.y - 2.0,
                    tr.w + 4.0,
                    tr.h + 4.0,
                    3.0,
                    accent,
                    1.5,
                );
                let label = idx.to_string();
                let bw = (label.len() as f64 * 5.0 + 6.0).max(11.0);
                let bh = 11.0;
                let bx = tr.x - 4.0;
                let by = tr.y - 4.0;
                d.fill_round_rect(bx, by, bw, bh, 2.5, accent);
                d.text(
                    bx + bw * 0.5,
                    by + bh * 0.5,
                    &label,
                    7.5,
                    ctx.pal.link_badge_text,
                    Align::Center,
                );
            }
            dashed_rect(d, sr, 3.0, accent, 1.5);
        }
        LinkMode::Exposed(pkg_id) => {
            let accent = ctx.pal.exposed_highlight;
            if let Some(pkg) = scene.item_by_id(pkg_id) {
                dashed_rect(d, pkg.hit_rect(), 3.0, accent, 1.5);
            }
            for it in scene.items() {
                if !it.main_comp {
                    continue;
                }
                let r = it.hit_rect();
                d.fill_round_rect(
                    r.x - 2.0,
                    r.y - 2.0,
                    r.w + 4.0,
                    r.h + 4.0,
                    3.0,
                    accent.fade(0.32),
                );
                d.stroke_round_rect(r.x - 2.0, r.y - 2.0, r.w + 4.0, r.h + 4.0, 3.0, accent, 1.6);
            }
        }
    }
}

pub fn paint_grid(d: &mut dyn Draw, sr: Rect, scale: f64, color: Color) {
    const NICE: [i32; 14] = [
        1, 2, 5, 10, 20, 50, 100, 200, 500, 1000, 2000, 5000, 10000, 20000,
    ];
    let mut grid_k = *NICE.last().unwrap();
    for n in NICE {
        if 8.0 * f64::from(n) * scale >= 7.0 {
            grid_k = n;
            break;
        }
    }
    d.grid_dots(sr, grid_k, color);
}

pub fn paint_wire(d: &mut dyn Draw, ctx: &PaintCtx<'_>, w: &Wire) {
    if w.points.len() < 2 {
        return;
    }
    let pts: Vec<[f64; 2]> = w.points.iter().map(|p| [p.x, p.y]).collect();
    let scope_highlight = ctx.canvas.hovered_wire_scope_color(&w.id);
    if let Some(hi) = scope_highlight {
        d.polyline(&pts, hi.fade(0.32), 6.0, false);
    }
    let color = if let Some(hi) = scope_highlight {
        hi
    } else if w.selected {
        ctx.pal.band
    } else if ctx.canvas.sim_running() && ctx.canvas.circ_settings().animate_logic {
        let v = ctx.canvas.pin_voltage(&w.start_pin).unwrap_or(0.0);
        if v > 2.5 {
            ctx.pal.pin_high
        } else {
            ctx.pal.pin_low
        }
    } else {
        ctx.pal.wire
    };
    let width = if scope_highlight.is_some() {
        (if w.is_bus { BUS_WIRE_WIDTH } else { WIRE_WIDTH }).max(2.2)
    } else if w.is_bus {
        BUS_WIRE_WIDTH
    } else if w.drawing() {
        WIRE_WIDTH * 1.2
    } else {
        WIRE_WIDTH
    };
    d.polyline(&pts, color, width, w.drawing());
}

pub fn paint_wire_chevrons(d: &mut dyn Draw, ctx: &PaintCtx<'_>, w: &Wire) {
    let chevrons = ctx.canvas.sim_running()
        && ctx.canvas.circ_settings().animate_curr
        && !w.drawing()
        && !w.is_bus;
    if chevrons {
        let current = ctx.canvas.wire_current(&w.id);
        if current.abs() > 1e-12 {
            paint_chevrons(
                d,
                &w.points,
                current,
                ctx.canvas.chevron_step(&w.id),
                ctx.pal.border,
            );
        }
    }
}

pub fn paint_wire_meter(d: &mut dyn Draw, ctx: &PaintCtx<'_>, w: &Wire) {
    if !w.show_meter || w.drawing() || w.is_bus {
        return;
    }
    let Some((v_text, i_text)) = ctx.canvas.wire_meter_values(w) else {
        return;
    };
    let Some((mid, horiz)) = w.meter_anchor() else {
        return;
    };
    let font_size = 5.5;
    let line_step = 6.2;
    let alpha = if ctx.canvas.sim_running() { 0.95 } else { 0.55 };
    let v_color = ctx.pal.component_id_text.fade(alpha);
    let i_color = ctx.pal.component_val_text.fade(alpha);

    if horiz {
        let i_y = mid.y - 5.0;
        let v_y = i_y - line_step;
        d.text(mid.x, v_y, &v_text, font_size, v_color, Align::Center);
        d.text(mid.x, i_y, &i_text, font_size, i_color, Align::Center);
    } else {
        let tx = mid.x + 3.5;
        let v_y = mid.y - line_step;
        let i_y = mid.y + 0.5;
        d.text(tx, v_y, &v_text, font_size, v_color, Align::TopLeft);
        d.text(tx, i_y, &i_text, font_size, i_color, Align::TopLeft);
    }
}

/// Spacing between chevrons along a wire, matching the C++ `m_step` wrap of 8.
const CHEVRON_SPACING: f64 = 8.0;
/// C++ `fadeDist = 0.35` with 1-unit spacing; scale to [`CHEVRON_SPACING`].
const CHEVRON_FADE_DIST: f64 = 0.35 * CHEVRON_SPACING;

struct ChevronMark {
    x: f64,
    y: f64,
    ux: f64,
    uy: f64,
    px: f64,
    py: f64,
    along: f64,
}

pub fn paint_chevrons(d: &mut dyn Draw, pts: &[Point], current: f64, step: f64, color: Color) {
    let mag = current.abs();
    if mag <= 1e-12 || pts.len() < 2 {
        return;
    }
    let reverse = current < 0.0;
    let mut offset = step;
    if offset < 0.0 {
        offset += CHEVRON_SPACING;
    }

    let mut total_len = 0.0;
    let mut marks = Vec::new();
    let mut remain = offset;
    for w in pts.windows(2) {
        let x0 = w[0].x;
        let y0 = w[0].y;
        let dx = w[1].x - x0;
        let dy = w[1].y - y0;
        let len = dx.hypot(dy);
        if len < 1e-6 {
            continue;
        }
        let mut ux = dx / len;
        let mut uy = dy / len;
        if reverse {
            ux = -ux;
            uy = -uy;
        }
        let px = -uy;
        let py = ux;
        let mut dist = remain;
        while dist < len {
            marks.push(ChevronMark {
                x: x0 + (dx / len) * dist,
                y: y0 + (dy / len) * dist,
                ux,
                uy,
                px,
                py,
                along: total_len + dist,
            });
            dist += CHEVRON_SPACING;
        }
        remain = dist - len;
        total_len += len;
    }
    if marks.is_empty() {
        return;
    }

    // C++ `ConnectorLine::collectChevrons`: alpha from |current|, then fade
    // the first mark in and the last mark out at the connector ends.
    let alpha_frac = (192.45 * mag / 4.0).min(1.0);
    let base_alpha = 0.25 + 0.75 * alpha_frac;
    let last_idx = marks.len() - 1;
    let mut first_alpha = (marks[0].along / CHEVRON_FADE_DIST).clamp(0.0, 1.0);
    let mut last_alpha = ((total_len - marks[last_idx].along) / CHEVRON_FADE_DIST).clamp(0.0, 1.0);
    if last_idx == 0 {
        first_alpha = first_alpha.min(last_alpha);
        last_alpha = first_alpha;
    }

    let wing = 2.0;
    let back = 1.0;
    let make_chevron = |m: &ChevronMark| -> [[f64; 2]; 3] {
        [
            [
                m.x - m.ux * back + m.px * wing,
                m.y - m.uy * back + m.py * wing,
            ],
            [m.x + m.ux * back, m.y + m.uy * back],
            [
                m.x - m.ux * back - m.px * wing,
                m.y - m.uy * back - m.py * wing,
            ],
        ]
    };

    if last_idx == 0 {
        let pts = make_chevron(&marks[0]);
        d.polyline(
            &pts,
            color.fade(base_alpha * first_alpha),
            WIRE_WIDTH,
            false,
        );
        return;
    }

    let first_pts = make_chevron(&marks[0]);
    d.polyline(
        &first_pts,
        color.fade(base_alpha * first_alpha),
        WIRE_WIDTH,
        false,
    );

    if marks.len() > 2 {
        let middle_pts: Vec<[[f64; 2]; 3]> = marks[1..last_idx].iter().map(make_chevron).collect();
        let slices: Vec<&[[f64; 2]]> = middle_pts.iter().map(|p| &p[..]).collect();
        d.polylines(&slices, color.fade(base_alpha), WIRE_WIDTH, false);
    }

    let last_pts = make_chevron(&marks[last_idx]);
    d.polyline(
        &last_pts,
        color.fade(base_alpha * last_alpha),
        WIRE_WIDTH,
        false,
    );
}

pub fn paint_component_rect(d: &mut dyn Draw, ctx: &PaintCtx<'_>, it: &Item) {
    d.push(it.x, it.y, it.rotation, it.hflip as f64, it.vflip as f64);

    let body = it.body_rect();
    let body_pts = [
        [body.x, body.y],
        [body.x + body.w, body.y],
        [body.x + body.w, body.y + body.h],
        [body.x, body.y + body.h],
        [body.x, body.y],
    ];
    let body_color = ctx.pal.band;
    d.polyline(&body_pts, body_color, 1.2, true);

    // Origin crosshair at (0, 0)
    let cross_color = Color::rgba(body_color.r, body_color.g, body_color.b, 160);
    d.line(-3.0, 0.0, 3.0, 0.0, cross_color, 0.8);
    d.line(0.0, -3.0, 0.0, 3.0, cross_color, 0.8);

    // Dimension label above the top-left of body
    let dim_text = format!("{:.0}×{:.0}", body.w, body.h);
    d.text(
        body.x,
        body.y - 6.0,
        &dim_text,
        5.5,
        body_color,
        Align::TopLeft,
    );

    // Total bounding box with pins (if larger than body)
    let total = it.local_total_bounding_rect();
    if total.w > body.w + 0.5 || total.h > body.h + 0.5 {
        let total_pts = [
            [total.x, total.y],
            [total.x + total.w, total.y],
            [total.x + total.w, total.y + total.h],
            [total.x, total.y + total.h],
            [total.x, total.y],
        ];
        let total_color = Color::rgba(body_color.r, body_color.g, body_color.b, 100);
        d.polyline(&total_pts, total_color, 0.8, true);
    }

    d.pop();
}

pub fn paint_item(
    d: &mut dyn Draw,
    ctx: &PaintCtx<'_>,
    scene: &Scene,
    it: &Item,
    connected_pins: &rustc_hash::FxHashSet<String>,
) {
    d.push(it.x, it.y, it.rotation, it.hflip as f64, it.vflip as f64);
    let mut item_pal = *ctx.pal;
    if it.selected {
        item_pal.border = ctx.pal.band;
    }
    let hide_pins_in_board_layout = ctx
        .canvas
        .board_layout_pkg()
        .is_some_and(|pkg_uid| pkg_uid != it.id);
    let item_ctx = PaintCtx {
        canvas: ctx.canvas,
        pal: &item_pal,
        scale: ctx.scale,
        item_id: &it.id,
        on_board: ctx.on_board || hide_pins_in_board_layout,
        active_item_id: ctx.active_item_id,
    };
    let pins = if it.is_node() || hide_pins_in_board_layout {
        Vec::new()
    } else {
        it.pins()
    };
    let mut interior_pins = Vec::new();
    for pin in &pins {
        if it.is_interior_pin(pin) {
            interior_pins.push(pin);
        } else {
            paint_pin(d, ctx, scene, it, pin, connected_pins.contains(&pin.id));
        }
    }
    it.kind.paint(d, &item_ctx);
    for pin in interior_pins {
        paint_pin(d, ctx, scene, it, pin, connected_pins.contains(&pin.id));
    }
    if !hide_pins_in_board_layout
        && !matches!(
            it.kind,
            crate::components::Part::Subcircuit(_)
                | crate::components::Part::Mcu(_)
                | crate::components::Part::SubPackage(_)
                | crate::components::Part::Node(_)
        )
        && it.show_id
        && !it.label.is_empty()
    {
        let (lx, ly) = it.label_pos();
        d.push(lx, ly, it.label_rot as f64, 1.0, 1.0);
        d.text(
            0.0,
            0.0,
            &it.label,
            9.0,
            item_ctx.pal.border,
            Align::TopLeft,
        );
        d.pop();
    }
    if !hide_pins_in_board_layout && !it.is_node() && it.show_val {
        let val_text = it.val_label_text();
        if !val_text.is_empty() {
            let (vx, vy) = it.val_pos();
            d.push(vx, vy, it.val_rot as f64, 1.0, 1.0);
            d.text(
                0.0,
                0.0,
                &val_text,
                9.0,
                item_ctx.pal.border,
                Align::TopLeft,
            );
            d.pop();
        }
    }
    if matches!(
        it.kind,
        crate::components::Part::Subcircuit(_)
            | crate::components::Part::Mcu(_)
            | crate::components::Part::QemuDevice(_)
            | crate::components::Part::SubPackage(_)
    ) {
        paint_chip_pin_labels(d, it);
    }
    if ctx.canvas.sim_running() {
        if let Some(st) = ctx.canvas.item_overload_state(&it.id) {
            if st.warning || st.crashed {
                let body = it.body_rect();
                if body.w > 0.0 && body.h > 0.0 {
                    let phase = (ctx.canvas.anim_tick() as f64 * 0.15).sin() * 0.5 + 0.5;
                    let alpha = 0.15 + 0.40 * phase;
                    let color = if st.crashed {
                        ctx.pal.msg_error
                    } else {
                        ctx.pal.msg_warn
                    };
                    d.fill_round_rect(
                        body.x - 2.0,
                        body.y - 2.0,
                        body.w + 4.0,
                        body.h + 4.0,
                        4.0,
                        color.fade(alpha),
                    );
                    d.stroke_round_rect(
                        body.x - 2.0,
                        body.y - 2.0,
                        body.w + 4.0,
                        body.h + 4.0,
                        4.0,
                        color.fade((alpha * 1.5).min(1.0)),
                        1.2,
                    );
                }
            }
        }
    }
    d.pop();
}

pub fn paint_chip_pin_labels(d: &mut dyn Draw, it: &Item) {
    let ls = it.logic_symbol();
    let color = if ls {
        parse_hex("#555555")
    } else {
        parse_hex("#cccccc")
    };
    let pkg = it.kind.package();
    let pins = it.pins();
    for pin in &pins {
        if pin.label.is_empty() {
            continue;
        }
        let pin_id_local = pin
            .id
            .strip_prefix(it.id.as_str())
            .unwrap_or("")
            .strip_prefix('-')
            .unwrap_or(&pin.id);
        let len = if pin.length == 0.0 { 8.0 } else { pin.length };
        let space = pkg
            .and_then(|p| p.find_pin(pin_id_local))
            .map(|p| p.space.max(0) as f64)
            .unwrap_or(0.0);
        let offset = len + space.max(2.0);
        match pin.angle {
            0 => {
                d.text(
                    pin.local.x - offset,
                    pin.local.y - 3.5,
                    &pin.label,
                    5.0,
                    color,
                    Align::Right,
                );
            }
            180 => {
                d.text(
                    pin.local.x + offset,
                    pin.local.y - 3.5,
                    &pin.label,
                    5.0,
                    color,
                    Align::TopLeft,
                );
            }
            90 => {
                d.push(pin.local.x + 3.0, pin.local.y + offset, 90.0, 1.0, 1.0);
                d.text(0.0, 0.0, &pin.label, 5.0, color, Align::TopLeft);
                d.pop();
            }
            270 => {
                d.push(pin.local.x - 3.0, pin.local.y - offset, -90.0, 1.0, 1.0);
                d.text(0.0, 0.0, &pin.label, 5.0, color, Align::TopLeft);
                d.pop();
            }
            _ => {
                d.text(
                    pin.local.x - 6.0,
                    pin.local.y - 4.0,
                    &pin.label,
                    5.0,
                    color,
                    Align::TopLeft,
                );
            }
        }
    }
}

fn interior_pin_idle_color(it: &Item, pal: &Palette) -> Color {
    if it.logic_symbol() {
        return pal.border;
    }
    if let Some(pkg) = it.kind.package() {
        if pkg.custom_color && !pkg.bckgndcolor.is_empty() {
            let bg = parse_hex(&pkg.bckgndcolor);
            let luma = 0.299 * f64::from(bg.r) + 0.587 * f64::from(bg.g) + 0.114 * f64::from(bg.b);
            if luma > 140.0 {
                return pal.border;
            }
        }
    }
    pal.chip_label_text
}

pub fn paint_pin(
    d: &mut dyn Draw,
    ctx: &PaintCtx<'_>,
    _scene: &Scene,
    it: &Item,
    pin: &Pin,
    connected: bool,
) {
    let is_interior = it.is_interior_pin(pin);
    let is_point = pin.length <= 1.5;
    let idle_stroke = if is_interior {
        interior_pin_idle_color(it, ctx.pal)
    } else {
        ctx.pal.border
    };
    let stroke = if ctx.canvas.sim_running() {
        match ctx.canvas.pin_voltage(&pin.id) {
            Some(v) if v > 2.5 => ctx.pal.pin_high,
            Some(_) => ctx.pal.pin_low,
            None => idle_stroke,
        }
    } else {
        idle_stroke
    };
    // Derive local pin id directly from the owning item — no O(N) scan.
    let pin_id_local = pin
        .id
        .strip_prefix(it.id.as_str())
        .unwrap_or("")
        .strip_prefix('-')
        .unwrap_or(&pin.id);
    let direction = ctx
        .canvas
        .pin_direction(&pin.id)
        .or_else(|| it.default_pin_direction(pin_id_local));
    // Check pullup: canvas runtime state first, then Part method.
    let has_pullup = ctx.canvas.is_pin_pullup(&pin.id)
        || it.default_pin_pullup(pin_id_local)
        || it.kind.is_pin_default_pullup(pin_id_local);

    d.push(pin.local.x, pin.local.y, (180 - pin.angle) as f64, 1.0, 1.0);
    if !is_point {
        let x = if connected { 0.0 } else { 2.0 };
        let w = (pin.length - if connected { 0.0 } else { 2.0 }).max(0.5);
        d.fill_rect(x, -0.5, w, COMPONENT_BORDER_WIDTH, stroke);
    }

    let is_directional =
        !pin.unused && ctx.canvas.circ_settings().animate_logic && direction.is_some();
    if is_directional {
        match direction {
            Some(crate::canvas::PinDirection::In) => {
                let pts = [[0.0, -2.0], [2.0, 0.0], [0.0, 2.0]];
                d.stroke_poly(&pts, stroke, COMPONENT_BORDER_WIDTH, false);
            }
            Some(crate::canvas::PinDirection::OpenCo) => {
                d.line(2.0, -2.0, 0.0, 0.0, stroke, COMPONENT_BORDER_WIDTH);
            }
            Some(crate::canvas::PinDirection::Out) => {
                let pts = [[2.0, -2.0], [0.0, 0.0], [2.0, 2.0]];
                d.stroke_poly(&pts, stroke, COMPONENT_BORDER_WIDTH, false);
            }
            None => {}
        }
    } else if !connected {
        d.stroke_circle(0.0, 0.0, 2.0, stroke, COMPONENT_BORDER_WIDTH);
        if pin.unused {
            d.fill_circle(0.0, 0.0, 0.8, stroke);
        }
    } else if is_point {
        d.fill_circle(0.0, 0.0, 1.5, stroke);
    }

    if has_pullup {
        if is_point {
            d.fill_circle(0.0, 0.0, 1.2, ctx.pal.pin_open_high);
        } else {
            let px = (pin.length - 3.9).max(0.0) + 1.5;
            d.fill_circle(px, 0.0, 1.5, ctx.pal.pin_open_high);
        }
    }

    d.pop();
}
