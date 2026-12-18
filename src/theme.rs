//! Sistema visual do Peter Mail (do design "Peter Mail · tema claro / escuro"):
//! paleta creme/quase-preto com laranja, serifada para títulos e leitura,
//! sans para a interface e mono para metadados e atalhos.

use eframe::egui::{
    self, text::LayoutJob, text::TextWrapping, viewport::ResizeDirection, Align2, Color32, CursorIcon, FontData,
    FontDefinitions, FontFamily, FontId, Galley, Id, Rect, Response, RichText, Sense, Stroke, TextFormat, TextStyle,
    Ui, Vec2, ViewportCommand,
};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
pub struct Pal {
    pub dark: bool,
    pub ink: Color32,
    pub ink2: Color32,
    pub rule: Color32,
    pub muted: Color32,
    pub border: Color32,
    pub bg: Color32,
    pub acc: Color32,
    pub raised: Color32,
    pub sel: Color32,
    pub danger: Color32,
    pub border2: Color32,
    pub ok: Color32,
    pub panel: Color32,
    pub body: Color32,
    pub search: Color32,
    pub sel_msg: Color32,
    pub kbd_t: Color32,
    pub kbd_b: Color32,
    pub field: Color32,
    pub placeholder: Color32,
}

const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

pub const CLARO: Pal = Pal {
    dark: false,
    ink: hex(0x1C1B18),
    ink2: hex(0x4A4740),
    rule: hex(0xDDD7CA),
    muted: hex(0x6E6A60),
    border: hex(0xCFC8B8),
    bg: hex(0xF4F1EA),
    acc: hex(0xB83A0B),
    raised: hex(0xFBF9F4),
    sel: hex(0xE6E0D3),
    danger: hex(0xA8340A),
    border2: hex(0xD2CBBC),
    ok: hex(0x2F5D50),
    panel: hex(0xEFEBE2),
    body: hex(0x2A2824),
    search: hex(0xF8F6F0),
    sel_msg: hex(0xE4DDCE),
    kbd_t: hex(0xD8D3C7),
    kbd_b: hex(0x55524A),
    field: hex(0xFFFFFF),
    placeholder: hex(0x857F73),
};

pub const ESCURO: Pal = Pal {
    dark: true,
    ink: hex(0xECE7DC),
    ink2: hex(0xB3AC9E),
    rule: hex(0x2E2B25),
    muted: hex(0x948D7F),
    border: hex(0x46413A),
    bg: hex(0x161512),
    acc: hex(0xC44A16),
    raised: hex(0x1D1C18),
    sel: hex(0x2C2924),
    danger: hex(0xF08A63),
    border2: hex(0x46413A),
    ok: hex(0x7DBFA6),
    panel: hex(0x1A1915),
    body: hex(0xD9D3C6),
    search: hex(0x121110),
    sel_msg: hex(0x302C25),
    kbd_t: hex(0x4A4740),
    kbd_b: hex(0x9E978A),
    field: hex(0x121110),
    placeholder: hex(0x857F73),
};

impl Pal {
    /// Cor de identificação de cada conta (quadradinho na barra lateral).
    pub fn account_color(&self, i: usize) -> Color32 {
        let extra = if self.dark {
            [self.ok, self.acc, hex(0x8FA9D6), hex(0xC6A0D8), hex(0xD8B86A)]
        } else {
            [self.ok, self.acc, hex(0x34558B), hex(0x6E3F7E), hex(0x8A6A14)]
        };
        extra[i % extra.len()]
    }
}

// ---------------------------------------------------------------------------
// Fontes

pub fn sans(size: f32) -> FontId {
    FontId::proportional(size)
}
pub fn semi(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semi".into()))
}
pub fn serif(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("serif".into()))
}
pub fn serif_it(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("serif_it".into()))
}
pub fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}
pub fn icon(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icons".into()))
}

pub const ICON_CLIP: &str = "\u{E723}";
pub const ICON_SEARCH: &str = "\u{E721}";

fn font_dirs() -> Vec<std::path::PathBuf> {
    let mut v = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            v.push(d.join("fonts"));
        }
    }
    v.push(std::path::PathBuf::from("assets/fonts"));
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        v.push(std::path::PathBuf::from(local).join("Microsoft\\Windows\\Fonts"));
    }
    v.push(std::path::PathBuf::from("C:\\Windows\\Fonts"));
    v
}

