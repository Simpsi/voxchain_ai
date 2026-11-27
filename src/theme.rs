//! Cybersigilism look: black, chrome gradients, sharp thorny sigil ornaments.
//! Everything functional stays high-contrast and readable; ornaments are decoration only.

use egui::epaint::{Mesh, PathStroke};
#[allow(unused_imports)]
use egui::Vec2 as _V2;
use egui::{
    pos2, vec2, Align, Align2, Color32, CornerRadius, FontId, Layout, Margin, Painter, Pos2, Rect, Response,
    RichText, Sense, Shape, Stroke, Ui, Vec2,
};
use nice_plug::context::gui::ParamSetter;
use nice_plug::prelude::*;

// ---------------------------------------------------------------------------------------------
// Palette
// ---------------------------------------------------------------------------------------------

pub const BG: Color32 = Color32::from_rgb(6, 6, 9);
pub const PANEL: Color32 = Color32::from_rgb(11, 12, 15);
pub const CARD: Color32 = Color32::from_rgb(16, 17, 21);
pub const CARD_OFF: Color32 = Color32::from_rgb(10, 10, 13);
pub const TEXT: Color32 = Color32::from_rgb(236, 238, 242);
pub const DIM: Color32 = Color32::from_rgb(146, 151, 160);
pub const FAINT: Color32 = Color32::from_rgb(64, 68, 76);
pub const CHROME_HI: Color32 = Color32::WHITE;
pub const CHROME_LT: Color32 = Color32::from_rgb(214, 219, 226);
pub const CHROME_MD: Color32 = Color32::from_rgb(150, 157, 167);
pub const CHROME_DK: Color32 = Color32::from_rgb(74, 79, 87);
pub const CHROME_SH: Color32 = Color32::from_rgb(28, 30, 34);
pub const ICE: Color32 = Color32::from_rgb(200, 228, 255);
pub const GOOD: Color32 = Color32::from_rgb(140, 240, 190);
pub const WARN: Color32 = Color32::from_rgb(255, 210, 140);
pub const BAD: Color32 = Color32::from_rgb(255, 122, 140);

pub fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

/// Classic chrome: bright sky on top, dark horizon line, bright reflection, darker floor.
pub fn chrome(t: f32) -> Color32 {
    const STOPS: [(f32, Color32); 6] = [
        (0.00, Color32::from_rgb(255, 255, 255)),
        (0.38, Color32::from_rgb(200, 206, 214)),
        (0.50, Color32::from_rgb(112, 118, 128)),
        (0.56, Color32::from_rgb(170, 177, 187)),
        (0.80, Color32::from_rgb(244, 246, 249)),
        (1.00, Color32::from_rgb(140, 147, 157)),
    ];
    let t = t.clamp(0.0, 1.0);
    for w in STOPS.windows(2) {
        let (t0, c0) = w[0];
        let (t1, c1) = w[1];
        if t <= t1 {
            return lerp(c0, c1, (t - t0) / (t1 - t0));
        }
    }
    STOPS[5].1
}

/// Metal ring shading for an angle (light from the top left).
pub fn chrome_angle(angle: f32) -> Color32 {
    let light = -2.3f32; // top-left
    let k = ((angle - light).cos() + 1.0) * 0.5;
    let k2 = ((angle * 2.0 - 0.6).cos() + 1.0) * 0.5; // secondary glints
    lerp(CHROME_DK, CHROME_HI, (k * 0.8 + k2 * 0.25).clamp(0.0, 1.0))
}

fn with_alpha(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a.clamp(0.0, 1.0) * 255.0) as u8)
}

// ---------------------------------------------------------------------------------------------
// Chrome text
// ---------------------------------------------------------------------------------------------

/// Draws text with a vertical chrome gradient (rendered in thin horizontal bands, like a
/// classic chrome logo) and a soft drop shadow. Returns the text rect.
pub fn chrome_text(painter: &Painter, pos: Pos2, align: Align2, text: &str, size: f32) -> Rect {
    chrome_text_font(painter, pos, align, text, FontId::proportional(size))
}

