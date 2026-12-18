//! Login moderno (OAuth2 + PKCE) para Google e Microsoft.
//!
//! O fluxo é o de "aplicativo instalado": o navegador abre a página de login do
//! provedor e devolve o código para um servidor temporário em 127.0.0.1. Só o
//! refresh token é guardado (no cofre criptografado); o access token vive em memória.

use crate::account::OAuth;
use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64URL, Engine};
use rand::{rngs::OsRng, RngCore};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

pub struct ProviderInfo {
    pub auth_url: &'static str,
    pub token_url: &'static str,
    pub scope: &'static str,
}

pub fn provider(name: &str) -> Option<ProviderInfo> {
    match name {
        "google" => Some(ProviderInfo {
            auth_url: "https://accounts.google.com/o/oauth2/v2/auth",
            token_url: "https://oauth2.googleapis.com/token",
            scope: "openid email profile https://mail.google.com/",
        }),
        "microsoft" => Some(ProviderInfo {
            auth_url: "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
            token_url: "https://login.microsoftonline.com/common/oauth2/v2.0/token",
            scope: "openid email profile offline_access https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send",
        }),
        _ => None,
    }
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: Option<String>,
    refresh_token: Option<String>,
    expires_in: Option<u64>,
    id_token: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

pub struct LoginResult {
    pub email: String,
    pub name: String,
    pub oauth: OAuth,
}

fn random_b64(n: usize) -> String {
    let mut b = vec![0u8; n];
    OsRng.fill_bytes(&mut b);
    B64URL.encode(b)
}

fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn dec(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                let hex = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("");
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    out.push(v);
                    i += 2;
                } else {
                    out.push(b'%');
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// TLS nativo do Windows (SChannel) com os certificados do sistema.
pub fn http_agent(timeout: Duration, status_as_error: bool) -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    ureq::Agent::config_builder()
        .tls_config(TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build())
        .http_status_as_error(status_as_error)
        .timeout_global(Some(timeout))
        .build()
        .into()
}

fn agent() -> ureq::Agent {
    http_agent(Duration::from_secs(30), false)
}

fn post_token(url: &str, form: &[(&str, &str)]) -> Result<TokenResponse> {
    let resp = agent().post(url).send_form(form.iter().copied()).context("sem resposta do servidor de login")?;
    let tr: TokenResponse = resp.into_body().read_json().context("resposta inválida do servidor de login")?;
    if let Some(e) = &tr.error {
        bail!("{}", tr.error_description.clone().unwrap_or_else(|| e.clone()));
    }
    Ok(tr)
}

/// Lê e-mail e nome do id_token (JWT) — a assinatura não precisa ser verificada
/// porque o token veio direto do provedor, por HTTPS.
fn id_claims(id_token: &str) -> (String, String) {
    let payload = id_token.split('.').nth(1).unwrap_or("");
    let json = B64URL.decode(payload.trim_end_matches('=')).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    let get = |k: &str| json.as_ref().and_then(|j| j.get(k)).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let mut email = get("email");
    if email.is_empty() {
        email = get("preferred_username");
    }
    (email, get("name"))
}

/// Abre o navegador e espera o usuário entrar. Bloqueia (rode numa thread).
pub fn login(provider_name: &str, client_id: &str, client_secret: &str) -> Result<LoginResult> {
    let p = provider(provider_name).ok_or_else(|| anyhow!("provedor desconhecido"))?;
    if client_id.trim().is_empty() {
        bail!("Configure o Client ID em Configurações → Login moderno (OAuth).");
    }
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let redirect = format!("http://127.0.0.1:{port}/");
    let verifier = random_b64(48);
    let challenge = B64URL.encode(Sha256::digest(verifier.as_bytes()));
    let state = random_b64(16);
    let mut url = format!(
        "{}?response_type=code&client_id={}&redirect_uri={}&scope={}&code_challenge={}&code_challenge_method=S256&state={}",
        p.auth_url,
        enc(client_id.trim()),
        enc(&redirect),
        enc(p.scope),
        challenge,
        state
    );
    if provider_name == "google" {
        url += "&access_type=offline&prompt=consent";
    } else {
        url += "&prompt=select_account";
    }
    opener::open_browser(&url).map_err(|e| anyhow!("não foi possível abrir o navegador: {e}"))?;

    // espera o redirecionamento (até 5 minutos)
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + Duration::from_secs(300);
    let code = loop {
        if Instant::now() > deadline {
            bail!("tempo esgotado esperando o login no navegador");
        }
        let (mut stream, _) = match listener.accept() {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(150));
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line)?;
        let path = line.split_whitespace().nth(1).unwrap_or("");
        let query = path.split_once('?').map(|(_, q)| q).unwrap_or("");
        let mut code = None;
        let mut got_state = None;
        let mut error = None;
        for kv in query.split('&') {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            match k {
                "code" => code = Some(dec(v)),
                "state" => got_state = Some(dec(v)),
                "error_description" => error = Some(dec(v)),
                "error" if error.is_none() => error = Some(dec(v)),
                _ => {}
            }
        }
        if code.is_none() && error.is_none() {
            // favicon ou outra requisição do navegador
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            continue;
        }
        let ok = error.is_none() && got_state.as_deref() == Some(state.as_str());
        let body = if ok {
            "<h2>Pronto!</h2><p>Login concluído. Pode fechar esta aba e voltar ao Peter Mail.</p>"
        } else {
            "<h2>Não deu certo</h2><p>Volte ao Peter Mail e tente de novo.</p>"
        };
        let html = format!(
            "<!doctype html><meta charset=utf-8><title>Peter Mail</title><body style=\"font-family:Segoe UI,sans-serif;background:#F4EFE6;color:#1A1714;padding:48px\">{body}</body>"
        );
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
            html.len()
        );
        if let Some(e) = error {
            bail!("login recusado: {e}");
        }
        if got_state.as_deref() != Some(state.as_str()) {
            bail!("resposta de login inválida (state)");
        }
        break code.unwrap();
    };

    let mut form = vec![
        ("grant_type", "authorization_code"),
        ("code", code.as_str()),
        ("redirect_uri", redirect.as_str()),
        ("client_id", client_id.trim()),
        ("code_verifier", verifier.as_str()),
    ];
    if !client_secret.trim().is_empty() {
        form.push(("client_secret", client_secret.trim()));
    }
    let tr = post_token(p.token_url, &form)?;
    let refresh = tr.refresh_token.ok_or_else(|| anyhow!("o provedor não devolveu um refresh token"))?;
    let (email, name) = tr.id_token.as_deref().map(id_claims).unwrap_or_default();
    if email.is_empty() {
        bail!("não foi possível descobrir o e-mail da conta");
    }
    Ok(LoginResult {
        email,
        name,
        oauth: OAuth {
            provider: provider_name.to_string(),
            client_id: client_id.trim().to_string(),
            client_secret: client_secret.trim().to_string(),
            refresh_token: refresh,
        },
    })
}

