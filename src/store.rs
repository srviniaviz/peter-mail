//! Cache local em SQLite: pastas, cabeçalhos e corpos já baixados.
//! É o que deixa o app instantâneo ao abrir: a lista vem do disco e o
//! servidor só envia o que mudou.
//!
//! Tudo o que é conteúdo de e-mail (remetente, destinatários, assunto, prévia e
//! a mensagem completa) é gravado criptografado com XChaCha20-Poly1305, usando
//! uma chave derivada da chave mestra do cofre. Em claro ficam só metadados
//! técnicos: pasta, UID, data, tamanho e flags.

use chacha20poly1305::{
    aead::{Aead, KeyInit, Payload},
    Key, XChaCha20Poly1305, XNonce,
};
use rand::{rngs::OsRng, RngCore};
use rusqlite::{params, params_from_iter, types::Value, Connection, OptionalExtension};
use std::collections::HashMap;
use std::path::Path;

pub type Result<T> = rusqlite::Result<T>;

const SCHEMA: i64 = 2;
const NONCE: usize = 24;

#[derive(Clone, Debug)]
pub struct FolderInfo {
    pub name: String,
    pub display: String,
    pub delim: Option<String>,
    pub role: String,
    pub unseen: u32,
    pub total: u32,
    pub selectable: bool,
}

#[derive(Clone, Debug)]
pub struct MsgSummary {
    pub account: String,
    pub folder: String,
    pub uid: u32,
    pub seen: bool,
    pub flagged: bool,
    pub date: i64,
    pub from_name: String,
    pub from_addr: String,
    pub to: String,
    pub cc: String,
    pub subject: String,
    pub message_id: String,
    pub has_attach: bool,
    pub snippet: String,
}

/// O que a lista de mensagens mostra.
pub enum Scope {
    /// Uma ou mais pastas (ex.: a Entrada de todas as contas).
    Folders(Vec<(String, String)>),
    /// Mensagens com estrela, de uma conta ou de todas.
    Flagged(Option<String>),
}

#[derive(Clone, Debug, Default)]
pub struct NewHeader {
    pub uid: u32,
    pub seen: bool,
    pub flagged: bool,
    pub date: i64,
    pub from_name: String,
    pub from_addr: String,
    pub to: String,
    pub cc: String,
    pub subject: String,
    pub message_id: String,
    pub has_attach: bool,
    pub size: u32,
}

/// Contato conhecido (para completar endereços).
#[derive(Clone, Debug)]
pub struct Contact {
    pub name: String,
    pub addr: String,
    pub hits: u32,
}

/// Chave de 256 bits do cache.
#[derive(Clone)]
pub struct CacheKey(pub [u8; 32]);

impl Drop for CacheKey {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.0.zeroize();
    }
}

pub struct Store {
    conn: Connection,
    cipher: XChaCha20Poly1305,
}

const COLS: &str = "account, folder, uid, seen, flagged, date, from_name, from_addr, to_addrs, cc_addrs, subject, message_id, has_attach, snippet";

