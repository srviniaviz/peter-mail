use rand::RngCore;
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Debug)]
pub enum Security {
    /// TLS implícito (IMAP 993 / SMTP 465)
    Tls,
    /// STARTTLS (IMAP 143 / SMTP 587)
    StartTls,
}

impl Security {
    pub fn label(self) -> &'static str {
        match self {
            Security::Tls => "SSL/TLS",
            Security::StartTls => "STARTTLS",
        }
    }
}

/// Uma conta de e-mail. Só existe em claro na memória; em disco fica dentro do cofre criptografado.
#[derive(Clone, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    /// Apelido da conta ("Pessoal", "Trabalho"…)
    #[serde(default)]
    pub label: String,
    pub display_name: String,
    pub email: String,
    pub username: String,
    pub password: String,
    pub imap_host: String,
    pub imap_port: u16,
    pub imap_security: Security,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_security: Security,
    /// Login moderno (OAuth2): quando presente, `password` não é usado.
    #[serde(default)]
    pub oauth: Option<OAuth>,
}

/// Credenciais OAuth2 (Google / Microsoft). Ficam no cofre criptografado.
#[derive(Clone, Serialize, Deserialize)]
pub struct OAuth {
    /// "google" ou "microsoft"
    pub provider: String,
    pub client_id: String,
    #[serde(default)]
    pub client_secret: String,
    pub refresh_token: String,
}

impl Drop for OAuth {
    fn drop(&mut self) {
        self.refresh_token.zeroize();
        self.client_secret.zeroize();
    }
}

impl Drop for Account {
    fn drop(&mut self) {
        self.password.zeroize();
    }
}

impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Account")
            .field("id", &self.id)
            .field("email", &self.email)
            .field("imap_host", &self.imap_host)
            .field("smtp_host", &self.smtp_host)
            .field("password", &"***")
            .finish()
    }
}

impl Account {
    pub fn title(&self) -> &str {
        if self.label.trim().is_empty() {
            &self.email
        } else {
            &self.label
        }
    }

    pub fn provider_name(&self) -> &'static str {
        let h = self.imap_host.to_ascii_lowercase();
        if h.contains("gmail") {
            "Gmail"
        } else if h.contains("office365") || h.contains("outlook") {
            "Outlook"
        } else if h.contains("me.com") {
            "iCloud"
        } else if h.contains("yahoo") {
            "Yahoo"
        } else {
            "IMAP"
        }
    }

    pub fn is_gmail(&self) -> bool {
        self.imap_host.ends_with("gmail.com") || self.imap_host.ends_with("googlemail.com")
    }
}

pub fn new_id() -> String {
    let mut b = [0u8; 8];
    rand::rngs::OsRng.fill_bytes(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub struct ServerPreset {
    pub imap_host: String,
    pub imap_port: u16,
    pub imap_security: Security,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_security: Security,
}

/// Sugere servidores pelo domínio do e-mail.
pub fn autodetect(email: &str) -> ServerPreset {
    let domain = email
        .rsplit_once('@')
        .map(|(_, d)| d.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let p = |ih: &str, ip, is, sh: &str, sp, ss| ServerPreset {
        imap_host: ih.into(),
        imap_port: ip,
        imap_security: is,
        smtp_host: sh.into(),
        smtp_port: sp,
        smtp_security: ss,
    };
    use Security::*;
    match domain.as_str() {
        "gmail.com" | "googlemail.com" => p("imap.gmail.com", 993, Tls, "smtp.gmail.com", 465, Tls),
        "outlook.com" | "hotmail.com" | "live.com" | "msn.com" | "outlook.com.br" | "hotmail.com.br" => p(
            "outlook.office365.com",
            993,
            Tls,
            "smtp-mail.outlook.com",
            587,
            StartTls,
        ),
        "yahoo.com" | "yahoo.com.br" | "ymail.com" => {
            p("imap.mail.yahoo.com", 993, Tls, "smtp.mail.yahoo.com", 465, Tls)
        }
        "icloud.com" | "me.com" | "mac.com" => {
            p("imap.mail.me.com", 993, Tls, "smtp.mail.me.com", 587, StartTls)
        }
        "zoho.com" => p("imap.zoho.com", 993, Tls, "smtp.zoho.com", 465, Tls),
        "uol.com.br" => p("imap.uol.com.br", 993, Tls, "smtps.uol.com.br", 587, StartTls),
        "terra.com.br" => p("imap.terra.com.br", 993, Tls, "smtp.terra.com.br", 587, StartTls),
        "" => p("", 993, Tls, "", 465, Tls),
        d => p(&format!("imap.{d}"), 993, Tls, &format!("smtp.{d}"), 465, Tls),
    }
}