/// Fontes do design embutidas no executável (SIL Open Font License, via Fontsource).
fn embedded(name: &str) -> Option<&'static [u8]> {
    Some(match name {
        "InstrumentSans-Regular.ttf" => include_bytes!("../assets/fonts/InstrumentSans-Regular.ttf"),
        "InstrumentSans-SemiBold.ttf" => include_bytes!("../assets/fonts/InstrumentSans-SemiBold.ttf"),
        "Newsreader-Regular.ttf" => include_bytes!("../assets/fonts/Newsreader-Regular.ttf"),
        "Newsreader-Italic.ttf" => include_bytes!("../assets/fonts/Newsreader-Italic.ttf"),
        "JetBrainsMono-Regular.ttf" => include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"),
        _ => return None,
    })
}

fn find_font(names: &[&str]) -> Option<Vec<u8>> {
    for n in names {
        if let Some(b) = embedded(n) {
            return Some(b.to_vec());
        }
    }
    let dirs = font_dirs();
    for n in names {
        for d in &dirs {
            if let Ok(b) = std::fs::read(d.join(n)) {
                return Some(b);
            }
        }
    }
    None
}

/// Usa as fontes do design (Instrument Sans, Newsreader, JetBrains Mono) se estiverem
/// instaladas ou numa pasta `fonts/` ao lado do executável; senão, os substitutos que o
/// próprio design indica (sans do sistema, Georgia, monoespaçada).
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let defaults = fonts.families[&FontFamily::Proportional].clone();
    let mut add = |key: &str, names: &[&str]| -> Option<String> {
        let b = find_font(names)?;
        fonts.font_data.insert(key.into(), FontData::from_owned(b));
        Some(key.to_string())
    };
    let sans = add("sans", &["InstrumentSans-Regular.ttf", "segoeui.ttf"]);
    let semi = add("semi", &["InstrumentSans-SemiBold.ttf", "InstrumentSans-Medium.ttf", "seguisb.ttf", "segoeuib.ttf"]);
    let serif = add("serif", &["Newsreader-Regular.ttf", "Newsreader_14pt-Regular.ttf", "georgia.ttf"]);
    let serif_it = add("serif_it", &["Newsreader-Italic.ttf", "Newsreader_14pt-Italic.ttf", "georgiai.ttf"]);
    let mono = add("mono", &["JetBrainsMono-Regular.ttf", "consola.ttf"]);
    let icons = add("icons", &["SegoeIcons.ttf", "segmdl2.ttf"]);
    let sym = add("sym", &["seguisym.ttf"]);

    let chain = |first: &Option<String>| -> Vec<String> {
        let mut v: Vec<String> = first.iter().cloned().collect();
        v.extend(defaults.iter().cloned());
        v.extend(sym.iter().cloned());
        v
    };
    let sans_chain = chain(&sans);
    fonts.families.insert(FontFamily::Proportional, sans_chain.clone());
    fonts.families.insert(FontFamily::Name("semi".into()), {
        let mut v = chain(&semi);
        if semi.is_none() {
            v = sans_chain.clone();
        }
        v
    });
    fonts.families.insert(FontFamily::Name("serif".into()), if serif.is_some() { chain(&serif) } else { sans_chain.clone() });
    fonts.families.insert(
        FontFamily::Name("serif_it".into()),
        if serif_it.is_some() { chain(&serif_it) } else { chain(&serif) },
    );
    let mut mono_chain: Vec<String> = mono.iter().cloned().collect();
    mono_chain.extend(fonts.families[&FontFamily::Monospace].iter().cloned());
    fonts.families.insert(FontFamily::Monospace, mono_chain);
    fonts.families.insert(FontFamily::Name("icons".into()), chain(&icons));
    ctx.set_fonts(fonts);
}

// ---------------------------------------------------------------------------
// Visuals

