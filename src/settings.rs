//! Preferências do app (não sensíveis) em settings.json.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum ThemeChoice {
    Claro,
    Escuro,
    Sistema,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemeChoice,
    /// 0 = só manualmente
    pub poll_minutes: u32,
    pub mark_read_on_open: bool,
    pub prefetch_previews: bool,
    pub signature: String,
    /// Push (IMAP IDLE): e-mails novos chegam na hora.
    pub push: bool,
    pub notifications: bool,
    /// Mostra e-mails em HTML (com o layout original).
    pub show_html: bool,
    /// Carregar imagens remotas automaticamente (rastreadores!).
    pub remote_images: bool,
    pub start_with_windows: bool,
    /// Baixa e instala atualizações sozinho (vale no próximo início).
    pub auto_update: bool,
    /// Credenciais do app OAuth (cadastradas pelo usuário no Google Cloud / Azure).
    pub google_client_id: String,
    /// Guardado no Gerenciador de Credenciais do Windows, nunca no settings.json.
    #[serde(skip)]
    pub google_client_secret: String,
    pub ms_client_id: String,
    #[serde(skip)]
    path: PathBuf,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::Sistema,
            poll_minutes: 5,
            mark_read_on_open: true,
            prefetch_previews: true,
            signature: String::new(),
            push: true,
            notifications: true,
            show_html: true,
            remote_images: false,
            start_with_windows: false,
            auto_update: true,
            google_client_id: String::new(),
            google_client_secret: String::new(),
            ms_client_id: String::new(),
            path: PathBuf::new(),
        }
    }
}

impl Settings {
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("settings.json");
        let mut s: Settings = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        s.path = path;
        if let Ok(e) = keyring::Entry::new("PeterMail", "google-client-secret") {
            s.google_client_secret = e.get_password().unwrap_or_default();
        }
        s
    }

    pub fn save(&self) {
        if let Ok(e) = keyring::Entry::new("PeterMail", "google-client-secret") {
            let _ = if self.google_client_secret.is_empty() {
                e.delete_credential().or(Ok::<(), keyring::Error>(()))
            } else {
                e.set_password(&self.google_client_secret)
            };
        }
        if let Ok(b) = serde_json::to_vec_pretty(self) {
            let _ = std::fs::write(&self.path, b);
        }
    }
}

/// Inicia o app junto com o Windows (registro do usuário, sem precisar de admin).
pub fn set_autostart(on: bool) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};
        let run = winreg::RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey_with_flags("Software\\Microsoft\\Windows\\CurrentVersion\\Run", KEY_SET_VALUE)?;
        if on {
            let exe = std::env::current_exe()?;
            run.set_value("PeterMail", &format!("\"{}\"", exe.display()))?;
        } else {
            match run.delete_value("PeterMail") {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
    }
    #[cfg(not(windows))]
    let _ = on;
    Ok(())
}