impl Store {
    pub fn open(path: &Path, key: &CacheKey) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             PRAGMA busy_timeout=5000;
             PRAGMA secure_delete=ON;",
        )?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version < SCHEMA {
            // versão antiga guardava o conteúdo em claro: apaga e sobrescreve
            conn.execute_batch(
                "DROP TABLE IF EXISTS messages;
                 DROP TABLE IF EXISTS mailbox_state;",
            )?;
            conn.execute_batch(&format!("PRAGMA user_version={SCHEMA};"))?;
            let _ = conn.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);");
        }
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS folders(
                account TEXT NOT NULL, name TEXT NOT NULL, display TEXT NOT NULL, delim TEXT,
                role TEXT NOT NULL DEFAULT '', unseen INTEGER NOT NULL DEFAULT 0,
                total INTEGER NOT NULL DEFAULT 0, selectable INTEGER NOT NULL DEFAULT 1,
                PRIMARY KEY(account, name));
             CREATE TABLE IF NOT EXISTS mailbox_state(
                account TEXT NOT NULL, folder TEXT NOT NULL, uidvalidity INTEGER NOT NULL,
                PRIMARY KEY(account, folder));
             CREATE TABLE IF NOT EXISTS messages(
                account TEXT NOT NULL, folder TEXT NOT NULL, uid INTEGER NOT NULL,
                seen INTEGER NOT NULL, flagged INTEGER NOT NULL, date INTEGER NOT NULL,
                from_name BLOB NOT NULL, from_addr BLOB NOT NULL, to_addrs BLOB NOT NULL,
                cc_addrs BLOB NOT NULL, subject BLOB NOT NULL, message_id BLOB NOT NULL,
                has_attach INTEGER NOT NULL, size INTEGER NOT NULL, raw BLOB,
                snippet BLOB NOT NULL DEFAULT x'',
                PRIMARY KEY(account, folder, uid));
             CREATE INDEX IF NOT EXISTS idx_msg_date ON messages(account, folder, date DESC);",
        )?;
        Ok(Self { conn, cipher: XChaCha20Poly1305::new(Key::from_slice(&key.0)) })
    }

    // ---------- criptografia ----------

    fn enc(&self, plain: &[u8]) -> Vec<u8> {
        if plain.is_empty() {
            return Vec::new();
        }
        let mut nonce = [0u8; NONCE];
        OsRng.fill_bytes(&mut nonce);
        let ct = self
            .cipher
            .encrypt(XNonce::from_slice(&nonce), Payload { msg: plain, aad: b"PMC1" })
            .expect("criptografia do cache");
        let mut out = Vec::with_capacity(NONCE + ct.len());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
        out
    }

    fn dec(&self, data: &[u8]) -> Vec<u8> {
        if data.len() <= NONCE {
            return Vec::new();
        }
        self.cipher
            .decrypt(XNonce::from_slice(&data[..NONCE]), Payload { msg: &data[NONCE..], aad: b"PMC1" })
            .unwrap_or_default()
    }

    fn enc_s(&self, s: &str) -> Vec<u8> {
        self.enc(s.as_bytes())
    }

    fn dec_s(&self, data: &[u8]) -> String {
        String::from_utf8(self.dec(data)).unwrap_or_default()
    }

    fn map_msg(&self, r: &rusqlite::Row) -> Result<MsgSummary> {
        let b = |i: usize| -> Result<String> { Ok(self.dec_s(&r.get::<_, Vec<u8>>(i)?)) };
        Ok(MsgSummary {
            account: r.get(0)?,
            folder: r.get(1)?,
            uid: r.get(2)?,
            seen: r.get(3)?,
            flagged: r.get(4)?,
            date: r.get(5)?,
            from_name: b(6)?,
            from_addr: b(7)?,
            to: b(8)?,
            cc: b(9)?,
            subject: b(10)?,
            message_id: b(11)?,
            has_attach: r.get(12)?,
            snippet: b(13)?,
        })
    }

    // ---------- pastas ----------

    pub fn upsert_folders(&mut self, account: &str, folders: &[FolderInfo]) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM folders WHERE account=?1", [account])?;
        {
            let mut st = tx.prepare(
                "INSERT INTO folders(account,name,display,delim,role,unseen,total,selectable)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            )?;
            for f in folders {
                st.execute(params![account, f.name, f.display, f.delim, f.role, f.unseen, f.total, f.selectable])?;
            }
        }
        // remove cache de pastas que sumiram do servidor
        tx.execute(
            "DELETE FROM messages WHERE account=?1 AND folder NOT IN (SELECT name FROM folders WHERE account=?1)",
            [account],
        )?;
        tx.commit()
    }

    pub fn folders(&self, account: &str) -> Result<Vec<FolderInfo>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT name,display,delim,role,unseen,total,selectable FROM folders WHERE account=?1")?;
        let rows = st.query_map([account], |r| {
            Ok(FolderInfo {
                name: r.get(0)?,
                display: r.get(1)?,
                delim: r.get(2)?,
                role: r.get(3)?,
                unseen: r.get(4)?,
                total: r.get(5)?,
                selectable: r.get(6)?,
            })
        })?;
        rows.collect()
    }

    pub fn set_folder_counts(&self, account: &str, folder: &str, unseen: u32, total: u32) -> Result<()> {
        self.conn.execute(
            "UPDATE folders SET unseen=?3, total=?4 WHERE account=?1 AND name=?2",
            params![account, folder, unseen, total],
        )?;
        Ok(())
    }

    pub fn adjust_unseen(&self, account: &str, folder: &str, delta: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE folders SET unseen=MAX(0, unseen + ?3) WHERE account=?1 AND name=?2",
            params![account, folder, delta],
        )?;
        Ok(())
    }

    pub fn folder_with_role(&self, account: &str, role: &str) -> Result<Option<String>> {
        self.conn
            .query_row("SELECT name FROM folders WHERE account=?1 AND role=?2 LIMIT 1", [account, role], |r| r.get(0))
            .optional()
    }

    // ---------- estado da pasta ----------

    pub fn uidvalidity(&self, account: &str, folder: &str) -> Result<Option<u32>> {
        self.conn
            .query_row(
                "SELECT uidvalidity FROM mailbox_state WHERE account=?1 AND folder=?2",
                [account, folder],
                |r| r.get(0),
            )
            .optional()
    }

    pub fn set_uidvalidity(&self, account: &str, folder: &str, v: u32) -> Result<()> {
        self.conn.execute(
            "INSERT INTO mailbox_state(account,folder,uidvalidity) VALUES(?1,?2,?3)
             ON CONFLICT(account,folder) DO UPDATE SET uidvalidity=excluded.uidvalidity",
            params![account, folder, v],
        )?;
        Ok(())
    }

    pub fn clear_folder(&self, account: &str, folder: &str) -> Result<()> {
        self.conn.execute("DELETE FROM messages WHERE account=?1 AND folder=?2", [account, folder])?;
        Ok(())
    }

    pub fn max_uid(&self, account: &str, folder: &str) -> Result<u32> {
        self.conn.query_row(
            "SELECT COALESCE(MAX(uid),0) FROM messages WHERE account=?1 AND folder=?2",
            [account, folder],
            |r| r.get(0),
        )
    }

    pub fn min_uid(&self, account: &str, folder: &str) -> Result<u32> {
        self.conn.query_row(
            "SELECT COALESCE(MIN(uid),0) FROM messages WHERE account=?1 AND folder=?2",
            [account, folder],
            |r| r.get(0),
        )
    }

    pub fn cached_uids(&self, account: &str, folder: &str) -> Result<Vec<u32>> {
        let mut st = self.conn.prepare_cached("SELECT uid FROM messages WHERE account=?1 AND folder=?2")?;
        let rows = st.query_map([account, folder], |r| r.get(0))?;
        rows.collect()
    }

    // ---------- mensagens ----------

    pub fn insert_headers(&mut self, account: &str, folder: &str, hs: &[NewHeader]) -> Result<()> {
        let rows: Vec<_> = hs
            .iter()
            .map(|h| {
                (
                    h,
                    self.enc_s(&h.from_name),
                    self.enc_s(&h.from_addr),
                    self.enc_s(&h.to),
                    self.enc_s(&h.cc),
                    self.enc_s(&h.subject),
                    self.enc_s(&h.message_id),
                )
            })
            .collect();
        let tx = self.conn.transaction()?;
        {
            let mut st = tx.prepare(
                "INSERT INTO messages(account,folder,uid,seen,flagged,date,from_name,from_addr,to_addrs,cc_addrs,subject,message_id,has_attach,size)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)
                 ON CONFLICT(account,folder,uid) DO UPDATE SET seen=excluded.seen, flagged=excluded.flagged",
            )?;
            for (h, fname, faddr, to, cc, subj, mid) in rows {
                st.execute(params![
                    account, folder, h.uid, h.seen, h.flagged, h.date, fname, faddr, to, cc, subj, mid, h.has_attach, h.size
                ])?;
            }
        }
        tx.commit()
    }

    pub fn update_flags(&mut self, account: &str, folder: &str, flags: &[(u32, bool, bool)]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut st = tx.prepare("UPDATE messages SET seen=?4, flagged=?5 WHERE account=?1 AND folder=?2 AND uid=?3")?;
            for (uid, seen, flagged) in flags {
                st.execute(params![account, folder, uid, seen, flagged])?;
            }
        }
        tx.commit()
    }

    pub fn delete_uids(&mut self, account: &str, folder: &str, uids: &[u32]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut st = tx.prepare("DELETE FROM messages WHERE account=?1 AND folder=?2 AND uid=?3")?;
            for u in uids {
                st.execute(params![account, folder, u])?;
            }
        }
        tx.commit()
    }

    pub fn set_seen(&self, account: &str, folder: &str, uid: u32, seen: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE messages SET seen=?4 WHERE account=?1 AND folder=?2 AND uid=?3",
            params![account, folder, uid, seen],
        )?;
        Ok(())
    }

    pub fn set_flagged(&self, account: &str, folder: &str, uid: u32, flagged: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE messages SET flagged=?4 WHERE account=?1 AND folder=?2 AND uid=?3",
            params![account, folder, uid, flagged],
        )?;
        Ok(())
    }

    pub fn list(&self, scope: &Scope, search: &str, unread_only: bool, attach_only: bool) -> Result<Vec<MsgSummary>> {
        let mut args: Vec<Value> = Vec::new();
        let scope_sql = match scope {
            Scope::Folders(list) => {
                if list.is_empty() {
                    return Ok(Vec::new());
                }
                let parts: Vec<String> = list
                    .iter()
                    .map(|(a, f)| {
                        args.push(Value::Text(a.clone()));
                        args.push(Value::Text(f.clone()));
                        format!("(account=?{} AND folder=?{})", args.len() - 1, args.len())
                    })
                    .collect();
                format!("({})", parts.join(" OR "))
            }
            Scope::Flagged(acc) => match acc {
                Some(a) => {
                    args.push(Value::Text(a.clone()));
                    format!("(flagged=1 AND account=?{})", args.len())
                }
                None => "flagged=1".to_string(),
            },
        };
        let mut sql = format!("SELECT {COLS} FROM messages WHERE {scope_sql}");
        if unread_only {
            sql += " AND seen=0";
        }
        if attach_only {
            sql += " AND has_attach=1";
        }
        let q = search.trim().to_lowercase();
        sql += " ORDER BY date DESC";
        if q.is_empty() {
            sql += " LIMIT 5000";
        }
        let mut st = self.conn.prepare_cached(&sql)?;
        let rows = st.query_map(params_from_iter(args), |r| self.map_msg(r))?;
        if q.is_empty() {
            return rows.collect();
        }
        // o conteúdo é criptografado, então a busca local acontece depois de descriptografar
        let mut out = Vec::new();
        for m in rows {
            let m = m?;
            let hit = [&m.subject, &m.from_name, &m.from_addr, &m.to, &m.cc, &m.snippet]
                .iter()
                .any(|f| f.to_lowercase().contains(&q));
            if hit {
                out.push(m);
                if out.len() >= 5000 {
                    break;
                }
            }
        }
        Ok(out)
    }

    /// Mensagens específicas de uma pasta (resultado de busca no servidor).
    pub fn get_many(&self, account: &str, folder: &str, uids: &[u32]) -> Result<Vec<MsgSummary>> {
        let mut st = self
            .conn
            .prepare_cached(&format!("SELECT {COLS} FROM messages WHERE account=?1 AND folder=?2 AND uid=?3"))?;
        let mut out = Vec::new();
        for u in uids {
            if let Some(m) = st.query_row(params![account, folder, u], |r| self.map_msg(r)).optional()? {
                out.push(m);
            }
        }
        Ok(out)
    }

    /// Mensagens recentes ainda sem corpo baixado (para prévia).
    pub fn uids_needing_body(&self, account: &str, folder: &str, limit: u32, max_size: u32) -> Result<Vec<u32>> {
        let mut st = self.conn.prepare_cached(
            "SELECT uid FROM messages WHERE account=?1 AND folder=?2 AND raw IS NULL AND size<=?3
             ORDER BY date DESC LIMIT ?4",
        )?;
        let rows = st.query_map(params![account, folder, max_size, limit], |r| r.get(0))?;
        rows.collect()
    }

    pub fn get_raw(&self, account: &str, folder: &str, uid: u32) -> Result<Option<Vec<u8>>> {
        let data = self
            .conn
            .query_row(
                "SELECT raw FROM messages WHERE account=?1 AND folder=?2 AND uid=?3",
                params![account, folder, uid],
                |r| r.get::<_, Option<Vec<u8>>>(0),
            )
            .optional()?
            .flatten();
        Ok(data.map(|d| self.dec(&d)).filter(|d| !d.is_empty()))
    }

    pub fn set_body(&self, account: &str, folder: &str, uid: u32, raw: &[u8], snippet: &str, has_attach: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE messages SET raw=?4, snippet=?5, has_attach=?6 WHERE account=?1 AND folder=?2 AND uid=?3",
            params![account, folder, uid, self.enc(raw), self.enc_s(snippet), has_attach],
        )?;
        Ok(())
    }

    /// Endereços conhecidos (remetentes e destinatários), dos mais frequentes aos menos.
    pub fn contacts(&self) -> Result<Vec<Contact>> {
        let mut st = self.conn.prepare("SELECT from_name, from_addr, to_addrs, cc_addrs FROM messages")?;
        let mut map: HashMap<String, Contact> = HashMap::new();
        let mut add = |name: &str, addr: &str, w: u32| {
            let addr = addr.trim().trim_matches(['<', '>']).to_string();
            if !addr.contains('@') || addr.len() > 200 {
                return;
            }
            let lname = name.trim().trim_matches('"').to_string();
            let e = map.entry(addr.to_lowercase()).or_insert(Contact { name: String::new(), addr, hits: 0 });
            e.hits += w;
            if e.name.is_empty() && !lname.is_empty() && !lname.contains('@') {
                e.name = lname;
            }
        };
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let fname = self.dec_s(&r.get::<_, Vec<u8>>(0)?);
            let faddr = self.dec_s(&r.get::<_, Vec<u8>>(1)?);
            add(&fname, &faddr, 1);
            for col in [2, 3] {
                let list = self.dec_s(&r.get::<_, Vec<u8>>(col)?);
                for part in list.split(", ") {
                    let (n, a) = match (part.rfind('<'), part.rfind('>')) {
                        (Some(i), Some(j)) if i < j => (&part[..i], &part[i + 1..j]),
                        _ => ("", part),
                    };
                    // quem recebe e-mails seus pesa mais do que quem só envia
                    add(n, a, 2);
                }
            }
        }
        let mut v: Vec<Contact> = map.into_values().collect();
        v.sort_by(|a, b| b.hits.cmp(&a.hits).then_with(|| a.addr.cmp(&b.addr)));
        Ok(v)
    }

    pub fn delete_account(&self, account: &str) -> Result<()> {
        self.conn.execute("DELETE FROM messages WHERE account=?1", [account])?;
        self.conn.execute("DELETE FROM folders WHERE account=?1", [account])?;
        self.conn.execute("DELETE FROM mailbox_state WHERE account=?1", [account])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conteudo_fica_criptografado() {
        let dir = std::env::temp_dir().join(format!("pm-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("c.db");
        let _ = std::fs::remove_file(&path);
        let key = CacheKey([7u8; 32]);
        let mut s = Store::open(&path, &key).unwrap();
        let h = NewHeader {
            uid: 1,
            subject: "Assunto secreto".into(),
            from_addr: "ana@exemplo.com".into(),
            date: 10,
            ..Default::default()
        };
        s.insert_headers("a", "INBOX", &[h]).unwrap();
        s.set_body("a", "INBOX", 1, b"corpo secreto", "corpo", false).unwrap();
        let l = s.list(&Scope::Folders(vec![("a".into(), "INBOX".into())]), "secreto", false, false).unwrap();
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].subject, "Assunto secreto");
        assert_eq!(s.get_raw("a", "INBOX", 1).unwrap().unwrap(), b"corpo secreto");
        assert_eq!(s.contacts().unwrap()[0].addr, "ana@exemplo.com");
        drop(s);
        let bytes = std::fs::read(&path).unwrap();
        let wal = std::fs::read(dir.join("c.db-wal")).unwrap_or_default();
        for b in [&bytes, &wal] {
            assert!(!b.windows(7).any(|w| w == b"secreto"), "texto em claro no disco");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
