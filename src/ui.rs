//! Telas do Peter Mail, seguindo o design: caixa de entrada (3 colunas),
//! nova mensagem (janela própria), adicionar conta e configurações.

use crate::account::Security;
use crate::app::{
    full_date, human_size, is_special_role, list_time, Action, MailApp, Row, Screen, Sel, Tab, UpdState, View, MANUAL, PROVIDERS, ROLES,
};
use crate::settings::ThemeChoice;
use crate::store::{Contact, MsgSummary};
use crate::theme::{self, icon, mono, sans, semi, serif, serif_it, text, Pal, TitleAction};
use chrono::{Local, NaiveDate};
use eframe::egui::{
    self, text::LayoutJob, Align, Align2, Color32, CursorIcon, Frame, Id, Key, Layout, Margin, Modifiers, Rect, Response,
    RichText, ScrollArea, Sense, Stroke, TextFormat, Ui, Vec2, ViewportBuilder, ViewportClass, ViewportCommand, ViewportId,
};
use std::time::Duration;

const HDR_H: f32 = 32.0;
const MSG_H: f32 = 78.0;
const SETTINGS_SECTIONS: [&str; 9] = [
    "Contas",
    "Sincronização",
    "Notificações",
    "Leitura",
    "Aparência",
    "Assinatura",
    "Login moderno (OAuth)",
    "Atualizações",
    "Atalhos de teclado",
];
pub const SEC_SHORTCUTS: usize = 8;
const SHORTCUTS: [(&str, &str); 17] = [
    ("C", "Escrever nova mensagem"),
    ("R", "Responder"),
    ("A", "Responder a todos"),
    ("F", "Encaminhar"),
    ("E", "Arquivar"),
    ("U", "Marcar como lida / não lida"),
    ("S", "Favoritar / desfavoritar"),
    ("Ctrl + clique", "Selecionar várias mensagens"),
    ("Shift + clique", "Selecionar um intervalo"),
    ("Ctrl + A", "Selecionar todas"),
    ("Del", "Apagar (vai para a Lixeira)"),
    ("J / ↓", "Próxima mensagem"),
    ("K / ↑", "Mensagem anterior"),
    ("/", "Buscar (Enter busca também no servidor)"),
    ("F5", "Sincronizar agora"),
    ("Ctrl + Enter", "Enviar (resposta rápida ou nova mensagem)"),
    ("Ctrl + S", "Salvar rascunho"),
];

/// Bloco com recuo horizontal (para alinhar com as linhas que têm fundo até a borda).
fn pad<R>(ui: &mut Ui, x: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::none().inner_margin(Margin::symmetric(x, 0.0)).show(ui, add).inner
}

fn nav_row(ui: &mut Ui, p: &Pal, label: &str, count: &str, selected: bool, indent: f32, h: f32, size: f32) -> Response {
    let w = ui.available_width();
    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let painter = ui.painter();
    if selected {
        painter.rect_filled(r, 3.0, p.sel);
    } else if resp.hovered() {
        painter.rect_filled(r, 3.0, p.sel.gamma_multiply(0.55));
    }
    let cy = r.center().y;
    let mut right = r.right() - 10.0;
    if !count.is_empty() {
        let g = theme::galley(ui, count, mono(12.0), p.muted, 80.0);
        right -= g.size().x;
        let gx = right;
        ui.painter().galley(egui::pos2(gx, cy - g.size().y / 2.0), g, p.muted);
        right -= 8.0;
    }
    let font = if selected { semi(size) } else { sans(size) };
    let x = r.left() + 10.0 + indent;
    let g = theme::galley(ui, label, font, p.ink, right - x);
    ui.painter().galley(egui::pos2(x, cy - g.size().y / 2.0), g, p.ink);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

fn radio_row(ui: &mut Ui, p: &Pal, name: &str, hint: &str, on: bool) -> Response {
    let w = ui.available_width();
    let h = if hint.is_empty() { 46.0 } else { 62.0 };
    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let painter = ui.painter();
    if on {
        painter.rect_filled(r, 0.0, p.sel);
    } else if resp.hovered() {
        painter.rect_filled(r, 0.0, p.sel.gamma_multiply(0.5));
    }
    painter.hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, p.rule));
    let c = egui::pos2(r.left() + 12.0 + 7.0, r.center().y);
    painter.circle_stroke(c, 6.25, Stroke::new(1.5, p.ink));
    if on {
        painter.circle_filled(c, 3.0, p.ink);
    }
    let x = r.left() + 12.0 + 14.0 + 14.0;
    let ng = theme::galley(ui, name, semi(15.0), p.ink, r.right() - x - 8.0);
    if hint.is_empty() {
        ui.painter().galley(egui::pos2(x, r.center().y - ng.size().y / 2.0), ng, p.ink);
    } else {
        let hg = theme::galley(ui, hint, sans(13.0), p.ink2, r.right() - x - 8.0);
        let top = r.center().y - (ng.size().y + 2.0 + hg.size().y) / 2.0;
        let nh = ng.size().y;
        ui.painter().galley(egui::pos2(x, top), ng, p.ink);
        ui.painter().galley(egui::pos2(x, top + nh + 2.0), hg, p.ink2);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

fn sec_combo(ui: &mut Ui, id: impl std::hash::Hash, v: &mut Security, width: f32) -> bool {
    let before = *v;
    egui::ComboBox::from_id_salt(id).selected_text(v.label()).width(width).height(200.0).show_ui(ui, |ui| {
        ui.selectable_value(v, Security::Tls, Security::Tls.label());
        ui.selectable_value(v, Security::StartTls, Security::StartTls.label());
    });
    before != *v
}

fn badge(ui: &mut Ui, p: &Pal, name: &str) {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_uppercase()).unwrap_or_else(|| "ARQ".into());
    let ext: String = ext.chars().take(4).collect();
    let g = theme::galley(ui, &ext, mono(11.0), p.bg, 60.0);
    let (r, _) = ui.allocate_exact_size(g.size() + Vec2::new(12.0, 8.0), Sense::hover());
    ui.painter().rect_filled(r, 2.0, p.ink);
    ui.painter().galley(r.min + Vec2::new(6.0, 4.0), g, p.bg);
}

#[allow(clippy::too_many_arguments)]
fn paint_row(ui: &Ui, p: &Pal, r: Rect, m: &MsgSummary, selected: bool, checked: bool, hovered: bool, today: NaiveDate, show_to: bool, acc_color: Option<Color32>) {
    let painter = ui.painter_at(r);
    if checked {
        painter.rect_filled(r, 0.0, p.sel_msg);
        painter.rect_filled(Rect::from_min_size(r.min, Vec2::new(3.0, r.height())), 0.0, p.acc);
    } else if selected {
        painter.rect_filled(r, 0.0, p.sel_msg);
    } else if hovered {
        painter.rect_filled(r, 0.0, p.sel_msg.gamma_multiply(0.45));
    }
    painter.hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, p.rule));
    let unread = !m.seen;
    let x0 = r.left() + 24.0;
    let right = r.right() - 24.0;
    let y1 = r.top() + 12.0;

    if let Some(c) = acc_color {
        painter.rect_filled(Rect::from_min_size(egui::pos2(r.left() + 10.0, y1 + 6.0), Vec2::splat(6.0)), 0.0, c);
    }

    let tg = theme::galley(ui, &list_time(m.date, today), mono(12.0), p.ink2, 90.0);
    let tw = tg.size().x;
    painter.galley(egui::pos2(right - tw, y1 + (18.0 - tg.size().y) / 2.0), tg, p.ink2);
    let mut rx = right - tw - 8.0;
    if m.has_attach {
        painter.text(egui::pos2(rx, y1 + 9.0), Align2::RIGHT_CENTER, theme::ICON_CLIP, icon(13.0), p.ink2);
        rx -= 21.0;
    }
    if m.flagged {
        painter.text(egui::pos2(rx, y1 + 9.0), Align2::RIGHT_CENTER, "\u{E735}", icon(12.0), p.acc);
        rx -= 20.0;
    }
    let mut nx = x0;
    if unread {
        painter.circle_filled(egui::pos2(x0 + 3.5, y1 + 9.0), 3.5, p.acc);
        nx += 15.0;
    }
    let who = if show_to {
        format!("Para: {}", m.to)
    } else if m.from_name.is_empty() {
        m.from_addr.clone()
    } else {
        m.from_name.clone()
    };
    let wf = |s: f32| if unread { semi(s) } else { sans(s) };
    let ng = theme::galley(ui, &who, wf(14.0), p.ink, rx - nx);
    painter.galley(egui::pos2(nx, y1 + (18.0 - ng.size().y) / 2.0), ng, p.ink);
    let subject = if m.subject.is_empty() { "(sem assunto)" } else { m.subject.as_str() };
    let sg = theme::galley(ui, subject, wf(14.0), p.ink, right - x0);
    painter.galley(egui::pos2(x0, y1 + 21.0), sg, p.ink);
    if !m.snippet.is_empty() {
        let pg = theme::galley(ui, &m.snippet, sans(13.0), p.muted, right - x0);
        painter.galley(egui::pos2(x0, y1 + 41.0), pg, p.muted);
    }
}

impl MailApp {
    // ================================================================== principal

    pub fn main_screen(&mut self, ctx: &egui::Context, act: &mut Vec<Action>) {
        let p = self.pal;
        let unread = self.role_counts("inbox", None).0;
        let title = if unread > 0 {
            format!("({unread}) Peter Mail — {}", self.list_title())
        } else {
            format!("Peter Mail — {}", self.list_title())
        };
        if title != self.window_title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.window_title = title.clone();
        }
        if let TitleAction::Close = theme::title_bar(ctx, &p, "main", &title, p.bg, true) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        self.shortcuts(ctx, act);
        self.footer(ctx, act);

        egui::SidePanel::left("nav")
            .exact_width(220.0)
            .resizable(false)
            .frame(Frame::none().fill(p.bg).inner_margin(Margin { left: 10.0, right: 10.0, top: 22.0, bottom: 18.0 }))
            .show(ctx, |ui| self.nav(ui, act));

        egui::SidePanel::left("list")
            .default_width(380.0)
            .width_range(300.0..=560.0)
            .resizable(true)
            .frame(Frame::none().fill(p.panel))
            .show(ctx, |ui| self.list(ui, act));