/// Name of the spiky display font family (logo).
pub const LOGO_FONT: &str = "metal";

/// Registers the display font for the logo (OFL licensed "Metal Mania").
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        LOGO_FONT.to_owned(),
        std::sync::Arc::new(egui::FontData::from_static(include_bytes!("../assets/MetalMania-Regular.ttf"))),
    );
    let mut fam = vec![LOGO_FONT.to_owned()];
    if let Some(prop) = fonts.families.get(&egui::FontFamily::Proportional) {
        fam.extend(prop.iter().cloned());
    }
    fonts.families.insert(egui::FontFamily::Name(LOGO_FONT.into()), fam);
    ctx.set_fonts(fonts);
}

pub fn logo_font(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name(LOGO_FONT.into()))
}

pub fn chrome_text_font(painter: &Painter, pos: Pos2, align: Align2, text: &str, font: FontId) -> Rect {
    let galley = painter.layout_no_wrap(text.to_string(), font, Color32::PLACEHOLDER);
    let rect = align.anchor_size(pos, galley.size());
    // glyph extent (tighter than the line height) for the gradient
    let glyphs = galley.mesh_bounds.translate(rect.min.to_vec2());
    let (top, h) = (glyphs.top(), glyphs.height().max(1.0));
    painter.galley(rect.min + vec2(0.0, 2.0), galley.clone(), Color32::from_black_alpha(230));
    let bands = (h / 1.5).ceil().max(8.0) as usize;
    for i in 0..bands {
        let y0 = top + h * i as f32 / bands as f32;
        let y1 = top + h * (i + 1) as f32 / bands as f32;
        let clip = Rect::from_min_max(pos2(glyphs.left() - 2.0, y0), pos2(glyphs.right() + 2.0, y1 + 0.5));
        let t = (i as f32 + 0.5) / bands as f32;
        painter.with_clip_rect(clip).galley(rect.min, galley.clone(), chrome(t));
    }
    rect
}

// ---------------------------------------------------------------------------------------------
// Sigil ornaments
// ---------------------------------------------------------------------------------------------

fn bezier(p: &[Pos2; 4], t: f32) -> (Pos2, Vec2) {
    let u = 1.0 - t;
    let pos = p[0].to_vec2() * (u * u * u)
        + p[1].to_vec2() * (3.0 * u * u * t)
        + p[2].to_vec2() * (3.0 * u * t * t)
        + p[3].to_vec2() * (t * t * t);
    let d = (p[1] - p[0]) * (3.0 * u * u) + (p[2] - p[1]) * (6.0 * u * t) + (p[3] - p[2]) * (3.0 * t * t);
    (pos.to_pos2(), d.normalized())
}

/// A sharp tapered spike.
pub fn thorn(painter: &Painter, base: Pos2, dir: Vec2, len: f32, width: f32, color: Color32) {
    let dir = dir.normalized();
    let n = vec2(-dir.y, dir.x);
    painter.add(Shape::convex_polygon(
        vec![base + n * (width * 0.5), base + dir * len, base - n * (width * 0.5)],
        color,
        Stroke::NONE,
    ));
}

/// A tapered bezier stroke with spikes: (t, side, length) per spike.
pub fn thorny_curve(painter: &Painter, p: [Pos2; 4], w0: f32, w1: f32, color: Color32, spikes: &[(f32, f32, f32)]) {
    let steps = 22;
    let mut prev = bezier(&p, 0.0).0;
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let (pt, _) = bezier(&p, t);
        let w = w0 + (w1 - w0) * t;
        painter.line_segment([prev, pt], Stroke::new(w.max(0.4), color));
        prev = pt;
    }
    // sharp tip
    let (end, dir) = bezier(&p, 1.0);
    thorn(painter, end, dir, w1 * 4.0 + 3.0, w1.max(0.8), color);
    for &(t, side, len) in spikes {
        let (pt, tan) = bezier(&p, t);
        let n = vec2(-tan.y, tan.x) * side;
        let w = w0 + (w1 - w0) * t;
        thorn(painter, pt, n * 0.85 + tan * 0.55, len, (w * 1.8).max(1.2), color);
    }
}