pub fn apply(ctx: &egui::Context, p: &Pal) {
    let theme = if p.dark { egui::Theme::Dark } else { egui::Theme::Light };
    ctx.set_theme(theme);
    ctx.style_mut_of(theme, |s| {
        let mut v = if p.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
        v.panel_fill = p.bg;
        v.window_fill = p.raised;
        v.window_stroke = Stroke::new(1.0, p.border);
        v.window_rounding = 4.0.into();
        v.menu_rounding = 4.0.into();
        v.window_shadow = egui::epaint::Shadow { offset: Vec2::new(0.0, 6.0), blur: 18.0, spread: 0.0, color: Color32::from_black_alpha(if p.dark { 90 } else { 30 }) };
        v.popup_shadow = v.window_shadow;
        v.extreme_bg_color = p.field;
        v.faint_bg_color = p.panel;
        v.code_bg_color = p.panel;
        v.hyperlink_color = p.acc;
        v.selection.bg_fill = p.acc.gamma_multiply(0.35);
        v.selection.stroke = Stroke::new(1.0, p.ink);
        v.text_cursor.stroke = Stroke::new(1.5, p.ink);
        v.override_text_color = None;
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = p.bg;
        w.noninteractive.weak_bg_fill = p.bg;
        w.noninteractive.bg_stroke = Stroke::new(1.0, p.rule);
        w.noninteractive.fg_stroke = Stroke::new(1.0, p.ink);
        w.noninteractive.rounding = 3.0.into();
        for (st, fill) in [(&mut w.inactive, Color32::TRANSPARENT), (&mut w.hovered, p.sel), (&mut w.active, p.sel_msg), (&mut w.open, p.sel)] {
            st.bg_fill = p.field;
            st.weak_bg_fill = fill;
            st.bg_stroke = Stroke::new(1.0, p.border);
            st.fg_stroke = Stroke::new(1.0, p.ink);
            st.rounding = 3.0.into();
            st.expansion = 0.0;
        }
        w.hovered.bg_stroke = Stroke::new(1.0, p.muted);
        w.active.bg_stroke = Stroke::new(1.0, p.ink);
        s.visuals = v;
        s.spacing.item_spacing = Vec2::new(8.0, 6.0);
        s.spacing.button_padding = Vec2::new(12.0, 6.0);
        s.spacing.interact_size.y = 30.0;
        s.spacing.scroll.bar_width = 6.0;
        s.spacing.scroll.floating = true;
        s.text_styles.insert(TextStyle::Body, sans(14.0));
        s.text_styles.insert(TextStyle::Button, sans(14.0));
        s.text_styles.insert(TextStyle::Heading, serif(26.0));
        s.text_styles.insert(TextStyle::Small, sans(12.0));
        s.text_styles.insert(TextStyle::Monospace, mono(12.0));
    });
}

// ---------------------------------------------------------------------------
// Helpers de desenho

pub fn galley(ui: &Ui, text: &str, font: FontId, color: Color32, max_w: f32) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(text.to_owned(), TextFormat { font_id: font, color, ..Default::default() });
    job.wrap = TextWrapping::truncate_at_width(max_w.max(4.0));
    ui.fonts(|f| f.layout_job(job))
}

pub fn text(font: FontId, s: impl Into<String>, color: Color32) -> RichText {
    RichText::new(s.into()).font(font).color(color)
}

/// Botão "fantasma" da barra de ações: rótulo + atalho em mono.
pub fn action_button(ui: &mut Ui, p: &Pal, label: &str, key: &str, color: Color32, enabled: bool) -> Response {
    let lg = galley(ui, label, semi(13.0), color, 400.0);
    let kg = galley(ui, key, mono(11.0), p.muted, 100.0);
    let w = 10.0 + lg.size().x + if key.is_empty() { 0.0 } else { 8.0 + kg.size().x } + 10.0;
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 34.0), sense);
    let painter = ui.painter();
    if enabled && resp.hovered() {
        painter.rect_filled(rect, 3.0, p.sel);
    }
    let alpha = if enabled { 1.0 } else { 0.4 };
    let cy = rect.center().y;
    let x = rect.left() + 10.0;
    let lw = lg.size().x;
    painter.galley(egui::pos2(x, cy - lg.size().y / 2.0), lg, color.gamma_multiply(alpha));
    if !key.is_empty() {
        painter.galley(egui::pos2(x + lw + 8.0, cy - kg.size().y / 2.0), kg, p.muted.gamma_multiply(alpha));
    }
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// Botão sólido (ex.: "Enviar" laranja, "Escrever" escuro).
pub fn solid_button(ui: &mut Ui, label: &str, hint: &str, bg: Color32, fg: Color32, hint_fg: Color32, h: f32, enabled: bool) -> Response {
    let lg = galley(ui, label, semi(14.0), fg, 400.0);
    let hg = galley(ui, hint, mono(11.0), hint_fg, 200.0);
    let w = 18.0 + lg.size().x + if hint.is_empty() { 0.0 } else { 12.0 + hg.size().x } + 18.0;
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), sense);
    let fill = if !enabled { bg.gamma_multiply(0.5) } else if resp.hovered() { bg.gamma_multiply(0.88) } else { bg };
    let painter = ui.painter();
    painter.rect_filled(rect, 3.0, fill);
    let cy = rect.center().y;
    let lw = lg.size().x;
    painter.galley(egui::pos2(rect.left() + 18.0, cy - lg.size().y / 2.0), lg, fg);
    if !hint.is_empty() {
        painter.galley(egui::pos2(rect.left() + 18.0 + lw + 12.0, cy - hg.size().y / 2.0), hg, hint_fg);
    }
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