        egui::CentralPanel::default().frame(Frame::none().fill(p.raised)).show(ctx, |ui| self.reader_ui(ui, act));
    }

    fn shortcuts(&mut self, ctx: &egui::Context, act: &mut Vec<Action>) {
        if ctx.wants_keyboard_input() {
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                ctx.memory_mut(|m| {
                    if let Some(id) = m.focused() {
                        m.surrender_focus(id)
                    }
                });
            }
            return;
        }
        ctx.input(|i| {
            if i.modifiers.command && i.key_pressed(Key::N) {
                act.push(Action::NewCompose);
            }
            if i.modifiers.command && i.key_pressed(Key::A) {
                act.push(Action::SelectAll);
            }
            if i.key_pressed(Key::Escape) {
                act.push(Action::ClearSelection);
            }
            if i.modifiers.command || i.modifiers.alt {
                return;
            }
            let k = |key| i.key_pressed(key);
            if k(Key::C) {
                act.push(Action::NewCompose);
            }
            if k(Key::R) {
                act.push(Action::Reply { all: i.modifiers.shift });
            }
            if k(Key::A) {
                act.push(Action::Reply { all: true });
            }
            if k(Key::F) {
                act.push(Action::Forward);
            }
            if k(Key::E) {
                act.push(Action::Archive);
            }
            if k(Key::U) {
                act.push(Action::ToggleRead);
            }
            if k(Key::S) {
                act.push(Action::ToggleStar);
            }
            if k(Key::Delete) {
                act.push(Action::Delete);
            }
            if k(Key::J) || k(Key::ArrowDown) {
                act.push(Action::Move(1));
            }
            if k(Key::K) || k(Key::ArrowUp) {
                act.push(Action::Move(-1));
            }
            if k(Key::F5) {
                act.push(Action::Refresh);
            }
            if k(Key::Slash) {
                self.focus_search = true;
            }
            if i.events.iter().any(|e| matches!(e, egui::Event::Text(t) if t == "?")) {
                act.push(Action::OpenSettings(Some(SEC_SHORTCUTS)));
            }
        });
    }

    fn footer(&mut self, ctx: &egui::Context, act: &mut Vec<Action>) {
        let p = self.pal;
        egui::TopBottomPanel::bottom("footer")
            .exact_height(28.0)
            .frame(Frame::none().fill(p.bg).inner_margin(Margin::symmetric(20.0, 0.0)))
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 24.0;
                    let busy = self.status.values().any(|s| !s.error && s.text.ends_with('…'));
                    let last = self.status.values().filter_map(|s| s.last_ok).max();
                    let sync = if busy {
                        "Sincronizando…".to_string()
                    } else if let Some(t) = last {
                        format!("Sincronizado às {}", t.format("%H:%M"))
                    } else {
                        "Aguardando sincronização".to_string()
                    };
                    ui.label(text(mono(11.0), sync, p.ink2));
                    let n = self.accounts.len();
                    ui.label(text(mono(11.0), if n == 1 { "1 conta".to_string() } else { format!("{n} contas") }, p.ink2));
                    for a in &self.accounts {
                        if let Some(st) = self.status.get(&a.id).filter(|s| s.error) {
                            let short: String = st.text.chars().take(70).collect();
                            ui.label(text(mono(11.0), format!("{}: {short}", a.title()), p.danger)).on_hover_text(st.text.as_str());
                        }
                    }
                    if let Some((t, when)) = &self.toast {
                        if when.elapsed() < Duration::from_secs(5) {
                            ui.label(text(mono(11.0), t.as_str(), p.acc));
                            ctx.request_repaint_after(Duration::from_millis(500));
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if theme::link_button(ui, "? atalhos", mono(11.0), p.ink2, p.ink).clicked() {
                            act.push(Action::OpenSettings(Some(SEC_SHORTCUTS)));
                        }
                        match &self.update {
                            UpdState::Available(u) => {
                                if theme::link_button(ui, &format!("Versão {} disponível · Atualizar", u.version), mono(11.0), p.acc, p.ink)
                                    .on_hover_text(if u.notes.is_empty() { "Sem notas desta versão" } else { u.notes.as_str() })
                                    .clicked()
                                {
                                    act.push(Action::InstallUpdate);
                                }
                            }
                            UpdState::Downloading(v) => {
                                ui.label(text(mono(11.0), format!("Baixando atualização {v}…"), p.ink2));
                            }
                            UpdState::Ready(v) => {
                                if theme::link_button(ui, &format!("Versão {v} pronta · Reiniciar"), mono(11.0), p.acc, p.ink).clicked() {
                                    act.push(Action::RestartForUpdate);
                                }
                            }
                            _ => {}
                        }
                    });
                });
            });
    }

    fn nav(&mut self, ui: &mut Ui, act: &mut Vec<Action>) {
        let p = self.pal;
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            pad(ui, 10.0, |ui| {
                if theme::link_button(ui, "Configurações", sans(14.0), p.ink2, p.ink).clicked() {
                    act.push(Action::OpenSettings(None));
                }
            });
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ScrollArea::vertical().id_salt("nav").auto_shrink([false; 2]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    pad(ui, 10.0, |ui| {
                        let mut job = LayoutJob::default();
                        job.append("Peter ", 0.0, TextFormat { font_id: serif(24.0), color: p.ink, ..Default::default() });
                        job.append("Mail", 0.0, TextFormat { font_id: serif_it(24.0), color: p.ink, ..Default::default() });
                        ui.label(job);
                        ui.add_space(26.0);
                        // Escrever
                        let w = ui.available_width();
                        let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 44.0), Sense::click());
                        let painter = ui.painter();
                        painter.rect_filled(r, 4.0, if resp.hovered() { p.ink.gamma_multiply(0.88) } else { p.ink });
                        painter.text(egui::pos2(r.left() + 14.0, r.center().y), Align2::LEFT_CENTER, "Escrever", semi(14.0), p.bg);
                        let kg = theme::galley(ui, "C", mono(11.0), p.kbd_t, 20.0);
                        let kr = Rect::from_min_size(
                            egui::pos2(r.right() - 14.0 - kg.size().x - 12.0, r.center().y - kg.size().y / 2.0 - 2.0),
                            kg.size() + Vec2::new(12.0, 4.0),
                        );
                        ui.painter().rect_stroke(kr, 3.0, Stroke::new(1.0, p.kbd_b));
                        ui.painter().galley(kr.min + Vec2::new(6.0, 2.0), kg, p.kbd_t);
                        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                            act.push(Action::NewCompose);
                        }
                    });
                    ui.add_space(26.0);

                    let acc_filter = self.sel.account.clone();
                    for (role, label) in ROLES {
                        let (u, t) = self.role_counts(role, acc_filter.as_deref());
                        let count = match role {
                            "inbox" if u > 0 => u.to_string(),
                            "drafts" if t > 0 => t.to_string(),
                            _ => String::new(),
                        };
                        let selected = self.sel.view == View::Role(role);
                        if nav_row(ui, &p, label, &count, selected, 0.0, 34.0, 14.0).clicked() {
                            act.push(Action::Select(Sel { view: View::Role(role), account: acc_filter.clone() }));
                        }
                    }
                    ui.add_space(26.0);

                    pad(ui, 10.0, |ui| {
                        ui.label(text(mono(11.0), "CONTAS", p.muted));
                        ui.add_space(8.0);
                        theme::hrule(ui, p.rule);
                    });
                    ui.add_space(6.0);
                    for (i, a) in self.accounts.iter().enumerate() {
                        let selected = acc_filter.as_deref() == Some(a.id.as_str());
                        let w = ui.available_width();
                        let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 34.0), Sense::click());
                        if selected {
                            ui.painter().rect_filled(r, 3.0, p.sel);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(r, 3.0, p.sel.gamma_multiply(0.55));
                        }
                        let cy = r.center().y;
                        ui.painter().rect_filled(Rect::from_center_size(egui::pos2(r.left() + 14.0, cy), Vec2::splat(8.0)), 0.0, p.account_color(i));
                        let unseen = self
                            .folders
                            .get(&a.id)
                            .and_then(|fs| fs.iter().find(|f| f.role == "inbox"))
                            .map(|f| f.unseen)
                            .unwrap_or(0);
                        let mut right = r.right() - 10.0;
                        if unseen > 0 {
                            let g = theme::galley(ui, &unseen.to_string(), mono(12.0), p.muted, 60.0);
                            right -= g.size().x;
                            ui.painter().galley(egui::pos2(right, cy - g.size().y / 2.0), g, p.muted);
                            right -= 8.0;
                        }
                        let g = theme::galley(ui, a.title(), if selected { semi(14.0) } else { sans(14.0) }, p.ink, right - r.left() - 28.0);
                        ui.painter().galley(egui::pos2(r.left() + 28.0, cy - g.size().y / 2.0), g, p.ink);
                        let resp = resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(a.email.as_str());
                        if resp.clicked() {
                            let view = match &self.sel.view {
                                View::Folder(_) => View::Role("inbox"),
                                v => v.clone(),
                            };
                            let account = if selected { None } else { Some(a.id.clone()) };
                            act.push(Action::Select(Sel { view, account }));
                        }
                        let id = a.id.clone();
                        resp.context_menu(|ui| {
                            if ui.button("Editar conta…").clicked() {
                                act.push(Action::EditAccount(id.clone()));
                                ui.close_menu();
                            }
                            if ui.button("Configurações…").clicked() {
                                act.push(Action::OpenSettings(Some(0)));
                                ui.close_menu();
                            }
                        });
                        if selected {
                            let fs = self.folders.get(&a.id).cloned().unwrap_or_default();
                            let mut others: Vec<_> = fs.iter().filter(|f| f.selectable && !is_special_role(&f.role)).collect();
                            others.sort_by_key(|f| f.name.to_lowercase());
                            for f in others {
                                let sel_here = self.sel.view == View::Folder(f.name.clone());
                                let count = if f.unseen > 0 { f.unseen.to_string() } else { String::new() };
                                if nav_row(ui, &p, &f.display, &count, sel_here, 18.0, 30.0, 13.5).on_hover_text(f.name.as_str()).clicked() {
                                    act.push(Action::Select(Sel { view: View::Folder(f.name.clone()), account: Some(a.id.clone()) }));
                                }
                            }
                        }
                    }
                    pad(ui, 10.0, |ui| {
                        ui.add_space(4.0);
                        if theme::link_button(ui, "+ Adicionar conta", sans(14.0), p.ink2, p.ink).clicked() {
                            act.push(Action::AddAccount);
                        }
                    });
                });
            });
        });
    }

    fn list(&mut self, ui: &mut Ui, act: &mut Vec<Action>) {
        let p = self.pal;
        Frame::none().inner_margin(Margin { left: 24.0, right: 24.0, top: 24.0, bottom: 16.0 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 14.0;
            ui.horizontal(|ui| {
                ui.label(text(serif(28.0), self.list_title(), p.ink));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let novas = self.messages.iter().filter(|m| !m.seen).count();
                    let label = if novas == 1 { "nova" } else { "novas" };
                    ui.label(text(mono(12.0), format!("{novas} {label} / {}", self.messages.len()), p.ink2));
                });
            });
            // busca
            let resp = Frame::none()
                .fill(p.search)
                .stroke(Stroke::new(1.0, p.border2))
                .rounding(4.0)
                .inner_margin(Margin::symmetric(12.0, 9.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        ui.label(text(icon(13.0), theme::ICON_SEARCH, p.muted));
                        let w = ui.available_width() - 18.0;
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut self.search)
                                .id(Id::new("search"))
                                .frame(false)
                                .margin(Vec2::ZERO)
                                .font(sans(14.0))
                                .text_color(p.ink)
                                .hint_text(RichText::new("Buscar por assunto, remetente…").color(p.placeholder))
                                .desired_width(w),
                        );
                        ui.label(text(mono(11.0), "/", p.muted));
                        r
                    })
                    .inner
                })
                .inner;
            if self.focus_search {
                resp.request_focus();
                self.focus_search = false;
            }
            if resp.changed() {
                self.server_search = None;
                self.reload_messages();
            }
            if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !self.search.trim().is_empty() {
                act.push(Action::ServerSearch);
            }
            if !self.search.trim().is_empty() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    match &self.server_search {
                        Some(ss) if ss.pending > 0 => {
                            ui.spinner();
                            ui.label(text(mono(11.0), "Buscando no servidor…", p.ink2));
                        }
                        Some(ss) => {
                            let t = match &ss.error {
                                Some(e) => format!("Erro na busca: {}", e.chars().take(60).collect::<String>()),
                                None => format!("{} resultado(s) no servidor para \"{}\"", ss.hits.len(), ss.query),
                            };
                            ui.label(text(mono(11.0), t, if ss.error.is_some() { p.danger } else { p.ink2 }));
                        }
                        None => {
                            if theme::link_button(ui, "Buscar também no servidor (Enter)", mono(11.0), p.acc, p.ink).clicked() {
                                act.push(Action::ServerSearch);
                            }
                        }
                    }
                });
            }
            // abas
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 18.0;
                for (t, label) in [(Tab::All, "Todas"), (Tab::Unread, "Não lidas"), (Tab::Attach, "Com anexo")] {
                    let on = self.tab == t;
                    let g = theme::galley(ui, label, if on { semi(13.0) } else { sans(13.0) }, if on { p.ink } else { p.ink2 }, 200.0);
                    let (r, resp) = ui.allocate_exact_size(Vec2::new(g.size().x, 26.0), Sense::click());
                    let c = if on || resp.hovered() { p.ink } else { p.ink2 };
                    ui.painter().galley(egui::pos2(r.left(), r.top() + 4.0), g, c);
                    if on {
                        ui.painter().rect_filled(Rect::from_min_size(egui::pos2(r.left(), r.bottom() - 2.0), Vec2::new(r.width(), 2.0)), 0.0, p.ink);
                    }
                    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && !on {
                        act.push(Action::SetTab(t));
                    }
                }
            });
        });
        ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), Stroke::new(1.0, p.rule));

        if self.messages.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                let t = if self.accounts.is_empty() {
                    "Nenhuma conta configurada"
                } else if !self.search.is_empty() {
                    "Nada encontrado"
                } else if self.status.values().any(|s| s.text.ends_with('…')) {
                    "Sincronizando…"
                } else {
                    "Nenhuma mensagem aqui"
                };
                ui.label(text(serif(17.0), t, p.muted));
            });
            return;
        }

        let today = Local::now().date_naive();
        let cur = self.cur_index();
        let scroll_to = self.scroll_to.take();
        let show_to = matches!(self.current_role(), "sent" | "drafts");
        let multi = self.accounts.len() > 1 && self.sel.account.is_none();
        let colors: std::collections::HashMap<&str, Color32> =
            self.accounts.iter().enumerate().map(|(i, a)| (a.id.as_str(), p.account_color(i))).collect();
        let total: f32 = self.rows.iter().map(|r| if matches!(r, Row::Header(_)) { HDR_H } else { MSG_H }).sum();
        let can_more = self.search.is_empty() && self.tab == Tab::All && self.current_role() != "flagged";

        ScrollArea::vertical().id_salt("msglist").auto_shrink([false; 2]).show_viewport(ui, |ui, vp| {
            let w = ui.available_width();
            let (area, _) = ui.allocate_exact_size(Vec2::new(w, total), Sense::hover());
            let mut y = 0.0;
            for row in &self.rows {
                let h = if matches!(row, Row::Header(_)) { HDR_H } else { MSG_H };
                let r = Rect::from_min_size(area.min + Vec2::new(0.0, y), Vec2::new(w, h));
                if let (Some(t), Row::Msg(i)) = (scroll_to, row) {
                    if *i == t {
                        ui.scroll_to_rect(r, None);
                    }
                }
                if y + h >= vp.min.y && y <= vp.max.y {
                    match row {
                        Row::Header(label) => {
                            ui.painter().text(egui::pos2(r.left() + 24.0, r.bottom() - 6.0), Align2::LEFT_BOTTOM, label, mono(11.0), p.muted);
                        }
                        Row::Msg(i) => {
                            let m = &self.messages[*i];
                            let resp = ui.interact(r, Id::new(("m", &m.account, &m.folder, m.uid)), Sense::click());
                            if resp.clicked() {
                                let md = ui.input(|i| i.modifiers);
                                if md.command || md.shift {
                                    act.push(Action::Click { i: *i, ctrl: md.command, shift: md.shift });
                                } else {
                                    act.push(Action::Open(*i));
                                }
                            }
                            let c = if multi { colors.get(m.account.as_str()).copied() } else { None };
                            let checked = !self.selected.is_empty() && self.selected.contains(&crate::app::MsgKey::of(m));
                            paint_row(ui, &p, r, m, cur == Some(*i) && self.selected.is_empty(), checked, resp.hovered(), today, show_to, c);
                        }
                    }
                }
                y += h;
            }
            if can_more {
                ui.add_space(14.0);
                ui.vertical_centered(|ui| {
                    if theme::outline_button(ui, &p, "Carregar mensagens mais antigas", p.ink2, 32.0).clicked() {
                        act.push(Action::LoadOlder);
                    }
                });
                ui.add_space(14.0);
            }
        });
    }

    fn reader_ui(&mut self, ui: &mut Ui, act: &mut Vec<Action>) {
        let p = self.pal;
        let bulk = self.selected.len();
        let targets = self.targets();
        let has = !targets.is_empty();
        let any_unread = targets.iter().any(|m| !m.seen);
        let all_starred = has && targets.iter().all(|m| m.flagged);
        let target_acc = targets.first().map(|m| m.account.clone());
        let one_account = target_acc.as_ref().is_some_and(|a| targets.iter().all(|m| &m.account == a));
        let in_drafts = bulk == 0
            && self.reader.as_ref().is_some_and(|r| self.folder_role(&r.key.account, &r.key.folder) == "drafts");

        egui::TopBottomPanel::top("actions")
            .frame(Frame::none().fill(p.raised).inner_margin(Margin::symmetric(30.0, 7.0)))
            .show_inside(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let sep = |ui: &mut Ui| {
                        let (r, _) = ui.allocate_exact_size(Vec2::new(13.0, 34.0), Sense::hover());
                        ui.painter().vline(r.center().x, r.center().y - 9.0..=r.center().y + 9.0, Stroke::new(1.0, p.rule));
                    };
                    if bulk == 0 {
                        if in_drafts && theme::action_button(ui, &p, "Editar rascunho", "", p.acc, true).clicked() {
                            act.push(Action::EditDraft);
                        }
                        for (label, key, a) in [
                            ("Responder", "R", Action::Reply { all: false }),
                            ("Responder a todos", "A", Action::Reply { all: true }),
                            ("Encaminhar", "F", Action::Forward),
                        ] {
                            if theme::action_button(ui, &p, label, key, p.ink, self.reader.is_some()).clicked() {
                                act.push(a);
                            }
                        }
                        sep(ui);
                    }
                    let items: [(&str, &str, Action); 3] = [
                        ("Arquivar", "E", Action::Archive),
                        (if any_unread { "Lida" } else { "Não lida" }, "U", Action::MarkRead(any_unread)),
                        (if all_starred { "Desfavoritar" } else { "Favoritar" }, "S", Action::ToggleStar),
                    ];
                    for (label, key, a) in items {
                        if theme::action_button(ui, &p, label, key, p.ink, has).clicked() {
                            act.push(a);
                        }
                    }
                    // Mover para…
                    ui.add_enabled_ui(has && one_account, |ui| {
                        let r = ui.menu_button(text(sans(14.0), "Mover para…", p.ink), |ui| {
                            ui.set_min_width(220.0);
                            let acc = target_acc.clone().unwrap_or_default();
                            let mut fs: Vec<_> = self.folders.get(&acc).cloned().unwrap_or_default().into_iter().filter(|f| f.selectable).collect();
                            fs.sort_by_key(|f| (!is_special_role(&f.role), f.name.to_lowercase()));
                            ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                                for f in fs {
                                    let label = match ROLES.iter().find(|(r, _)| *r == f.role) {
                                        Some((_, l)) => l.to_string(),
                                        None => f.display.clone(),
                                    };
                                    if ui.button(text(sans(14.0), label, p.ink)).on_hover_text(f.name.as_str()).clicked() {
                                        act.push(Action::MoveTo { account: acc.clone(), dest: f.name.clone() });
                                        ui.close_menu();
                                    }
                                }
                            });
                        });
                        if r.inner.is_some() {
                            self.overlay = true;
                        }
                    });
                    sep(ui);
                    if theme::action_button(ui, &p, "Apagar", "Del", p.danger, has).clicked() {
                        act.push(Action::Delete);
                    }
                });
            });

        if bulk > 0 {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.3);
                ui.label(text(serif(30.0), format!("{bulk} mensagens selecionadas"), p.ink));
                ui.add_space(10.0);
                ui.label(text(sans(14.0), "Use os botões acima, ou E · U · S · Del.", p.ink2));
                ui.add_space(18.0);
                if theme::outline_button(ui, &p, "Limpar seleção (Esc)", p.ink, 34.0).clicked() {
                    act.push(Action::ClearSelection);
                }
            });
            return;
        }

        let Some(r) = &self.reader else {
            ui.centered_and_justified(|ui| {
                if self.accounts.is_empty() {
                    ui.label(text(serif(20.0), "Adicione uma conta para começar", p.muted));
                } else {
                    ui.label(text(serif(20.0), "Nenhuma mensagem selecionada", p.muted));
                }
            });
            return;
        };
        let html_mode = self.wants_html();
        let images_on = r.allow_images || self.settings.remote_images;

        // resposta rápida
        let sender = r.sender();
        egui::TopBottomPanel::bottom("quick")
            .show_separator_line(false)
            .frame(Frame::none().fill(p.raised).inner_margin(Margin { left: 40.0, right: 40.0, top: 8.0, bottom: 24.0 }))
            .show_inside(ui, |ui| {
                ui.set_max_width(680.0);
                Frame::none().fill(p.field).stroke(Stroke::new(1.0, p.border2)).rounding(4.0).show(ui, |ui| {
                    let id = Id::new("quick_reply");
                    if ui.memory(|m| m.has_focus(id)) && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter)) {
                        act.push(Action::QuickReply);
                    }
                    Frame::none().inner_margin(Margin::symmetric(16.0, 12.0)).show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut self.quick_reply)
                                .id(id)
                                .frame(false)
                                .margin(Vec2::ZERO)
                                .font(serif(17.0))
                                .text_color(p.ink)
                                .hint_text(RichText::new(format!("Responder a {sender}…")).color(p.placeholder).font(serif(17.0)))
                                .desired_rows(2)
                                .desired_width(f32::INFINITY),
                        );
                    });
                    theme::hrule(ui, p.sel);
                    Frame::none().inner_margin(Margin { left: 16.0, right: 8.0, top: 8.0, bottom: 8.0 }).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(text(mono(11.0), "Ctrl + Enter para enviar", p.muted));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let sending = self.quick_sending.is_some();
                                let can = !sending && !self.quick_reply.trim().is_empty();
                                if theme::solid_button(ui, "Enviar", "", p.acc, Color32::WHITE, Color32::WHITE, 36.0, can).clicked() {
                                    act.push(Action::QuickReply);
                                }
                                if sending {
                                    ui.spinner();
                                }
                            });
                        });
                    });
                });
            });

        let r = self.reader.as_ref().unwrap();
        let account_label = self.account(&r.key.account).map(|a| a.title().to_string()).unwrap_or_default();
        let header = |ui: &mut Ui, act: &mut Vec<Action>| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let subject = if r.subject.is_empty() { "(sem assunto)" } else { r.subject.as_str() };
            ui.add(egui::Label::new(text(serif(34.0), subject, p.ink).line_height(Some(39.0))).wrap());
            ui.add_space(18.0);
            theme::hrule(ui, p.rule);
            ui.add_space(10.0);
            egui::Grid::new("meta").num_columns(2).min_col_width(56.0).spacing([12.0, 6.0]).show(ui, |ui| {
                let lab = |ui: &mut Ui, s: &str| {
                    ui.label(text(mono(12.0), s, p.muted));
                };
                lab(ui, "DE");
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.label(text(semi(14.0), r.sender(), p.ink));
                    if !r.from_name.is_empty() {
                        ui.label(text(sans(14.0), r.from_addr.as_str(), p.ink2));
                    }
                });
                ui.end_row();
                lab(ui, "PARA");
                let to = if account_label.is_empty() { r.to.clone() } else { format!("{} · {}", r.to, account_label) };
                ui.add(egui::Label::new(text(sans(14.0), to, p.ink2)).wrap());
                ui.end_row();
                if !r.cc.is_empty() {
                    lab(ui, "CC");
                    ui.add(egui::Label::new(text(sans(14.0), r.cc.as_str(), p.ink2)).wrap());
                    ui.end_row();
                }
                lab(ui, "DATA");
                ui.label(text(sans(14.0), full_date(r.date), p.ink2));
                ui.end_row();
            });
            ui.add_space(10.0);
            theme::hrule(ui, p.rule);
            if r.html.is_some() && !r.loading {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.0;
                    if html_mode {
                        if !images_on {
                            ui.label(text(mono(11.0), "Imagens externas bloqueadas", p.muted));
                            if theme::link_button(ui, "Mostrar imagens", mono(11.0), p.acc, p.ink).clicked() {
                                act.push(Action::ShowImages);
                            }
                        }
                        if theme::link_button(ui, "Ver como texto", mono(11.0), p.ink2, p.ink).clicked() {
                            act.push(Action::ToggleText);
                        }
                    } else if r.as_text && theme::link_button(ui, "Ver formatado (HTML)", mono(11.0), p.acc, p.ink).clicked() {
                        act.push(Action::ToggleText);
                    }
                });
            }
            ui.add_space(14.0);
        };
        let attachments = |ui: &mut Ui, act: &mut Vec<Action>| {
            for (i, (name, data)) in r.attachments.iter().enumerate() {
                ui.add_space(10.0);
                Frame::none().stroke(Stroke::new(1.0, p.border2)).rounding(4.0).inner_margin(Margin { left: 14.0, right: 8.0, top: 8.0, bottom: 8.0 }).show(ui, |ui| {
                    ui.set_width(398.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 14.0;
                        badge(ui, &p, name);
                        let save_w = 70.0;
                        let avail = ui.available_width() - save_w - 14.0;
                        let size = human_size(data.len());
                        let sg = theme::galley(ui, &size, mono(12.0), p.muted, 100.0);
                        let ng = theme::galley(ui, name, sans(14.0), p.ink, avail - sg.size().x - 8.0);
                        let (rr, _) = ui.allocate_exact_size(Vec2::new(avail, 30.0), Sense::hover());
                        let nw = ng.size().x;
                        ui.painter().galley(egui::pos2(rr.left(), rr.center().y - ng.size().y / 2.0), ng, p.ink);
                        ui.painter().galley(egui::pos2(rr.left() + nw + 8.0, rr.center().y - sg.size().y / 2.0), sg, p.muted);
                        let b = egui::Button::new(text(semi(13.0), "Salvar", p.ink)).fill(p.panel).stroke(Stroke::NONE).min_size(Vec2::new(save_w - 6.0, 30.0));
                        if ui.add(b).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                            act.push(Action::SaveAttachment(i));
                        }
                    });
                });
            }
        };

        if html_mode {
            // cabeçalho fixo; o HTML ocupa o resto (rola dentro do próprio WebView)
            let mut web_rect = None;
            Frame::none().inner_margin(Margin { left: 40.0, right: 40.0, top: 32.0, bottom: 16.0 }).show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(900.0));
                header(ui, act);
                if !r.attachments.is_empty() {
                    ScrollArea::vertical().id_salt("atts").max_height(150.0).show(ui, |ui| attachments(ui, act));
                    ui.add_space(12.0);
                }
                let rect = ui.available_rect_before_wrap();
                ui.painter().rect_filled(rect, 4.0, Color32::WHITE);
                web_rect = Some(rect.shrink(1.0));
                ui.allocate_rect(rect, Sense::hover());
            });
            self.web_rect = web_rect.filter(|r| r.width() > 20.0 && r.height() > 20.0);
            return;
        }

        ScrollArea::vertical().id_salt(("reader", r.key.uid, &r.key.folder)).auto_shrink([false; 2]).show(ui, |ui| {
            Frame::none().inner_margin(Margin { left: 40.0, right: 40.0, top: 32.0, bottom: 24.0 }).show(ui, |ui| {
                ui.set_max_width(680.0);
                header(ui, act);
                if r.loading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(text(sans(14.0), "Baixando mensagem…", p.muted));
                    });
                } else {
                    ui.add(egui::Label::new(text(serif(17.0), r.text.as_str(), p.body).line_height(Some(27.0))).selectable(true).wrap());
                }
                ui.add_space(8.0);
                attachments(ui, act);
            });
        });
    }

    // ================================================================== nova mensagem

    pub fn compose_windows(&mut self, ctx: &egui::Context) {
        let p = self.pal;
        let mut to_send = Vec::new();
        let mut to_draft = Vec::new();
        if !self.composes.is_empty() {
            self.refresh_contacts();
        }
        let accounts = &self.accounts;
        let contacts = &self.contacts;
        for c in self.composes.iter_mut() {
            let before = fingerprint(c);
            let title = if c.subject.trim().is_empty() { "Nova mensagem".to_string() } else { format!("Nova mensagem — {}", c.subject) };
            let vid = ViewportId::from_hash_of(("compose", c.id));
            let builder = ViewportBuilder::default()
                .with_title(title.clone())
                .with_inner_size([960.0, 760.0])
                .with_min_inner_size([620.0, 460.0])
                .with_decorations(false);
            ctx.show_viewport_immediate(vid, builder, |ctx, class| {
                if class == ViewportClass::Embedded {
                    let mut open = c.open;
                    egui::Window::new(title.clone())
                        .id(Id::new(("cw", c.id)))
                        .open(&mut open)
                        .default_size([760.0, 600.0])
                        .show(ctx, |ui| compose_body(ui, ctx, &p, c, accounts, contacts, &mut to_send, &mut to_draft));
                    if !open {
                        c.close = Some(true);
                    }
                    return;
                }
                if ctx.input(|i| i.viewport().close_requested()) {
                    ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                    c.close = Some(true);
                }
                if let TitleAction::Close = theme::title_bar(ctx, &p, &format!("c{}", c.id), &title, p.bg, true) {
                    c.close = Some(true);
                }
                egui::CentralPanel::default()
                    .frame(Frame::none().fill(p.raised))
                    .show(ctx, |ui| compose_body(ui, ctx, &p, c, accounts, contacts, &mut to_send, &mut to_draft));
                theme::window_outline(ctx, &p);
                theme::resize_edges(ctx);
            });
            if fingerprint(c) != before {
                c.dirty = true;
            }
        }
        for id in to_send {
            self.send_compose(id);
        }
        for id in to_draft {
            self.save_draft(id);
        }
    }

    // ================================================================== adicionar conta

    pub fn account_screen(&mut self, ctx: &egui::Context, act: &mut Vec<Action>) {
        let p = self.pal;
        let has_accounts = !self.accounts.is_empty();
        let google_id = self.settings.google_client_id.trim().to_string();
        let ms_id = self.settings.ms_client_id.trim().to_string();
        let Screen::Account(f) = &mut self.screen else { return };
        let editing = f.editing.is_some();
        let title = if editing { "Peter Mail — Editar conta" } else { "Peter Mail — Adicionar conta" };
        if title != self.window_title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.into()));
            self.window_title = title.into();
        }
        if let TitleAction::Close = theme::title_bar(ctx, &p, "main", title, p.bg, true) {
            if has_accounts {
                act.push(Action::CloseScreen);
            } else {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
        if has_accounts && ctx.input(|i| i.key_pressed(Key::Escape)) {
            act.push(Action::CloseScreen);
        }

        egui::SidePanel::left("acc_left")
            .exact_width(400.0)
            .resizable(false)
            .frame(Frame::none().fill(p.bg).inner_margin(Margin::symmetric(40.0, 48.0)))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                ui.label(text(mono(12.0), "PASSO 1 DE 2", p.ink2));
                ui.label(text(serif(40.0), if editing { "Editar conta" } else { "Nova conta" }, p.ink));
                ui.label(text(sans(14.0), "Escolha onde está o seu e-mail.", p.ink2));
                ui.add_space(18.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                theme::hrule(ui, p.ink);
                for (i, (name, hint, _)) in PROVIDERS.iter().enumerate() {
                    if radio_row(ui, &p, name, hint, f.provider == i).clicked() && f.provider != i {
                        f.provider = i;
                        f.auto = true;
                        f.apply_provider();
                        f.result = None;
                    }
                }
            });

        egui::CentralPanel::default().frame(Frame::none().fill(p.raised)).show(ctx, |ui| {
            egui::TopBottomPanel::bottom("acc_footer")
                .frame(Frame::none().fill(p.bg).inner_margin(Margin::symmetric(24.0, 14.0)))
                .show_inside(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(text(mono(11.0), if has_accounts { "Esc para cancelar" } else { "Suas credenciais ficam criptografadas" }, p.ink2));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            let label = if editing { "Salvar e reconectar" } else { "Conectar conta" };
                            if theme::solid_button(ui, label, "", p.acc, Color32::WHITE, Color32::WHITE, 36.0, !f.busy).clicked() {
                                act.push(Action::ConnectAccount { save_anyway: false });
                            }
                            if has_accounts && theme::outline_button(ui, &p, "Cancelar", p.ink, 36.0).clicked() {
                                act.push(Action::CloseScreen);
                            }
                            if f.test_failed && theme::outline_button(ui, &p, "Salvar mesmo assim", p.ink2, 36.0).clicked() {
                                act.push(Action::ConnectAccount { save_anyway: true });
                            }
                            if f.busy {
                                ui.spinner();
                                ui.label(text(sans(13.0), "Testando conexão…", p.ink2));
                            }
                        });
                    });
                });

            ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
                Frame::none().inner_margin(Margin::symmetric(56.0, 48.0)).show(ui, |ui| {
                    ui.set_max_width(568.0);
                    ui.spacing_mut().item_spacing.y = 6.0;
                    ui.label(text(mono(12.0), "PASSO 2 DE 2 · DADOS DE ACESSO", p.ink2));
                    ui.add_space(16.0);
                    let enter = ui.input(|i| i.key_pressed(Key::Enter));
                    let mut submit = false;
                    ui.columns(2, |cols| {
                        let w = cols[0].available_width();
                        theme::field_label(&mut cols[0], &p, "Seu nome");
                        submit |= theme::field(&mut cols[0], &p, &mut f.display_name, "Peter Silva", false, w, false).lost_focus() && enter;
                        theme::field_label(&mut cols[1], &p, "Nome da conta");
                        submit |= theme::field(&mut cols[1], &p, &mut f.label, "Pessoal, Trabalho…", false, w, false).lost_focus() && enter;
                    });
                    ui.add_space(16.0);
                    let w = ui.available_width();
                    if f.provider <= 1 {
                        let (prov, label) = if f.provider == 0 { ("google", "Entrar com Google") } else { ("microsoft", "Entrar com Microsoft") };
                        let configured = if f.provider == 0 { !google_id.is_empty() } else { !ms_id.is_empty() };
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            let waiting = f.oauth_wait.is_some();
                            if theme::solid_button(ui, label, "", p.ink, p.bg, p.bg, 40.0, !waiting && !f.busy).clicked() {
                                act.push(Action::OAuthLogin(prov));
                            }
                            if waiting {
                                ui.spinner();
                                ui.label(text(sans(13.0), "Termine o login no navegador…", p.ink2));
                            } else if f.oauth.is_some() {
                                ui.label(text(sans(13.0), "✓ Login moderno ativo", p.ok));
                            }
                        });
                        ui.add_space(6.0);
                        let hint = if configured {
                            "Login moderno (OAuth): sem senha guardada, funciona com verificação em duas etapas. Ou use uma senha de app abaixo."
                        } else {
                            "Para entrar com o navegador, cadastre o Client ID em Configurações → Login moderno (OAuth). Ou use uma senha de app abaixo."
                        };
                        ui.add(egui::Label::new(text(sans(12.5), hint, p.ink2).line_height(Some(19.0))).wrap());
                        ui.add_space(16.0);
                    }
                    theme::field_label(ui, &p, "E-mail");
                    let er = theme::field(ui, &p, &mut f.email, "voce@exemplo.com", false, w, false);
                    submit |= er.lost_focus() && enter;
                    if er.changed() && !editing {
                        let d = f.email.rsplit_once('@').map(|(_, d)| d.to_ascii_lowercase()).unwrap_or_default();
                        let guess = match d.as_str() {
                            "gmail.com" | "googlemail.com" => Some(0),
                            "outlook.com" | "hotmail.com" | "live.com" | "msn.com" | "outlook.com.br" | "hotmail.com.br" => Some(1),
                            "icloud.com" | "me.com" | "mac.com" => Some(2),
                            "yahoo.com" | "yahoo.com.br" | "ymail.com" => Some(3),
                            "" => None,
                            _ if d.contains('.') => Some(MANUAL),
                            _ => None,
                        };
                        if let Some(g) = guess {
                            if g != f.provider {
                                f.provider = g;
                                f.auto = true;
                            }
                        }
                        if f.auto {
                            f.apply_provider();
                        }
                    }
                    ui.add_space(16.0);
                    if f.oauth.is_none() {
                        theme::field_label(ui, &p, "Senha ou senha de app");
                        submit |= theme::field(ui, &p, &mut f.password, "Sua senha", true, w, false).lost_focus() && enter;
                    } else {
                        ui.label(text(sans(13.0), "Esta conta usa login moderno: nenhuma senha é guardada.", p.ink2));
                    }

                    if f.provider == MANUAL {
                        ui.add_space(16.0);
                        theme::field_label(ui, &p, "Usuário (se for diferente do e-mail)");
                        theme::field(ui, &p, &mut f.username, &f.email.clone(), false, w, false);
                        let mut changed = false;
                        for (title, imap) in [("RECEBIMENTO · IMAP", true), ("ENVIO · SMTP", false)] {
                            ui.add_space(18.0);
                            theme::hrule(ui, p.rule);
                            ui.add_space(8.0);
                            ui.label(text(mono(12.0), title, p.ink2));
                            ui.add_space(4.0);
                            let (host, port, sec) = if imap {
                                (&mut f.imap_host, &mut f.imap_port, &mut f.imap_sec)
                            } else {
                                (&mut f.smtp_host, &mut f.smtp_port, &mut f.smtp_sec)
                            };
                            let gap = 12.0;
                            let unit = (w - 2.0 * gap) / 5.3;
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = gap;
                                ui.vertical(|ui| {
                                    ui.set_width(unit * 3.0);
                                    theme::field_label(ui, &p, "Servidor");
                                    let ph = if imap { "imap.exemplo.com" } else { "smtp.exemplo.com" };
                                    changed |= theme::field(ui, &p, host, ph, false, unit * 3.0, false).changed();
                                });
                                ui.vertical(|ui| {
                                    ui.set_width(unit);
                                    theme::field_label(ui, &p, "Porta");
                                    changed |= theme::field(ui, &p, port, "", false, unit, true).changed();
                                });
                                ui.vertical(|ui| {
                                    ui.set_width(unit * 1.3);
                                    theme::field_label(ui, &p, "Segurança");
                                    ui.add_space(2.0);
                                    changed |= sec_combo(ui, (title, "sec"), sec, unit * 1.3 - 4.0);
                                });
                            });
                        }
                        if changed {
                            f.auto = false;
                        }
                    }
                    ui.add_space(18.0);
                    let tip = if f.provider == MANUAL {
                        "Não sabe os dados do servidor? Eles costumam estar na página de ajuda do seu provedor."
                    } else if f.provider == 1 {
                        "Contas Microsoft pessoais podem exigir login moderno (OAuth). Se o login falhar, use uma senha de app ou configure manualmente."
                    } else {
                        "Se a conta usa verificação em duas etapas, gere uma senha de app nas configurações de segurança do provedor."
                    };
                    ui.add(egui::Label::new(text(sans(13.0), tip, p.ink2).line_height(Some(21.0))).wrap());
                    ui.add_space(10.0);
                    match &f.result {
                        Some(Ok(m)) => {
                            ui.label(text(sans(13.5), format!("✓ {m}"), p.ok));
                        }
                        Some(Err(e)) => {
                            ui.add(egui::Label::new(text(sans(13.5), e.as_str(), p.danger)).wrap());
                        }
                        None => {}
                    }
                    ui.add_space(10.0);
                    ui.add(
                        egui::Label::new(text(
                            sans(12.0),
                            "Senhas e tokens ficam num cofre criptografado (XChaCha20-Poly1305), e os e-mails baixados também são guardados criptografados. A chave fica no Gerenciador de Credenciais do Windows.",
                            p.muted,
                        ))
                        .wrap(),
                    );
                    if submit && !f.busy {
                        act.push(Action::ConnectAccount { save_anyway: false });
                    }
                });
            });
        });
    }

    // ================================================================== configurações

    pub fn settings_screen(&mut self, ctx: &egui::Context, act: &mut Vec<Action>) {
        let p = self.pal;
        if self.window_title != "Configurações" {
            ctx.send_viewport_cmd(ViewportCommand::Title("Configurações".into()));
            self.window_title = "Configurações".into();
        }
        if let TitleAction::Close = theme::title_bar(ctx, &p, "main", "Configurações", p.bg, true) {
            act.push(Action::CloseScreen);
        }
        if !ctx.wants_keyboard_input() && ctx.input(|i| i.key_pressed(Key::Escape)) {
            act.push(Action::CloseScreen);
        }

        egui::SidePanel::left("set_nav")
            .exact_width(220.0)
            .resizable(false)
            .frame(Frame::none().fill(p.bg).inner_margin(Margin { left: 10.0, right: 10.0, top: 28.0, bottom: 20.0 }))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                pad(ui, 10.0, |ui| ui.label(text(serif(26.0), "Configurações", p.ink)));
                ui.add_space(18.0);
                for (i, s) in SETTINGS_SECTIONS.iter().enumerate() {
                    if nav_row(ui, &p, s, "", self.settings_section == i, 0.0, 32.0, 14.0).clicked() {
                        self.settings_section = i;
                        self.settings_scroll = Some(i);
                    }
                }
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    pad(ui, 10.0, |ui| {
                        if theme::link_button(ui, "← Voltar para a caixa de entrada", sans(13.0), p.ink2, p.ink).clicked() {
                            act.push(Action::CloseScreen);
                        }
                    });
                });
            });

        let target = self.settings_scroll.take();
        let mut changed = false;
        egui::CentralPanel::default().frame(Frame::none().fill(p.raised)).show(ctx, |ui| {
            ScrollArea::vertical().id_salt("settings").auto_shrink([false; 2]).show(ui, |ui| {
                Frame::none().inner_margin(Margin { left: 40.0, right: 40.0, top: 28.0, bottom: 40.0 }).show(ui, |ui| {
                    ui.set_max_width(760.0);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let header = |ui: &mut Ui, i: usize, title: &str, button: Option<&str>| -> bool {
                        let mut clicked = false;
                        let r = ui
                            .horizontal(|ui| {
                                ui.set_min_height(32.0);
                                ui.label(text(semi(20.0), title, p.ink));
                                if let Some(b) = button {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        clicked = theme::solid_button(ui, b, "", p.ink, p.bg, p.bg, 32.0, true).clicked();
                                    });
                                }
                            })
                            .response
                            .rect;
                        ui.add_space(12.0);
                        theme::hrule(ui, p.ink);
                        if target == Some(i) {
                            ui.scroll_to_rect(r, Some(Align::TOP));
                        }
                        clicked
                    };
                    let setting_row = |ui: &mut Ui, label: &str, hint: &str, right: &mut dyn FnMut(&mut Ui)| {
                        ui.horizontal(|ui| {
                            ui.set_min_height(68.0);
                            ui.vertical(|ui| {
                                ui.add_space(14.0);
                                ui.label(text(semi(14.0), label, p.ink));
                                ui.add_space(3.0);
                                ui.label(text(sans(13.0), hint, p.ink2));
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| right(ui));
                        });
                        theme::hrule(ui, p.rule);
                    };

                    // Contas
                    if header(ui, 0, "Contas", Some("Adicionar conta")) {
                        act.push(Action::AddAccount);
                    }
                    if self.accounts.is_empty() {
                        ui.add_space(14.0);
                        ui.label(text(sans(14.0), "Nenhuma conta ainda.", p.ink2));
                    }
                    let mut new_confirm = self.confirm_remove.clone();
                    for (i, a) in self.accounts.iter().enumerate() {
                        let st = self.status.get(&a.id);
                        let (status, color, fix) = match st {
                            Some(s) if s.error => (format!("{} · {}", a.provider_name(), s.text), p.danger, true),
                            Some(s) if s.last_ok.is_some() => {
                                let mins = (Local::now() - s.last_ok.unwrap()).num_minutes();
                                let when = if mins < 1 { "agora".to_string() } else { format!("há {mins} min") };
                                (format!("{} · sincronizado {when}", a.provider_name()), p.ok, false)
                            }
                            Some(s) => (format!("{} · {}", a.provider_name(), s.text.to_lowercase()), p.ink2, false),
                            None => (format!("{} · conectando…", a.provider_name()), p.ink2, false),
                        };
                        ui.horizontal(|ui| {
                            ui.set_min_height(72.0);
                            ui.spacing_mut().item_spacing.x = 16.0;
                            let (sq, _) = ui.allocate_exact_size(Vec2::new(10.0, 10.0), Sense::hover());
                            ui.painter().rect_filled(sq, 0.0, p.account_color(i));
                            ui.vertical(|ui| {
                                ui.add_space(16.0);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    ui.label(text(semi(15.0), a.title(), p.ink));
                                    if !a.label.is_empty() {
                                        ui.label(text(sans(15.0), format!("· {}", a.email), p.ink2));
                                    }
                                });
                                ui.add_space(4.0);
                                let short: String = status.chars().take(90).collect();
                                ui.label(text(mono(12.0), short, color)).on_hover_text(status.as_str());
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                if new_confirm.as_deref() == Some(a.id.as_str()) {
                                    if theme::solid_button(ui, "Confirmar remoção", "", p.danger, Color32::WHITE, Color32::WHITE, 32.0, true).clicked() {
                                        act.push(Action::RemoveAccount(a.id.clone()));
                                    }
                                    if theme::link_button(ui, "Cancelar", sans(13.0), p.ink2, p.ink).clicked() {
                                        new_confirm = None;
                                    }
                                } else {
                                    if theme::link_button(ui, "Remover", sans(13.0), p.danger, p.danger).clicked() {
                                        new_confirm = Some(a.id.clone());
                                    }
                                    if theme::outline_button(ui, &p, if fix { "Corrigir" } else { "Editar" }, p.ink, 32.0).clicked() {
                                        act.push(Action::EditAccount(a.id.clone()));
                                    }
                                }
                            });
                        });
                        theme::hrule(ui, p.rule);
                    }
                    self.confirm_remove = new_confirm;
                    ui.add_space(36.0);

                    // Sincronização
                    header(ui, 1, "Sincronização", None);
                    let s = &mut self.settings;
                    setting_row(ui, "Verificar novas mensagens", "Com que frequência buscar e-mails no servidor", &mut |ui| {
                        let opts = [(1, "A cada minuto"), (5, "A cada 5 minutos"), (15, "A cada 15 minutos"), (60, "A cada hora"), (0, "Só manualmente")];
                        let cur = opts.iter().find(|(m, _)| *m == s.poll_minutes).map(|(_, l)| *l).unwrap_or("Personalizado");
                        egui::ComboBox::from_id_salt("poll").selected_text(cur).width(170.0).show_ui(ui, |ui| {
                            for (m, l) in opts {
                                changed |= ui.selectable_value(&mut s.poll_minutes, m, l).changed();
                            }
                        });
                    });
                    setting_row(ui, "Marcar como lida ao abrir", "A mensagem deixa de aparecer como nova assim que você a abre", &mut |ui| {
                        changed |= theme::toggle(ui, &p, &mut s.mark_read_on_open).clicked();
                    });
                    setting_row(
                        ui,
                        "Baixar prévias",
                        "Baixa o conteúdo das mensagens recentes para mostrar a prévia na lista e abrir na hora",
                        &mut |ui| {
                            changed |= theme::toggle(ui, &p, &mut s.prefetch_previews).clicked();
                        },
                    );
                    setting_row(ui, "Iniciar com o Windows", "Abre o Peter Mail automaticamente quando você entra no Windows", &mut |ui| {
                        changed |= theme::toggle(ui, &p, &mut s.start_with_windows).clicked();
                    });
                    ui.add_space(36.0);

                    // Notificações
                    header(ui, 2, "Notificações", None);
                    setting_row(ui, "Receber na hora (push)", "Mantém uma conexão aberta com a Entrada (IMAP IDLE): e-mails novos chegam em segundos", &mut |ui| {
                        changed |= theme::toggle(ui, &p, &mut s.push).clicked();
                    });
                    setting_row(ui, "Avisos do Windows", "Mostra uma notificação quando chega e-mail novo na Entrada", &mut |ui| {
                        changed |= theme::toggle(ui, &p, &mut s.notifications).clicked();
                    });
                    ui.add_space(36.0);

                    // Leitura
                    header(ui, 3, "Leitura", None);
                    setting_row(ui, "Mostrar e-mails formatados (HTML)", "Exibe newsletters e faturas com o layout original. Sem scripts, por segurança", &mut |ui| {
                        changed |= theme::toggle(ui, &p, &mut s.show_html).clicked();
                    });
                    setting_row(ui, "Carregar imagens externas sempre", "Desligado: imagens de fora só aparecem quando você clica (bloqueia rastreadores)", &mut |ui| {
                        changed |= theme::toggle(ui, &p, &mut s.remote_images).clicked();
                    });
                    ui.add_space(36.0);

                    // Aparência
                    header(ui, 4, "Aparência", None);
                    for (t, name, hint) in [
                        (ThemeChoice::Claro, "Claro", "Fundo creme, texto escuro"),
                        (ThemeChoice::Escuro, "Escuro", "Fundo quase preto, texto creme"),
                        (ThemeChoice::Sistema, "Igual ao sistema", "Segue o tema do Windows"),
                    ] {
                        if radio_row(ui, &p, name, hint, s.theme == t).clicked() && s.theme != t {
                            s.theme = t;
                            changed = true;
                        }
                    }
                    ui.add_space(36.0);

                    // Assinatura
                    header(ui, 5, "Assinatura", None);
                    ui.add_space(14.0);
                    ui.label(text(sans(13.0), "Adicionada ao fim de novas mensagens, respostas e encaminhamentos.", p.ink2));
                    ui.add_space(10.0);
                    Frame::none().fill(p.field).stroke(Stroke::new(1.0, p.border)).rounding(3.0).inner_margin(Margin::symmetric(14.0, 12.0)).show(ui, |ui| {
                        changed |= ui
                            .add(
                                egui::TextEdit::multiline(&mut s.signature)
                                    .frame(false)
                                    .margin(Vec2::ZERO)
                                    .font(serif(16.0))
                                    .text_color(p.body)
                                    .hint_text(RichText::new("Abraço,\nPeter").color(p.placeholder).font(serif(16.0)))
                                    .desired_rows(4)
                                    .desired_width(f32::INFINITY),
                            )
                            .changed();
                    });
                    ui.add_space(36.0);

                    // OAuth
                    header(ui, 6, "Login moderno (OAuth)", None);
                    ui.add_space(14.0);
                    ui.add(
                        egui::Label::new(text(
                            sans(13.0),
                            "Para usar \"Entrar com Google/Microsoft\", cadastre um app do tipo \"Aplicativo para computador\" no Google Cloud Console \
                             (API do Gmail) ou no Azure (Registros de aplicativo, redirecionamento http://localhost) e cole os dados aqui. \
                             Os tokens de cada conta ficam no cofre criptografado.",
                            p.ink2,
                        ).line_height(Some(20.0)))
                        .wrap(),
                    );
                    ui.add_space(12.0);
                    let w = ui.available_width();
                    theme::field_label(ui, &p, "Google · Client ID");
                    changed |= theme::field(ui, &p, &mut s.google_client_id, "xxxx.apps.googleusercontent.com", false, w, true).changed();
                    ui.add_space(10.0);
                    theme::field_label(ui, &p, "Google · Client secret");
                    changed |= theme::field(ui, &p, &mut s.google_client_secret, "GOCSPX-…", true, w, true).changed();
                    ui.add_space(10.0);
                    theme::field_label(ui, &p, "Microsoft · Application (client) ID");
                    changed |= theme::field(ui, &p, &mut s.ms_client_id, "00000000-0000-0000-0000-000000000000", false, w, true).changed();
                    ui.add_space(36.0);

                    // Atualizações
                    header(ui, 7, "Atualizações", None);
                    setting_row(ui, "Atualizar automaticamente", "Baixa versões novas do GitHub em segundo plano; valem no próximo início", &mut |ui| {
                        changed |= theme::toggle(ui, &p, &mut s.auto_update).clicked();
                    });
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 14.0;
                        ui.label(text(mono(12.0), format!("Versão instalada: {}", crate::updater::VERSION), p.ink2));
                        let (msg, color) = match &self.update {
                            UpdState::Idle => (String::new(), p.ink2),
                            UpdState::Checking => ("Procurando…".into(), p.ink2),
                            UpdState::UpToDate => ("Você está na versão mais recente".into(), p.ok),
                            UpdState::Available(u) => (format!("Versão {} disponível", u.version), p.acc),
                            UpdState::Downloading(v) => (format!("Baixando {v}…"), p.ink2),
                            UpdState::Ready(v) => (format!("Versão {v} instalada — reinicie para usar"), p.ok),
                            UpdState::Failed(e) => (format!("Erro: {}", e.chars().take(90).collect::<String>()), p.danger),
                        };
                        ui.label(text(mono(12.0), msg, color));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| match &self.update {
                            UpdState::Available(_) => {
                                if theme::solid_button(ui, "Atualizar", "", p.acc, Color32::WHITE, Color32::WHITE, 32.0, true).clicked() {
                                    act.push(Action::InstallUpdate);
                                }
                            }
                            UpdState::Ready(_) => {
                                if theme::solid_button(ui, "Reiniciar agora", "", p.acc, Color32::WHITE, Color32::WHITE, 32.0, true).clicked() {
                                    act.push(Action::RestartForUpdate);
                                }
                            }
                            UpdState::Checking | UpdState::Downloading(_) => {
                                ui.spinner();
                            }
                            _ => {
                                if theme::outline_button(ui, &p, "Procurar agora", p.ink, 32.0).clicked() {
                                    act.push(Action::CheckUpdate);
                                }
                            }
                        });
                    });
                    ui.add_space(36.0);

                    // Atalhos
                    header(ui, 8, "Atalhos de teclado", None);
                    for (k, d) in SHORTCUTS {
                        ui.horizontal(|ui| {
                            ui.set_min_height(40.0);
                            ui.add_space(2.0);
                            let g = theme::galley(ui, k, mono(12.0), p.ink, 200.0);
                            let (r, _) = ui.allocate_exact_size(Vec2::new(130.0, 24.0), Sense::hover());
                            let kr = Rect::from_min_size(egui::pos2(r.left(), r.center().y - g.size().y / 2.0 - 3.0), g.size() + Vec2::new(14.0, 6.0));
                            ui.painter().rect_stroke(kr, 3.0, Stroke::new(1.0, p.border));
                            ui.painter().galley(kr.min + Vec2::new(7.0, 3.0), g, p.ink);
                            ui.label(text(sans(14.0), d, p.ink2));
                        });
                        theme::hrule(ui, p.rule);
                    }
                });
            });
        });
        if changed {
            act.push(Action::SettingsChanged);
        }
    }
}

