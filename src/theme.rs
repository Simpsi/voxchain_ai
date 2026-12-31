//! "Clear Grape": translucent grape-purple plastic, pea-green LCDs, black rubber knobs and
//! candy-orange keys – a late-90s gadget.
//!
//! Everything is painted. Translucent parts are composited onto the shell colour underneath
//! (see [`shell_at`]), so the shadows drawn below them never shine through.

use egui::epaint::{Mesh, Shadow, TextShape};
use egui::{
    pos2, vec2, Align2, Color32, CornerRadius, FontFamily, FontId, Painter, Pos2, Rect, Response, Sense, Shape,
    Stroke, StrokeKind, Ui, Vec2,
};
use nice_plug::context::gui::ParamSetter;
use nice_plug::prelude::*;

// ---------------------------------------------------------------------------------------------
// Palette
// ---------------------------------------------------------------------------------------------

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

pub const SHELL_A: Color32 = rgb(0x75, 0x56, 0xD2);
pub const SHELL_B: Color32 = rgb(0x5A, 0x3D, 0xB2);
pub const SHELL_C: Color32 = rgb(0x45, 0x29, 0x8F);
/// LCD bezels and dark text on white keys.
pub const DEEP: Color32 = rgb(0x2E, 0x1D, 0x66);
pub const TEXT: Color32 = rgb(0xF4, 0xEF, 0xFF);
pub const TEXT_DIM: Color32 = rgb(0xE3, 0xD9, 0xFF);
pub const TEXT_FAINT: Color32 = rgb(0xC7, 0xB9, 0xF2);
pub const LCD: Color32 = rgb(0xBC, 0xCA, 0xA2);
pub const LCD_LINE: Color32 = rgb(0xB3, 0xC2, 0x99);
pub const LCD_INK: Color32 = rgb(0x26, 0x31, 0x1E);
pub const LCD_DIM: Color32 = rgb(0x46, 0x55, 0x3A);
pub const LCD_FAINT: Color32 = rgb(0x5E, 0x6B, 0x52);
pub const CANDY: Color32 = rgb(0xFF, 0x8A, 0x3D);
pub const CANDY_LIGHT: Color32 = rgb(0xFF, 0xB3, 0x7E);
pub const LED_OFF: Color32 = rgb(0x5A, 0x3A, 0x6E);
pub const LED_RED: Color32 = rgb(0xFF, 0x4F, 0x6D);
/// Status colours, light enough for the purple shell.
pub const GOOD: Color32 = rgb(0xB8, 0xF5, 0xCC);
pub const WARN: Color32 = rgb(0xFF, 0xD3, 0x9A);
pub const BAD: Color32 = rgb(0xFF, 0xC0, 0xCB);
/// Background of windows and popups.
pub const WINDOW: Color32 = rgb(0x4A, 0x31, 0x96);
const SHADE: Color32 = rgb(18, 6, 52);
const WELL_TINT: Color32 = rgb(28, 10, 74);

pub fn with_alpha(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// `fg` at opacity `a` over the opaque colour `bg` (result is opaque).
pub fn over(bg: Color32, fg: Color32, a: f32) -> Color32 {
    let a = a.clamp(0.0, 1.0);
    let m = |b: u8, f: u8| (b as f32 + (f as f32 - b as f32) * a).round() as u8;
    rgb(m(bg.r(), fg.r()), m(bg.g(), fg.g()), m(bg.b(), fg.b()))
}

pub fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

fn cr(r: f32) -> CornerRadius {
    CornerRadius::same(r.round().clamp(0.0, 255.0) as u8)
}

// ---------------------------------------------------------------------------------------------
// The shell
// ---------------------------------------------------------------------------------------------

/// Colour of the plastic shell at `p`: a diagonal grape gradient plus a soft highlight in
/// the top left, as if light falls through clear plastic.
pub fn shell_at(screen: Rect, p: Pos2) -> Color32 {
    let u = ((p.x - screen.left()) / screen.width().max(1.0)).clamp(0.0, 1.0);
    let v = ((p.y - screen.top()) / screen.height().max(1.0)).clamp(0.0, 1.0);
    let (tl, tr) = (SHELL_A, lerp(SHELL_A, SHELL_B, 0.55));
    let (bl, br) = (lerp(SHELL_B, SHELL_C, 0.35), SHELL_C);
    let c = lerp(lerp(tl, tr, u), lerp(bl, br, u), v);
    // highlight: ellipse centred above the top left
    let s = screen.width() / 1120.0;
    let gc = screen.left_top() + vec2(330.0, -30.0) * s;
    let (rx, ry) = (450.0 * s, 230.0 * s);
    let d = (((p.x - gc.x) / rx).powi(2) + ((p.y - gc.y) / ry).powi(2)).sqrt();
    over(c, Color32::WHITE, (1.0 - d).max(0.0) * 0.16)
}

/// Opaque colour of whatever a widget at `p` is drawn on.
pub fn base_for(ui: &Ui, p: Pos2) -> Color32 {
    if ui.layer_id().order == egui::Order::Background {
        shell_at(ui.ctx().content_rect(), p)
    } else {
        WINDOW
    }
}

/// Opaque colour inside a well at `p`.
pub fn well_color(screen: Rect, p: Pos2) -> Color32 {
    over(shell_at(screen, p), WELL_TINT, 0.42)
}

/// Paints the whole shell (a fine grid, so the highlight is part of the gradient).
pub fn shell(painter: &Painter, screen: Rect) {
    let (nx, ny) = (24u32, 16u32);
    let mut m = Mesh::default();
    for j in 0..=ny {
        for i in 0..=nx {
            let p = pos2(
                screen.left() + screen.width() * i as f32 / nx as f32,
                screen.top() + screen.height() * j as f32 / ny as f32,
            );
            m.colored_vertex(p, shell_at(screen, p));
        }
    }
    for j in 0..ny {
        for i in 0..nx {
            let a = j * (nx + 1) + i;
            let (b, c) = (a + 1, a + nx + 1);
            m.add_triangle(a, b, c + 1);
            m.add_triangle(a, c + 1, c);
        }
    }
    painter.add(Shape::mesh(m));
}

// ---------------------------------------------------------------------------------------------
// Fonts
// ---------------------------------------------------------------------------------------------

const F_BOLD: &str = "grape-bold";
const F_LOGO: &str = "grape-logo";
const F_LCD: &str = "grape-lcd";

/// Chakra Petch (labels, OFL) and VT323 (LCD text, OFL). egui's own fonts stay behind them
/// for icons and emoji.
pub fn install_fonts(ctx: &egui::Context) {
    use std::sync::Arc;
    let mut fonts = egui::FontDefinitions::default();
    let data: [(&str, &'static [u8]); 4] = [
        ("cp-medium", include_bytes!("../assets/ChakraPetch-Medium.ttf")),
        ("cp-bold", include_bytes!("../assets/ChakraPetch-Bold.ttf")),
        ("cp-bolditalic", include_bytes!("../assets/ChakraPetch-BoldItalic.ttf")),
        ("vt323", include_bytes!("../assets/VT323-Regular.ttf")),
    ];
    for (name, bytes) in data {
        fonts.font_data.insert(name.to_owned(), Arc::new(egui::FontData::from_static(bytes)));
    }
    let fallback = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let fam = |first: &str| {
        let mut v = vec![first.to_owned()];
        v.extend(fallback.iter().cloned());
        v
    };
    fonts.families.insert(FontFamily::Proportional, fam("cp-medium"));
    fonts.families.insert(FontFamily::Name(F_BOLD.into()), fam("cp-bold"));
    fonts.families.insert(FontFamily::Name(F_LOGO.into()), fam("cp-bolditalic"));
    fonts.families.insert(FontFamily::Name(F_LCD.into()), fam("vt323"));
    ctx.set_fonts(fonts);
}

pub fn body(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(F_BOLD.into()))
}

pub fn logo(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(F_LOGO.into()))
}

