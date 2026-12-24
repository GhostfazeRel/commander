//! The matte graphite look: flat dark panels, hairlines, big thin readouts and one mint accent.

use eframe::egui::{self, *};
use std::sync::Arc;

pub const BG: Color32 = Color32::from_rgb(0x0a, 0x0b, 0x0d);
pub const PANEL: Color32 = Color32::from_rgb(0x11, 0x12, 0x15);
pub const RAISE: Color32 = Color32::from_rgb(0x17, 0x18, 0x1c);
pub const LINE: Color32 = Color32::from_rgb(0x21, 0x23, 0x28);
pub const LINE2: Color32 = Color32::from_rgb(0x2e, 0x31, 0x37);
pub const TEXT: Color32 = Color32::from_rgb(0xec, 0xed, 0xef);
pub const DIM: Color32 = Color32::from_rgb(0x8b, 0x90, 0x99);
pub const MUTE: Color32 = Color32::from_rgb(0x57, 0x5b, 0x63);
pub const MINT: Color32 = Color32::from_rgb(0x8f, 0xd9, 0xc4);
pub const SKY: Color32 = Color32::from_rgb(0x7f, 0xb4, 0xd9);
pub const BAD: Color32 = Color32::from_rgb(0xe0, 0x7a, 0x7a);
pub const WARN: Color32 = Color32::from_rgb(0xd9, 0xb4, 0x6f);
const INK: Color32 = Color32::from_rgb(0x0a, 0x14, 0x11);

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

pub fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}

fn display(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("display".into()))
}

pub fn apply(ctx: &Context) {
    // The default fonts stay behind ours, for letters that ours don't have.
    let mut fonts = FontDefinitions::default();
    let geist: &'static [u8] = include_bytes!("../assets/Geist.ttf");
    let geist_mono: &'static [u8] = include_bytes!("../assets/GeistMono.ttf");
    let inter: &'static [u8] = include_bytes!("../assets/InterDisplay-Light.ttf");
    let rest = fonts.families[&FontFamily::Proportional].clone();
    for (name, family, data, weight) in [
        ("geist", FontFamily::Proportional, geist, 400.0),
        ("geist-mono", FontFamily::Monospace, geist_mono, 400.0),
        ("geist-bold", FontFamily::Name("bold".into()), geist, 600.0),
        ("mono-bold", FontFamily::Name("label".into()), geist_mono, 600.0),
        ("inter-light", FontFamily::Name("display".into()), inter, 300.0),
    ] {
        let mut data = FontData::from_static(data);
        data.tweak.coords.push(b"wght", weight);
        fonts.font_data.insert(name.into(), Arc::new(data));
        fonts.families.entry(family).or_insert_with(|| rest.clone()).insert(0, name.into());
    }
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    ctx.global_style_mut(|s| {
        for (style, font) in [
            (TextStyle::Body, FontId::proportional(14.0)),
            (TextStyle::Button, FontId::proportional(13.0)),
            (TextStyle::Small, FontId::proportional(12.0)),
            (TextStyle::Monospace, mono(12.0)),
            (TextStyle::Heading, bold(16.0)),
        ] {
            s.text_styles.insert(style, font);
        }
        s.spacing.item_spacing = vec2(10.0, 8.0);
        s.spacing.button_padding = vec2(16.0, 9.0);
        s.spacing.interact_size = vec2(20.0, 20.0);
        s.spacing.combo_width = 60.0;
        s.spacing.menu_margin = Margin::same(6);
        s.spacing.window_margin = Margin::same(28);
        s.spacing.scroll = style::ScrollStyle::thin();
        let v = &mut s.visuals;
        v.panel_fill = BG;
        v.window_fill = PANEL;
        v.window_stroke = Stroke::new(1.0, LINE2);
        v.extreme_bg_color = BG;
        v.text_edit_bg_color = Some(BG);
        v.faint_bg_color = RAISE;
        v.hyperlink_color = SKY;
        v.warn_fg_color = WARN;
        v.error_fg_color = BAD;
        v.weak_text_color = Some(DIM);
        v.disabled_alpha = 0.35;
        (v.window_shadow, v.popup_shadow) = (Shadow::NONE, Shadow::NONE);
        (v.window_corner_radius, v.menu_corner_radius) = (CornerRadius::same(6), CornerRadius::same(4));
        v.selection.bg_fill = MINT.gamma_multiply(0.25);
        v.selection.stroke = Stroke::new(1.0, MINT);
        let w = &mut v.widgets;
        for (one, fill, line, text) in [
            (&mut w.noninteractive, PANEL, LINE, TEXT),
            (&mut w.inactive, Color32::TRANSPARENT, LINE2, TEXT),
            (&mut w.hovered, RAISE, Color32::from_rgb(0x44, 0x48, 0x50), TEXT),
            (&mut w.active, RAISE, MINT, TEXT), // also has the keyboard focus
            (&mut w.open, RAISE, LINE2, TEXT),
        ] {
            (one.bg_fill, one.weak_bg_fill) = (fill, fill);
            one.bg_stroke = Stroke::new(1.0, line);
            one.fg_stroke = Stroke::new(1.0, text);
            one.corner_radius = CornerRadius::same(4);
            one.expansion = 0.0;
        }
    });
}