// ================================================================== corpo da janela "Nova mensagem"

fn compose_row(ui: &mut Ui, p: &Pal, h: f32, label: &str, add: impl FnOnce(&mut Ui)) {
    let w = ui.available_width();
    let top = ui.cursor().top();
    ui.allocate_ui_with_layout(Vec2::new(w, h), Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_size(Vec2::new(w, h));
        ui.spacing_mut().item_spacing.x = 12.0;
        let (r, _) = ui.allocate_exact_size(Vec2::new(72.0, h), Sense::hover());
        ui.painter().text(egui::pos2(r.left(), r.center().y), Align2::LEFT_CENTER, label, mono(12.0), p.ink2);
        add(ui);
    });
    ui.painter().hline(ui.min_rect().left()..=ui.min_rect().left() + w, top + h - 0.5, Stroke::new(1.0, p.rule));
}

fn single<'a>(value: &'a mut String, p: &Pal, hint: &str, font: egui::FontId, width: f32) -> egui::TextEdit<'a> {
    egui::TextEdit::singleline(value)
        .frame(false)
        .margin(Vec2::ZERO)
        .font(font)
        .text_color(p.ink)
        .hint_text(RichText::new(hint).color(p.placeholder))
        .desired_width(width)
}

fn fingerprint(c: &crate::app::Compose) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (&c.to, &c.cc, &c.bcc, &c.subject, &c.body, c.attachments.len(), &c.account).hash(&mut h);
    h.finish()
}

