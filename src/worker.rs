//! Um worker (thread) por conta: mantém a sessão IMAP aberta, sincroniza para o
//! cache SQLite e envia via SMTP. A UI nunca bloqueia esperando a rede.
//!
//! Cada conta tem ainda uma segunda conexão em IMAP IDLE, que avisa na hora
//! quando chega e-mail novo na Entrada (push), sem esperar o intervalo de sincronização.

use crate::account::{Account, OAuth, Security};
use crate::oauth;
use crate::store::{CacheKey, FolderInfo, NewHeader, Store};
use crate::utf7;
use anyhow::{anyhow, bail, Context, Result};
use eframe::egui;
use imap::extensions::idle::WaitOutcome;
use imap::types::{Flag, NameAttribute, StatusAttribute, UnsolicitedResponse};
use mail_parser::{Address, MessageParser, MimeHeaders};
use std::collections::HashMap;
use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type ImapSession = imap::Session<native_tls::TlsStream<TcpStream>>;

/// Quantas mensagens baixar (cabeçalhos) na primeira sincronização de uma pasta.
const INITIAL_SYNC: usize = 300;
/// Quantas mensagens antigas buscar ao clicar em "carregar mais".
const OLDER_BATCH: usize = 300;
/// Quantas prévias (corpos) baixar por sincronização de pasta.
const PREFETCH: u32 = 40;
const PREFETCH_MAX_SIZE: u32 = 512 * 1024;
/// Máximo de resultados trazidos por uma busca no servidor (por pasta).
const SEARCH_MAX: usize = 300;

/// Configuração compartilhada entre a UI e os workers.
pub struct SyncCfg {
    /// 0 = só manualmente
    pub poll_secs: AtomicU64,
    pub prefetch: AtomicBool,
    pub push: AtomicBool,
}

impl SyncCfg {
    pub fn new(poll_minutes: u32, prefetch: bool, push: bool) -> Arc<Self> {
        Arc::new(Self {
            poll_secs: AtomicU64::new(poll_minutes as u64 * 60),
            prefetch: AtomicBool::new(prefetch),
            push: AtomicBool::new(push),
        })
    }
}

#[derive(Clone, Default)]
pub struct Outgoing {
    pub compose_id: u64,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub body: String,
    /// Corpo com marcações (**negrito** etc.): envia também uma versão HTML.
    pub rich: bool,
    pub attachments: Vec<(String, Vec<u8>)>,
    pub in_reply_to: Option<String>,
    /// Rascunho salvo no servidor que esta mensagem substitui (pasta, UID).
    pub draft: Option<(String, u32)>,
}

#[derive(Clone, Copy)]
pub enum FlagKind {
    Seen,
    Flagged,
}

impl FlagKind {
    fn imap(self) -> &'static str {
        match self {
            FlagKind::Seen => "\\Seen",
            FlagKind::Flagged => "\\Flagged",
        }
    }
}

pub enum Cmd {
    SyncAll,
    SyncFolder(String),
    /// A conexão IDLE viu mudança na Entrada.
    InboxChanged,
    LoadOlder(String),
    FetchBody { folder: String, uid: u32 },
    SetFlags { folder: String, uids: Vec<u32>, flag: FlagKind, on: bool },
    Delete { folder: String, uids: Vec<u32> },
    Move { folder: String, uids: Vec<u32>, dest: String },
    Search { nonce: u64, folder: String, query: String },
    Send(Box<Outgoing>),
    SaveDraft(Box<Outgoing>),
    DeleteDraft { folder: String, uid: u32 },
    Nop,
    Shutdown,
}

pub enum Event {
    Status { account: String, text: String, error: bool },
    FoldersUpdated { account: String },
    FolderUpdated { account: String, folder: String },
    BodyReady { account: String, folder: String, uid: u32 },
    Sent { compose_id: u64 },
    SendFailed { compose_id: u64, error: String },
    DraftSaved { compose_id: u64, folder: String, uid: Option<u32> },
    DraftFailed { compose_id: u64, error: String },
    NewMail { account: String, count: usize, from: String, subject: String },
    SearchResult { nonce: u64, account: String, folder: String, uids: Vec<u32> },
    SearchFailed { nonce: u64, error: String },
    TokenRotated { account: String, refresh_token: String },
    TestResult { nonce: u64, result: Result<String, String> },
    OAuthDone { nonce: u64, result: Result<Box<oauth::LoginResult>, String> },
    UpdateChecked { manual: bool, result: Result<Option<crate::updater::UpdateInfo>, String> },
    UpdateInstalled(Result<(), String>),
}

#[derive(Clone)]
struct Emitter {
    account: String,
    tx: Sender<Event>,
    ctx: egui::Context,
}

impl Emitter {
    fn send(&self, e: Event) {
        let _ = self.tx.send(e);
        self.ctx.request_repaint();
    }
    fn status(&self, text: impl Into<String>) {
        self.send(Event::Status { account: self.account.clone(), text: text.into(), error: false });
    }
    fn error(&self, text: impl Into<String>) {
        self.send(Event::Status { account: self.account.clone(), text: text.into(), error: true });
    }
    fn folder_updated(&self, folder: &str) {
        self.send(Event::FolderUpdated { account: self.account.clone(), folder: folder.to_string() });
    }
}

