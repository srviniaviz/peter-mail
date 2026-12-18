use crate::account::{self, Account, Security};
use crate::mime;
use crate::settings::{Settings, ThemeChoice};
use crate::store::{CacheKey, Contact, FolderInfo, MsgSummary, Scope, Store};
use crate::theme::{self, Pal};
use crate::vault::Vault;
use crate::web::HtmlView;
use crate::worker::{self, Cmd, Event, FlagKind, Outgoing, SyncCfg};
use anyhow::{anyhow, Result};
use chrono::{DateTime, Datelike, Local, NaiveDate, TimeZone};
use eframe::egui;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// Datas em pt-BR

const WD_SHORT: [&str; 7] = ["seg", "ter", "qua", "qui", "sex", "sáb", "dom"];
const WD_CAP: [&str; 7] = ["Seg", "Ter", "Qua", "Qui", "Sex", "Sáb", "Dom"];
const MONTHS: [&str; 12] = [
    "JANEIRO", "FEVEREIRO", "MARÇO", "ABRIL", "MAIO", "JUNHO", "JULHO", "AGOSTO", "SETEMBRO", "OUTUBRO", "NOVEMBRO", "DEZEMBRO",
];
const MON_SHORT: [&str; 12] = ["jan", "fev", "mar", "abr", "mai", "jun", "jul", "ago", "set", "out", "nov", "dez"];

pub fn local(ts: i64) -> DateTime<Local> {
    Local.timestamp_opt(ts, 0).single().unwrap_or_else(Local::now)
}

fn group_label(ts: i64, today: NaiveDate) -> String {
    let d = local(ts).date_naive();
    match (today - d).num_days() {
        i64::MIN..=0 => "HOJE".into(),
        1 => "ONTEM".into(),
        2..=6 => "ESTA SEMANA".into(),
        7..=13 => "SEMANA PASSADA".into(),
        _ if d.year() == today.year() => MONTHS[d.month0() as usize].into(),
        _ => d.year().to_string(),
    }
}

pub fn list_time(ts: i64, today: NaiveDate) -> String {
    let dt = local(ts);
    let d = dt.date_naive();
    match (today - d).num_days() {
        i64::MIN..=1 => dt.format("%H:%M").to_string(),
        2..=6 => WD_SHORT[d.weekday().num_days_from_monday() as usize].into(),
        _ if d.year() == today.year() => dt.format("%d/%m").to_string(),
        _ => dt.format("%d/%m/%y").to_string(),
    }
}

pub fn full_date(ts: i64) -> String {
    let dt = local(ts);
    format!(
        "{}, {} {} {}, {}",
        WD_CAP[dt.weekday().num_days_from_monday() as usize],
        dt.day(),
        MON_SHORT[dt.month0() as usize],
        dt.year(),
        dt.format("%H:%M")
    )
}

pub fn human_size(n: usize) -> String {
    if n >= 1 << 20 {
        format!("{:.1} MB", n as f64 / (1u64 << 20) as f64).replace('.', ",")
    } else {
        format!("{} KB", n.div_ceil(1024))
    }
}

/// O atalho criado pelo instalador MSI existe (com o AppUserModelID do app)?
#[cfg(windows)]
fn installed_by_msi() -> bool {
    winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey("Software\\PeterMail")
        .and_then(|k| k.get_value::<u32, _>("StartMenuShortcut"))
        .is_ok_and(|v| v == 1)
}

fn extract_addr(s: &str) -> String {
    match (s.rfind('<'), s.rfind('>')) {
        (Some(a), Some(b)) if a < b => s[a + 1..b].trim().to_string(),
        _ => s.trim().to_string(),
    }
}

// ---------------------------------------------------------------------------
// Tipos

pub const ROLES: [(&str, &str); 7] = [
    ("inbox", "Entrada"),
    ("flagged", "Favoritos"),
    ("sent", "Enviados"),
    ("drafts", "Rascunhos"),
    ("archive", "Arquivo"),
    ("junk", "Spam"),
    ("trash", "Lixeira"),
];

pub fn is_special_role(r: &str) -> bool {
    ROLES.iter().any(|(x, _)| *x == r) || r == "all"
}

#[derive(Clone, PartialEq, Eq)]
pub enum View {
    Role(&'static str),
    Folder(String),
}

#[derive(Clone, PartialEq, Eq)]
pub struct Sel {
    pub view: View,
    /// None = todas as contas
    pub account: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    All,
    Unread,
    Attach,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct MsgKey {
    pub account: String,
    pub folder: String,
    pub uid: u32,
}

impl MsgKey {
    pub fn of(m: &MsgSummary) -> Self {
        Self { account: m.account.clone(), folder: m.folder.clone(), uid: m.uid }
    }
}

pub enum Row {
    Header(String),
    Msg(usize),
}

pub struct Reader {
    pub key: MsgKey,
    pub subject: String,
    pub from_name: String,
    pub from_addr: String,
    pub to: String,
    pub cc: String,
    pub date: i64,
    pub message_id: String,
    pub loading: bool,
    pub text: String,
    pub html: Option<String>,
    /// Usuário pediu para carregar as imagens remotas desta mensagem.
    pub allow_images: bool,
    /// Usuário pediu para ver como texto simples.
    pub as_text: bool,
    pub attachments: Vec<(String, Vec<u8>)>,
}

impl Reader {
    fn loading(m: &MsgSummary) -> Self {
        Self {
            key: MsgKey::of(m),
            subject: m.subject.clone(),
            from_name: m.from_name.clone(),
            from_addr: m.from_addr.clone(),
            to: m.to.clone(),
            cc: m.cc.clone(),
            date: m.date,
            message_id: m.message_id.clone(),
            loading: true,
            text: String::new(),
            html: None,
            allow_images: false,
            as_text: false,
            attachments: Vec::new(),
        }
    }

    fn parse(m: &MsgSummary, raw: &[u8]) -> Self {
        let mut r = Self::loading(m);
        let p = mime::parse_body(raw);
        r.loading = false;
        r.text = p.text;
        r.html = p.html;
        r.attachments = p.attachments;
        r
    }

    pub fn sender(&self) -> String {
        if self.from_name.is_empty() {
            self.from_addr.clone()
        } else {
            self.from_name.clone()
        }
    }
}

pub struct Compose {
    pub id: u64,
    pub account: String,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub show_cc: bool,
    pub show_bcc: bool,
    pub subject: String,
    pub body: String,
    pub attachments: Vec<(String, Vec<u8>)>,
    pub in_reply_to: Option<String>,
    pub sending: bool,
    pub error: Option<String>,
    pub open: bool,
    pub focused: bool,
    /// Rascunho no servidor (pasta, UID) que esta janela está editando.
    pub draft: Option<(String, u32)>,
    pub saving_draft: bool,
    /// Houve edição desde o último rascunho salvo.
    pub dirty: bool,
    /// Usa formatação (**negrito**, listas…): envia também em HTML.
    pub rich: bool,
    /// Seleção atual no corpo (início, fim) em caracteres, para a barra de formatação.
    pub cursor: (usize, usize),
    /// Fechar a janela: Some(true) salva rascunho, Some(false) descarta.
    pub close: Option<bool>,
    /// Mouse sobre as sugestões de endereço (PARA, CC, CCO) no último quadro.
    pub sugg_hover: [bool; 3],
}

impl Compose {
    pub fn has_content(&self) -> bool {
        !self.to.trim().is_empty() || !self.subject.trim().is_empty() || !self.attachments.is_empty() || self.body.trim().len() > 40
    }