pub fn lcd_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(F_LCD.into()))
}

// ---------------------------------------------------------------------------------------------
// Surfaces
// ---------------------------------------------------------------------------------------------

fn rrect_path(rect: Rect, r: f32) -> Vec<Pos2> {
    let n = ((r * 0.6).ceil() as usize).clamp(2, 10);
    rrect_path_n(rect, r, n)
}

/// Outline of a rounded rectangle with `n` segments per corner (clockwise from the top right).
fn rrect_path_n(rect: Rect, r: f32, n: usize) -> Vec<Pos2> {
    let r = r.min(rect.width() * 0.5).min(rect.height() * 0.5).max(0.0);
    let corners = [
        (pos2(rect.right() - r, rect.top() + r), -90.0f32),
        (pos2(rect.right() - r, rect.bottom() - r), 0.0),
        (pos2(rect.left() + r, rect.bottom() - r), 90.0),
        (pos2(rect.left() + r, rect.top() + r), 180.0),
    ];
    let mut pts = Vec::with_capacity(4 * (n + 1));
    for (c, a0) in corners {
        for k in 0..=n {
            let a = (a0 + 90.0 * k as f32 / n as f32).to_radians();
            pts.push(c + vec2(a.cos(), a.sin()) * r);
        }
    }
    pts
}