/// Campo de endereços com sugestões dos contatos conhecidos.
#[allow(clippy::too_many_arguments)]
fn addr_field(ui: &mut Ui, ctx: &egui::Context, p: &Pal, value: &mut String, id: Id, hint: &str, width: f32, contacts: &[Contact], hover: &mut bool) -> Response {
    let r = ui.add(single(value, p, hint, sans(14.0), width).id(id));
    let token = value.rsplit(',').next().unwrap_or("").trim().to_lowercase();
    let show = (r.has_focus() || *hover) && token.chars().count() >= 2;
    *hover = false;
    if !show {
        return r;
    }
    let already: Vec<String> = value.to_lowercase().split(',').map(|s| s.trim().to_string()).collect();
    let sugg: Vec<&Contact> = contacts
        .iter()
        .filter(|c| {
            (c.addr.to_lowercase().contains(&token) || c.name.to_lowercase().contains(&token))
                && !already.iter().any(|a| a.contains(&c.addr.to_lowercase()))
        })
        .take(6)
        .collect();
    if sugg.is_empty() {
        return r;
    }
    let mut pick: Option<&Contact> = None;
    if r.has_focus() && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Tab)) {
        pick = Some(sugg[0]);
    }
    let area = egui::Area::new(id.with("sugg")).order(egui::Order::Foreground).fixed_pos(r.rect.left_bottom() + Vec2::new(0.0, 6.0)).show(ctx, |ui| {
        Frame::none().fill(p.raised).stroke(Stroke::new(1.0, p.border2)).rounding(4.0).inner_margin(Margin::same(4.0)).show(ui, |ui| {
            ui.set_width(width.min(460.0));
            for (i, c) in sugg.iter().enumerate() {
                let label = if c.name.is_empty() { c.addr.clone() } else { format!("{} <{}>", c.name, c.addr) };
                let b = egui::Button::new(text(sans(13.5), label, p.ink)).frame(false).min_size(Vec2::new(width.min(460.0) - 8.0, 26.0));
                let resp = ui.add(b).on_hover_cursor(CursorIcon::PointingHand);
                if i == 0 {
                    resp.clone().on_hover_text("Tab para escolher");
                }
                if resp.clicked() {
                    pick = Some(c);
                }
            }
        });
    });
    *hover = area.response.contains_pointer();
    if let Some(c) = pick {
        let mut parts: Vec<String> = value.split(',').map(|s| s.trim().to_string()).collect();
        parts.pop();
        parts.retain(|s| !s.is_empty());
        parts.push(if c.name.is_empty() { c.addr.clone() } else { format!("{} <{}>", c.name, c.addr) });
        *value = parts.join(", ") + ", ";
        *hover = false;
        r.request_focus();
        if let Some(mut st) = egui::text_edit::TextEditState::load(ctx, id) {
            let n = value.chars().count();
            st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(n))));
            st.store(ctx, id);
        }
    }
    r
}