    fn outgoing(&self) -> Outgoing {
        Outgoing {
            compose_id: self.id,
            to: self.to.clone(),
            cc: self.cc.clone(),
            bcc: self.bcc.clone(),
            subject: self.subject.clone(),
            body: self.body.clone(),
            rich: self.rich,
            attachments: self.attachments.clone(),
            in_reply_to: self.in_reply_to.clone(),
            draft: self.draft.clone(),
        }
    }
}

pub const PROVIDERS: [(&str, &str, &str); 5] = [
    ("Gmail", "Conta Google", "x@gmail.com"),
    ("Outlook", "Microsoft 365, Hotmail, Live", "x@outlook.com"),
    ("iCloud", "Apple", "x@icloud.com"),
    ("Yahoo", "Yahoo Mail", "x@yahoo.com"),
    ("Outro servidor", "Configuração manual IMAP / SMTP", ""),
];
pub const MANUAL: usize = 4;

pub struct AccountForm {
    pub editing: Option<String>,
    pub provider: usize,
    pub display_name: String,
    pub label: String,
    pub email: String,
    pub username: String,
    pub password: String,
    pub imap_host: String,
    pub imap_port: String,
    pub imap_sec: Security,
    pub smtp_host: String,
    pub smtp_port: String,
    pub smtp_sec: Security,
    pub auto: bool,
    pub busy: bool,
    pub nonce: u64,
    pub result: Option<Result<String, String>>,
    pub test_failed: bool,
    /// Conta com login moderno (OAuth); senha não é usada.
    pub oauth: Option<account::OAuth>,
    /// Esperando o login no navegador (nonce).
    pub oauth_wait: Option<u64>,
}

impl AccountForm {
    fn new() -> Self {
        let mut f = Self {
            editing: None,
            provider: 0,
            display_name: String::new(),
            label: String::new(),
            email: String::new(),
            username: String::new(),
            password: String::new(),
            imap_host: String::new(),
            imap_port: String::new(),
            imap_sec: Security::Tls,
            smtp_host: String::new(),
            smtp_port: String::new(),
            smtp_sec: Security::Tls,
            auto: true,
            busy: false,
            nonce: 0,
            result: None,
            test_failed: false,
            oauth: None,
            oauth_wait: None,
        };
        f.apply_provider();
        f
    }

    fn from_account(a: &Account) -> Self {
        Self {
            editing: Some(a.id.clone()),
            provider: MANUAL,
            display_name: a.display_name.clone(),
            label: a.label.clone(),
            email: a.email.clone(),
            username: if a.username == a.email { String::new() } else { a.username.clone() },
            password: a.password.clone(),
            imap_host: a.imap_host.clone(),
            imap_port: a.imap_port.to_string(),
            imap_sec: a.imap_security,
            smtp_host: a.smtp_host.clone(),
            smtp_port: a.smtp_port.to_string(),
            smtp_sec: a.smtp_security,
            auto: false,
            busy: false,
            nonce: 0,
            result: None,
            test_failed: false,
            oauth: a.oauth.clone(),
            oauth_wait: None,
        }
    }

    pub fn apply_provider(&mut self) {
        let sample = PROVIDERS[self.provider].2;
        let p = account::autodetect(if sample.is_empty() { &self.email } else { sample });
        self.imap_host = p.imap_host;
        self.imap_port = p.imap_port.to_string();
        self.imap_sec = p.imap_security;
        self.smtp_host = p.smtp_host;
        self.smtp_port = p.smtp_port.to_string();
        self.smtp_sec = p.smtp_security;
    }

    fn to_account(&self, id: String) -> Result<Account, String> {
        let email = self.email.trim();
        if !email.contains('@') {
            return Err("Informe um e-mail válido.".into());
        }
        if self.password.is_empty() && self.oauth.is_none() {
            return Err("Informe a senha (ou senha de app).".into());
        }
        if self.imap_host.trim().is_empty() || self.smtp_host.trim().is_empty() {
            return Err("Informe os servidores IMAP e SMTP.".into());
        }
        let ip: u16 = self.imap_port.trim().parse().map_err(|_| "Porta IMAP inválida.".to_string())?;
        let sp: u16 = self.smtp_port.trim().parse().map_err(|_| "Porta SMTP inválida.".to_string())?;
        Ok(Account {
            id,
            label: self.label.trim().to_string(),
            display_name: self.display_name.trim().to_string(),
            email: email.to_string(),
            username: if self.username.trim().is_empty() { email.to_string() } else { self.username.trim().to_string() },
            password: self.password.clone(),
            imap_host: self.imap_host.trim().to_string(),
            imap_port: ip,
            imap_security: self.imap_sec,
            smtp_host: self.smtp_host.trim().to_string(),
            smtp_port: sp,
            smtp_security: self.smtp_sec,
            oauth: self.oauth.clone(),
        })
    }
}

impl Drop for AccountForm {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.password.zeroize();
    }
}

pub enum Screen {
    Main,
    Account(Box<AccountForm>),
    Settings,
}

#[derive(Default)]
pub struct AccStatus {
    pub text: String,
    pub error: bool,
    pub last_ok: Option<DateTime<Local>>,
}

pub enum Action {
    Select(Sel),
    SetTab(Tab),
    Open(usize),
    /// Clique na lista com Ctrl/Shift (seleção múltipla).
    Click { i: usize, ctrl: bool, shift: bool },
    SelectAll,
    ClearSelection,
    ToggleStar,
    MarkRead(bool),
    MoveTo { account: String, dest: String },
    ServerSearch,
    ShowImages,
    ToggleText,
    EditDraft,
    OAuthLogin(&'static str),
    CheckUpdate,
    InstallUpdate,
    RestartForUpdate,
    Move(i32),
    Refresh,
    NewCompose,
    Reply { all: bool },
    Forward,
    Archive,
    Delete,
    ToggleRead,
    SaveAttachment(usize),
    LoadOlder,
    QuickReply,
    AddAccount,
    EditAccount(String),
    RemoveAccount(String),
    OpenSettings(Option<usize>),
    CloseScreen,
    ConnectAccount { save_anyway: bool },
    SettingsChanged,
}

// ---------------------------------------------------------------------------

pub enum Root {
    Ready(Box<MailApp>),
    Failed(String),
}

impl Root {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::install_fonts(&cc.egui_ctx);
        match MailApp::new(cc.egui_ctx.clone()) {
            Ok(a) => Root::Ready(Box::new(a)),
            Err(e) => {
                theme::apply(&cc.egui_ctx, &theme::CLARO);
                Root::Failed(format!("{e:#}"))
            }
        }
    }
}

impl eframe::App for Root {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        match self {
            Root::Ready(app) => app.update(ctx, frame),
            Root::Failed(e) => {
                let p = theme::CLARO;
                if let theme::TitleAction::Close = theme::title_bar(ctx, &p, "main", "Peter Mail", p.bg, true) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                egui::CentralPanel::default().frame(egui::Frame::none().fill(p.raised).inner_margin(48.0)).show(ctx, |ui| {
                    ui.label(theme::text(theme::serif(34.0), "Não foi possível iniciar", p.ink));
                    ui.add_space(12.0);
                    ui.label(theme::text(theme::sans(14.0), e.as_str(), p.danger));
                });
                theme::resize_edges(ctx);
            }
        }
    }
}

/// Busca no servidor em andamento ou concluída.
pub struct ServerSearch {
    pub nonce: u64,
    pub query: String,
    pub pending: usize,
    pub hits: Vec<MsgKey>,
    pub error: Option<String>,
}

enum RemoveOp {
    Delete,
    Archive,
    MoveTo(String),
}