/// Rounded rectangle with a vertical gradient (opaque colours) and an anti-aliased edge.
pub fn gradient_rrect(painter: &Painter, rect: Rect, r: f32, top: Color32, bottom: Color32) {
    let pts = rrect_path(rect, r);
    let col = |y: f32| lerp(top, bottom, (y - rect.top()) / rect.height().max(1.0));
    let mut m = Mesh::default();
    m.colored_vertex(rect.center(), col(rect.center().y));
    for p in &pts {
        m.colored_vertex(*p, col(p.y));
    }
    let n = pts.len() as u32;
    for i in 0..n {
        m.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    painter.add(Shape::mesh(m));
    painter.add(Shape::closed_line(pts, Stroke::new(1.0, lerp(top, bottom, 0.5))));
}

/// A thin light line under a raised or recessed part.
fn lip(painter: &Painter, rect: Rect, r: f32, color: Color32) {
    painter.line_segment(
        [pos2(rect.left() + r * 0.7, rect.bottom() + 1.0), pos2(rect.right() - r * 0.7, rect.bottom() + 1.0)],
        Stroke::new(1.0, color),
    );
}

/// Soft inner shadow inside a rounded `rect`: strongest along the top edge, a hint at the
/// bottom. Built as a band between the outline and an inset outline, so it never leaves the
/// rounded shape.
fn inner_shadow(painter: &Painter, rect: Rect, r: f32, color: Color32, strength: f32) {
    let w = (rect.height().min(rect.width()) * 0.3).clamp(1.5, 6.0);
    let n = ((r * 0.6).ceil() as usize).clamp(2, 10);
    let outer = rrect_path_n(rect, r, n);
    let inner_rect = Rect::from_min_max(rect.min + vec2(w * 0.5, w), rect.max - vec2(w * 0.5, w * 0.25));
    let inner = rrect_path_n(inner_rect, (r - w * 0.5).max(0.0), n);
    let alpha = |y: f32| {
        let t = ((y - rect.top()) / rect.height().max(1.0)).clamp(0.0, 1.0);
        strength * (0.12 + 0.48 * (1.0 - t).powi(2))
    };
    let mut m = Mesh::default();
    for (o, i) in outer.iter().zip(&inner) {
        m.colored_vertex(*o, with_alpha(color, alpha(o.y)));
        m.colored_vertex(*i, Color32::TRANSPARENT);
    }
    let k = outer.len() as u32;
    for j in 0..k {
        let (o0, i0) = (2 * j, 2 * j + 1);
        let (o1, i1) = (2 * ((j + 1) % k), 2 * ((j + 1) % k) + 1);
        m.add_triangle(o0, i0, o1);
        m.add_triangle(i0, i1, o1);
    }
    painter.add(Shape::mesh(m));
}

/// Recessed area in the shell.
pub fn well(painter: &Painter, screen: Rect, rect: Rect, r: f32) {
    painter.rect_filled(rect, cr(r), well_color(screen, rect.center()));
    inner_shadow(painter, rect, r, SHADE, 1.0);
    lip(painter, rect, r, over(shell_at(screen, rect.center_bottom()), Color32::WHITE, 0.18));
}

/// Raised plastic panel on the opaque colour `base`.
pub fn plastic(painter: &Painter, rect: Rect, r: f32, base: Color32) {
    painter.rect_filled(rect.translate(vec2(0.0, 2.0)), cr(r), over(base, SHADE, 0.5));
    gradient_rrect(painter, rect, r, over(base, Color32::WHITE, 0.13), over(base, Color32::WHITE, 0.05));
    painter.line_segment(
        [pos2(rect.left() + r * 0.8, rect.top() + 1.0), pos2(rect.right() - r * 0.8, rect.top() + 1.0)],
        Stroke::new(1.0, over(base, Color32::WHITE, 0.34)),
    );
}

/// Backlit LCD with a dark bezel and scanlines.
pub fn lcd(painter: &Painter, rect: Rect, r: f32, bezel: f32) {
    painter.rect_filled(rect, cr(r), DEEP);
    let inner = rect.shrink(bezel);
    let ri = (r - bezel).max(1.0);
    painter.rect_filled(inner, cr(ri), LCD);
    let clip = painter.with_clip_rect(inner.shrink(0.5));
    let mut y = inner.top() + 2.0;
    while y < inner.bottom() {
        clip.hline(inner.x_range(), y + 0.5, Stroke::new(1.0, LCD_LINE));
        y += 3.0;
    }
    inner_shadow(painter, inner, ri, rgb(30, 40, 20), 0.55);
    lip(painter, rect, r, with_alpha(Color32::WHITE, 0.25));
}

/// Small LCD label (e.g. "C Moll" on the Tune module). Returns its rect.
pub fn lcd_tag(painter: &Painter, center: Pos2, text: &str, size: f32) -> Rect {
    let galley = painter.layout_no_wrap(text.to_string(), lcd_font(size), LCD_INK);
    let rect = Rect::from_center_size(center, vec2(galley.size().x + 10.0, size * 0.85));
    painter.rect_filled(rect, cr(3.0), LCD);
    painter.galley(rect.center() - galley.size() * 0.5, galley, LCD_INK);
    rect
}

/// Logo text pressed into the plastic.
pub fn emboss_text(painter: &Painter, pos: Pos2, align: Align2, text: &str, font: FontId, color: Color32) -> Rect {
    painter.text(pos + vec2(0.0, 1.0), align, text, font.clone(), with_alpha(Color32::WHITE, 0.35));
    painter.text(pos - vec2(0.0, 1.0), align, text, font.clone(), with_alpha(rgb(20, 8, 60), 0.45));
    painter.text(pos, align, text, font, color)
}

/// Width of one line of text.
pub fn text_width(painter: &Painter, text: &str, font: &FontId) -> f32 {
    painter.layout_no_wrap(text.to_string(), font.clone(), Color32::PLACEHOLDER).size().x
}

/// `text`, cut with "…" so it fits into `max_w`.
pub fn fit_text(painter: &Painter, text: &str, font: FontId, max_w: f32) -> String {
    if text_width(painter, text, &font) <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut n = chars.len();
    while n > 1 {
        n -= 1;
        let t: String = chars[..n].iter().collect::<String>().trim_end().to_string() + "…";
        if text_width(painter, &t, &font) <= max_w {
            return t;
        }
    }
    "…".into()
}

/// Font size between `min` and `max` at which `text` fits into `max_w`.
pub fn fit_size(painter: &Painter, text: &str, font: FontId, max_w: f32, max: f32, min: f32) -> f32 {
    let w = text_width(painter, text, &FontId::new(max, font.family.clone()));
    if w <= max_w {
        max
    } else {
        (max * max_w / w).floor().max(min)
    }
}

/// `font`, made smaller (down to 9 px) until `text` fits into `max_w`.
pub fn fit_font(painter: &Painter, text: &str, font: FontId, max_w: f32) -> FontId {
    let size = fit_size(painter, text, font.clone(), max_w, font.size, 9.0);
    FontId::new(size, font.family)
}

/// Text turned by 90° (reads bottom to top), centred on `center`.
pub fn vertical_text(painter: &Painter, center: Pos2, text: &str, font: FontId, color: Color32) {
    let galley = painter.layout_no_wrap(text.to_string(), font, color);
    let size = galley.size();
    // rotate around the galley's top left; place it so the rotated box is centred
    let pos = center + vec2(-size.y * 0.5, size.x * 0.5);
    painter.add(TextShape::new(pos, galley, color).with_angle(-std::f32::consts::FRAC_PI_2));
}

// ---------------------------------------------------------------------------------------------
// Keys and buttons
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
pub enum Btn {
    /// candy-orange key: the main action
    Primary,
    /// clear plastic key
    Secondary,
    /// white key
    Special,
    /// small recessed pill
    Chip,
}

/// How much of its text colour a disabled key keeps (about 3:1 on the brightest part of the shell).
const DISABLED_KEY_TEXT: f32 = 0.7;
/// The same for the names of knobs in a module that is off.
const OFF_LABEL: f32 = 0.6;

struct KeyLook {
    top: Color32,
    bottom: Color32,
    edge: Color32,
    text: Color32,
    gloss: f32,
}

fn key_look(kind: Btn, base: Color32) -> KeyLook {
    match kind {
        Btn::Primary => KeyLook { top: rgb(0xFF, 0xA5, 0x62), bottom: rgb(0xF0, 0x7A, 0x2B), edge: rgb(0x9B, 0x4A, 0x14), text: rgb(0x2A, 0x14, 0x05), gloss: 0.45 },
        Btn::Special => KeyLook { top: Color32::WHITE, bottom: rgb(0xDC, 0xD2, 0xF7), edge: over(base, rgb(30, 12, 80), 0.6), text: DEEP, gloss: 0.0 },
        Btn::Secondary => KeyLook {
            top: over(base, Color32::WHITE, 0.28),
            bottom: over(base, Color32::WHITE, 0.10),
            edge: over(base, rgb(30, 12, 80), 0.6),
            text: TEXT,
            gloss: 0.35,
        },
        Btn::Chip => {
            let c = over(base, rgb(30, 12, 80), 0.38);
            KeyLook { top: c, bottom: c, edge: c, text: rgb(0xED, 0xE6, 0xFF), gloss: 0.0 }
        }
    }
}

/// Depth of a key's side below its face.
fn key_depth(kind: Btn) -> f32 {
    if kind == Btn::Chip {
        0.0
    } else {
        3.0
    }
}

/// Paints a key in `rect` (face plus the side below it) and returns the face and text colour.
fn draw_key(painter: &Painter, rect: Rect, kind: Btn, base: Color32, resp: &Response, enabled: bool, r: f32) -> (Rect, Color32) {
    // disabled keys lose their colour and look like faded clear keys
    let k = key_look(if enabled || kind == Btn::Chip { kind } else { Btn::Secondary }, base);
    let depth = key_depth(kind);
    let face = Rect::from_min_size(rect.min, vec2(rect.width(), rect.height() - depth));
    let press = enabled && resp.is_pointer_button_down_on();
    let hover = enabled && resp.hovered();
    let face = if press { face.translate(vec2(0.0, depth * 0.67)) } else { face };
    if depth > 0.0 {
        painter.rect_filled(face.translate(vec2(0.0, depth - if press { depth * 0.67 } else { 0.0 })), cr(r), k.edge);
    }
    let (mut top, mut bottom) = (k.top, k.bottom);
    if hover && !press {
        top = over(top, Color32::WHITE, 0.10);
        bottom = over(bottom, Color32::WHITE, 0.08);
    }
    if !enabled {
        top = over(base, top, 0.2);
        bottom = over(base, bottom, 0.2);
    }
    gradient_rrect(painter, face, r, top, bottom);
    if kind == Btn::Chip {
        inner_shadow(painter, face, r, SHADE, 0.6);
    }
    if k.gloss > 0.0 {
        painter.line_segment(
            [pos2(face.left() + r * 0.8, face.top() + 1.0), pos2(face.right() - r * 0.8, face.top() + 1.0)],
            Stroke::new(1.0, with_alpha(Color32::WHITE, if enabled { k.gloss } else { k.gloss * 0.4 })),
        );
    }
    (face, if enabled { k.text } else { over(base, k.text, DISABLED_KEY_TEXT) })
}

pub fn button(ui: &mut Ui, text: &str, kind: Btn, enabled: bool, min_width: f32) -> Response {
    let h = if kind == Btn::Chip { 26.0 } else { 34.0 };
    button_sized(ui, text, kind, enabled, min_width, h)
}

/// A key of face height `h` (the side adds 3 px below).
pub fn button_sized(ui: &mut Ui, text: &str, kind: Btn, enabled: bool, min_width: f32, h: f32) -> Response {
    let font = if kind == Btn::Chip { body(13.0) } else { bold(14.0) };
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, Color32::PLACEHOLDER);
    let pad = if kind == Btn::Chip { 12.0 } else { 16.0 };
    let w = (galley.size().x + pad * 2.0).max(min_width);
    let size = vec2(w, h + key_depth(kind));
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let resp = if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp };
    let base = base_for(ui, rect.center());
    let r = if kind == Btn::Chip { h * 0.5 } else { 12.0f32.min(h * 0.36) };
    let painter = ui.painter();
    let (face, color) = draw_key(painter, rect, kind, base, &resp, enabled, r);
    painter.galley(face.center() - galley.size() * 0.5, galley, color);
    resp
}