/// A flourish in unit space (about 1 x 0.5), mirrored with `sx`/`sy` = +-1.
pub fn sigil_flourish(painter: &Painter, origin: Pos2, scale: f32, sx: f32, sy: f32, color: Color32) {
    let tf = |x: f32, y: f32| origin + vec2(x * scale * sx, y * scale * sy);
    let s = scale * 0.01;
    thorny_curve(
        painter,
        [tf(0.0, 0.0), tf(0.35, -0.30), tf(0.65, 0.38), tf(1.0, 0.12)],
        2.2 * s.max(0.6),
        0.6,
        color,
        &[(0.28, -sy * sx, scale * 0.20), (0.52, sy * sx, scale * 0.16), (0.78, -sy * sx, scale * 0.12)],
    );
    thorny_curve(
        painter,
        [tf(0.14, 0.04), tf(0.16, 0.30), tf(0.36, 0.46), tf(0.52, 0.40)],
        1.4 * s.max(0.6),
        0.5,
        color,
        &[(0.55, sy * sx, scale * 0.10)],
    );
}

/// Symmetric emblem: central blade, mirrored flourishes and a small diamond.
pub fn sigil_emblem(painter: &Painter, c: Pos2, size: f32, color: Color32) {
    thorn(painter, c + vec2(0.0, size * 0.05), vec2(0.0, -1.0), size * 0.95, size * 0.10, color);
    thorn(painter, c - vec2(0.0, size * 0.05), vec2(0.0, 1.0), size * 0.55, size * 0.08, color);
    for sx in [-1.0, 1.0] {
        sigil_flourish(painter, c + vec2(sx * size * 0.06, size * 0.02), size * 0.85, sx, 1.0, color);
        sigil_flourish(painter, c + vec2(sx * size * 0.06, -size * 0.10), size * 0.55, sx, -1.0, color);
    }
    let d = size * 0.07;
    painter.add(Shape::convex_polygon(
        vec![c + vec2(0.0, -d * 1.6), c + vec2(d, 0.0), c + vec2(0.0, d * 1.6), c + vec2(-d, 0.0)],
        color,
        Stroke::NONE,
    ));
}

/// Horizontal separator with small barbs.
pub fn barbed_line(painter: &Painter, a: Pos2, b: Pos2, color: Color32) {
    painter.line_segment([a, b], Stroke::new(1.0, color));
    let len = (b.x - a.x).abs();
    let n = (len / 18.0) as i32;
    for i in 1..n {
        let x = a.x + i as f32 * 18.0;
        let up = if i % 2 == 0 { -1.0 } else { 1.0 };
        thorn(painter, pos2(x, a.y), vec2(0.7, up), 5.0, 1.6, color);
    }
    // blade tips at both ends
    thorn(painter, a, vec2(-1.0, 0.0), 8.0, 2.2, color);
    thorn(painter, b, vec2(1.0, 0.0), 8.0, 2.2, color);
}

// ---------------------------------------------------------------------------------------------
// Frames
// ---------------------------------------------------------------------------------------------

/// Clockwise polygon of a rectangle with cut corners.
pub fn chamfer_points(r: Rect, c: f32) -> Vec<Pos2> {
    let c = c.min(r.width() * 0.5).min(r.height() * 0.5);
    vec![
        pos2(r.left() + c, r.top()),
        pos2(r.right() - c, r.top()),
        pos2(r.right(), r.top() + c),
        pos2(r.right(), r.bottom() - c),
        pos2(r.right() - c, r.bottom()),
        pos2(r.left() + c, r.bottom()),
        pos2(r.left(), r.bottom() - c),
        pos2(r.left(), r.top() + c),
    ]
}