/// Troca o refresh token por um access token novo.
/// Devolve (access_token, validade, refresh token novo se o provedor trocou).
pub fn refresh(o: &OAuth) -> Result<(String, Duration, Option<String>)> {
    let p = provider(&o.provider).ok_or_else(|| anyhow!("provedor OAuth desconhecido"))?;
    let mut form = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", o.refresh_token.as_str()),
        ("client_id", o.client_id.as_str()),
    ];
    if !o.client_secret.is_empty() {
        form.push(("client_secret", o.client_secret.as_str()));
    }
    let tr = post_token(p.token_url, &form).context("falha ao renovar o login (entre de novo na conta)")?;
    let access = tr.access_token.ok_or_else(|| anyhow!("o provedor não devolveu access token"))?;
    let new_refresh = tr.refresh_token.filter(|r| *r != o.refresh_token);
    Ok((access, Duration::from_secs(tr.expires_in.unwrap_or(3600)), new_refresh))
}

/// Autenticação SASL XOAUTH2 para o IMAP.
pub struct XOAuth2 {
    pub user: String,
    pub token: String,
}

impl imap::Authenticator for XOAuth2 {
    type Response = String;
    fn process(&self, _challenge: &[u8]) -> Self::Response {
        format!("user={}\x01auth=Bearer {}\x01\x01", self.user, self.token)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn url_encoding() {
        assert_eq!(super::enc("a b/c"), "a%20b%2Fc");
        assert_eq!(super::dec("a%20b%2Fc+d"), "a b/c d");
        assert_eq!(super::dec("100%"), "100%");
    }
}