/// Aplica uma formatação à seleção do corpo (marcações estilo Markdown).
fn format_body(ctx: &egui::Context, c: &mut crate::app::Compose, id: Id, kind: &str) {
    let (mut a, mut b) = c.cursor;
    if let Some(st) = egui::text_edit::TextEditState::load(ctx, id) {
        if let Some(r) = st.cursor.char_range() {
            a = r.primary.index.min(r.secondary.index);
            b = r.primary.index.max(r.secondary.index);
        }
    }
    let n = c.body.chars().count();
    let (a, b) = (a.min(n), b.min(n));
    let byte = |s: &str, i: usize| s.char_indices().nth(i).map(|(x, _)| x).unwrap_or(s.len());
    let (ba, bb) = (byte(&c.body, a), byte(&c.body, b));
    let sel = c.body[ba..bb].to_string();
    let (new, ca, cb) = match kind {
        "list" => {
            let ls = c.body[..ba].rfind('\n').map(|i| i + 1).unwrap_or(0);
            let block = &c.body[ls..bb];
            let out: String = block.split('\n').map(|l| if l.starts_with("- ") { l.to_string() } else { format!("- {l}") }).collect::<Vec<_>>().join("\n");
            let start = c.body[..ls].chars().count();
            let len = out.chars().count();
            (format!("{}{}{}", &c.body[..ls], out, &c.body[bb..]), start + len, start + len)
        }
        "link" => {
            let label = if sel.is_empty() { "texto".to_string() } else { sel.clone() };
            let ins = format!("[{label}](https://)");
            let url_at = a + label.chars().count() + 3;
            (format!("{}{}{}", &c.body[..ba], ins, &c.body[bb..]), url_at, url_at + 8)
        }
        _ => {
            let m = if kind == "bold" { "**" } else { "*" };
            let ins = format!("{m}{sel}{m}");
            let k = m.len();
            (format!("{}{}{}", &c.body[..ba], ins, &c.body[bb..]), a + k, b + k)
        }
    };
    c.body = new;
    c.rich = true;
    c.cursor = (ca, cb);
    let mut st = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
    st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(ca), egui::text::CCursor::new(cb))));
    st.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
}