/// Chrome-gradient outline of a chamfered rect. `bright` 0 = dark steel, 1 = full chrome.
pub fn chrome_border(painter: &Painter, r: Rect, c: f32, bright: f32, width: f32) {
    let pts = chamfer_points(r, c);
    painter.add(Shape::closed_line(
        pts,
        PathStroke::new_uv(width, move |rect, p| {
            let t = (p.y - rect.top()) / rect.height().max(1.0);
            lerp(CHROME_SH, chrome(t), bright)
        }),
    ));
}

/// Vertical chrome gradient fill of a chamfered rect (as a mesh, outlined for clean edges).
pub fn chrome_fill(painter: &Painter, r: Rect, c: f32, dim: f32) {
    let pts = chamfer_points(r, c);
    let mut mesh = Mesh::default();
    let center = r.center();
    let col = |p: Pos2| {
        let t = (p.y - r.top()) / r.height().max(1.0);
        lerp(chrome(t), CHROME_SH, dim)
    };
    mesh.colored_vertex(center, col(center));
    for p in &pts {
        mesh.colored_vertex(*p, col(*p));
    }
    let n = pts.len() as u32;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    painter.add(Shape::mesh(mesh));
    chrome_border(painter, r, c, 0.6, 1.0);
}

// ---------------------------------------------------------------------------------------------
// Widgets
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
pub enum Btn {
    /// chrome fill, dark text: the main action
    Primary,
    /// dark fill, chrome outline
    Secondary,
    /// dark fill, ice outline: special action
    Special,
    /// small chip
    Chip,
}

/// Dropdown-style field (fixed width, text cut with "…", ▾ on the right).
pub fn picker(ui: &mut Ui, text: &str, width: f32) -> Response {
    let font = FontId::proportional(13.0);
    let max_text = width - 38.0;
    let mut shown = text.to_string();
    let fits = |s: &str, ui: &Ui| ui.painter().layout_no_wrap(s.to_string(), font.clone(), TEXT).size().x <= max_text;
    if !fits(&shown, ui) {
        let mut chars: Vec<char> = text.chars().collect();
        while !chars.is_empty() && !fits(&format!("{}…", chars.iter().collect::<String>()), ui) {
            chars.pop();
        }
        shown = format!("{}…", chars.iter().collect::<String>().trim_end());
    }
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 28.0), Sense::click());
    let painter = ui.painter();
    let hover = resp.hovered();
    painter.add(Shape::convex_polygon(
        chamfer_points(rect, 6.0),
        if hover { Color32::from_rgb(26, 28, 33) } else { Color32::from_rgb(18, 19, 23) },
        Stroke::NONE,
    ));
    chrome_border(painter, rect, 6.0, if hover { 0.95 } else { 0.6 }, 1.0);
    painter.text(rect.left_center() + vec2(11.0, 0.0), Align2::LEFT_CENTER, shown, font, CHROME_HI);
    // dropdown arrow (drawn, the default font has no ▾)
    let c = rect.right_center() - vec2(14.0, -1.0);
    painter.add(Shape::convex_polygon(
        vec![c + vec2(-4.5, -2.5), c + vec2(4.5, -2.5), c + vec2(0.0, 3.0)],
        if hover { CHROME_HI } else { CHROME_LT },
        Stroke::NONE,
    ));
    resp
}