#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    Undo,
    Gear,
    Help,
    Info,
    Plus,
    Close,
    Chevron,
    Window,
}

/// Vector icon centred in `rect` (16-unit design grid).
pub fn draw_icon(painter: &Painter, rect: Rect, icon: Icon, color: Color32, size: f32) {
    let s = size / 16.0;
    let o = rect.center() - vec2(8.0, 8.0) * s;
    let p = |x: f32, y: f32| o + vec2(x, y) * s;
    let st = Stroke::new(1.8 * s.max(0.8), color);
    match icon {
        Icon::Undo => {
            painter.add(Shape::line(vec![p(5.0, 3.0), p(2.0, 6.0), p(5.0, 9.0)], st));
            let mut pts = vec![p(2.5, 6.0), p(10.0, 6.0)];
            for k in 0..=12 {
                let a = (-90.0 + 180.0 * k as f32 / 12.0f32).to_radians();
                pts.push(p(10.0 + 3.5 * a.cos(), 9.5 + 3.5 * a.sin()));
            }
            pts.push(p(6.0, 13.0));
            painter.add(Shape::line(pts, st));
        }
        Icon::Gear => {
            painter.circle_stroke(p(8.0, 8.0), 2.2 * s, st);
            for k in 0..8 {
                let a = (k as f32 * 45.0).to_radians();
                let d = vec2(a.cos(), a.sin());
                painter.line_segment([p(8.0, 8.0) + d * 4.1 * s, p(8.0, 8.0) + d * 6.0 * s], st);
            }
        }
        Icon::Help => {
            painter.text(rect.center() + vec2(0.0, 0.5), Align2::CENTER_CENTER, "?", bold(17.0 * s), color);
        }
        Icon::Info => {
            painter.circle_filled(p(8.0, 3.6), 1.3 * s, color);
            painter.line_segment([p(8.0, 6.6), p(8.0, 13.0)], Stroke::new(2.2 * s, color));
        }
        Icon::Plus => {
            painter.line_segment([p(8.0, 3.0), p(8.0, 13.0)], st);
            painter.line_segment([p(3.0, 8.0), p(13.0, 8.0)], st);
        }
        Icon::Close => {
            painter.line_segment([p(4.0, 4.0), p(12.0, 12.0)], st);
            painter.line_segment([p(12.0, 4.0), p(4.0, 12.0)], st);
        }
        Icon::Chevron => {
            painter.add(Shape::line(vec![p(3.5, 6.0), p(8.0, 10.5), p(12.5, 6.0)], st));
        }
        Icon::Window => {
            painter.rect_stroke(Rect::from_min_max(p(2.5, 3.5), p(13.5, 12.5)), cr(1.5 * s), st, StrokeKind::Middle);
            painter.line_segment([p(2.5, 6.5), p(13.5, 6.5)], st);
        }
    }
}

