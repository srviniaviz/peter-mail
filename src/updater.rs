//! Atualização automática pelas Releases do GitHub.
//!
//! Cada release traz `peter-mail.exe` e `peter-mail.exe.sig`: uma assinatura
//! Ed25519 de "peter-mail <versão>\n<sha256 do exe>". A chave pública está
//! embutida no app e a privada só existe como segredo do CI — então nem quem
//! controla o download consegue empurrar um executável que não foi gerado pelo
//! pipeline oficial, nem reaproveitar uma versão antiga.

use anyhow::{anyhow, bail, Context, Result};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::time::Duration;

pub const REPO: &str = "srviniaviz/peter-mail";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const PUBLIC_KEY: &str = include_str!("../assets/update-key.pub");
const EXE_ASSET: &str = "peter-mail.exe";
const MAX_SIZE: u64 = 200 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct UpdateInfo {
    pub version: String,
    pub notes: String,
    exe_url: String,
    sig_url: String,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

fn agent() -> ureq::Agent {
    crate::oauth::http_agent(Duration::from_secs(300), true)
}

fn get(url: &str) -> Result<ureq::http::Response<ureq::Body>> {
    agent()
        .get(url)
        .header("User-Agent", "PeterMail-updater")
        .header("Accept", "application/vnd.github+json")
        .call()
        .with_context(|| format!("falha ao acessar {url}"))
}

/// "1.2.10" -> [1, 2, 10]
fn parse_version(v: &str) -> Vec<u64> {
    v.trim().trim_start_matches(['v', 'V']).split(['.', '-', '+']).map_while(|p| p.parse().ok()).collect()
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    parse_version(candidate) > parse_version(current)
}

/// Procura uma versão mais nova que a atual.
pub fn check() -> Result<Option<UpdateInfo>> {
    let mut resp = get(&format!("https://api.github.com/repos/{REPO}/releases/latest"))?;
    let rel: Release = resp.body_mut().read_json().context("resposta inválida do GitHub")?;
    if rel.draft || rel.prerelease || !is_newer(&rel.tag_name, VERSION) {
        return Ok(None);
    }
    let find = |n: &str| rel.assets.iter().find(|a| a.name == n).map(|a| a.browser_download_url.clone());
    let (Some(exe_url), Some(sig_url)) = (find(EXE_ASSET), find(&format!("{EXE_ASSET}.sig"))) else {
        return Ok(None);
    };
    Ok(Some(UpdateInfo {
        version: rel.tag_name.trim_start_matches(['v', 'V']).to_string(),
        notes: rel.body.unwrap_or_default(),
        exe_url,
        sig_url,
    }))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Result<Vec<u8>> {
    let s = s.trim();
    if s.len() % 2 != 0 {
        bail!("hex inválido");
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|_| anyhow!("hex inválido"))).collect()
}

/// Mensagem assinada: amarra o binário à versão (impede "atualizar" para uma versão velha).
pub fn signed_message(version: &str, exe: &[u8]) -> String {
    format!("peter-mail {}\n{}", version.trim_start_matches(['v', 'V']), hex(&Sha256::digest(exe)))
}

pub fn verify(version: &str, exe: &[u8], sig_hex: &str) -> Result<()> {
    let pk: [u8; 32] = unhex(PUBLIC_KEY)?.try_into().map_err(|_| anyhow!("chave pública inválida"))?;
    let key = VerifyingKey::from_bytes(&pk).map_err(|_| anyhow!("chave pública inválida"))?;
    let sig: [u8; 64] = unhex(sig_hex)?.try_into().map_err(|_| anyhow!("assinatura com tamanho inválido"))?;
    key.verify_strict(signed_message(version, exe).as_bytes(), &Signature::from_bytes(&sig))
        .map_err(|_| anyhow!("assinatura da atualização NÃO confere — download recusado"))
}

fn old_path(exe: &std::path::Path) -> PathBuf {
    exe.with_extension("old.exe")
}

/// Baixa, confere a assinatura e troca o executável. O app novo vale a partir
/// do próximo início (chame `restart`).
pub fn install(u: &UpdateInfo) -> Result<()> {
    let exe_bytes = get(&u.exe_url)?.body_mut().with_config().limit(MAX_SIZE).read_to_vec().context("falha no download")?;
    let sig = get(&u.sig_url)?.body_mut().read_to_string().context("falha no download da assinatura")?;
    verify(&u.version, &exe_bytes, &sig)?;

    let current = std::env::current_exe()?;
    let old = old_path(&current);
    let _ = std::fs::remove_file(&old);
    // no Windows dá para renomear o executável em uso, mas não sobrescrevê-lo
    std::fs::rename(&current, &old).context("sem permissão para substituir o executável")?;
    if let Err(e) = std::fs::write(&current, &exe_bytes) {
        let _ = std::fs::rename(&old, &current);
        return Err(e).context("falha ao gravar a nova versão");
    }
    Ok(())
}

pub fn restart() -> Result<()> {
    std::process::Command::new(std::env::current_exe()?).spawn()?;
    Ok(())
}

/// Remove o executável antigo deixado pela última atualização.
pub fn cleanup() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(old_path(&exe));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versoes() {
        assert!(is_newer("v0.2.0", "0.1.9"));
        assert!(is_newer("1.0.10", "1.0.9"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
    }

    /// Confere uma assinatura real gerada pelo sign-release (rodar com --ignored).
    #[test]
    #[ignore]
    fn assinatura_real() {
        let exe = std::fs::read(std::env::var("PM_TEST_FILE").unwrap()).unwrap();
        let sig = std::fs::read_to_string(std::env::var("PM_TEST_SIG").unwrap()).unwrap();
        let v = std::env::var("PM_TEST_VERSION").unwrap_or_else(|_| "9.9.9".into());
        verify(&v, &exe, &sig).unwrap();
        assert!(verify("9.9.8", &exe, &sig).is_err(), "assinatura não pode valer para outra versão");
    }

    #[test]
    fn assinatura_errada_e_recusada() {
        let bad = "00".repeat(64);
        assert!(verify("1.0.0", b"exe", &bad).is_err());
    }
}

#[cfg(test)]
mod net_tests {
    #[test]
    #[ignore]
    fn consulta_github() {
        let mut resp = super::get(&format!("https://api.github.com/repos/{}/releases/latest", super::REPO)).unwrap();
        let rel: super::Release = resp.body_mut().read_json().unwrap();
        println!("tag={} assets={}", rel.tag_name, rel.assets.len());
        println!("check={:?}", super::check().map(|u| u.map(|u| u.version)));
    }
}