/// A panel that fills `rect`.
pub fn panel<R>(ui: &mut Ui, rect: Rect, margin: Vec2, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.painter().rect(rect, 6.0, PANEL, Stroke::new(1.0, LINE), StrokeKind::Inside);
    let inner = rect.shrink2(margin);
    ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
        ui.set_clip_rect(rect.shrink(1.0).intersect(ui.clip_rect()));
        add(ui)
    })
    .inner
}

/// A screen over the window, with its title and a Close button. True when it should close (button, Escape, click beside it).
pub fn screen(ctx: &Context, title: &str, width: f32, add: impl FnOnce(&mut Ui)) -> bool {
    let mut close = false;
    let frame = Frame::new().fill(PANEL).stroke(Stroke::new(1.0, LINE2)).corner_radius(6).inner_margin(28);
    let modal = Modal::new(Id::unique(title)).frame(frame).backdrop_color(Color32::from_black_alpha(170)).show(ctx, |ui| {
        let room = ctx.content_rect().size() - vec2(120.0, 120.0);
        ui.set_width(width.min(room.x));
        ui.set_max_height(room.y); // else egui stops a screen at 400 high
        ui.horizontal(|ui| {
            ui.set_min_height(36.0);
            ui.label(label(title));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| close = ui.add(button("Close")).clicked());
        });
        ui.add_space(8.0);
        // Without the minimum, the screen can't grow when something in it opens.
        ScrollArea::vertical().id_salt(title).max_height(room.y - 44.0).min_scrolled_height(room.y - 44.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
    });
    close || modal.should_close()
}

/// The mint-to-sky line: on top of the header, on changed rows, in progress bars.
pub fn accent_line(painter: &Painter, rect: Rect) {
    let mut mesh = Mesh::default();
    let across = rect.width() > rect.height();
    for (at, color) in [(rect.left_top(), MINT), (rect.right_top(), if across { SKY } else { MINT }), (rect.right_bottom(), SKY), (rect.left_bottom(), if across { MINT } else { SKY })] {
        mesh.colored_vertex(at, color.gamma_multiply(0.85));
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(mesh);
}

/// Small spaced capitals above a section or a readout.
pub fn label(text: &str) -> RichText {
    label_in(text, DIM)
}

pub fn label_in(text: &str, color: Color32) -> RichText {
    RichText::new(text.to_uppercase()).font(FontId::new(10.5, FontFamily::Name("label".into()))).extra_letter_spacing(2.1).color(color)
}

pub fn readout(text: impl Into<String>, color: Color32) -> RichText {
    RichText::new(text).font(display(25.0)).color(color)
}

pub fn dim(text: impl Into<String>) -> RichText {
    RichText::new(text).size(12.5).color(DIM)
}

pub fn button(text: impl Into<String>) -> Button<'static> {
    Button::new(RichText::new(text).size(13.0))
}

/// The one important button of an area.
pub fn main_button(text: impl Into<String>) -> Button<'static> {
    Button::new(RichText::new(text).font(bold(13.0)).color(INK)).fill(MINT).stroke(Stroke::new(1.0, MINT))
}

pub fn danger_button(text: impl Into<String>) -> Button<'static> {
    Button::new(RichText::new(text).size(13.0).color(BAD))
}

/// Something newer or live can be had here.
pub fn mint_button(text: impl Into<String>) -> Button<'static> {
    Button::new(RichText::new(text).size(13.0).color(MINT)).stroke(Stroke::new(1.0, MINT.gamma_multiply(0.33)))
}

pub fn small(text: impl Into<String>, color: Color32) -> Button<'static> {
    Button::new(RichText::new(text).font(mono(12.0)).color(color)).min_size(vec2(0.0, 28.0))
}

pub fn input<'a>(text: &'a mut String, hint: &str) -> TextEdit<'a> {
    TextEdit::singleline(text).hint_text(RichText::new(hint).color(DIM)).margin(Margin::symmetric(12, 9)).font(FontId::proportional(13.0))
}