pub fn outline_button(ui: &mut Ui, p: &Pal, label: &str, color: Color32, h: f32) -> Response {
    let g = galley(ui, label, sans(13.5), color, 400.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(g.size().x + 26.0, h), Sense::click());
    let painter = ui.painter();
    if resp.hovered() {
        painter.rect_filled(rect, 3.0, p.sel);
    }
    painter.rect_stroke(rect.shrink(0.5), 3.0, Stroke::new(1.0, p.border));
    painter.galley(egui::pos2(rect.left() + 13.0, rect.center().y - g.size().y / 2.0), g, color);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

pub fn link_button(ui: &mut Ui, label: &str, font: FontId, color: Color32, hover: Color32) -> Response {
    let g = galley(ui, label, font, color, 400.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(g.size().x + 4.0, g.size().y.max(24.0)), Sense::click());
    let c = if resp.hovered() { hover } else { color };
    ui.painter().galley(egui::pos2(rect.left(), rect.center().y - g.size().y / 2.0), g, c);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Campo de texto com moldura no estilo do design.
pub fn field(ui: &mut Ui, p: &Pal, value: &mut String, hint: &str, password: bool, width: f32, mono_font: bool) -> Response {
    let font = if mono_font { mono(13.0) } else { sans(14.0) };
    let inner = egui::Frame::none()
        .fill(p.field)
        .stroke(Stroke::new(1.0, p.border))
        .rounding(3.0)
        .inner_margin(egui::Margin::symmetric(10.0, 9.0))
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::singleline(value)
                    .frame(false)
                    .password(password)
                    .font(font)
                    .text_color(p.ink)
                    .hint_text(RichText::new(hint).color(p.placeholder))
                    .desired_width(width - 20.0)
                    .margin(Vec2::ZERO),
            )
        });
    if inner.inner.has_focus() {
        ui.painter().rect_stroke(inner.response.rect, 3.0, Stroke::new(1.0, p.ink2));
    }
    inner.inner
}

/// Rótulo pequeno acima de um campo.
pub fn field_label(ui: &mut Ui, p: &Pal, label: &str) {
    ui.label(text(sans(13.0), label, p.ink2));
}

/// Interruptor LIGADO/DESLIG. do design.
pub fn toggle(ui: &mut Ui, p: &Pal, on: &mut bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(100.0, 32.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
    }
    let painter = ui.painter();
    let word = if *on { "LIGADO" } else { "DESLIG." };
    let track = Rect::from_min_size(egui::pos2(rect.right() - 40.0, rect.center().y - 11.0), Vec2::new(40.0, 22.0));
    painter.text(egui::pos2(track.left() - 8.0, rect.center().y), Align2::RIGHT_CENTER, word, mono(11.0), p.ink2);
    painter.rect_filled(track, 3.0, if *on { p.ink } else { p.border });
    let knob_x = if *on { track.right() - 20.0 } else { track.left() + 2.0 };
    painter.rect_filled(Rect::from_min_size(egui::pos2(knob_x, track.top() + 2.0), Vec2::splat(18.0)), 2.0, p.raised);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Linha horizontal de 1px na posição atual.
pub fn hrule(ui: &mut Ui, color: Color32) {
    let r = ui.available_rect_before_wrap();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(r.width(), 1.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.0, color));
}

// ---------------------------------------------------------------------------
// Janela sem moldura: barra de título própria + redimensionamento pelas bordas

pub enum TitleAction {
    None,
    Close,
}