#[derive(Clone, PartialEq)]
pub enum UpdState {
    Idle,
    Checking,
    UpToDate,
    Available(crate::updater::UpdateInfo),
    Downloading(String),
    Ready(String),
    Failed(String),
}

impl PartialEq for crate::updater::UpdateInfo {
    fn eq(&self, o: &Self) -> bool {
        self.version == o.version
    }
}

pub struct MailApp {
    pub ctx: egui::Context,
    pub update: UpdState,
    pub vault: Vault,
    pub key: CacheKey,
    pub accounts: Vec<Account>,
    pub workers: HashMap<String, Sender<Cmd>>,
    pub store: Store,
    pub db_path: PathBuf,
    pub ev_tx: Sender<Event>,
    pub ev_rx: Receiver<Event>,
    pub cfg: Arc<SyncCfg>,
    pub settings: Settings,
    pub pal: Pal,
    pub applied: Option<Pal>,
    pub folders: HashMap<String, Vec<FolderInfo>>,
    pub sel: Sel,
    pub tab: Tab,
    pub messages: Vec<MsgSummary>,
    pub rows: Vec<Row>,
    pub cur: Option<MsgKey>,
    pub selected: HashSet<MsgKey>,
    pub anchor: Option<usize>,
    pub reader: Option<Reader>,
    pub search: String,
    pub focus_search: bool,
    pub server_search: Option<ServerSearch>,
    pub status: HashMap<String, AccStatus>,
    pub composes: Vec<Compose>,
    pub contacts: Vec<Contact>,
    pub contacts_at: Option<Instant>,
    pub next_id: u64,
    pub screen: Screen,
    pub settings_section: usize,
    pub settings_scroll: Option<usize>,
    pub confirm_remove: Option<String>,
    pub scroll_to: Option<usize>,
    pub toast: Option<(String, Instant)>,
    pub quick_reply: String,
    pub quick_sending: Option<u64>,
    pub window_title: String,
    pub web: HtmlView,
    /// Área (em pontos) onde o HTML da mensagem deve aparecer neste quadro.
    pub web_rect: Option<egui::Rect>,
    /// Algum menu está aberto sobre a área de leitura (o HTML precisa sumir).
    pub overlay: bool,
}

