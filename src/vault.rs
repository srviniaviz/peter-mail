//! Cofre de credenciais.
//!
//! As contas (incluindo senhas) são serializadas e criptografadas com XChaCha20-Poly1305
//! em `accounts.vault`. A chave mestra de 256 bits é aleatória e fica guardada no
//! cofre do sistema operacional (Gerenciador de Credenciais do Windows, protegido por
//! DPAPI / Keychain no macOS) — nunca em texto puro no disco.

use crate::account::Account;
use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use chacha20poly1305::{
    aead::{Aead, KeyInit, Payload},
    Key, XChaCha20Poly1305, XNonce,
};
use rand::{rngs::OsRng, RngCore};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

const SERVICE: &str = "PeterMail";
const KEY_USER: &str = "vault-master-key";
const MAGIC: &[u8; 4] = b"PMV1";
const NONCE_LEN: usize = 24;

pub struct Vault {
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
}

impl Vault {
    pub fn open(dir: &Path) -> Result<Self> {
        let path = dir.join("accounts.vault");
        let entry = keyring::Entry::new(SERVICE, KEY_USER)
            .context("Não foi possível acessar o cofre do sistema (Gerenciador de Credenciais)")?;

        let key = match entry.get_password() {
            Ok(b64) => {
                let bytes = Zeroizing::new(B64.decode(b64.trim()).context("chave mestra corrompida")?);
                if bytes.len() != 32 {
                    bail!("chave mestra com tamanho inválido");
                }
                let mut k = Zeroizing::new([0u8; 32]);
                k.copy_from_slice(&bytes);
                k
            }
            Err(keyring::Error::NoEntry) => {
                if path.exists() {
                    bail!(
                        "O cofre de contas existe, mas a chave mestra não foi encontrada no \
                         Gerenciador de Credenciais. Apague '{}' para recomeçar.",
                        path.display()
                    );
                }
                let mut k = Zeroizing::new([0u8; 32]);
                OsRng.fill_bytes(&mut *k);
                let encoded = Zeroizing::new(B64.encode(k.as_slice()));
                entry
                    .set_password(encoded.as_str())
                    .context("Não foi possível salvar a chave mestra no cofre do sistema")?;
                k
            }
            Err(e) => return Err(e).context("Erro ao ler a chave mestra do cofre do sistema"),
        };
        Ok(Self { path, key })
    }

    /// Chave derivada para criptografar o cache local (ChaCha20 como PRF da chave mestra).
    pub fn cache_key(&self) -> Zeroizing<[u8; 32]> {
        let mut nonce = [0u8; NONCE_LEN];
        let label = b"PeterMail/cache-key/v1";
        nonce[..label.len()].copy_from_slice(label);
        let stream = Zeroizing::new(
            self.cipher().encrypt(XNonce::from_slice(&nonce), [0u8; 32].as_slice()).expect("derivação da chave"),
        );
        let mut k = Zeroizing::new([0u8; 32]);
        k.copy_from_slice(&stream[..32]);
        k
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new(Key::from_slice(&*self.key))
    }

    pub fn load(&self) -> Result<Vec<Account>> {
        if !self.path.exists() {
            return Ok(Vec::new());
        }
        let data = std::fs::read(&self.path)?;
        if data.len() < MAGIC.len() + NONCE_LEN || &data[..4] != MAGIC {
            bail!("arquivo do cofre inválido");
        }
        let nonce = XNonce::from_slice(&data[4..4 + NONCE_LEN]);
        let plain = Zeroizing::new(
            self.cipher()
                .decrypt(nonce, Payload { msg: &data[4 + NONCE_LEN..], aad: MAGIC })
                .map_err(|_| anyhow!("não foi possível descriptografar o cofre (chave incorreta ou arquivo alterado)"))?,
        );
        Ok(serde_json::from_slice(&plain)?)
    }

    pub fn save(&self, accounts: &[Account]) -> Result<()> {
        let plain = Zeroizing::new(serde_json::to_vec(accounts)?);
        let mut nonce = [0u8; NONCE_LEN];
        OsRng.fill_bytes(&mut nonce);
        let ct = self
            .cipher()
            .encrypt(XNonce::from_slice(&nonce), Payload { msg: &plain, aad: MAGIC })
            .map_err(|_| anyhow!("falha ao criptografar o cofre"))?;
        let mut out = Vec::with_capacity(4 + NONCE_LEN + ct.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
        let tmp = self.path.with_extension("vault.tmp");
        std::fs::write(&tmp, &out)?;
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }
}