// ---------------------------------------------------------------------------
// Autenticação (senha ou OAuth2, com o access token compartilhado entre as conexões)

pub struct Auth {
    acc: Account,
    oauth: Mutex<Option<OAuth>>,
    token: Mutex<Option<(String, Instant)>>,
    em: Option<Emitter>,
}

impl Auth {
    fn new(acc: Account, em: Option<Emitter>) -> Arc<Self> {
        Arc::new(Self { oauth: Mutex::new(acc.oauth.clone()), acc, token: Mutex::new(None), em })
    }

    fn is_oauth(&self) -> bool {
        self.acc.oauth.is_some()
    }

    fn access_token(&self) -> Result<String> {
        let mut tok = self.token.lock().unwrap();
        if let Some((t, exp)) = tok.as_ref() {
            if Instant::now() + Duration::from_secs(120) < *exp {
                return Ok(t.clone());
            }
        }
        let mut o = self.oauth.lock().unwrap();
        let cur = o.as_ref().ok_or_else(|| anyhow!("conta sem OAuth"))?;
        let (access, ttl, new_refresh) = oauth::refresh(cur)?;
        if let Some(r) = new_refresh {
            if let Some(o) = o.as_mut() {
                o.refresh_token = r.clone();
            }
            if let Some(em) = &self.em {
                em.send(Event::TokenRotated { account: self.acc.id.clone(), refresh_token: r });
            }
        }
        *tok = Some((access.clone(), Instant::now() + ttl));
        Ok(access)
    }

    fn invalidate(&self) {
        *self.token.lock().unwrap() = None;
    }
}

fn connect(auth: &Auth) -> Result<ImapSession> {
    let acc = &auth.acc;
    let tls = native_tls::TlsConnector::builder().build()?;
    let host = acc.imap_host.trim();
    let client = match acc.imap_security {
        Security::Tls => {
            let addr = (host, acc.imap_port)
                .to_socket_addrs()
                .with_context(|| format!("servidor IMAP '{host}' não encontrado"))?
                .next()
                .ok_or_else(|| anyhow!("servidor IMAP '{host}' não encontrado"))?;
            let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(15))
                .with_context(|| format!("não foi possível conectar a {host}:{}", acc.imap_port))?;
            tcp.set_read_timeout(Some(Duration::from_secs(120)))?;
            tcp.set_write_timeout(Some(Duration::from_secs(60)))?;
            let stream = tls.connect(host, tcp).map_err(|e| anyhow!("TLS: {e}"))?;
            let mut c = imap::Client::new(stream);
            c.read_greeting()?;
            c
        }
        Security::StartTls => imap::connect_starttls((host, acc.imap_port), host, &tls)?,
    };
    if auth.is_oauth() {
        let token = auth.access_token()?;
        let x = oauth::XOAuth2 { user: acc.username.trim().to_string(), token };
        client.authenticate("XOAUTH2", &x).map_err(|(e, _)| {
            auth.invalidate();
            anyhow!("falha no login IMAP (OAuth): {e}")
        })
    } else {
        client.login(acc.username.trim(), &acc.password).map_err(|(e, _)| anyhow!("falha no login IMAP: {e}"))
    }
}

fn smtp_transport(auth: &Auth) -> Result<lettre::SmtpTransport> {
    use lettre::transport::smtp::authentication::{Credentials, Mechanism};
    let acc = &auth.acc;
    let host = acc.smtp_host.trim();
    let builder = match acc.smtp_security {
        Security::Tls => lettre::SmtpTransport::relay(host)?,
        Security::StartTls => lettre::SmtpTransport::starttls_relay(host)?,
    };
    let builder = builder.port(acc.smtp_port).timeout(Some(Duration::from_secs(30)));
    Ok(if auth.is_oauth() {
        builder
            .credentials(Credentials::new(acc.username.trim().to_string(), auth.access_token()?))
            .authentication(vec![Mechanism::Xoauth2])
            .build()
    } else {
        builder.credentials(Credentials::new(acc.username.trim().to_string(), acc.password.clone())).build()
    })
}

/// Testa login IMAP e conexão SMTP (usado na tela de adicionar conta).
pub fn test_account(acc: &Account) -> Result<String> {
    let auth = Auth::new(acc.clone(), None);
    let mut s = connect(&auth)?;
    let _ = s.logout();
    let smtp = smtp_transport(&auth)?;
    match smtp.test_connection() {
        Ok(true) => Ok("IMAP e SMTP OK".into()),
        Ok(false) => Ok("IMAP OK — SMTP não respondeu".into()),
        Err(e) => Err(anyhow!("IMAP OK, mas SMTP falhou: {e}")),
    }
}

// ---------------------------------------------------------------------------