pub fn switch(ui: &mut Ui, on: &mut bool, name: &str) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(vec2(34.0, 18.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(Role::Switch, ui.is_enabled(), *on, name));
    let how = ui.ctx().animate_bool_with_time(response.id, *on, 0.12);
    let line = if response.has_focus() { MINT } else if *on { MINT.gamma_multiply(0.5) } else { LINE2 };
    ui.painter().rect(rect, 4.0, if *on { MINT.gamma_multiply(0.15) } else { BG }, Stroke::new(1.0, line), StrokeKind::Inside);
    let knob = Rect::from_min_size(rect.min + vec2(3.0 + 16.0 * how, 3.0), vec2(12.0, 12.0));
    ui.painter().rect_filled(knob, 2.0, if *on { MINT } else { MUTE });
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// Levels out the jitter and rounds the corners, but keeps a real drop as deep as it was.
fn smooth(values: &[f64], top: f64) -> Vec<f64> {
    let reach = (values.len() / 50).max(1);
    let near = |v: &[f64], i: usize| (i.saturating_sub(reach), (i + reach + 1).min(v.len()));
    let level: Vec<f64> = (0..values.len())
        .map(|i| {
            let (from, to) = near(values, i);
            let part = &values[from..to];
            let (mean, low) = (part.iter().sum::<f64>() / part.len() as f64, part.iter().copied().fold(f64::MAX, f64::min));
            let both_sides = part[0].min(part[part.len() - 1]);
            if both_sides - low > top * 0.1 { low } else { mean }
        })
        .collect();
    (0..level.len())
        .map(|i| {
            let (from, to) = near(&level, i);
            let weight = |j: usize| (-4.5 * (j as f64 - i as f64).powi(2) / (reach * reach) as f64).exp();
            (from..to).map(|j| level[j] * weight(j)).sum::<f64>() / (from..to).map(weight).sum::<f64>()
        })
        .collect()
}

/// One value over time, `points` being (seconds, value). Returns the point under the mouse.
pub fn chart(ui: &mut Ui, size: Vec2, points: &[(f64, f64)], top: f64, color: Color32, name: &str) -> Option<(f64, f64)> {
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Image, true, name));
    let painter = ui.painter_at(rect.expand(1.0));
    for part in [0.0, 0.5, 1.0] {
        painter.hline(rect.x_range(), rect.top() + rect.height() * part, Stroke::new(1.0, LINE));
    }
    let (first, last) = (points.first()?.0, points.last()?.0);
    let at = |p: &(f64, f64)| {
        let x = (p.0 - first) / (last - first).max(1.0);
        pos2(rect.left() + rect.width() * x as f32, rect.bottom() - rect.height() * (p.1 / top.max(1e-9)).clamp(0.0, 1.0) as f32)
    };
    let values = smooth(&points.iter().map(|p| p.1).collect::<Vec<_>>(), top);
    let line: Vec<Pos2> = points.iter().zip(values).map(|(p, v)| at(&(p.0, v))).collect();
    let mut under = Mesh::default();
    for p in &line {
        under.colored_vertex(*p, color.gamma_multiply(0.10));
        under.colored_vertex(pos2(p.x, rect.bottom()), color.gamma_multiply(0.10));
    }
    for i in 0..(line.len() as u32 - 1) * 2 {
        under.add_triangle(i, i + 1, i + 2);
    }
    painter.add(under);
    painter.line(line.clone(), Stroke::new(1.5, color));
    let mouse = response.hover_pos()?;
    let near = (0..line.len()).min_by(|a, b| (line[*a].x - mouse.x).abs().total_cmp(&(line[*b].x - mouse.x).abs()))?;
    painter.vline(line[near].x, rect.y_range(), Stroke::new(1.0, MUTE));
    painter.circle(line[near], 3.0, color, Stroke::new(1.0, PANEL));
    Some(points[near])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smooth_lines_keep_drops() {
        let mut fps: Vec<f64> = (0..300).map(|i| 58.0 + (i as f64 * 0.7).sin() * 1.6).collect();
        fps[150] = 12.0;
        let line = smooth(&fps, 60.0);
        assert!(line[..130].iter().all(|v| (v - 58.0).abs() < 0.5), "jitter is gone");
        assert!(line[150] < 16.0, "a short drop stays deep: {}", line[150]);
        assert!(line.windows(2).all(|w| (w[0] - w[1]).abs() < 12.0), "no hard corners");
        let steps: Vec<f64> = (0..300).map(|i| f64::from(i / 60)).collect();
        assert!(smooth(&steps, 5.0).windows(2).all(|w| w[0] <= w[1] + 1e-9), "steps up only go up");
        assert_eq!((smooth(&[], 1.0), smooth(&[3.0], 5.0)), (vec![], vec![3.0]));
    }
}