/// A key with an icon instead of text; `round` makes it a circle.
pub fn icon_key(ui: &mut Ui, icon: Icon, kind: Btn, size: Vec2, round: bool, enabled: bool) -> Response {
    let full = size + vec2(0.0, key_depth(kind));
    let (rect, resp) = ui.allocate_exact_size(full, if enabled { Sense::click() } else { Sense::hover() });
    let resp = if enabled { resp.on_hover_cursor(egui::CursorIcon::PointingHand) } else { resp };
    let base = base_for(ui, rect.center());
    let r = if round { size.y * 0.5 } else { 10.0 };
    let painter = ui.painter();
    let (face, color) = draw_key(painter, rect, kind, base, &resp, enabled, r);
    draw_icon(painter, face, icon, color, 16.0);
    resp
}

/// Options in a recessed pill; the selected one is a white key. Returns the clicked index.
pub fn segmented(ui: &mut Ui, options: &[&str], selected: usize, h: f32) -> Option<usize> {
    let font = bold(14.0);
    let widths: Vec<f32> = options
        .iter()
        .map(|o| ui.painter().layout_no_wrap(o.to_string(), font.clone(), TEXT).size().x + 30.0)
        .collect();
    let total = widths.iter().sum::<f32>() + 6.0;
    let (rect, _) = ui.allocate_exact_size(vec2(total, h), Sense::hover());
    let base = base_for(ui, rect.center());
    let painter = ui.painter().clone();
    painter.rect_filled(rect, cr(12.0), over(base, rgb(30, 12, 80), 0.45));
    inner_shadow(&painter, rect, 12.0, SHADE, 0.9);
    let mut x = rect.left() + 3.0;
    let mut clicked = None;
    for (i, (o, w)) in options.iter().zip(&widths).enumerate() {
        let r = Rect::from_min_size(pos2(x, rect.top() + 3.0), vec2(*w, h - 6.0));
        let resp = ui.interact(r, ui.scope_id().with(("seg", o)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        if i == selected {
            gradient_rrect(&painter, r, 9.0, Color32::WHITE, rgb(0xDC, 0xD2, 0xF7));
            painter.text(r.center(), Align2::CENTER_CENTER, *o, font.clone(), DEEP);
        } else {
            painter.text(r.center(), Align2::CENTER_CENTER, *o, font.clone(), if resp.hovered() { TEXT } else { TEXT_FAINT });
            if resp.clicked() {
                clicked = Some(i);
            }
        }
        x += w;
    }
    clicked
}

// ---------------------------------------------------------------------------------------------
// Knobs, switches, meters
// ---------------------------------------------------------------------------------------------

/// Black rubber knob with a white pointer (`norm` 0..1 over 270°).
pub fn rubber(painter: &Painter, c: Pos2, r: f32, norm: f32, enabled: bool) {
    painter.circle_filled(c + vec2(0.0, 3.0), r, with_alpha(rgb(12, 4, 36), 0.55));
    let h = c + vec2(-0.24 * r, -0.44 * r);
    let (c0, c1, c2) = (rgb(0x4A, 0x44, 0x52), rgb(0x24, 0x20, 0x2B), rgb(0x14, 0x11, 0x18));
    let n = 48u32;
    let mut m = Mesh::default();
    m.colored_vertex(h, c0);
    for i in 0..n {
        let a = i as f32 / n as f32 * std::f32::consts::TAU;
        let p = c + vec2(a.cos(), a.sin()) * r;
        m.colored_vertex(h + (p - h) * 0.55, c1);
        m.colored_vertex(p, c2);
    }
    for i in 0..n {
        let (q0, p0) = (1 + 2 * i, 2 + 2 * i);
        let j = (i + 1) % n;
        let (q1, p1) = (1 + 2 * j, 2 + 2 * j);
        m.add_triangle(0, q0, q1);
        m.add_triangle(q0, p0, p1);
        m.add_triangle(q0, p1, q1);
    }
    painter.add(Shape::mesh(m));
    painter.circle_stroke(c, r - 0.5, Stroke::new(1.0, c2));
    let rim: Vec<Pos2> = (0..=16)
        .map(|k| {
            let a = (200.0 + 140.0 * k as f32 / 16.0f32).to_radians();
            c + vec2(a.cos(), a.sin()) * (r - 1.5)
        })
        .collect();
    painter.add(Shape::line(rim, Stroke::new(1.0, with_alpha(Color32::WHITE, 0.18))));
    let a = std::f32::consts::PI * (0.75 + 1.5 * norm.clamp(0.0, 1.0));
    let dir = vec2(a.cos(), a.sin());
    let col = if enabled { TEXT } else { with_alpha(TEXT, 0.35) };
    let w = (r * 0.19).max(2.0);
    let (p0, p1) = (c + dir * r * 0.29, c + dir * r * 0.81);
    painter.line_segment([p0, p1], Stroke::new(w, col));
    painter.circle_filled(p0, w * 0.5, col);
    painter.circle_filled(p1, w * 0.5, col);
}

#[derive(Clone, Copy, PartialEq)]
pub enum KnobLabel {
    /// name below; the value replaces it while the knob is touched
    Hover,
    /// name and value below each other
    Always,
}

/// Centre of a knob's name below the lower edge of the knob.
pub const KNOB_NAME_DY: f32 = 12.0;

/// Knob for any parameter: drag up/down (Shift = fine), wheel, double-click = default.
/// Stepped parameters (modes, sync values) also step with a click.
pub fn knob<P: Param>(ui: &mut Ui, setter: &ParamSetter, p: &P, label: &str, enabled: bool, d: f32, mode: KnobLabel) -> Response {
    knob_with(ui, setter, p, label, enabled, d, mode, None)
}

/// [`knob`] with its own value text, made from the plain value ("+12", "Aus").
#[allow(clippy::too_many_arguments)]
pub fn knob_with<P: Param>(
    ui: &mut Ui,
    setter: &ParamSetter,
    p: &P,
    label: &str,
    enabled: bool,
    d: f32,
    mode: KnobLabel,
    text: Option<&dyn Fn(P::Plain) -> String>,
) -> Response {
    let label_h = if mode == KnobLabel::Always { 31.0 } else { 16.0 };
    let w = (d + 26.0).min(ui.available_width().max(d + 4.0));
    let (rect, resp) = ui.allocate_exact_size(vec2(w, d + 5.0 + label_h), Sense::click_and_drag());
    let id = resp.id;
    let steps = p.step_count();
    // stepped knobs also react to a click; continuous ones are dragged up and down
    let resp = resp.on_hover_and_drag_cursor(if steps.is_some() { egui::CursorIcon::PointingHand } else { egui::CursorIcon::ResizeVertical });
    let norm = p.unmodulated_normalized_value();
    if resp.drag_started() {
        setter.begin_set_parameter(p);
        ui.data_mut(|m| m.insert_temp(id, norm));
    }
    if resp.dragged() {
        let fine = ui.input(|i| i.modifiers.shift);
        let scale = match steps {
            Some(n) => 1.0 / (n.max(1) as f32 * 14.0),
            None if fine => 0.0012,
            None => 0.0055,
        };
        let acc: f32 = ui.data(|m| m.get_temp(id)).unwrap_or(norm);
        let acc = (acc - resp.drag_delta().y * scale).clamp(0.0, 1.0);
        ui.data_mut(|m| m.insert_temp(id, acc));
        setter.set_parameter_normalized(p, acc);
    }
    if resp.drag_stopped() {
        setter.end_set_parameter(p);
    }
    let set_step = |step: usize, n: usize| {
        setter.begin_set_parameter(p);
        setter.set_parameter_normalized(p, step as f32 / n as f32);
        setter.end_set_parameter(p);
    };
    match steps {
        // every click steps, also the second one of a fast series (no double-click action here)
        Some(n) if n > 0 && resp.clicked() => {
            let cur = (norm * n as f32).round() as usize;
            set_step((cur + 1) % (n + 1), n);
        }
        Some(n) if n > 0 && resp.hovered() => {
            // wheel: one step per notch, collected so touchpads don't race through the list
            let (scroll, _) = wheel(ui);
            if scroll.abs() > 0.1 {
                let key = id.with("wheel");
                let acc = ui.data(|m| m.get_temp::<f32>(key)).unwrap_or(0.0) + scroll;
                let cur = (norm * n as f32).round() as i32;
                let (acc, next) = if acc >= 40.0 {
                    (0.0, (cur + 1).min(n as i32))
                } else if acc <= -40.0 {
                    (0.0, (cur - 1).max(0))
                } else {
                    (acc, cur)
                };
                ui.data_mut(|m| m.insert_temp(key, acc));
                if next != cur {
                    set_step(next as usize, n);
                }
            }
        }
        None if resp.double_clicked() => {
            set_param(setter, p, p.default_plain_value());
        }
        None if resp.hovered() => {
            let (scroll, fine) = wheel(ui);
            if scroll.abs() > 0.1 {
                setter.begin_set_parameter(p);
                setter.set_parameter_normalized(p, (norm + scroll * if fine { 0.0003 } else { 0.0015 }).clamp(0.0, 1.0));
                setter.end_set_parameter(p);
            }
        }
        _ => {}
    }

    let painter = ui.painter_at(rect.expand(6.0));
    let c = pos2(rect.center().x, rect.top() + d * 0.5);
    let norm = p.unmodulated_normalized_value();
    rubber(&painter, c, d * 0.5, norm, enabled);
    let touched = resp.hovered() || resp.dragged();
    // formatted only when shown (most knobs show their name)
    let value = || match text {
        Some(f) => f(p.preview_plain(norm)),
        None => de_decimal(&p.normalized_value_to_string(norm, true)),
    };
    let y = rect.top() + d + KNOB_NAME_DY;
    let name_col = if enabled { TEXT_DIM } else { with_alpha(TEXT_DIM, OFF_LABEL) };
    match mode {
        KnobLabel::Hover if touched => {
            // "1/4 punktiert" is wider than a module
            let v = value();
            let font = fit_font(&painter, &v, bold(12.0), rect.width() + 2.0);
            painter.text(pos2(c.x, y), Align2::CENTER_CENTER, v, font, CANDY_LIGHT);
        }
        KnobLabel::Hover => {
            painter.text(pos2(c.x, y), Align2::CENTER_CENTER, label, body(12.0), name_col);
        }
        KnobLabel::Always => {
            painter.text(pos2(c.x, y), Align2::CENTER_CENTER, label, body(12.0), name_col);
            painter.text(pos2(c.x, y + 15.0), Align2::CENTER_CENTER, value(), bold(12.0), if touched { CANDY_LIGHT } else { TEXT });
        }
    }
    resp
}

/// Sets a parameter as one complete gesture, so the host records it.
pub fn set_param<P: Param>(setter: &ParamSetter, p: &P, v: P::Plain) {
    setter.begin_set_parameter(p);
    setter.set_parameter(p, v);
    setter.end_set_parameter(p);
}

/// Wheel movement over a knob, and whether Shift makes it fine (egui turns the wheel sideways
/// while Shift is held).
fn wheel(ui: &Ui) -> (f32, bool) {
    ui.input(|i| {
        let d = i.smooth_scroll_delta;
        if i.modifiers.shift {
            (d.x + d.y, true)
        } else {
            (d.y, false)
        }
    })
}

/// German decimal comma: "5.0 ms" -> "5,0 ms" (only points between two digits).
pub fn de_decimal(s: &str) -> String {
    let b = s.as_bytes();
    s.char_indices()
        .map(|(i, ch)| {
            let digit = |j: Option<usize>| j.and_then(|j| b.get(j)).is_some_and(|c| c.is_ascii_digit());
            if ch == '.' && digit(i.checked_sub(1)) && digit(Some(i + 1)) {
                ','
            } else {
                ch
            }
        })
        .collect()
}

/// Recessed pill with an LED (module on/off, plugin bypass). The caller handles the click.
pub fn led_toggle(ui: &mut Ui, on: bool, size: Vec2) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let base = base_for(ui, rect.center());
    led_pill(ui.painter(), rect, on, base, resp.hovered());
    resp
}

pub fn led_pill(painter: &Painter, rect: Rect, on: bool, base: Color32, hover: bool) {
    let r = rect.height() * 0.5;
    painter.rect_filled(rect, cr(r), over(base, SHADE, 0.45));
    inner_shadow(painter, rect, r, rgb(12, 4, 36), 0.8);
    led(painter, rect.center(), (rect.height() * 0.23).max(3.0), on);
    if hover {
        painter.rect_stroke(rect, cr(r), Stroke::new(1.0, with_alpha(Color32::WHITE, 0.30)), StrokeKind::Inside);
    }
}

/// The same recessed pill with the LED on the left and a short text ("Stack", "+2,5 dB").
pub fn led_text_pill(painter: &Painter, rect: Rect, on: bool, base: Color32, hover: bool, text: &str) {
    let r = rect.height() * 0.5;
    painter.rect_filled(rect, cr(r), over(base, SHADE, 0.45));
    inner_shadow(painter, rect, r, rgb(12, 4, 36), 0.8);
    let lr = (rect.height() * 0.2).max(2.5);
    let c = pos2(rect.left() + r, rect.center().y);
    led(painter, c, lr, on);
    // centred between the LED (with its glow) and the right end
    let (x0, x1) = (c.x + lr * 1.8, rect.right() - r * 0.6);
    let font = fit_font(painter, text, bold(11.0), x1 - x0);
    painter.text(pos2((x0 + x1) * 0.5, rect.center().y), Align2::CENTER_CENTER, text, font, if on { TEXT } else { TEXT_FAINT });
    if hover {
        painter.rect_stroke(rect, cr(r), Stroke::new(1.0, with_alpha(Color32::WHITE, 0.30)), StrokeKind::Inside);
    }
}

/// Candy LED with glow (on) or a dark dot (off).
fn led(painter: &Painter, c: Pos2, lr: f32, on: bool) {
    if on {
        for (k, a) in [(2.4, 0.10), (1.8, 0.18), (1.35, 0.30)] {
            painter.circle_filled(c, lr * k, with_alpha(CANDY, a));
        }
        painter.circle_filled(c, lr, CANDY);
        painter.circle_filled(c + vec2(-lr * 0.3, -lr * 0.3), lr * 0.35, with_alpha(Color32::WHITE, 0.55));
    } else {
        painter.circle_filled(c, lr, LED_OFF);
    }
}

/// On/off LED pill bound to a parameter.
pub fn switch(ui: &mut Ui, setter: &ParamSetter, p: &BoolParam, size: Vec2) -> Response {
    let on = p.value();
    let resp = led_toggle(ui, on, size);
    if resp.clicked() {
        set_param(setter, p, !on);
    }
    resp
}

/// Six-LED gain-reduction ladder (orange, the last two red).
pub fn gr_leds(painter: &Painter, rect: Rect, gr_db: f32, base: Color32) {
    let lit = ((-gr_db / 12.0).clamp(0.0, 1.0) * 6.0).round() as usize;
    let w = (rect.width() - 10.0) / 6.0;
    for i in 0..6 {
        let r = Rect::from_min_size(pos2(rect.left() + i as f32 * (w + 2.0), rect.top()), vec2(w, rect.height()));
        let col = if i < lit {
            if i < 4 {
                CANDY
            } else {
                LED_RED
            }
        } else {
            over(base, SHADE, 0.5)
        };
        painter.rect_filled(r, cr(1.0), col);
    }
}

/// Vertical LCD level meter (peak, −60…0 dBFS), segments filled from the bottom.
pub fn lcd_meter(painter: &Painter, rect: Rect, lin: f32) {
    painter.rect_filled(rect, cr(3.0), LCD);
    inner_shadow(painter, rect, 3.0, rgb(30, 40, 20), 0.6);
    let db = 20.0 * lin.max(1e-6).log10();
    let amt = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
    let inner = rect.shrink2(vec2(2.0, 3.0));
    let seg = 6.0;
    let n = (inner.height() / seg).floor() as usize;
    let lit = (amt * n as f32).round() as usize;
    for i in 0..lit {
        let y1 = inner.bottom() - i as f32 * seg;
        painter.rect_filled(Rect::from_min_max(pos2(inner.left(), y1 - 4.0), pos2(inner.right(), y1)), cr(0.5), LCD_INK);
    }
}

/// Column header inside the preset menu.
pub fn menu_header(ui: &mut Ui, title: &str) {
    ui.horizontal(|ui| {
        // in line with the text of the entries below
        ui.add_space(ui.spacing().button_padding.x);
        ui.label(egui::RichText::new(title).font(bold(12.0)).color(TEXT_FAINT));
    });
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 5.0), Sense::hover());
    ui.painter().hline(r.x_range(), r.center().y, Stroke::new(1.0, with_alpha(Color32::WHITE, 0.18)));
}

