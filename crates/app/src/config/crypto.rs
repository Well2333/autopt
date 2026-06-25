//! 凭据加密（spec §12）：AES-256-GCM，主密钥来自 `AUTOPT_SECRET` 或自动生成的 0600 密钥文件。

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use anyhow::Context;
use rand::RngCore;
use std::path::Path;

pub struct Crypto {
    cipher: Aes256Gcm,
}

impl Crypto {
    /// 用 32 字节密钥构造。
    pub fn from_key(key: &[u8; 32]) -> Self {
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key));
        Crypto { cipher }
    }

    /// 解析主密钥：优先 `AUTOPT_SECRET`（hex 或任意串经 SHA-less 截断扩展），
    /// 否则在 `key_path` 读/写一个随机 0600 密钥文件。
    pub fn resolve(key_path: &Path) -> anyhow::Result<Self> {
        if let Ok(secret) = std::env::var("AUTOPT_SECRET") {
            return Ok(Crypto::from_key(&derive_key(secret.as_bytes())));
        }
        if key_path.exists() {
            let raw = std::fs::read(key_path).context("读取密钥文件")?;
            anyhow::ensure!(raw.len() >= 32, "密钥文件损坏");
            let mut k = [0u8; 32];
            k.copy_from_slice(&raw[..32]);
            return Ok(Crypto::from_key(&k));
        }
        // 生成新密钥
        let mut k = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut k);
        if let Some(parent) = key_path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        std::fs::write(key_path, k).context("写入密钥文件")?;
        set_owner_only(key_path);
        Ok(Crypto::from_key(&k))
    }

    /// 加密，输出 hex(nonce(12) || ciphertext)。
    pub fn seal(&self, plaintext: &str) -> anyhow::Result<String> {
        let mut nonce_bytes = [0u8; 12];
        rand::thread_rng().fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ct = self
            .cipher
            .encrypt(nonce, plaintext.as_bytes())
            .map_err(|e| anyhow::anyhow!("加密失败: {e}"))?;
        let mut out = nonce_bytes.to_vec();
        out.extend_from_slice(&ct);
        Ok(hex_encode(&out))
    }

    /// 解密 hex(nonce || ciphertext)。
    pub fn open(&self, hex: &str) -> anyhow::Result<String> {
        let raw = hex_decode(hex).context("hex 解码")?;
        anyhow::ensure!(raw.len() > 12, "密文过短");
        let nonce = Nonce::from_slice(&raw[..12]);
        let pt = self
            .cipher
            .decrypt(nonce, &raw[12..])
            .map_err(|e| anyhow::anyhow!("解密失败: {e}"))?;
        Ok(String::from_utf8(pt).context("密文非 UTF-8")?)
    }
}

/// 把任意 secret 扩展为 32 字节密钥（重复/截断，足够本地保护用途）。
fn derive_key(secret: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 32];
    if secret.is_empty() {
        return k;
    }
    for (i, b) in k.iter_mut().enumerate() {
        *b = secret[i % secret.len()] ^ (i as u8).wrapping_mul(31);
    }
    k
}

#[cfg(unix)]
fn set_owner_only(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}
#[cfg(not(unix))]
fn set_owner_only(_path: &Path) {}

fn hex_encode(data: &[u8]) -> String {
    let mut s = String::with_capacity(data.len() * 2);
    for b in data {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn hex_decode(s: &str) -> anyhow::Result<Vec<u8>> {
    anyhow::ensure!(s.len() % 2 == 0, "hex 长度非偶数");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).context("非法 hex"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_open_roundtrip() {
        let c = Crypto::from_key(&[7u8; 32]);
        let secret = "ET9AnVeLNziq-密码";
        let sealed = c.seal(secret).unwrap();
        assert_ne!(sealed, secret);
        assert_eq!(c.open(&sealed).unwrap(), secret);
    }

    #[test]
    fn different_key_fails_to_open() {
        let a = Crypto::from_key(&[1u8; 32]);
        let b = Crypto::from_key(&[2u8; 32]);
        let sealed = a.seal("hello").unwrap();
        assert!(b.open(&sealed).is_err());
    }

    #[test]
    fn nonce_randomized_each_time() {
        let c = Crypto::from_key(&[9u8; 32]);
        assert_ne!(c.seal("x").unwrap(), c.seal("x").unwrap());
    }

    #[test]
    fn hex_roundtrip() {
        let data = vec![0u8, 255, 16, 128];
        assert_eq!(hex_decode(&hex_encode(&data)).unwrap(), data);
    }
}