pub fn button(ui: &mut Ui, text: &str, kind: Btn, enabled: bool, min_width: f32) -> Response {
    let (size_font, pad) = match kind {
        Btn::Chip => (11.0, vec2(9.0, 4.0)),
        _ => (13.0, vec2(13.0, 7.0)),
    };
    let text_col = match kind {
        Btn::Primary => Color32::from_rgb(12, 13, 16),
        _ => TEXT,
    };
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(size_font), if enabled { text_col } else { DIM });
    let size = vec2((galley.size().x + pad.x * 2.0).max(min_width), galley.size().y + pad.y * 2.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let painter = ui.painter();
    let hover = enabled && resp.hovered();
    let press = enabled && resp.is_pointer_button_down_on();
    let c = if kind == Btn::Chip { 4.0 } else { 6.0 };
    match kind {
        Btn::Primary => {
            let dim = if !enabled { 0.75 } else if press { 0.35 } else if hover { 0.0 } else { 0.12 };
            chrome_fill(painter, rect, c, dim);
        }
        Btn::Special => {
            painter.add(Shape::convex_polygon(
                chamfer_points(rect, c),
                if hover { Color32::from_rgb(26, 32, 42) } else { Color32::from_rgb(16, 20, 27) },
                Stroke::NONE,
            ));
            painter.add(Shape::closed_line(chamfer_points(rect, c), Stroke::new(1.0, if enabled { ICE } else { FAINT })));
        }
        Btn::Secondary | Btn::Chip => {
            painter.add(Shape::convex_polygon(
                chamfer_points(rect, c),
                if press {
                    Color32::from_rgb(34, 37, 43)
                } else if hover {
                    Color32::from_rgb(26, 28, 33)
                } else {
                    Color32::from_rgb(18, 19, 23)
                },
                Stroke::NONE,
            ));
            chrome_border(painter, rect, c, if hover { 0.9 } else if kind == Btn::Chip { 0.35 } else { 0.55 }, 1.0);
        }
    }
    painter.galley(rect.center() - galley.size() * 0.5, galley, text_col);
    resp
}

pub fn knob(ui: &mut Ui, setter: &ParamSetter, p: &FloatParam, label: &str, enabled: bool) -> Response {
    let size = vec2(52.0, 66.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    if resp.drag_started() {
        setter.begin_set_parameter(p);
    }
    if resp.dragged() {
        let fine = ui.input(|i| i.modifiers.shift);
        let d = -resp.drag_delta().y * if fine { 0.0012 } else { 0.0055 };
        if d != 0.0 {
            setter.set_parameter_normalized(p, (p.unmodulated_normalized_value() + d).clamp(0.0, 1.0));
        }
    }
    if resp.drag_stopped() {
        setter.end_set_parameter(p);
    }
    if resp.double_clicked() {
        setter.begin_set_parameter(p);
        setter.set_parameter(p, p.default_plain_value());
        setter.end_set_parameter(p);
    }
    if resp.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll.abs() > 0.1 {
            setter.begin_set_parameter(p);
            setter.set_parameter_normalized(p, (p.unmodulated_normalized_value() + scroll * 0.0015).clamp(0.0, 1.0));
            setter.end_set_parameter(p);
        }
    }

    let painter = ui.painter_at(rect.expand(2.0));
    let c = pos2(rect.center().x, rect.top() + 22.0);
    let norm = p.unmodulated_normalized_value();
    let start = std::f32::consts::PI * 0.75;
    let sweep = std::f32::consts::PI * 1.5;
    let arc = |r: f32, from: f32, to: f32| -> Vec<Pos2> {
        let steps = 32;
        (0..=steps)
            .map(|i| {
                let a = from + (to - from) * i as f32 / steps as f32;
                pos2(c.x + r * a.cos(), c.y + r * a.sin())
            })
            .collect()
    };
    // value track + arc (outside the bezel)
    painter.add(Shape::line(arc(19.5, start, start + sweep), Stroke::new(2.0, Color32::from_rgb(30, 32, 37))));
    if norm > 0.002 {
        let end = start + sweep * norm;
        let col = if enabled { CHROME_HI } else { CHROME_DK };
        if enabled {
            painter.add(Shape::line(arc(19.5, start, end), Stroke::new(5.0, with_alpha(ICE, 0.14))));
        }
        painter.add(Shape::line(arc(19.5, start, end), Stroke::new(2.0, col)));
    }
    // chrome bezel ring
    let segs = 40;
    for i in 0..segs {
        let a0 = i as f32 / segs as f32 * std::f32::consts::TAU;
        let a1 = (i + 1) as f32 / segs as f32 * std::f32::consts::TAU;
        let col = if enabled { chrome_angle((a0 + a1) * 0.5) } else { lerp(CHROME_SH, CHROME_DK, ((a0 - 2.3).cos() + 1.0) * 0.4) };
        painter.line_segment(
            [pos2(c.x + 14.5 * a0.cos(), c.y + 14.5 * a0.sin()), pos2(c.x + 14.5 * a1.cos(), c.y + 14.5 * a1.sin())],
            Stroke::new(2.6, col),
        );
    }
    painter.circle_filled(c, 13.0, Color32::from_rgb(18, 19, 23));
    painter.circle_filled(c + vec2(-3.0, -4.0), 6.0, Color32::from_rgba_unmultiplied(255, 255, 255, 6));
    // blade pointer
    let a = start + sweep * norm;
    let dir = vec2(a.cos(), a.sin());
    thorn(&painter, c - dir * 3.0, dir, 14.0, 3.2, if enabled { CHROME_HI } else { DIM });
    // min/max ticks
    for ang in [start, start + sweep] {
        let d = vec2(ang.cos(), ang.sin());
        thorn(&painter, c + d * 22.0, d, 4.0, 1.4, FAINT);
    }
    painter.text(pos2(c.x, rect.top() + 47.0), Align2::CENTER_CENTER, label, FontId::proportional(10.5), DIM);
    let value = p.normalized_value_to_string(norm, true);
    painter.text(
        pos2(c.x, rect.top() + 59.0),
        Align2::CENTER_CENTER,
        value.clone(),
        FontId::proportional(10.5),
        if resp.hovered() || resp.dragged() { CHROME_HI } else { CHROME_LT },
    );
    resp.on_hover_text(format!("{}: {}\nZiehen = ändern · Shift = fein · Doppelklick = Reset", p.name(), value))
}