pub fn apply_visuals(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = SHELL_B;
    v.window_fill = WINDOW;
    v.window_stroke = Stroke::new(1.0, with_alpha(Color32::WHITE, 0.22));
    v.window_corner_radius = CornerRadius::same(14);
    v.window_shadow = Shadow { offset: [0, 6], blur: 20, spread: 0, color: with_alpha(rgb(12, 4, 36), 0.55) };
    v.popup_shadow = Shadow { offset: [0, 4], blur: 12, spread: 0, color: with_alpha(rgb(12, 4, 36), 0.5) };
    v.menu_corner_radius = CornerRadius::same(10);
    v.extreme_bg_color = rgb(0x2B, 0x1A, 0x63);
    v.faint_bg_color = rgb(0x3D, 0x27, 0x85);
    v.selection.bg_fill = CANDY;
    v.selection.stroke = Stroke::new(1.0, rgb(0x2A, 0x14, 0x05));
    v.hyperlink_color = CANDY_LIGHT;
    v.text_cursor.stroke = Stroke::new(2.0, CANDY);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = WINDOW;
    w.noninteractive.weak_bg_fill = WINDOW;
    w.noninteractive.bg_stroke = Stroke::new(1.0, with_alpha(Color32::WHITE, 0.14));
    w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    w.inactive.weak_bg_fill = rgb(0x3B, 0x27, 0x80);
    w.inactive.bg_fill = rgb(0x3B, 0x27, 0x80);
    w.inactive.bg_stroke = Stroke::new(1.0, with_alpha(Color32::WHITE, 0.12));
    w.inactive.fg_stroke = Stroke::new(1.0, TEXT_DIM);
    w.hovered.weak_bg_fill = rgb(0x55, 0x3B, 0xA8);
    w.hovered.bg_fill = rgb(0x55, 0x3B, 0xA8);
    w.hovered.bg_stroke = Stroke::new(1.0, with_alpha(Color32::WHITE, 0.32));
    w.hovered.fg_stroke = Stroke::new(1.5, TEXT);
    w.active.weak_bg_fill = rgb(0x66, 0x4B, 0xBE);
    w.active.bg_fill = rgb(0x66, 0x4B, 0xBE);
    w.active.bg_stroke = Stroke::new(1.0, CANDY);
    w.active.fg_stroke = Stroke::new(1.5, TEXT);
    w.open.weak_bg_fill = rgb(0x55, 0x3B, 0xA8);
    w.open.bg_fill = rgb(0x55, 0x3B, 0xA8);
    w.open.bg_stroke = Stroke::new(1.0, with_alpha(Color32::WHITE, 0.32));
    for wv in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        wv.corner_radius = CornerRadius::same(8);
    }
    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 6.0);
        s.spacing.button_padding = vec2(12.0, 6.0);
        // always visible: egui's default shows them under the mouse only, and a list that happens
        // to end between two lines (help, presets) looked complete
        s.spacing.scroll = egui::style::ScrollStyle { foreground_color: true, dormant_background_opacity: 0.0, dormant_handle_opacity: 0.35, ..egui::style::ScrollStyle::thin() };
        s.text_styles.insert(egui::TextStyle::Body, body(13.5));
        s.text_styles.insert(egui::TextStyle::Button, body(13.5));
        s.text_styles.insert(egui::TextStyle::Heading, bold(18.0));
        s.text_styles.insert(egui::TextStyle::Small, body(11.5));
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn decimal_comma_only_between_digits() {
        assert_eq!(super::de_decimal("5.0 ms"), "5,0 ms");
        assert_eq!(super::de_decimal("-3.5 dB"), "-3,5 dB");
        assert_eq!(super::de_decimal("1/8D"), "1/8D");
        assert_eq!(super::de_decimal("Liste..."), "Liste...");
    }
}