pub fn spawn(account: Account, db_path: PathBuf, key: CacheKey, tx: Sender<Event>, ctx: egui::Context, cfg: Arc<SyncCfg>) -> Sender<Cmd> {
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let em = Emitter { account: account.id.clone(), tx, ctx };
    let auth = Auth::new(account.clone(), Some(em.clone()));

    // conexão de push (IDLE) — termina sozinha quando o worker some
    {
        let (auth, cmd_tx, cfg) = (auth.clone(), cmd_tx.clone(), cfg.clone());
        let _ = std::thread::Builder::new()
            .name(format!("idle-{}", account.email))
            .spawn(move || idle_loop(&auth, &cmd_tx, &cfg));
    }

    std::thread::Builder::new()
        .name(format!("imap-{}", account.email))
        .spawn(move || {
            let store = match Store::open(&db_path, &key) {
                Ok(s) => s,
                Err(e) => {
                    em.error(format!("Cache indisponível: {e}"));
                    return;
                }
            };
            drop(key);
            let mut w = Worker { acc: account, auth, store, session: None, selected: None, em, last_folder: "INBOX".into(), cfg };
            w.run(cmd_rx);
        })
        .expect("falha ao criar thread");
    cmd_tx
}

/// Mantém uma conexão em IDLE na Entrada e avisa o worker quando algo muda.
fn idle_loop(auth: &Auth, cmd: &Sender<Cmd>, cfg: &SyncCfg) {
    // dá tempo da primeira sincronização terminar antes de abrir a segunda conexão
    std::thread::sleep(Duration::from_secs(20));
    let mut backoff = 30;
    loop {
        if cmd.send(Cmd::Nop).is_err() {
            return;
        }
        if !cfg.push.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_secs(30));
            continue;
        }
        let r: Result<()> = (|| {
            let mut s = connect(auth)?;
            if !s.capabilities()?.has_str("IDLE") {
                let _ = s.logout();
                bail!("sem IDLE");
            }
            s.select("INBOX")?;
            backoff = 30;
            loop {
                if !cfg.push.load(Ordering::Relaxed) {
                    let _ = s.logout();
                    return Ok(());
                }
                let outcome = s.idle()?.wait_with_timeout(Duration::from_secs(240))?;
                // esvazia avisos acumulados
                while s.unsolicited_responses.try_recv().is_ok() {}
                let msg = match outcome {
                    WaitOutcome::MailboxChanged => Cmd::InboxChanged,
                    WaitOutcome::TimedOut => Cmd::Nop,
                };
                if cmd.send(msg).is_err() {
                    let _ = s.logout();
                    return Ok(());
                }
            }
        })();
        if let Err(e) = r {
            if e.to_string() == "sem IDLE" {
                return; // servidor não suporta push: fica só a sincronização periódica
            }
            std::thread::sleep(Duration::from_secs(backoff));
            backoff = (backoff * 2).min(600);
        }
    }
}

fn guess_role(name: &str) -> &'static str {
    let last = utf7::decode(name).to_lowercase();
    let last = last.rsplit(['/', '.']).next().unwrap_or("").trim().to_string();
    if name.eq_ignore_ascii_case("INBOX") {
        return "inbox";
    }
    match last.as_str() {
        "sent" | "sent items" | "sent mail" | "sent messages" | "enviados" | "enviadas" | "itens enviados" | "e-mails enviados"
        | "mensagens enviadas" => "sent",
        "drafts" | "draft" | "rascunhos" | "rascunho" => "drafts",
        "trash" | "deleted" | "deleted items" | "deleted messages" | "lixeira" | "lixo" | "itens excluídos" | "itens excluidos" => {
            "trash"
        }
        "spam" | "junk" | "junk e-mail" | "junk email" | "lixo eletrônico" | "lixo eletronico" => "junk",
        "archive" | "archives" | "arquivo" | "arquivados" | "arquivadas" => "archive",
        _ => "",
    }
}

fn fmt_addr(a: &mail_parser::Addr) -> String {
    match (a.name(), a.address()) {
        (Some(n), Some(e)) if !n.is_empty() => format!("{n} <{e}>"),
        (_, Some(e)) => e.to_string(),
        (Some(n), None) => n.to_string(),
        _ => String::new(),
    }
}

fn addr_list(a: Option<&Address>) -> String {
    a.map(|a| a.iter().map(fmt_addr).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ")).unwrap_or_default()
}

fn parse_header(uid: u32, raw: &[u8], seen: bool, flagged: bool, fallback_date: i64, size: u32) -> NewHeader {
    let mut h = NewHeader { uid, seen, flagged, date: fallback_date, size, ..Default::default() };
    if let Some(m) = MessageParser::default().parse_headers(raw) {
        h.subject = m.subject().unwrap_or("").trim().to_string();
        if let Some(f) = m.from().and_then(|f| f.first()) {
            h.from_name = f.name().unwrap_or("").to_string();
            h.from_addr = f.address().unwrap_or("").to_string();
        }
        h.to = addr_list(m.to());
        h.cc = addr_list(m.cc());
        if let Some(d) = m.date() {
            h.date = d.to_timestamp();
        }
        h.message_id = m.message_id().unwrap_or("").to_string();
        if let Some(ct) = m.content_type() {
            let sub = ct.subtype().unwrap_or("").to_ascii_lowercase();
            h.has_attach = ct.ctype().eq_ignore_ascii_case("multipart") && sub == "mixed";
        }
    }
    h
}

fn uid_set(uids: &[u32]) -> String {
    uids.iter().map(|u| u.to_string()).collect::<Vec<_>>().join(",")
}

/// String IMAP entre aspas.
fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace(['\r', '\n'], " "))
}