pub fn switch(ui: &mut Ui, setter: &ParamSetter, p: &BoolParam) -> Response {
    let on = p.value();
    let resp = toggle(ui, on);
    if resp.clicked() {
        setter.begin_set_parameter(p);
        setter.set_parameter(p, !on);
        setter.end_set_parameter(p);
    }
    resp.on_hover_text(if on { "Modul an (klicken = aus)" } else { "Modul aus (klicken = an)" })
}

/// The on/off switch drawing for a plain bool (caller handles the click).
pub fn toggle(ui: &mut Ui, on: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(32.0, 16.0), Sense::click());
    let painter = ui.painter_at(rect.expand(1.0));
    if on {
        chrome_fill(&painter, rect, 4.0, 0.55);
    } else {
        painter.add(Shape::convex_polygon(chamfer_points(rect, 4.0), Color32::from_rgb(14, 15, 18), Stroke::NONE));
        chrome_border(&painter, rect, 4.0, 0.3, 1.0);
    }
    let x = if on { rect.right() - 8.5 } else { rect.left() + 8.5 };
    let knob = Rect::from_center_size(pos2(x, rect.center().y), vec2(11.0, 11.0));
    if on {
        painter.add(Shape::convex_polygon(chamfer_points(knob, 3.0), CHROME_HI, Stroke::new(1.0, CHROME_SH)));
    } else {
        painter.add(Shape::convex_polygon(chamfer_points(knob, 3.0), CHROME_DK, Stroke::NONE));
    }
    resp
}

pub fn enum_combo<T: Enum + PartialEq + Copy + 'static>(ui: &mut Ui, setter: &ParamSetter, p: &EnumParam<T>, width: f32) {
    let cur = p.value();
    let names = T::variants();
    egui::ComboBox::from_id_salt(p.name())
        .width(width)
        .selected_text(RichText::new(names[cur.to_index()]).color(TEXT))
        .show_ui(ui, |ui| {
            for (i, n) in names.iter().enumerate() {
                if ui.selectable_label(cur.to_index() == i, *n).clicked() {
                    setter.begin_set_parameter(p);
                    setter.set_parameter(p, T::from_index(i));
                    setter.end_set_parameter(p);
                }
            }
        });
}

