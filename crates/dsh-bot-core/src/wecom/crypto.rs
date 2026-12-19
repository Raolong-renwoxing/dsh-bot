use aes::Aes256;
use anyhow::{bail, Result};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use cbc::cipher::{BlockDecryptMut, KeyIvInit};

type Aes256CbcDec = cbc::Decryptor<Aes256>;

/// Decrypt a WeCom smart-bot media attachment using AES-256-CBC with
/// **32-byte block PKCS#7 unpadding** (exact match to `@wecom/aibot-node-sdk`).
pub fn decrypt_file(encrypted: &[u8], aes_key_b64: &str) -> Result<Vec<u8>> {
    if encrypted.is_empty() {
        bail!("decrypt_file: encrypted buffer is empty");
    }
    let trimmed = aes_key_b64.trim();
    if trimmed.is_empty() {
        bail!("decrypt_file: aesKey is empty");
    }
    let padded_key = if trimmed.len() % 4 != 0 {
        format!("{}{}", trimmed, "=".repeat(4 - (trimmed.len() % 4)))
    } else {
        trimmed.to_string()
    };
    let key = STANDARD
        .decode(padded_key.as_bytes())
        .or_else(|_| STANDARD.decode(trimmed.as_bytes()))?;
    if key.len() != 32 {
        bail!("decrypt_file: expected 32-byte AES key, got {} bytes", key.len());
    }
    if encrypted.len() % 16 != 0 {
        bail!(
            "decrypt_file: ciphertext length ({}) is not a multiple of 16",
            encrypted.len()
        );
    }

    let iv = &key[..16];
    let mut buf = encrypted.to_vec();
    let mut cipher = Aes256CbcDec::new_from_slices(&key, iv)
        .map_err(|e| anyhow::anyhow!("decrypt_file: cipher init failed: {e}"))?;

    for chunk in buf.chunks_exact_mut(16) {
        let block = cbc::cipher::Block::<Aes256CbcDec>::from_mut_slice(chunk);
        cipher.decrypt_block_mut(block);
    }

    pkcs7_unpad_32(&buf)
}

fn pkcs7_unpad_32(decrypted: &[u8]) -> Result<Vec<u8>> {
    if decrypted.is_empty() {
        bail!("decrypt_file: empty decrypted payload");
    }
    let pad_len = decrypted[decrypted.len() - 1] as usize;
    if pad_len < 1 || pad_len > 32 || pad_len > decrypted.len() {
        bail!("decrypt_file: invalid PKCS#7 padding value {pad_len}");
    }
    for &b in &decrypted[decrypted.len() - pad_len..] {
        if b as usize != pad_len {
            bail!("decrypt_file: PKCS#7 padding bytes mismatch");
        }
    }
    Ok(decrypted[..decrypted.len() - pad_len].to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cbc::cipher::BlockEncryptMut;

    type Aes256CbcEnc = cbc::Encryptor<Aes256>;

    #[test]
    fn decrypts_aes256_cbc_with_32_byte_pkcs7() {
        let key = [0x42u8; 32];
        let iv = &key[..16];
        let plaintext = b"hello wecom media payload!";
        let rem = plaintext.len() % 32;
        let pad = 32 - rem;
        let mut padded = plaintext.to_vec();
        padded.extend(std::iter::repeat_n(pad as u8, pad));

        let mut cipher = Aes256CbcEnc::new_from_slices(&key, iv).unwrap();
        for chunk in padded.chunks_exact_mut(16) {
            let block = cbc::cipher::Block::<Aes256CbcEnc>::from_mut_slice(chunk);
            cipher.encrypt_block_mut(block);
        }
        let key_b64 = STANDARD.encode(key);
        let out = decrypt_file(&padded, &key_b64).unwrap();
        assert_eq!(out, plaintext);
    }
}