#[allow(clippy::too_many_arguments)]
fn compose_body(
    ui: &mut Ui,
    ctx: &egui::Context,
    p: &Pal,
    c: &mut crate::app::Compose,
    accounts: &[crate::account::Account],
    contacts: &[Contact],
    to_send: &mut Vec<u64>,
    to_draft: &mut Vec<u64>,
) {
    if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S)) {
        to_draft.push(c.id);
    }
    if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter)) && !c.sending {
        to_send.push(c.id);
    }
    // arrastar arquivos para anexar
    let dropped: Vec<std::path::PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
    for path in dropped {
        if let Ok(d) = std::fs::read(&path) {
            let n = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "anexo".into());
            c.attachments.push((n, d));
        }
    }

    egui::TopBottomPanel::bottom(Id::new(("cfoot", c.id)))
        .frame(Frame::none().fill(p.bg).inner_margin(Margin { left: 28.0, right: 20.0, top: 12.0, bottom: 12.0 }))
        .show_inside(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                if theme::solid_button(ui, "Enviar", "Ctrl+Enter", p.acc, Color32::WHITE, Color32::from_rgb(0xFB, 0xE3, 0xD8), 36.0, !c.sending).clicked() {
                    to_send.push(c.id);
                }
                let draft_label = if c.saving_draft {
                    "Salvando…"
                } else if c.draft.is_some() && !c.dirty {
                    "Rascunho salvo"
                } else {
                    "Salvar rascunho"
                };
                if theme::outline_button(ui, p, draft_label, p.ink2, 36.0).on_hover_text("Ctrl+S · também salva ao fechar a janela").clicked() {
                    to_draft.push(c.id);
                }
                if theme::outline_button(ui, p, "Anexar…", p.ink, 36.0).clicked() {
                    if let Some(paths) = rfd::FileDialog::new().pick_files() {
                        for path in paths {
                            match std::fs::read(&path) {
                                Ok(d) => {
                                    let n = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "anexo".into());
                                    c.attachments.push((n, d));
                                }
                                Err(e) => c.error = Some(format!("Não foi possível ler {}: {e}", path.display())),
                            }
                        }
                    }
                }
                if c.sending {
                    ui.spinner();
                    ui.label(text(mono(11.0), "Enviando…", p.ink2));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if theme::link_button(ui, "Descartar", sans(14.0), p.danger, p.danger).clicked() {
                        c.close = Some(false);
                    }
                    if let Some(e) = &c.error {
                        let short: String = e.chars().take(80).collect();
                        ui.label(text(mono(11.0), short, p.danger)).on_hover_text(e.as_str());
                    } else {
                        ui.label(text(mono(11.0), "Arraste arquivos aqui para anexar", p.muted));
                    }
                });
            });
        });

    if !c.attachments.is_empty() {
        egui::TopBottomPanel::bottom(Id::new(("catt", c.id)))
            .show_separator_line(false)
            .frame(Frame::none().fill(p.raised).inner_margin(Margin { left: 28.0, right: 28.0, top: 6.0, bottom: 14.0 }))
            .show_inside(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let mut remove = None;
                    for (i, (n, d)) in c.attachments.iter().enumerate() {
                        Frame::none().stroke(Stroke::new(1.0, p.border)).rounding(3.0).inner_margin(Margin { left: 10.0, right: 4.0, top: 6.0, bottom: 6.0 }).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                badge(ui, p, n);
                                ui.label(text(sans(13.0), n.as_str(), p.ink));
                                ui.label(text(mono(12.0), human_size(d.len()), p.ink2));
                                if ui.add(egui::Button::new(text(sans(12.0), "✕", p.ink2)).frame(false)).on_hover_text("Remover anexo").clicked() {
                                    remove = Some(i);
                                }
                            });
                        });
                    }
                    if let Some(i) = remove {
                        c.attachments.remove(i);
                    }
                });
            });
    }

    egui::TopBottomPanel::top(Id::new(("chead", c.id)))
        .show_separator_line(false)
        .frame(Frame::none().fill(p.raised).inner_margin(Margin::symmetric(28.0, 0.0)))
        .show_inside(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            compose_row(ui, p, 46.0, "DE", |ui| {
                let cur = accounts
                    .iter()
                    .find(|a| a.id == c.account)
                    .map(|a| format!("{} <{}> — {}", if a.display_name.is_empty() { &a.email } else { &a.display_name }, a.email, a.title()))
                    .unwrap_or_else(|| "(escolha a conta)".into());
                egui::ComboBox::from_id_salt(("from", c.id)).selected_text(text(sans(14.0), cur, p.ink)).width(ui.available_width() - 4.0).show_ui(ui, |ui| {
                    for a in accounts {
                        let name = if a.display_name.is_empty() { &a.email } else { &a.display_name };
                        ui.selectable_value(&mut c.account, a.id.clone(), format!("{name} <{}> — {}", a.email, a.title()));
                    }
                });
            });
            compose_row(ui, p, 46.0, "PARA", |ui| {
                let w = ui.available_width() - 90.0;
                let r = addr_field(ui, ctx, p, &mut c.to, Id::new(("to", c.id)), "Adicionar destinatário (separe por vírgula)", w, contacts, &mut c.sugg_hover[0]);
                if !c.focused {
                    if c.to.is_empty() {
                        r.request_focus();
                    }
                    c.focused = true;
                }
                if ui.add(egui::Button::new(text(mono(12.0), "CC", if c.show_cc { p.ink } else { p.ink2 })).frame(false)).clicked() {
                    c.show_cc = !c.show_cc;
                }
                if ui.add(egui::Button::new(text(mono(12.0), "CCO", if c.show_bcc { p.ink } else { p.ink2 })).frame(false)).clicked() {
                    c.show_bcc = !c.show_bcc;
                }
            });
            if c.show_cc {
                compose_row(ui, p, 46.0, "CC", |ui| {
                    let w = ui.available_width();
                    addr_field(ui, ctx, p, &mut c.cc, Id::new(("cc", c.id)), "", w, contacts, &mut c.sugg_hover[1]);
                });
            }
            if c.show_bcc {
                compose_row(ui, p, 46.0, "CCO", |ui| {
                    let w = ui.available_width();
                    addr_field(ui, ctx, p, &mut c.bcc, Id::new(("bcc", c.id)), "", w, contacts, &mut c.sugg_hover[2]);
                });
            }
            compose_row(ui, p, 56.0, "ASSUNTO", |ui| {
                let w = ui.available_width();
                ui.add(single(&mut c.subject, p, "Assunto", serif(22.0), w));
            });
            ui.horizontal(|ui| {
                ui.set_min_height(38.0);
                ui.spacing_mut().item_spacing.x = 4.0;
                let body_id = Id::new(("body", c.id));
                for (label, font, kind, tip) in [
                    ("B", semi(15.0), "bold", "Negrito (Ctrl+B)"),
                    ("I", serif_it(16.0), "italic", "Itálico (Ctrl+I)"),
                    ("• Lista", sans(13.0), "list", "Lista com marcadores"),
                    ("Link", sans(13.0), "link", "Inserir link"),
                ] {
                    let b = egui::Button::new(text(font, label, p.ink)).frame(false).min_size(Vec2::new(34.0, 28.0));
                    if ui.add(b).on_hover_text(tip).clicked() {
                        format_body(ctx, c, body_id, kind);
                    }
                }
                let focused = ui.memory(|m| m.has_focus(body_id));
                if focused && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::B)) {
                    format_body(ctx, c, body_id, "bold");
                }
                if focused && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::I)) {
                    format_body(ctx, c, body_id, "italic");
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let hint = if c.rich { "Envia formatado (HTML + texto)" } else { "Texto simples" };
                    ui.add(egui::Checkbox::new(&mut c.rich, text(mono(11.0), hint, p.ink2)));
                });
            });
            theme::hrule(ui, p.rule);
        });

    ScrollArea::vertical().id_salt(("cbody", c.id)).auto_shrink([false; 2]).show(ui, |ui| {
        Frame::none().inner_margin(Margin::symmetric(28.0, 24.0)).show(ui, |ui| {
            let h = ui.available_height().max(200.0);
            let r = ui.add_sized(
                [ui.available_width(), h],
                egui::TextEdit::multiline(&mut c.body)
                    .id(Id::new(("body", c.id)))
                    .frame(false)
                    .margin(Vec2::ZERO)
                    .font(serif(18.0))
                    .text_color(p.body)
                    .lock_focus(true),
            );
            if c.focused && !c.to.is_empty() && !ui.memory(|m| m.focused().is_some()) && c.body.starts_with('\n') {
                r.request_focus();
            }
        });
    });
}