pub fn labeled_combo<T: Enum + PartialEq + Copy + 'static>(ui: &mut Ui, setter: &ParamSetter, p: &EnumParam<T>, label: &str, width: f32) {
    ui.vertical(|ui| {
        ui.add_space(6.0);
        ui.add(egui::Label::new(RichText::new(label).size(10.5).color(DIM)).wrap_mode(egui::TextWrapMode::Extend));
        enum_combo(ui, setter, p, width);
    });
}

pub fn bool_chip(ui: &mut Ui, setter: &ParamSetter, p: &BoolParam, label: &str) {
    ui.vertical(|ui| {
        ui.add_space(6.0);
        ui.add(egui::Label::new(RichText::new(label).size(10.5).color(DIM)).wrap_mode(egui::TextWrapMode::Extend));
        let on = p.value();
        if button(ui, if on { "AN" } else { "AUS" }, if on { Btn::Primary } else { Btn::Secondary }, true, 46.0).clicked() {
            setter.begin_set_parameter(p);
            setter.set_parameter(p, !on);
            setter.end_set_parameter(p);
        }
    });
}

/// Thin segmented meter (gain reduction: fills from the right).
pub fn gr_meter(ui: &mut Ui, gr_db: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(64.0, 8.0), Sense::hover());
    let painter = ui.painter_at(rect);
    let amt = (-gr_db / 18.0).clamp(0.0, 1.0);
    let segs = 12;
    let w = rect.width() / segs as f32;
    for i in 0..segs {
        let x0 = rect.right() - (i + 1) as f32 * w + 1.0;
        let r = Rect::from_min_max(pos2(x0, rect.top()), pos2(x0 + w - 2.0, rect.bottom()));
        let lit = (i as f32 + 0.5) / segs as f32 <= amt;
        painter.rect_filled(r, CornerRadius::same(1), if lit { lerp(CHROME_LT, ICE, i as f32 / segs as f32) } else { Color32::from_rgb(26, 28, 33) });
    }
}

/// Peak meter with label (dBFS scale -60..0).
pub fn level_meter(ui: &mut Ui, label: &str, lin: f32) {
    ui.vertical(|ui| {
        ui.label(RichText::new(label).size(9.5).color(DIM));
        let (rect, _) = ui.allocate_exact_size(vec2(84.0, 7.0), Sense::hover());
        let painter = ui.painter_at(rect);
        let db = 20.0 * lin.max(1e-6).log10();
        let amt = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
        let segs = 16;
        let w = rect.width() / segs as f32;
        for i in 0..segs {
            let x0 = rect.left() + i as f32 * w;
            let r = Rect::from_min_max(pos2(x0, rect.top()), pos2(x0 + w - 1.5, rect.bottom()));
            let pos = (i as f32 + 0.5) / segs as f32;
            let lit = pos <= amt;
            let col = if pos > 0.95 { BAD } else if pos > 0.82 { WARN } else { CHROME_LT };
            painter.rect_filled(r, CornerRadius::same(1), if lit { col } else { Color32::from_rgb(24, 26, 30) });
        }
    });
}