impl MailApp {
    fn new(ctx: egui::Context) -> Result<Self> {
        let dirs = directories::ProjectDirs::from("com", "PeterMail", "PeterMail")
            .ok_or_else(|| anyhow!("pasta de dados do usuário não encontrada"))?;
        let dir = dirs.data_dir().to_path_buf();
        std::fs::create_dir_all(&dir)?;
        let settings = Settings::load(&dir);
        let vault = Vault::open(&dir)?;
        let accounts = vault.load()?;
        let key = CacheKey(*vault.cache_key());
        let db_path = dir.join("cache.db");
        let store = Store::open(&db_path, &key)?;
        let (ev_tx, ev_rx) = mpsc::channel();
        let cfg = SyncCfg::new(settings.poll_minutes, settings.prefetch_previews, settings.push);

        let mut app = Self {
            update: UpdState::Idle,
            ctx: ctx.clone(),
            vault,
            key,
            accounts: Vec::new(),
            workers: HashMap::new(),
            store,
            db_path,
            ev_tx,
            ev_rx,
            cfg,
            settings,
            pal: theme::CLARO,
            applied: None,
            folders: HashMap::new(),
            sel: Sel { view: View::Role("inbox"), account: None },
            tab: Tab::All,
            messages: Vec::new(),
            rows: Vec::new(),
            cur: None,
            selected: HashSet::new(),
            anchor: None,
            reader: None,
            search: String::new(),
            focus_search: false,
            server_search: None,
            status: HashMap::new(),
            composes: Vec::new(),
            contacts: Vec::new(),
            contacts_at: None,
            next_id: 1,
            screen: Screen::Main,
            settings_section: 0,
            settings_scroll: None,
            confirm_remove: None,
            scroll_to: None,
            toast: None,
            quick_reply: String::new(),
            quick_sending: None,
            window_title: String::new(),
            web: HtmlView::new(dir.join("webview")),
            web_rect: None,
            overlay: false,
        };
        for acc in accounts {
            app.folders.insert(acc.id.clone(), app.store.folders(&acc.id).unwrap_or_default());
            app.spawn_worker(acc.clone());
            app.accounts.push(acc);
        }
        if app.accounts.is_empty() {
            app.screen = Screen::Account(Box::new(AccountForm::new()));
        }
        app.reload_messages();
        // verificação de atualizações: logo após abrir e a cada 6 horas
        {
            let (tx, ctx) = (app.ev_tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(8));
                loop {
                    let result = crate::updater::check().map_err(|e| format!("{e:#}"));
                    if tx.send(Event::UpdateChecked { manual: false, result }).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                    std::thread::sleep(Duration::from_secs(6 * 3600));
                }
            });
        }
        Ok(app)
    }

    fn spawn_worker(&mut self, acc: Account) {
        let id = acc.id.clone();
        let tx = worker::spawn(acc, self.db_path.clone(), self.key.clone(), self.ev_tx.clone(), self.ctx.clone(), self.cfg.clone());
        self.workers.insert(id, tx);
    }

    pub fn next_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    pub fn account(&self, id: &str) -> Option<&Account> {
        self.accounts.iter().find(|a| a.id == id)
    }

    fn send_cmd(&self, account: &str, cmd: Cmd) {
        if let Some(tx) = self.workers.get(account) {
            let _ = tx.send(cmd);
        }
    }

    pub fn toast(&mut self, s: impl Into<String>) {
        self.toast = Some((s.into(), Instant::now()));
    }

    /// Pasta de cada conta que corresponde a um papel (Entrada, Enviados…).
    pub fn role_folders(&self, role: &str, account: Option<&str>) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for a in &self.accounts {
            if account.is_some_and(|x| x != a.id) {
                continue;
            }
            let fs = self.folders.get(&a.id).map(|v| v.as_slice()).unwrap_or(&[]);
            let mut found = fs.iter().find(|f| f.role == role && f.selectable).map(|f| f.name.clone());
            if found.is_none() && role == "archive" {
                found = fs.iter().find(|f| f.role == "all" && f.selectable).map(|f| f.name.clone());
            }
            if found.is_none() && role == "inbox" {
                found = Some("INBOX".into());
            }
            if let Some(f) = found {
                out.push((a.id.clone(), f));
            }
        }
        out
    }

    /// (não lidas, total) de um papel nas contas filtradas.
    pub fn role_counts(&self, role: &str, account: Option<&str>) -> (u32, u32) {
        let mut u = 0;
        let mut t = 0;
        for (acc, folder) in self.role_folders(role, account) {
            if let Some(f) = self.folders.get(&acc).and_then(|fs| fs.iter().find(|f| f.name == folder)) {
                u += f.unseen;
                t += f.total;
            }
        }
        (u, t)
    }

    pub fn folder_role(&self, account: &str, folder: &str) -> String {
        self.folders
            .get(account)
            .and_then(|fs| fs.iter().find(|f| f.name == folder))
            .map(|f| f.role.clone())
            .unwrap_or_default()
    }

    pub fn list_title(&self) -> String {
        match &self.sel.view {
            View::Role(r) => ROLES.iter().find(|(x, _)| x == r).map(|(_, l)| l.to_string()).unwrap_or_default(),
            View::Folder(f) => self
                .sel
                .account
                .as_ref()
                .and_then(|a| self.folders.get(a))
                .and_then(|fs| fs.iter().find(|x| &x.name == f))
                .map(|x| x.display.clone())
                .unwrap_or_else(|| f.clone()),
        }
    }

    fn scope(&self) -> Scope {
        match &self.sel.view {
            View::Role("flagged") => Scope::Flagged(self.sel.account.clone()),
            View::Role(r) => Scope::Folders(self.role_folders(r, self.sel.account.as_deref())),
            View::Folder(f) => match &self.sel.account {
                Some(a) => Scope::Folders(vec![(a.clone(), f.clone())]),
                None => Scope::Folders(Vec::new()),
            },
        }
    }

    /// Pastas (conta, pasta) mostradas na lista atual.
    fn scope_folders(&self) -> Vec<(String, String)> {
        match self.scope() {
            Scope::Folders(v) => v,
            Scope::Flagged(acc) => self.role_folders("inbox", acc.as_deref()),
        }
    }

    pub fn current_role(&self) -> &str {
        match &self.sel.view {
            View::Role(r) => r,
            View::Folder(_) => "",
        }
    }

    fn sel_matches(&self, account: &str, folder: &str) -> bool {
        match &self.sel.view {
            View::Role("flagged") => true,
            View::Role(r) => self.role_folders(r, self.sel.account.as_deref()).iter().any(|(a, f)| a == account && f == folder),
            View::Folder(f) => self.sel.account.as_deref() == Some(account) && f == folder,
        }
    }

    pub fn reload_messages(&mut self) {
        let scope = self.scope();
        let unread = self.tab == Tab::Unread;
        let attach = self.tab == Tab::Attach;
        let mut msgs = self.store.list(&scope, &self.search, unread, attach).unwrap_or_default();
        // resultados vindos do servidor (inclusive os que só batem pelo corpo)
        if let Some(ss) = &self.server_search {
            if !ss.hits.is_empty() {
                let have: HashSet<MsgKey> = msgs.iter().map(MsgKey::of).collect();
                let mut groups: HashMap<(String, String), Vec<u32>> = HashMap::new();
                for k in ss.hits.iter().filter(|k| !have.contains(k)) {
                    groups.entry((k.account.clone(), k.folder.clone())).or_default().push(k.uid);
                }
                for ((a, f), uids) in groups {
                    msgs.extend(
                        self.store
                            .get_many(&a, &f, &uids)
                            .unwrap_or_default()
                            .into_iter()
                            .filter(|m| (!unread || !m.seen) && (!attach || m.has_attach)),
                    );
                }
                msgs.sort_by(|a, b| b.date.cmp(&a.date));
            }
        }
        self.messages = msgs;
        let keys: HashSet<MsgKey> = self.messages.iter().map(MsgKey::of).collect();
        self.selected.retain(|k| keys.contains(k));
        let today = Local::now().date_naive();
        self.rows.clear();
        let mut last: Option<String> = None;
        for (i, m) in self.messages.iter().enumerate() {
            let g = group_label(m.date, today);
            if last.as_deref() != Some(g.as_str()) {
                self.rows.push(Row::Header(g.clone()));
                last = Some(g);
            }
            self.rows.push(Row::Msg(i));
        }
    }

    fn refresh_folders(&mut self, account: &str) {
        self.folders.insert(account.to_string(), self.store.folders(account).unwrap_or_default());
    }

    pub fn cur_index(&self) -> Option<usize> {
        let k = self.cur.as_ref()?;
        self.messages.iter().position(|m| m.uid == k.uid && m.folder == k.folder && m.account == k.account)
    }

    /// Mensagens em que as ações agem: a seleção múltipla, ou a mensagem aberta.
    pub fn targets(&self) -> Vec<MsgSummary> {
        if !self.selected.is_empty() {
            return self.messages.iter().filter(|m| self.selected.contains(&MsgKey::of(m))).cloned().collect();
        }
        self.cur_index().map(|i| vec![self.messages[i].clone()]).unwrap_or_default()
    }

    pub fn refresh_contacts(&mut self) {
        if self.contacts_at.is_none_or(|t| t.elapsed() > Duration::from_secs(120)) {
            self.contacts = self.store.contacts().unwrap_or_default();
            self.contacts_at = Some(Instant::now());
        }
    }

    fn sync_selection(&self) {
        match &self.sel.view {
            View::Role("flagged") => {}
            View::Role(r) => {
                for (a, f) in self.role_folders(r, self.sel.account.as_deref()) {
                    self.send_cmd(&a, Cmd::SyncFolder(f));
                }
            }
            View::Folder(f) => {
                if let Some(a) = &self.sel.account {
                    self.send_cmd(a, Cmd::SyncFolder(f.clone()));
                }
            }
        }
    }

    // ------------------------------------------------------------------ eventos

    fn process_events(&mut self) {
        let mut reload = false;
        while let Ok(ev) = self.ev_rx.try_recv() {
            match ev {
                Event::Status { account, text, error } => {
                    let st = self.status.entry(account).or_default();
                    if !error && text == "Pronto" {
                        st.last_ok = Some(Local::now());
                    }
                    st.text = text;
                    st.error = error;
                }
                Event::FoldersUpdated { account } => {
                    self.refresh_folders(&account);
                    if matches!(self.sel.view, View::Role(_)) {
                        reload = true;
                    }
                }
                Event::FolderUpdated { account, folder } => {
                    if self.sel_matches(&account, &folder) || self.server_search.is_some() {
                        reload = true;
                    }
                }
                Event::BodyReady { account, folder, uid } => {
                    let key = MsgKey { account, folder, uid };
                    if self.reader.as_ref().is_some_and(|r| r.key == key && r.loading) {
                        if let Ok(Some(raw)) = self.store.get_raw(&key.account, &key.folder, key.uid) {
                            if let Some(m) = self.messages.iter().find(|m| MsgKey::of(m) == key) {
                                self.reader = Some(Reader::parse(m, &raw));
                            }
                        }
                    }
                }
                Event::Sent { compose_id } => {
                    if self.quick_sending == Some(compose_id) {
                        self.quick_sending = None;
                        self.quick_reply.clear();
                    }
                    self.composes.retain(|c| c.id != compose_id);
                    self.toast("Mensagem enviada");
                }
                Event::SendFailed { compose_id, error } => {
                    if self.quick_sending == Some(compose_id) {
                        self.quick_sending = None;
                        self.toast(format!("Falha no envio: {error}"));
                    }
                    if let Some(c) = self.composes.iter_mut().find(|c| c.id == compose_id) {
                        c.sending = false;
                        c.error = Some(error);
                    }
                }
                Event::DraftSaved { compose_id, folder, uid } => match self.composes.iter_mut().find(|c| c.id == compose_id) {
                    Some(c) => {
                        c.saving_draft = false;
                        c.draft = uid.map(|u| (folder, u));
                        c.error = None;
                    }
                    None => self.toast("Rascunho salvo"),
                },
                Event::DraftFailed { compose_id, error } => match self.composes.iter_mut().find(|c| c.id == compose_id) {
                    Some(c) => {
                        c.saving_draft = false;
                        c.dirty = true;
                        c.error = Some(format!("Rascunho não salvo: {error}"));
                    }
                    None => self.toast(format!("Rascunho não salvo: {error}")),
                },
                Event::NewMail { account, count, from, subject } => {
                    if self.settings.notifications {
                        let acc = self.account(&account).map(|a| a.title().to_string()).unwrap_or_default();
                        let title = if count == 1 { format!("{from} · {acc}") } else { format!("{count} novas mensagens · {acc}") };
                        let body = if subject.is_empty() { "(sem assunto)".to_string() } else { subject };
                        std::thread::spawn(move || {
                            let mut n = notify_rust::Notification::new();
                            n.appname("Peter Mail").summary(&title).body(&body);
                            // instalado pelo MSI: o atalho do menu Iniciar registra a identidade do app
                            #[cfg(windows)]
                            if installed_by_msi() {
                                n.app_id("PeterMail.PeterMail");
                            }
                            let _ = n.show();
                        });
                        self.ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
                    }
                }
                Event::SearchResult { nonce, account, folder, uids } => {
                    if let Some(ss) = self.server_search.as_mut().filter(|s| s.nonce == nonce) {
                        ss.pending = ss.pending.saturating_sub(1);
                        ss.hits.extend(uids.into_iter().map(|uid| MsgKey { account: account.clone(), folder: folder.clone(), uid }));
                        reload = true;
                    }
                }
                Event::SearchFailed { nonce, error } => {
                    if let Some(ss) = self.server_search.as_mut().filter(|s| s.nonce == nonce) {
                        ss.pending = ss.pending.saturating_sub(1);
                        ss.error = Some(error);
                    }
                }
                Event::TokenRotated { account, refresh_token } => {
                    let mut list = self.accounts.clone();
                    if let Some(o) = list.iter_mut().find(|a| a.id == account).and_then(|a| a.oauth.as_mut()) {
                        o.refresh_token = refresh_token;
                        if self.vault.save(&list).is_ok() {
                            self.accounts = list;
                        }
                    }
                }
                Event::UpdateChecked { manual, result } => {
                    if matches!(self.update, UpdState::Downloading(_) | UpdState::Ready(_)) {
                        continue;
                    }
                    match result {
                        Ok(Some(info)) => {
                            let auto = self.settings.auto_update;
                            self.update = UpdState::Available(info);
                            if auto {
                                self.apply(Action::InstallUpdate);
                            }
                        }
                        Ok(None) => self.update = UpdState::UpToDate,
                        // falha silenciosa na verificação automática (ex.: sem internet)
                        Err(e) => self.update = if manual { UpdState::Failed(e) } else { UpdState::Idle },
                    }
                }
                Event::UpdateInstalled(r) => {
                    let v = match &self.update {
                        UpdState::Downloading(v) => v.clone(),
                        _ => String::new(),
                    };
                    self.update = match r {
                        Ok(()) => UpdState::Ready(v),
                        Err(e) => UpdState::Failed(e),
                    };
                }
                Event::TestResult { nonce, result } => {
                    let mut save = false;
                    if let Screen::Account(f) = &mut self.screen {
                        if f.nonce == nonce {
                            f.busy = false;
                            f.test_failed = result.is_err();
                            save = result.is_ok();
                            f.result = Some(result);
                        }
                    }
                    if save {
                        self.save_account();
                    }
                }
                Event::OAuthDone { nonce, result } => {
                    let mut save = false;
                    if let Screen::Account(f) = &mut self.screen {
                        if f.oauth_wait == Some(nonce) {
                            f.oauth_wait = None;
                            match result {
                                Ok(lr) => {
                                    let lr = *lr;
                                    let (ih, ip, is, sh, sp, ss) = if lr.oauth.provider == "google" {
                                        ("imap.gmail.com", 993, Security::Tls, "smtp.gmail.com", 465, Security::Tls)
                                    } else {
                                        ("outlook.office365.com", 993, Security::Tls, "smtp.office365.com", 587, Security::StartTls)
                                    };
                                    f.email = lr.email.clone();
                                    f.username = String::new();
                                    if f.display_name.trim().is_empty() {
                                        f.display_name = lr.name.clone();
                                    }
                                    f.imap_host = ih.into();
                                    f.imap_port = ip.to_string();
                                    f.imap_sec = is;
                                    f.smtp_host = sh.into();
                                    f.smtp_port = sp.to_string();
                                    f.smtp_sec = ss;
                                    f.oauth = Some(lr.oauth.clone());
                                    f.result = Some(Ok(format!("Login feito como {}", lr.email)));
                                    save = true;
                                }
                                Err(e) => f.result = Some(Err(e)),
                            }
                        }
                    }
                    if save {
                        self.save_account();
                    }
                }
            }
        }
        if reload {
            self.reload_messages();
        }
    }

    // ------------------------------------------------------------------ ações

    pub fn apply(&mut self, a: Action) {
        match a {
            Action::Select(sel) => {
                if self.sel != sel {
                    self.sel = sel;
                    self.cur = None;
                    self.reader = None;
                    self.selected.clear();
                    self.server_search = None;
                    self.reload_messages();
                }
                self.sync_selection();
            }
            Action::SetTab(t) => {
                self.tab = t;
                self.reload_messages();
            }
            Action::Open(i) => {
                self.selected.clear();
                self.anchor = Some(i);
                self.open_message(i);
            }
            Action::Click { i, ctrl, shift } => self.click(i, ctrl, shift),
            Action::SelectAll => {
                self.selected = self.messages.iter().map(MsgKey::of).collect();
            }
            Action::ClearSelection => self.selected.clear(),
            Action::Move(d) => {
                if self.messages.is_empty() {
                    return;
                }
                let i = match self.cur_index() {
                    Some(i) => (i as i64 + d as i64).clamp(0, self.messages.len() as i64 - 1) as usize,
                    None => 0,
                };
                self.selected.clear();
                self.anchor = Some(i);
                self.open_message(i);
                self.scroll_to = Some(i);
            }
            Action::Refresh => {
                for tx in self.workers.values() {
                    let _ = tx.send(Cmd::SyncAll);
                }
                self.sync_selection();
            }
            Action::NewCompose => {
                let account = self
                    .sel
                    .account
                    .clone()
                    .or_else(|| self.accounts.first().map(|a| a.id.clone()))
                    .unwrap_or_default();
                if account.is_empty() {
                    self.screen = Screen::Account(Box::new(AccountForm::new()));
                    return;
                }
                let body = self.signature_block();
                self.open_compose(account, "", "", "", body, Vec::new(), None);
            }
            Action::Reply { all } => self.reply(all),
            Action::Forward => self.forward(),
            Action::Archive => self.remove_targets(RemoveOp::Archive),
            Action::Delete => self.remove_targets(RemoveOp::Delete),
            Action::MoveTo { account, dest } => {
                let ts = self.targets();
                if ts.iter().any(|m| m.account != account) {
                    self.toast("Selecione mensagens de uma conta só para mover");
                    return;
                }
                self.remove_targets(RemoveOp::MoveTo(dest));
            }
            Action::ToggleRead => {
                let ts = self.targets();
                let any_unread = ts.iter().any(|m| !m.seen);
                self.set_flag_targets(FlagKind::Seen, any_unread);
            }
            Action::MarkRead(on) => self.set_flag_targets(FlagKind::Seen, on),
            Action::ToggleStar => {
                let ts = self.targets();
                let all = !ts.is_empty() && ts.iter().all(|m| m.flagged);
                self.set_flag_targets(FlagKind::Flagged, !all);
            }
            Action::SaveAttachment(i) => {
                if let Some((name, data)) = self.reader.as_ref().and_then(|r| r.attachments.get(i)) {
                    if let Some(path) = rfd::FileDialog::new().set_file_name(name.as_str()).save_file() {
                        match std::fs::write(&path, data) {
                            Ok(()) => self.toast(format!("Salvo em {}", path.display())),
                            Err(e) => self.toast(format!("Erro ao salvar: {e}")),
                        }
                    }
                }
            }
            Action::LoadOlder => match &self.sel.view {
                View::Role(r) if *r != "flagged" => {
                    for (a, f) in self.role_folders(r, self.sel.account.as_deref()) {
                        self.send_cmd(&a, Cmd::LoadOlder(f));
                    }
                }
                View::Folder(f) => {
                    if let Some(a) = &self.sel.account {
                        self.send_cmd(a, Cmd::LoadOlder(f.clone()));
                    }
                }
                _ => {}
            },
            Action::ServerSearch => {
                let q = self.search.trim().to_string();
                if q.is_empty() {
                    return;
                }
                let folders = self.scope_folders();
                let nonce = self.next_id();
                self.server_search = Some(ServerSearch { nonce, query: q.clone(), pending: folders.len(), hits: Vec::new(), error: None });
                for (a, f) in folders {
                    self.send_cmd(&a, Cmd::Search { nonce, folder: f, query: q.clone() });
                }
            }
            Action::ShowImages => {
                if let Some(r) = self.reader.as_mut() {
                    r.allow_images = true;
                }
            }
            Action::ToggleText => {
                if let Some(r) = self.reader.as_mut() {
                    r.as_text = !r.as_text;
                }
            }
            Action::EditDraft => self.edit_draft(),
            Action::QuickReply => self.quick_reply_send(),
            Action::AddAccount => self.screen = Screen::Account(Box::new(AccountForm::new())),
            Action::EditAccount(id) => {
                if let Some(a) = self.account(&id) {
                    self.screen = Screen::Account(Box::new(AccountForm::from_account(a)));
                }
            }
            Action::RemoveAccount(id) => self.remove_account(&id),
            Action::OpenSettings(section) => {
                self.screen = Screen::Settings;
                if let Some(s) = section {
                    self.settings_section = s;
                    self.settings_scroll = Some(s);
                }
            }
            Action::CloseScreen => {
                self.screen = Screen::Main;
                self.confirm_remove = None;
            }
            Action::ConnectAccount { save_anyway } => {
                if save_anyway {
                    self.save_account();
                } else {
                    self.test_account();
                }
            }
            Action::OAuthLogin(provider) => self.oauth_login(provider),
            Action::CheckUpdate => {
                self.update = UpdState::Checking;
                let (tx, ctx) = (self.ev_tx.clone(), self.ctx.clone());
                std::thread::spawn(move || {
                    let result = crate::updater::check().map_err(|e| format!("{e:#}"));
                    let _ = tx.send(Event::UpdateChecked { manual: true, result });
                    ctx.request_repaint();
                });
            }
            Action::InstallUpdate => {
                let UpdState::Available(info) = self.update.clone() else { return };
                self.update = UpdState::Downloading(info.version.clone());
                let (tx, ctx) = (self.ev_tx.clone(), self.ctx.clone());
                std::thread::spawn(move || {
                    let r = crate::updater::install(&info).map_err(|e| format!("{e:#}"));
                    let _ = tx.send(Event::UpdateInstalled(r));
                    ctx.request_repaint();
                });
            }
            Action::RestartForUpdate => {
                // rascunhos abertos vão para o servidor antes de reiniciar
                for c in self.composes.iter_mut() {
                    c.close = Some(true);
                }
                self.close_composes();
                match crate::updater::restart() {
                    Ok(()) => self.ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                    Err(e) => self.toast(format!("Não foi possível reiniciar: {e}")),
                }
            }
            Action::SettingsChanged => {
                self.settings.save();
                self.cfg.poll_secs.store(self.settings.poll_minutes as u64 * 60, Ordering::Relaxed);
                self.cfg.prefetch.store(self.settings.prefetch_previews, Ordering::Relaxed);
                self.cfg.push.store(self.settings.push, Ordering::Relaxed);
                if let Err(e) = crate::settings::set_autostart(self.settings.start_with_windows) {
                    self.toast(format!("Não foi possível alterar a inicialização com o Windows: {e}"));
                }
            }
        }
    }

    fn click(&mut self, i: usize, ctrl: bool, shift: bool) {
        let Some(m) = self.messages.get(i) else { return };
        let key = MsgKey::of(m);
        if shift {
            let a = self.anchor.or_else(|| self.cur_index()).unwrap_or(i);
            let (lo, hi) = (a.min(i), a.max(i));
            self.selected = self.messages[lo..=hi].iter().map(MsgKey::of).collect();
        } else if ctrl {
            if self.selected.is_empty() {
                if let Some(c) = self.cur.clone() {
                    self.selected.insert(c);
                }
            }
            if !self.selected.remove(&key) {
                self.selected.insert(key);
            }
            self.anchor = Some(i);
        } else {
            self.selected.clear();
            self.anchor = Some(i);
            self.open_message(i);
            return;
        }
        if self.selected.len() == 1 {
            let k = self.selected.iter().next().cloned().unwrap();
            self.selected.clear();
            if let Some(j) = self.messages.iter().position(|m| MsgKey::of(m) == k) {
                self.open_message(j);
            }
        }
    }

    fn signature_block(&self) -> String {
        let s = self.settings.signature.trim();
        if s.is_empty() {
            String::new()
        } else {
            format!("\n\n--\n{s}")
        }
    }

    /// Marca/desmarca lida ou estrela em todas as mensagens-alvo.
    fn set_flag_targets(&mut self, kind: FlagKind, on: bool) {
        let ts = self.targets();
        let mut groups: HashMap<(String, String), Vec<u32>> = HashMap::new();
        for t in &ts {
            let Some(m) = self.messages.iter_mut().find(|m| MsgKey::of(m) == MsgKey::of(t)) else { continue };
            match kind {
                FlagKind::Seen => {
                    if m.seen == on {
                        continue;
                    }
                    m.seen = on;
                    let _ = self.store.set_seen(&m.account, &m.folder, m.uid, on);
                    let _ = self.store.adjust_unseen(&m.account, &m.folder, if on { -1 } else { 1 });
                }
                FlagKind::Flagged => {
                    if m.flagged == on {
                        continue;
                    }
                    m.flagged = on;
                    let _ = self.store.set_flagged(&m.account, &m.folder, m.uid, on);
                }
            }
            groups.entry((m.account.clone(), m.folder.clone())).or_default().push(m.uid);
        }
        for ((acc, folder), uids) in groups {
            self.refresh_folders(&acc);
            self.send_cmd(&acc, Cmd::SetFlags { folder, uids, flag: kind, on });
        }
        if matches!(kind, FlagKind::Flagged) && self.current_role() == "flagged" && !on {
            self.reload_messages();
        }
    }

    fn open_message(&mut self, i: usize) {
        let Some(m) = self.messages.get(i).cloned() else { return };
        let key = MsgKey::of(&m);
        if self.cur.as_ref() == Some(&key) && self.reader.is_some() {
            return;
        }
        self.cur = Some(key);
        if self.quick_sending.is_none() {
            self.quick_reply.clear();
        }
        match self.store.get_raw(&m.account, &m.folder, m.uid) {
            Ok(Some(raw)) => self.reader = Some(Reader::parse(&m, &raw)),
            _ => {
                self.reader = Some(Reader::loading(&m));
                self.send_cmd(&m.account, Cmd::FetchBody { folder: m.folder.clone(), uid: m.uid });
            }
        }
        if !m.seen && self.settings.mark_read_on_open {
            let saved = std::mem::take(&mut self.selected);
            self.set_flag_targets(FlagKind::Seen, true);
            self.selected = saved;
        }
    }

    /// Tira as mensagens-alvo da lista (de forma otimista) e manda o servidor
    /// apagar / arquivar / mover.
    fn remove_targets(&mut self, op: RemoveOp) {
        let ts = self.targets();
        if ts.is_empty() {
            return;
        }
        let first = ts.iter().filter_map(|t| self.messages.iter().position(|m| MsgKey::of(m) == MsgKey::of(t))).min().unwrap_or(0);
        let mut groups: HashMap<(String, String), Vec<&MsgSummary>> = HashMap::new();
        for t in &ts {
            groups.entry((t.account.clone(), t.folder.clone())).or_default().push(t);
        }
        let mut done = 0;
        let mut skipped = 0;
        for ((acc, folder), ms) in groups {
            let uids: Vec<u32> = ms.iter().map(|m| m.uid).collect();
            let cmd = match &op {
                RemoveOp::Delete => Cmd::Delete { folder: folder.clone(), uids: uids.clone() },
                RemoveOp::Archive => {
                    match self.role_folders("archive", Some(&acc)).into_iter().next().map(|(_, f)| f).filter(|d| *d != folder) {
                        Some(dest) => Cmd::Move { folder: folder.clone(), uids: uids.clone(), dest },
                        None => {
                            skipped += uids.len();
                            continue;
                        }
                    }
                }
                RemoveOp::MoveTo(dest) => {
                    if *dest == folder {
                        skipped += uids.len();
                        continue;
                    }
                    Cmd::Move { folder: folder.clone(), uids: uids.clone(), dest: dest.clone() }
                }
            };
            let _ = self.store.delete_uids(&acc, &folder, &uids);
            let unseen = ms.iter().filter(|m| !m.seen).count() as i64;
            if unseen > 0 {
                let _ = self.store.adjust_unseen(&acc, &folder, -unseen);
            }
            self.refresh_folders(&acc);
            self.send_cmd(&acc, cmd);
            done += uids.len();
        }
        if let Some(ss) = self.server_search.as_mut() {
            let gone: HashSet<MsgKey> = ts.iter().map(MsgKey::of).collect();
            ss.hits.retain(|k| !gone.contains(k));
        }
        let single = self.selected.is_empty();
        self.selected.clear();
        if done > 0 {
            self.cur = None;
            self.reader = None;
            self.reload_messages();
            if single && !self.messages.is_empty() {
                self.open_message(first.min(self.messages.len() - 1));
            }
        }
        let what = |n: usize| if n == 1 { "1 mensagem".to_string() } else { format!("{n} mensagens") };
        match op {
            RemoveOp::Archive if skipped > 0 && done == 0 => self.toast("Esta conta não tem pasta de Arquivo"),
            RemoveOp::Archive => self.toast(format!("{} arquivada(s)", what(done))),
            RemoveOp::Delete if done > 1 => self.toast(format!("{} na Lixeira", what(done))),
            RemoveOp::MoveTo(_) if done > 0 => self.toast(format!("{} movida(s)", what(done))),
            _ => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn open_compose(
        &mut self,
        account: String,
        to: &str,
        cc: &str,
        subject: &str,
        body: String,
        attachments: Vec<(String, Vec<u8>)>,
        in_reply_to: Option<String>,
    ) -> u64 {
        let id = self.next_id();
        self.refresh_contacts();
        self.composes.push(Compose {
            id,
            account,
            to: to.into(),
            show_cc: !cc.is_empty(),
            cc: cc.into(),
            bcc: String::new(),
            show_bcc: false,
            subject: subject.into(),
            body,
            attachments,
            in_reply_to,
            sending: false,
            error: None,
            open: true,
            focused: false,
            draft: None,
            saving_draft: false,
            dirty: false,
            rich: false,
            cursor: (0, 0),
            close: None,
            sugg_hover: [false; 3],
        });
        id
    }

    fn edit_draft(&mut self) {
        let Some(r) = &self.reader else { return };
        if r.loading {
            return;
        }
        let k = r.key.clone();
        let (to, cc, subject, text, atts) = (r.to.clone(), r.cc.clone(), r.subject.clone(), r.text.clone(), r.attachments.clone());
        let id = self.open_compose(k.account.clone(), &to, &cc, &subject, text, atts, None);
        if let Some(c) = self.composes.iter_mut().find(|c| c.id == id) {
            c.draft = Some((k.folder, k.uid));
        }
    }

    /// Fecha janelas de nova mensagem pedidas pela UI (salvando ou descartando o rascunho).
    pub fn close_composes(&mut self) {
        let mut cmds = Vec::new();
        for c in self.composes.iter_mut().filter(|c| c.close.is_some()) {
            let save = c.close.take().unwrap();
            c.open = false;
            if save && c.dirty && c.has_content() {
                cmds.push((c.account.clone(), Cmd::SaveDraft(Box::new(c.outgoing()))));
            } else if !save {
                if let Some((folder, uid)) = c.draft.clone() {
                    cmds.push((c.account.clone(), Cmd::DeleteDraft { folder, uid }));
                }
            }
        }
        self.composes.retain(|c| c.open);
        for (acc, cmd) in cmds {
            self.send_cmd(&acc, cmd);
        }
    }

    pub fn save_draft(&mut self, id: u64) {
        let Some(c) = self.composes.iter_mut().find(|c| c.id == id) else { return };
        if c.saving_draft {
            return;
        }
        c.saving_draft = true;
        c.dirty = false;
        let (acc, out) = (c.account.clone(), c.outgoing());
        self.send_cmd(&acc, Cmd::SaveDraft(Box::new(out)));
    }

    #[allow(clippy::type_complexity)]
    fn reply_parts(&self, all: bool) -> Option<(String, String, String, String, Option<String>)> {
        let r = self.reader.as_ref()?;
        let me = self.account(&r.key.account).map(|a| a.email.to_lowercase()).unwrap_or_default();
        let subject = if r.subject.to_lowercase().starts_with("re:") { r.subject.clone() } else { format!("Re: {}", r.subject) };
        let mut cc = String::new();
        if all {
            let mut seen = HashSet::new();
            seen.insert(me);
            seen.insert(r.from_addr.to_lowercase());
            let list: Vec<String> = r
                .to
                .split(", ")
                .chain(r.cc.split(", "))
                .map(extract_addr)
                .filter(|a| a.contains('@') && seen.insert(a.to_lowercase()))
                .collect();
            cc = list.join(", ");
        }
        let quoted: String = r.text.lines().map(|l| format!("> {l}\n")).collect();
        let quote = format!("\n\nEm {}, {} escreveu:\n{}", full_date(r.date), r.sender(), quoted);
        Some((r.from_addr.clone(), cc, subject, quote, Some(r.message_id.clone())))
    }

    fn reply(&mut self, all: bool) {
        let Some((to, cc, subject, quote, irt)) = self.reply_parts(all) else { return };
        let account = self.reader.as_ref().unwrap().key.account.clone();
        let body = format!("{}{}", self.signature_block(), quote);
        self.open_compose(account, &to, &cc, &subject, body, Vec::new(), irt);
    }

    fn quick_reply_send(&mut self) {
        if self.quick_reply.trim().is_empty() || self.quick_sending.is_some() {
            return;
        }
        let Some((to, _, subject, quote, irt)) = self.reply_parts(false) else { return };
        let account = self.reader.as_ref().unwrap().key.account.clone();
        let id = self.next_id();
        let out = Outgoing {
            compose_id: id,
            to,
            subject,
            body: format!("{}{}{}", self.quick_reply.trim_end(), self.signature_block(), quote),
            in_reply_to: irt,
            ..Default::default()
        };
        self.quick_sending = Some(id);
        self.send_cmd(&account, Cmd::Send(Box::new(out)));
    }

    fn forward(&mut self) {
        let Some(r) = &self.reader else { return };
        let subject = format!("Enc: {}", r.subject);
        let body = format!(
            "{}\n\n---------- Mensagem encaminhada ----------\nDe: {} <{}>\nData: {}\nAssunto: {}\nPara: {}\n\n{}",
            self.signature_block(),
            r.from_name,
            r.from_addr,
            full_date(r.date),
            r.subject,
            r.to,
            r.text
        );
        let (account, atts) = (r.key.account.clone(), r.attachments.clone());
        self.open_compose(account, "", "", &subject, body, atts, None);
    }

    pub fn send_compose(&mut self, id: u64) {
        let Some(c) = self.composes.iter_mut().find(|c| c.id == id) else { return };
        c.sending = true;
        c.error = None;
        let out = c.outgoing();
        match self.workers.get(&c.account) {
            Some(tx) => {
                let _ = tx.send(Cmd::Send(Box::new(out)));
            }
            None => {
                c.sending = false;
                c.error = Some("Escolha a conta de envio.".into());
            }
        }
    }

    /// Clique num link dentro de um e-mail HTML.
    fn open_link(&mut self, url: &str) {
        if let Some(rest) = url.strip_prefix("mailto:").or_else(|| url.strip_prefix("MAILTO:")) {
            let (addr, query) = rest.split_once('?').unwrap_or((rest, ""));
            let mut subject = String::new();
            for kv in query.split('&') {
                if let Some(v) = kv.strip_prefix("subject=") {
                    subject = v.replace("%20", " ").replace('+', " ");
                }
            }
            let account = self.reader.as_ref().map(|r| r.key.account.clone()).or_else(|| self.accounts.first().map(|a| a.id.clone()));
            if let Some(account) = account {
                let body = self.signature_block();
                self.open_compose(account, &addr.replace("%40", "@"), "", &subject, body, Vec::new(), None);
            }
        } else if let Err(e) = opener::open_browser(url) {
            self.toast(format!("Não foi possível abrir o link: {e}"));
        }
    }

    fn oauth_login(&mut self, provider: &'static str) {
        let nonce = self.next_id();
        let (id, secret) = match provider {
            "google" => (self.settings.google_client_id.clone(), self.settings.google_client_secret.clone()),
            _ => (self.settings.ms_client_id.clone(), String::new()),
        };
        let Screen::Account(f) = &mut self.screen else { return };
        if id.trim().is_empty() {
            f.result = Some(Err("Cadastre o Client ID em Configurações → Login moderno (OAuth) antes de entrar.".into()));
            return;
        }
        f.oauth_wait = Some(nonce);
        f.result = None;
        let tx = self.ev_tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let result = crate::oauth::login(provider, &id, &secret).map(Box::new).map_err(|e| format!("{e:#}"));
            let _ = tx.send(Event::OAuthDone { nonce, result });
            ctx.request_repaint();
        });
    }

    fn test_account(&mut self) {
        let nonce = self.next_id();
        let Screen::Account(f) = &mut self.screen else { return };
        match f.to_account(String::from("test")) {
            Err(e) => f.result = Some(Err(e)),
            Ok(acc) => {
                f.busy = true;
                f.result = None;
                f.test_failed = false;
                f.nonce = nonce;
                let tx = self.ev_tx.clone();
                let ctx = self.ctx.clone();
                std::thread::spawn(move || {
                    let result = worker::test_account(&acc).map_err(|e| format!("{e:#}"));
                    let _ = tx.send(Event::TestResult { nonce, result });
                    ctx.request_repaint();
                });
            }
        }
    }

    fn save_account(&mut self) {
        let Screen::Account(f) = &mut self.screen else { return };
        let id = f.editing.clone().unwrap_or_else(account::new_id);
        let acc = match f.to_account(id.clone()) {
            Ok(a) => a,
            Err(e) => {
                f.result = Some(Err(e));
                return;
            }
        };
        let mut list = self.accounts.clone();
        let mut server_changed = false;
        if let Some(pos) = list.iter().position(|a| a.id == id) {
            server_changed = list[pos].imap_host != acc.imap_host || list[pos].username != acc.username;
            list[pos] = acc.clone();
        } else {
            list.push(acc.clone());
        }
        if let Err(e) = self.vault.save(&list) {
            f.result = Some(Err(format!("Erro ao salvar no cofre: {e:#}")));
            return;
        }
        self.accounts = list;
        if let Some(tx) = self.workers.remove(&id) {
            let _ = tx.send(Cmd::Shutdown);
        }
        if server_changed {
            let _ = self.store.delete_account(&id);
        }
        self.status.remove(&id);
        self.refresh_folders(&id);
        self.spawn_worker(acc);
        self.screen = Screen::Main;
        self.reload_messages();
        self.toast("Conta conectada · credenciais criptografadas");
    }

    fn remove_account(&mut self, id: &str) {
        let list: Vec<Account> = self.accounts.iter().filter(|a| a.id != id).cloned().collect();
        if let Err(e) = self.vault.save(&list) {
            self.toast(format!("Erro ao salvar no cofre: {e:#}"));
            return;
        }
        self.accounts = list;
        if let Some(tx) = self.workers.remove(id) {
            let _ = tx.send(Cmd::Shutdown);
        }
        let _ = self.store.delete_account(id);
        self.folders.remove(id);
        self.status.remove(id);
        if self.sel.account.as_deref() == Some(id) {
            self.sel = Sel { view: View::Role("inbox"), account: None };
        }
        if self.cur.as_ref().is_some_and(|k| k.account == id) {
            self.cur = None;
            self.reader = None;
        }
        self.confirm_remove = None;
        self.reload_messages();
    }

    // ------------------------------------------------------------------ quadro

    fn update(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        self.process_events();

        let pal = match self.settings.theme {
            ThemeChoice::Claro => theme::CLARO,
            ThemeChoice::Escuro => theme::ESCURO,
            ThemeChoice::Sistema => match ctx.system_theme() {
                Some(egui::Theme::Light) => theme::CLARO,
                _ => theme::ESCURO,
            },
        };
        if self.applied != Some(pal) {
            theme::apply(ctx, &pal);
            self.applied = Some(pal);
        }
        self.pal = pal;

        self.web_rect = None;
        self.overlay = false;
        let mut act: Vec<Action> = Vec::new();
        match self.screen {
            Screen::Main => self.main_screen(ctx, &mut act),
            Screen::Account(_) => self.account_screen(ctx, &mut act),
            Screen::Settings => self.settings_screen(ctx, &mut act),
        }
        self.compose_windows(ctx);
        self.close_composes();
        theme::window_outline(ctx, &self.pal);
        theme::resize_edges(ctx);

        for a in act {
            self.apply(a);
        }

        // e-mail em HTML (janela filha do WebView2 sobre a área de leitura)
        let overlay = self.overlay || ctx.memory(|m| m.any_popup_open());
        let show = match (&self.reader, self.web_rect) {
            (Some(r), Some(rect)) if !overlay && matches!(self.screen, Screen::Main) && self.selected.is_empty() => {
                r.html.as_ref().map(|h| (rect, h.clone(), r.allow_images || self.settings.remote_images, r.key.clone()))
            }
            _ => None,
        };
        match show {
            Some((rect, html, images, key)) => {
                let ppp = ctx.pixels_per_point();
                let px = [rect.min.x * ppp, rect.min.y * ppp, rect.width() * ppp, rect.height() * ppp];
                let id = format!("{}/{}/{}/{}", key.account, key.folder, key.uid, images);
                self.web.show(frame, px, &id, || crate::mime::reader_page(&html, images));
            }
            None => self.web.hide(),
        }
        for url in self.web.take_links() {
            self.open_link(&url);
        }
    }

    /// O leitor deve usar o HTML (e não o texto) para esta mensagem?
    pub fn wants_html(&self) -> bool {
        self.settings.show_html
            && self.web.failed.is_none()
            && self.reader.as_ref().is_some_and(|r| r.html.is_some() && !r.as_text && !r.loading)
    }
}