pub fn title_bar(ctx: &egui::Context, p: &Pal, id: &str, title: &str, fill: Color32, show_maximize: bool) -> TitleAction {
    let mut out = TitleAction::None;
    egui::TopBottomPanel::top(Id::new(("titlebar", id)))
        .exact_height(34.0)
        .frame(egui::Frame::none().fill(fill).stroke(Stroke::new(1.0, p.rule)))
        .show_separator_line(false)
        .show(ctx, |ui| {
            let rect = ui.max_rect();
            let painter = ui.painter();
            painter.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, p.rule));
            let btn_w = 46.0;
            let n = if show_maximize { 3.0 } else { 2.0 };
            let drag_rect = Rect::from_min_max(rect.min, egui::pos2(rect.right() - btn_w * n, rect.bottom()));
            let drag = ui.interact(drag_rect, Id::new(("drag", id)), Sense::click_and_drag());
            let g = galley(ui, title, sans(12.0), p.ink2, drag_rect.width() - 20.0);
            ui.painter().galley(egui::pos2(rect.left() + 14.0, rect.center().y - g.size().y / 2.0), g, p.ink2);
            let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
            if drag.drag_started() {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
            if drag.double_clicked() && show_maximize {
                ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
            }

            let mut x = rect.right() - btn_w * n;
            let mut button = |kind: u8| -> bool {
                let r = Rect::from_min_size(egui::pos2(x, rect.top()), Vec2::new(btn_w, 33.0));
                x += btn_w;
                let resp = ui.interact(r, Id::new(("wbtn", id, kind)), Sense::click());
                let painter = ui.painter();
                if resp.hovered() {
                    painter.rect_filled(r, 0.0, if kind == 2 { hex(0xC42B1C) } else { p.sel });
                }
                let c = if resp.hovered() && kind == 2 { Color32::WHITE } else { p.ink };
                let s = Stroke::new(1.0, c);
                let ctr = r.center();
                match kind {
                    0 => {
                        painter.hline(ctr.x - 5.0..=ctr.x + 5.0, ctr.y, s);
                    }
                    1 => {
                        if maximized {
                            painter.rect_stroke(Rect::from_center_size(ctr + Vec2::new(-1.0, 1.0), Vec2::splat(8.0)), 0.0, s);
                            painter.line_segment([ctr + Vec2::new(-3.0, -5.0), ctr + Vec2::new(5.0, -5.0)], s);
                            painter.line_segment([ctr + Vec2::new(5.0, -5.0), ctr + Vec2::new(5.0, 3.0)], s);
                        } else {
                            painter.rect_stroke(Rect::from_center_size(ctr, Vec2::splat(9.0)), 0.0, s);
                        }
                    }
                    _ => {
                        painter.line_segment([ctr + Vec2::new(-5.0, -5.0), ctr + Vec2::new(5.0, 5.0)], s);
                        painter.line_segment([ctr + Vec2::new(5.0, -5.0), ctr + Vec2::new(-5.0, 5.0)], s);
                    }
                }
                resp.clicked()
            };
            if button(0) {
                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
            }
            if show_maximize && button(1) {
                ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
            }
            if button(2) {
                out = TitleAction::Close;
            }
        });
    out
}

/// Bordas de redimensionamento para a janela sem moldura.
pub fn resize_edges(ctx: &egui::Context) {
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else { return };
    let r = ctx.screen_rect();
    let m = 5.0;
    let (l, rt, t, b) = (pos.x <= r.left() + m, pos.x >= r.right() - m, pos.y <= r.top() + m, pos.y >= r.bottom() - m);
    let dir = match (l, rt, t, b) {
        (true, _, true, _) => Some((ResizeDirection::NorthWest, CursorIcon::ResizeNwSe)),
        (_, true, true, _) => Some((ResizeDirection::NorthEast, CursorIcon::ResizeNeSw)),
        (true, _, _, true) => Some((ResizeDirection::SouthWest, CursorIcon::ResizeNeSw)),
        (_, true, _, true) => Some((ResizeDirection::SouthEast, CursorIcon::ResizeNwSe)),
        (true, ..) => Some((ResizeDirection::West, CursorIcon::ResizeHorizontal)),
        (_, true, ..) => Some((ResizeDirection::East, CursorIcon::ResizeHorizontal)),
        (_, _, true, _) => Some((ResizeDirection::North, CursorIcon::ResizeVertical)),
        (_, _, _, true) => Some((ResizeDirection::South, CursorIcon::ResizeVertical)),
        _ => None,
    };
    if let Some((d, cursor)) = dir {
        ctx.set_cursor_icon(cursor);
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(d));
        }
    }
}

/// Contorno de 1px em volta da janela sem moldura.
pub fn window_outline(ctx: &egui::Context, p: &Pal) {
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::new("window_outline")));
    painter.rect_stroke(ctx.screen_rect().shrink(0.5), 0.0, Stroke::new(1.0, if p.dark { p.border } else { p.border2 }));
}