/// Module card: chamfered dark plate, chrome edge, small sigil ornaments.
#[allow(clippy::too_many_arguments)]
pub fn card(
    ui: &mut Ui,
    width: f32,
    title: &str,
    setter: &ParamSetter,
    on: Option<&BoolParam>,
    info: impl FnOnce(&mut Ui),
    body: impl FnOnce(&mut Ui, bool),
) {
    let enabled = on.map(|p| p.value()).unwrap_or(true);
    let bg = ui.painter().add(Shape::Noop);
    let inner = egui::Frame::new().inner_margin(Margin::symmetric(12, 9)).show(ui, |ui| {
        ui.vertical(|ui| {
            ui.set_width(width - 24.0);
            ui.horizontal(|ui| {
                if let Some(p) = on {
                    switch(ui, setter, p);
                }
                ui.label(RichText::new(title.to_uppercase()).size(12.5).strong().color(if enabled { TEXT } else { DIM }));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| info(ui));
            });
            ui.add_space(2.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 2.0);
                body(ui, enabled)
            });
        });
    });
    let r = inner.response.rect;
    let painter = ui.painter();
    painter.set(
        bg,
        Shape::convex_polygon(chamfer_points(r, 9.0), if enabled { CARD } else { CARD_OFF }, Stroke::NONE),
    );
    chrome_border(painter, r, 9.0, if enabled { 0.85 } else { 0.25 }, 1.0);
    // ornaments: thorn flourish in the top right and bottom left corners
    let orn = if enabled { with_alpha(CHROME_LT, 0.42) } else { with_alpha(CHROME_DK, 0.40) };
    sigil_flourish(painter, pos2(r.right() - 10.0, r.bottom() - 7.0), 34.0, -1.0, -1.0, orn);
    thorn(painter, pos2(r.left() + 9.0, r.top() + 1.0), vec2(1.0, 0.0), 26.0, 2.0, if enabled { CHROME_LT } else { CHROME_DK });
}

/// Section header for the side panel: small caps label with a barbed underline.
pub fn section(ui: &mut Ui, text: &str) {
    ui.add_space(2.0);
    let resp = ui.label(RichText::new(text.to_uppercase()).size(11.5).strong().color(CHROME_LT));
    let y = resp.rect.bottom() + 3.0;
    let x0 = resp.rect.left();
    let x1 = ui.max_rect().right() - 10.0;
    barbed_line(ui.painter(), pos2(x0 + 8.0, y), pos2(x1, y), with_alpha(CHROME_DK, 0.9));
    ui.add_space(7.0);
}

pub fn apply_visuals(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = Color32::from_rgb(13, 14, 18);
    v.window_stroke = Stroke::new(1.0, CHROME_DK);
    v.window_corner_radius = CornerRadius::same(4);
    v.extreme_bg_color = Color32::from_rgb(8, 9, 11);
    v.faint_bg_color = Color32::from_rgb(14, 15, 18);
    v.selection.bg_fill = Color32::from_rgb(58, 63, 71);
    v.selection.stroke = Stroke::new(1.0, CHROME_HI);
    v.hyperlink_color = ICE;
    v.override_text_color = Some(TEXT);
    let w = &mut v.widgets;
    w.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(34, 36, 41));
    w.inactive.weak_bg_fill = Color32::from_rgb(20, 21, 25);
    w.inactive.bg_fill = Color32::from_rgb(20, 21, 25);
    w.inactive.bg_stroke = Stroke::new(1.0, CHROME_DK);
    w.hovered.weak_bg_fill = Color32::from_rgb(30, 32, 38);
    w.hovered.bg_fill = Color32::from_rgb(30, 32, 38);
    w.hovered.bg_stroke = Stroke::new(1.0, CHROME_MD);
    w.active.weak_bg_fill = Color32::from_rgb(42, 45, 52);
    w.active.bg_fill = Color32::from_rgb(42, 45, 52);
    w.active.bg_stroke = Stroke::new(1.0, CHROME_HI);
    w.open.weak_bg_fill = Color32::from_rgb(30, 32, 38);
    w.open.bg_stroke = Stroke::new(1.0, CHROME_MD);
    for wv in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        wv.corner_radius = CornerRadius::same(3);
    }
    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 6.0);
        s.spacing.button_padding = vec2(10.0, 5.0);
        s.text_styles.insert(egui::TextStyle::Body, FontId::proportional(13.0));
        s.text_styles.insert(egui::TextStyle::Button, FontId::proportional(13.0));
    });
}