fn split_addrs(s: &str) -> Vec<String> {
    s.split([',', ';']).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()
}

struct Worker {
    acc: Account,
    auth: Arc<Auth>,
    store: Store,
    session: Option<ImapSession>,
    selected: Option<String>,
    em: Emitter,
    last_folder: String,
    cfg: Arc<SyncCfg>,
}

impl Worker {
    fn run(&mut self, rx: Receiver<Cmd>) {
        self.handle(Cmd::SyncAll);
        let mut last = Instant::now();
        loop {
            match rx.recv_timeout(Duration::from_secs(10)) {
                Ok(Cmd::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(Cmd::Nop) => {}
                Ok(cmd) => {
                    if matches!(cmd, Cmd::SyncAll | Cmd::SyncFolder(_)) {
                        last = Instant::now();
                    }
                    self.handle(cmd)
                }
                Err(RecvTimeoutError::Timeout) => {
                    let poll = self.cfg.poll_secs.load(Ordering::Relaxed);
                    if poll == 0 || last.elapsed() < Duration::from_secs(poll) {
                        continue;
                    }
                    last = Instant::now();
                    let f = self.last_folder.clone();
                    if !f.eq_ignore_ascii_case("INBOX") {
                        self.handle(Cmd::InboxChanged);
                    }
                    self.handle(Cmd::SyncFolder(f));
                }
            }
        }
        if let Some(mut s) = self.session.take() {
            let _ = s.logout();
        }
    }

    fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Send(out) => {
                let id = out.compose_id;
                match self.send(&out) {
                    Ok(()) => self.em.send(Event::Sent { compose_id: id }),
                    Err(e) => self.em.send(Event::SendFailed { compose_id: id, error: format!("{e:#}") }),
                }
                return;
            }
            Cmd::SaveDraft(out) => {
                let id = out.compose_id;
                let r = self.save_draft(&out).or_else(|_| {
                    self.reset();
                    self.save_draft(&out)
                });
                match r {
                    Ok((folder, uid)) => {
                        self.em.send(Event::DraftSaved { compose_id: id, folder, uid })
                    }
                    Err(e) => self.em.send(Event::DraftFailed { compose_id: id, error: format!("{e:#}") }),
                }
                return;
            }
            Cmd::Search { nonce, folder, query } => {
                let r = self.search(&folder, &query).or_else(|_| {
                    self.reset();
                    self.search(&folder, &query)
                });
                match r {
                    Ok(uids) => self.em.send(Event::SearchResult { nonce, account: self.acc.id.clone(), folder, uids }),
                    Err(e) => self.em.send(Event::SearchFailed { nonce, error: format!("{e:#}") }),
                }
                return;
            }
            _ => {}
        }
        if let Err(_first) = self.exec(&cmd) {
            // a conexão pode ter caído: reconecta e tenta mais uma vez
            self.reset();
            if let Err(e) = self.exec(&cmd) {
                self.reset();
                self.em.error(format!("{e:#}"));
            }
        }
    }

    fn reset(&mut self) {
        self.session = None;
        self.selected = None;
    }

    fn ensure_connected(&mut self) -> Result<()> {
        if self.session.is_none() {
            self.em.status("Conectando…");
            self.session = Some(connect(&self.auth)?);
            self.selected = None;
        }
        Ok(())
    }

    fn ensure_selected(&mut self, folder: &str) -> Result<()> {
        self.ensure_connected()?;
        if self.selected.as_deref() != Some(folder) {
            self.session.as_mut().unwrap().select(folder)?;
            self.selected = Some(folder.to_string());
        }
        Ok(())
    }

    fn drain_unsolicited(&mut self) -> HashMap<String, (u32, u32)> {
        let mut out = HashMap::new();
        if let Some(s) = self.session.as_mut() {
            while let Ok(r) = s.unsolicited_responses.try_recv() {
                if let UnsolicitedResponse::Status { mailbox, attributes } = r {
                    let (mut total, mut unseen) = (0, 0);
                    for a in attributes {
                        match a {
                            StatusAttribute::Messages(n) => total = n,
                            StatusAttribute::Unseen(n) => unseen = n,
                            _ => {}
                        }
                    }
                    out.insert(mailbox, (unseen, total));
                }
            }
        }
        out
    }

    fn exec(&mut self, cmd: &Cmd) -> Result<()> {
        match cmd {
            Cmd::SyncAll => {
                self.sync_folders()?;
                self.sync_folder("INBOX")?;
                let f = self.last_folder.clone();
                if !f.eq_ignore_ascii_case("INBOX") {
                    self.sync_folder(&f)?;
                }
                Ok(())
            }
            Cmd::SyncFolder(f) => {
                self.last_folder = f.clone();
                self.sync_folder(f)
            }
            Cmd::InboxChanged => self.sync_folder("INBOX"),
            Cmd::LoadOlder(f) => self.load_older(f),
            Cmd::FetchBody { folder, uid } => self.fetch_body(folder, *uid),
            Cmd::SetFlags { folder, uids, flag, on } => {
                self.ensure_selected(folder)?;
                let op = format!("{}FLAGS ({})", if *on { "+" } else { "-" }, flag.imap());
                self.session.as_mut().unwrap().uid_store(uid_set(uids), op)?;
                self.drain_unsolicited();
                Ok(())
            }
            Cmd::Delete { folder, uids } => self.delete(folder, uids),
            Cmd::Move { folder, uids, dest } => self.move_to(folder, uids, dest),
            Cmd::DeleteDraft { folder, uid } => {
                self.ensure_selected(folder)?;
                let s = self.session.as_mut().unwrap();
                s.uid_store(uid.to_string(), "+FLAGS (\\Deleted)")?;
                s.expunge()?;
                self.drain_unsolicited();
                self.store.delete_uids(&self.acc.id, folder, &[*uid])?;
                self.em.folder_updated(folder);
                Ok(())
            }
            Cmd::Send(_) | Cmd::SaveDraft(_) | Cmd::Search { .. } | Cmd::Nop | Cmd::Shutdown => Ok(()),
        }
    }

    fn sync_folders(&mut self) -> Result<()> {
        self.ensure_connected()?;
        self.em.status("Atualizando pastas…");
        let s = self.session.as_mut().unwrap();
        let mut folders = Vec::new();
        {
            let names = s.list(Some(""), Some("*"))?;
            for n in names.iter() {
                let name = n.name().to_string();
                let delim = n.delimiter().map(|d| d.to_string());
                let mut selectable = true;
                let mut role = String::new();
                for a in n.attributes() {
                    match a {
                        NameAttribute::NoSelect => selectable = false,
                        NameAttribute::Custom(c) => match c.to_ascii_lowercase().as_str() {
                            "\\sent" => role = "sent".into(),
                            "\\drafts" => role = "drafts".into(),
                            "\\trash" => role = "trash".into(),
                            "\\junk" => role = "junk".into(),
                            "\\archive" => role = "archive".into(),
                            "\\all" => role = "all".into(),
                            "\\flagged" => role = "flagged".into(),
                            "\\nonexistent" | "\\noselect" => selectable = false,
                            _ => {}
                        },
                        _ => {}
                    }
                }
                if name.eq_ignore_ascii_case("INBOX") {
                    role = "inbox".into();
                }
                if role.is_empty() {
                    role = guess_role(&name).into();
                }
                let last = match &delim {
                    Some(d) if !d.is_empty() => name.rsplit(d.as_str()).next().unwrap_or(&name).to_string(),
                    _ => name.clone(),
                };
                folders.push(FolderInfo { display: utf7::decode(&last), name, delim, role, unseen: 0, total: 0, selectable });
            }
        }
        // contagens (STATUS chega pelo canal de respostas não solicitadas no imap 2.x)
        for f in folders.iter().filter(|f| f.selectable) {
            let _ = s.status(&f.name, "(MESSAGES UNSEEN)");
        }
        let counts = self.drain_unsolicited();
        for f in folders.iter_mut() {
            if let Some((u, t)) = counts.get(&f.name) {
                f.unseen = *u;
                f.total = *t;
            }
        }
        self.store.upsert_folders(&self.acc.id, &folders)?;
        self.em.send(Event::FoldersUpdated { account: self.acc.id.clone() });
        Ok(())
    }

    fn fetch_headers(&mut self, folder: &str, uids: &[u32]) -> Result<()> {
        let acc = self.acc.id.clone();
        // mais novas primeiro: a lista já aparece enquanto o resto baixa
        for chunk in uids.rchunks(100) {
            let s = self.session.as_mut().unwrap();
            let fetches = s.uid_fetch(uid_set(chunk), "(UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[HEADER])")?;
            let mut rows = Vec::with_capacity(chunk.len());
            for f in fetches.iter() {
                let Some(uid) = f.uid else { continue };
                let flags = f.flags();
                let seen = flags.iter().any(|x| matches!(x, Flag::Seen));
                let flagged = flags.iter().any(|x| matches!(x, Flag::Flagged));
                let date = f.internal_date().map(|d| d.timestamp()).unwrap_or(0);
                rows.push(parse_header(uid, f.header().unwrap_or(b""), seen, flagged, date, f.size.unwrap_or(0)));
            }
            drop(fetches);
            self.store.insert_headers(&acc, folder, &rows)?;
            self.em.folder_updated(folder);
        }
        Ok(())
    }

    fn sync_folder(&mut self, folder: &str) -> Result<()> {
        self.ensure_connected()?;
        let acc = self.acc.id.clone();
        self.em.status(format!("Sincronizando {}…", utf7::decode(folder)));
        let mb = self.session.as_mut().unwrap().select(folder)?;
        self.selected = Some(folder.to_string());

        let uv = mb.uid_validity.unwrap_or(0);
        if self.store.uidvalidity(&acc, folder)? != Some(uv) {
            self.store.clear_folder(&acc, folder)?;
            self.store.set_uidvalidity(&acc, folder, uv)?;
        }

        let max = self.store.max_uid(&acc, folder)?;
        let new: Vec<u32> = if mb.exists == 0 {
            Vec::new()
        } else if max == 0 {
            let mut all: Vec<u32> = self.session.as_mut().unwrap().uid_search("ALL")?.into_iter().collect();
            all.sort_unstable();
            let k = all.len().saturating_sub(INITIAL_SYNC);
            all.split_off(k)
        } else {
            let mut v: Vec<u32> = self
                .session
                .as_mut()
                .unwrap()
                .uid_search(format!("UID {}:*", max + 1))?
                .into_iter()
                .filter(|u| *u > max)
                .collect();
            v.sort_unstable();
            v
        };
        if !new.is_empty() {
            self.fetch_headers(folder, &new)?;
            // aviso de e-mail novo (só na Entrada, e não na primeira sincronização)
            if max > 0 && folder.eq_ignore_ascii_case("INBOX") {
                let fresh: Vec<_> = self.store.get_many(&acc, folder, &new)?.into_iter().filter(|m| !m.seen).collect();
                if let Some(last) = fresh.iter().max_by_key(|m| m.date) {
                    let from = if last.from_name.is_empty() { last.from_addr.clone() } else { last.from_name.clone() };
                    self.em.send(Event::NewMail { account: acc.clone(), count: fresh.len(), from, subject: last.subject.clone() });
                }
            }
        }

        // sincroniza flags e remoções do que já está em cache
        let min = self.store.min_uid(&acc, folder)?;
        if mb.exists == 0 {
            self.store.clear_folder(&acc, folder)?;
        } else if min > 0 {
            let mut present: HashMap<u32, (bool, bool)> = HashMap::new();
            {
                let fetches = self.session.as_mut().unwrap().uid_fetch(format!("{min}:*"), "(UID FLAGS)")?;
                for f in fetches.iter() {
                    if let Some(uid) = f.uid {
                        let fl = f.flags();
                        present.insert(
                            uid,
                            (fl.iter().any(|x| matches!(x, Flag::Seen)), fl.iter().any(|x| matches!(x, Flag::Flagged))),
                        );
                    }
                }
            }
            let gone: Vec<u32> = self.store.cached_uids(&acc, folder)?.into_iter().filter(|u| !present.contains_key(u)).collect();
            self.store.delete_uids(&acc, folder, &gone)?;
            let flags: Vec<(u32, bool, bool)> = present.into_iter().map(|(u, (s, f))| (u, s, f)).collect();
            self.store.update_flags(&acc, folder, &flags)?;
        }

        if self.cfg.prefetch.load(Ordering::Relaxed) {
            self.prefetch_bodies(folder)?;
        }

        let unseen = self.session.as_mut().unwrap().uid_search("UNSEEN")?.len() as u32;
        self.store.set_folder_counts(&acc, folder, unseen, mb.exists)?;
        self.drain_unsolicited();
        self.em.folder_updated(folder);
        self.em.send(Event::FoldersUpdated { account: acc });
        self.em.status("Pronto");
        Ok(())
    }

    fn load_older(&mut self, folder: &str) -> Result<()> {
        let acc = self.acc.id.clone();
        let min = self.store.min_uid(&acc, folder)?;
        if min <= 1 {
            return Ok(());
        }
        self.ensure_selected(folder)?;
        self.em.status("Carregando mensagens antigas…");
        let mut older: Vec<u32> = self
            .session
            .as_mut()
            .unwrap()
            .uid_search(format!("UID 1:{}", min - 1))?
            .into_iter()
            .filter(|u| *u < min)
            .collect();
        older.sort_unstable();
        let k = older.len().saturating_sub(OLDER_BATCH);
        let batch = older.split_off(k);
        if !batch.is_empty() {
            self.fetch_headers(folder, &batch)?;
        }
        self.em.status("Pronto");
        Ok(())
    }

    /// Busca no servidor (assunto, remetente, destinatário e corpo) e baixa os
    /// cabeçalhos dos resultados que ainda não estão no cache.
    fn search(&mut self, folder: &str, query: &str) -> Result<Vec<u32>> {
        self.ensure_selected(folder)?;
        self.em.status("Buscando no servidor…");
        let q = quoted(query.trim());
        let criteria = if self.acc.is_gmail() {
            format!("X-GM-RAW {q}")
        } else {
            let base = format!("OR OR OR SUBJECT {q} FROM {q} TO {q} BODY {q}");
            if query.is_ascii() {
                base
            } else {
                format!("CHARSET UTF-8 {base}")
            }
        };
        let mut uids: Vec<u32> = self.session.as_mut().unwrap().uid_search(&criteria)?.into_iter().collect();
        uids.sort_unstable();
        let k = uids.len().saturating_sub(SEARCH_MAX);
        let uids = uids.split_off(k);
        let cached: std::collections::HashSet<u32> = self.store.cached_uids(&self.acc.id, folder)?.into_iter().collect();
        let missing: Vec<u32> = uids.iter().copied().filter(|u| !cached.contains(u)).collect();
        if !missing.is_empty() {
            self.fetch_headers(folder, &missing)?;
        }
        self.em.status("Pronto");
        Ok(uids)
    }

    fn fetch_body(&mut self, folder: &str, uid: u32) -> Result<()> {
        let acc = self.acc.id.clone();
        if self.store.get_raw(&acc, folder, uid)?.is_none() {
            self.ensure_selected(folder)?;
            let fetches = self.session.as_mut().unwrap().uid_fetch(uid.to_string(), "BODY.PEEK[]")?;
            let raw = fetches.iter().find_map(|f| f.body().map(|b| b.to_vec()));
            drop(fetches);
            match raw {
                Some(raw) => self.save_body(folder, uid, &raw)?,
                None => return Err(anyhow!("mensagem não encontrada no servidor")),
            }
        }
        self.em.send(Event::BodyReady { account: acc, folder: folder.to_string(), uid });
        Ok(())
    }

    fn save_body(&mut self, folder: &str, uid: u32, raw: &[u8]) -> Result<()> {
        let p = crate::mime::parse_body(raw);
        let snippet = crate::mime::snippet(&p.text);
        self.store.set_body(&self.acc.id, folder, uid, raw, &snippet, !p.attachments.is_empty())?;
        Ok(())
    }

    /// Baixa o corpo das mensagens mais recentes: prévia na lista e abertura instantânea.
    fn prefetch_bodies(&mut self, folder: &str) -> Result<()> {
        let uids = self.store.uids_needing_body(&self.acc.id, folder, PREFETCH, PREFETCH_MAX_SIZE)?;
        if uids.is_empty() {
            return Ok(());
        }
        for chunk in uids.chunks(10) {
            let mut bodies = Vec::new();
            {
                let fetches = self.session.as_mut().unwrap().uid_fetch(uid_set(chunk), "(UID BODY.PEEK[])")?;
                for f in fetches.iter() {
                    if let (Some(uid), Some(b)) = (f.uid, f.body()) {
                        bodies.push((uid, b.to_vec()));
                    }
                }
            }
            for (uid, raw) in bodies {
                self.save_body(folder, uid, &raw)?;
            }
            self.em.folder_updated(folder);
        }
        Ok(())
    }

    fn move_to(&mut self, folder: &str, uids: &[u32], dest: &str) -> Result<()> {
        let acc = self.acc.id.clone();
        self.ensure_selected(folder)?;
        let set = uid_set(uids);
        let s = self.session.as_mut().unwrap();
        if s.uid_mv(&set, dest).is_err() {
            s.uid_copy(&set, dest)?;
            s.uid_store(&set, "+FLAGS (\\Deleted)")?;
            s.expunge()?;
        }
        self.drain_unsolicited();
        self.store.delete_uids(&acc, folder, uids)?;
        self.em.folder_updated(folder);
        self.em.folder_updated(dest);
        Ok(())
    }

    fn delete(&mut self, folder: &str, uids: &[u32]) -> Result<()> {
        let acc = self.acc.id.clone();
        let trash = self.store.folder_with_role(&acc, "trash")?;
        self.ensure_selected(folder)?;
        let set = uid_set(uids);
        let s = self.session.as_mut().unwrap();
        match trash.as_deref() {
            Some(t) if t != folder => {
                if s.uid_mv(&set, t).is_err() {
                    s.uid_copy(&set, t)?;
                    s.uid_store(&set, "+FLAGS (\\Deleted)")?;
                    s.expunge()?;
                }
            }
            _ => {
                s.uid_store(&set, "+FLAGS (\\Deleted)")?;
                s.expunge()?;
            }
        }
        self.drain_unsolicited();
        self.store.delete_uids(&acc, folder, uids)?;
        self.em.folder_updated(folder);
        if let Some(t) = trash {
            if t != folder {
                self.em.folder_updated(&t);
            }
        }
        Ok(())
    }

    /// Monta a mensagem (texto, versão HTML opcional, anexos). Para rascunhos,
    /// destinatários podem faltar.
    fn build_message(&self, out: &Outgoing, draft: bool, message_id: Option<String>) -> Result<lettre::Message> {
        use lettre::message::{header::ContentType, Attachment, Mailbox, MultiPart, SinglePart};
        let from = Mailbox::new(
            Some(self.acc.display_name.clone()).filter(|n| !n.is_empty()),
            self.acc.email.trim().parse().context("e-mail do remetente inválido")?,
        );
        let mut b = lettre::Message::builder().from(from.clone()).subject(out.subject.clone());
        if let Some(id) = message_id {
            b = b.message_id(Some(id));
        }
        let to = split_addrs(&out.to);
        if to.is_empty() && !draft {
            bail!("informe pelo menos um destinatário");
        }
        let parse = |a: &str, what: &str| -> Result<Mailbox> {
            match a.parse() {
                Ok(m) => Ok(m),
                Err(_) if draft => Ok(from.clone()),
                Err(_) => Err(anyhow!("{what} inválido: {a}")),
            }
        };
        for a in &to {
            b = b.to(parse(a, "destinatário")?);
        }
        for a in split_addrs(&out.cc) {
            b = b.cc(parse(&a, "Cc")?);
        }
        for a in split_addrs(&out.bcc) {
            b = b.bcc(parse(&a, "Cco")?);
        }
        if draft {
            // rascunho sem destinatário: o envelope SMTP não é usado, mas o lettre exige um
            b = b.envelope(lettre::address::Envelope::new(Some(from.email.clone()), vec![from.email.clone()])?);
        }
        if let Some(r) = &out.in_reply_to {
            if !r.is_empty() {
                let id = if r.starts_with('<') { r.clone() } else { format!("<{r}>") };
                b = b.in_reply_to(id.clone()).references(id);
            }
        }
        let text_part = if out.rich {
            MultiPart::alternative()
                .singlepart(SinglePart::plain(out.body.clone()))
                .singlepart(SinglePart::html(crate::mime::markdown_to_html(&out.body)))
        } else {
            MultiPart::mixed().singlepart(SinglePart::plain(out.body.clone()))
        };
        let msg = if out.attachments.is_empty() {
            if out.rich {
                b.multipart(text_part)?
            } else {
                b.header(ContentType::TEXT_PLAIN).body(out.body.clone())?
            }
        } else {
            let mut mp = if out.rich { MultiPart::mixed().multipart(text_part) } else { text_part };
            for (name, data) in &out.attachments {
                let ct = ContentType::parse("application/octet-stream").unwrap();
                mp = mp.singlepart(Attachment::new(name.clone()).body(data.clone(), ct));
            }
            b.multipart(mp)?
        };
        Ok(msg)
    }

    fn send(&mut self, out: &Outgoing) -> Result<()> {
        use lettre::Transport;
        self.em.status("Enviando…");
        let msg = self.build_message(out, false, None)?;
        let r = smtp_transport(&self.auth)?.send(&msg);
        if let Err(e) = r {
            // token pode ter expirado no meio do caminho
            if self.auth.is_oauth() {
                self.auth.invalidate();
                smtp_transport(&self.auth)?.send(&msg).context("falha no envio SMTP")?;
            } else {
                return Err(anyhow!(e).context("falha no envio SMTP"));
            }
        }

        let r: Result<()> = (|| {
            // Gmail já salva a cópia em "Enviados" sozinho; nos outros, salvamos via IMAP.
            if !self.acc.is_gmail() {
                if let Some(sent) = self.store.folder_with_role(&self.acc.id, "sent")? {
                    self.ensure_connected()?;
                    self.session.as_mut().unwrap().append_with_flags(&sent, msg.formatted(), &[Flag::Seen])?;
                    self.drain_unsolicited();
                }
            }
            // o rascunho que deu origem à mensagem não é mais necessário
            if let Some((folder, uid)) = &out.draft {
                self.exec(&Cmd::DeleteDraft { folder: folder.clone(), uid: *uid })?;
            }
            Ok(())
        })();
        if let Err(e) = r {
            self.reset();
            self.em.error(format!("Enviado, mas não foi possível atualizar as pastas: {e:#}"));
            return Ok(());
        }
        self.em.status("Mensagem enviada");
        Ok(())
    }

    /// Grava o rascunho na pasta Rascunhos do servidor, substituindo o anterior.
    fn save_draft(&mut self, out: &Outgoing) -> Result<(String, Option<u32>)> {
        let folder = self
            .store
            .folder_with_role(&self.acc.id, "drafts")?
            .ok_or_else(|| anyhow!("esta conta não tem pasta de Rascunhos"))?;
        let mut rnd = [0u8; 12];
        rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut rnd);
        let id: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
        let message_id = format!("<{id}@petermail>");
        let msg = self.build_message(out, true, Some(message_id.clone()))?;
        self.ensure_connected()?;
        self.session.as_mut().unwrap().append_with_flags(&folder, msg.formatted(), &[Flag::Seen, Flag::Draft])?;
        self.drain_unsolicited();
        if let Some((old_folder, old_uid)) = &out.draft {
            let _ = self.exec(&Cmd::DeleteDraft { folder: old_folder.clone(), uid: *old_uid });
        }
        // descobre o UID do rascunho novo e atualiza o cache
        self.ensure_selected(&folder)?;
        let uid = self
            .session
            .as_mut()
            .unwrap()
            .uid_search(format!("HEADER Message-ID {}", quoted(&message_id)))?
            .into_iter()
            .max();
        let _ = self.sync_folder(&folder);
        Ok((folder, uid))
    }
}
