//! The store's key for the Touch ID unlock, sealed for a key that only this Mac's Secure Enclave can use, and only after a
//! finger or the Mac's password (docs/prd-store-stays-open.md). The app makes and asks the enclave key, because the prompt
//! is its own; here is the sealed file. No Keychain: macOS refuses it to a program without a provisioning profile.

use super::{files, seal, KEY_LEN};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use ring::{agreement, hmac, rand::SystemRandom};
use serde::{Deserialize, Serialize};
use std::path::Path;
use zeroize::Zeroizing;

const VERSION: u32 = 1;
const MISSING: &str = "The Touch ID key could not be found.";
const UNUSABLE: &str = "The Touch ID key of this Mac cannot be used. Unlock with the master password and turn Touch ID on again.";

/// The enclave key as the app made it: bytes that only this Mac's enclave can open, and the public part (X9.63).
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnclaveKey {
    pub enclave_key: String,
    pub public_key: String,
}

/// What the enclave has to agree with for the next unlock.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub enclave_key: String,
    pub ephemeral: String,
}

/// The enclave's answer to a `Request`.
pub struct Proof {
    pub ephemeral: String,
    pub shared: Zeroizing<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sealed {
    version: u32,
    #[serde(flatten)]
    key: EnclaveKey,
    ephemeral: String,
    nonce: String,
    sealed: String,
    /// Made with the store's key: the enclave key is the one that was given to an open store. Any program of this user can
    /// write this file, and a key slipped in would get the store's next key when the master password changes.
    vouched: String,
}

fn vouching(store_key: &[u8; KEY_LEN]) -> Result<hmac::Key, String> {
    let mut key = Zeroizing::new([0u8; KEY_LEN]);
    hkdf::Hkdf::<sha2::Sha256>::new(None, store_key).expand(b"muya touch id vouch v1", key.as_mut()).map_err(|_| "key derivation failed")?;
    Ok(hmac::Key::new(hmac::HMAC_SHA256, key.as_ref()))
}

fn vouched_text(k: &EnclaveKey) -> Vec<u8> {
    format!("{}:{}:{}", k.enclave_key.len(), k.enclave_key, k.public_key).into_bytes()
}

fn read(vault: &Path) -> Result<Sealed, String> {
    let bytes = std::fs::read(files::beside(vault, files::TOUCH_ID)).map_err(|_| MISSING)?;
    serde_json::from_slice::<Sealed>(&bytes).ok().filter(|s| s.version == VERSION).ok_or_else(|| UNUSABLE.into())
}

/// The key that seals: from the agreement and both public parts, so an answer fits this one seal only.
fn sealing_key(shared: &[u8], ephemeral: &[u8], public: &[u8]) -> Result<Zeroizing<[u8; KEY_LEN]>, String> {
    let info = [b"muya touch id v1".as_slice(), ephemeral, public].concat();
    let mut key = Zeroizing::new([0u8; KEY_LEN]);
    hkdf::Hkdf::<sha2::Sha256>::new(None, shared).expand(&info, key.as_mut()).map_err(|_| "key derivation failed")?;
    Ok(key)
}

/// Seals `key` for a new enclave key, or for the one that is there if the store's key `known` vouches for it.
pub(super) fn store(vault: &Path, new: Option<EnclaveKey>, known: &[u8; KEY_LEN], key: &[u8; KEY_LEN]) -> Result<(), String> {
    let for_key = match new {
        Some(k) => k,
        None => {
            let there = read(vault)?;
            let tag = B64.decode(&there.vouched).map_err(|_| UNUSABLE)?;
            hmac::verify(&vouching(known)?, &vouched_text(&there.key), &tag).map_err(|_| UNUSABLE)?;
            there.key
        }
    };
    let vouched = B64.encode(hmac::sign(&vouching(key)?, &vouched_text(&for_key)));
    let public = B64.decode(&for_key.public_key).map_err(|_| "The enclave key is not valid.")?;
    let failed = |_| "The enclave key is not valid.".to_string();
    let mine = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &SystemRandom::new()).map_err(failed)?;
    let ephemeral = mine.compute_public_key().map_err(failed)?;
    let sealing = agreement::agree_ephemeral(mine, &agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, &public), |shared| {
        sealing_key(shared, ephemeral.as_ref(), &public)
    })
    .map_err(failed)??;
    let (nonce, sealed) = seal(&sealing, key)?;
    let file = Sealed { version: VERSION, key: for_key, ephemeral: B64.encode(ephemeral.as_ref()), nonce: B64.encode(nonce), sealed: B64.encode(sealed), vouched };
    super::atomic_write(&files::beside(vault, files::TOUCH_ID), &serde_json::to_vec_pretty(&file).map_err(|e| e.to_string())?)
}

pub(super) fn request(vault: &Path) -> Result<Request, String> {
    read(vault).map(|s| Request { enclave_key: s.key.enclave_key, ephemeral: s.ephemeral })
}

pub(super) fn load(vault: &Path, proof: &Proof) -> Result<[u8; KEY_LEN], String> {
    let s = read(vault)?;
    if s.ephemeral != proof.ephemeral {
        // Sealed again since the app asked: the master password was changed meanwhile.
        return Err(super::OVERTAKEN.into());
    }
    let bytes = |t: &str| B64.decode(t).map_err(|_| UNUSABLE.to_string());
    let shared = Zeroizing::new(bytes(&proof.shared)?);
    let sealing = sealing_key(&shared, &bytes(&s.ephemeral)?, &bytes(&s.key.public_key)?)?;
    let key = Zeroizing::new(super::open(&sealing, &bytes(&s.nonce)?, &bytes(&s.sealed)?).map_err(|_| UNUSABLE)?);
    key.as_slice().try_into().map_err(|_| UNUSABLE.into())
}

pub(super) fn exists(vault: &Path) -> bool {
    files::beside(vault, files::TOUCH_ID).exists()
}

pub(super) fn delete(vault: &Path) -> Result<(), String> {
    match std::fs::remove_file(files::beside(vault, files::TOUCH_ID)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// Stands for the enclave: a key that can agree once.
    fn enclave() -> (agreement::EphemeralPrivateKey, EnclaveKey) {
        let k = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &SystemRandom::new()).unwrap();
        let public = B64.encode(k.compute_public_key().unwrap().as_ref());
        (k, EnclaveKey { enclave_key: "blob".into(), public_key: public })
    }

    fn agree(k: agreement::EphemeralPrivateKey, r: &Request) -> Proof {
        let theirs = agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, B64.decode(&r.ephemeral).unwrap());
        Proof { ephemeral: r.ephemeral.clone(), shared: agreement::agree_ephemeral(k, &theirs, |s| Zeroizing::new(B64.encode(s))).unwrap() }
    }

    #[test]
    fn only_the_enclave_s_own_answer_opens_the_key() {
        let d = tempfile::tempdir().unwrap();
        let vault = d.path().join("vault");
        let key = [7u8; KEY_LEN];
        assert!(!exists(&vault) && request(&vault).is_err() && store(&vault, None, &key, &key).is_err());
        let (k, public) = enclave();
        store(&vault, Some(public), &key, &key).unwrap();
        let file = files::beside(&vault, files::TOUCH_ID);
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        let r = request(&vault).unwrap();
        assert_eq!(r.enclave_key, "blob");
        let stranger = agree(enclave().0, &r);
        assert_eq!(load(&vault, &stranger).unwrap_err(), UNUSABLE);
        let mine = agree(k, &r);
        assert_eq!(load(&vault, &mine).unwrap(), key);
        // Sealed again for the same enclave key: the answer to the old request opens nothing.
        store(&vault, None, &key, &[8u8; KEY_LEN]).unwrap();
        assert_eq!(request(&vault).unwrap().enclave_key, "blob");
        assert_eq!(load(&vault, &mine).unwrap_err(), super::super::OVERTAKEN);
        delete(&vault).unwrap();
        delete(&vault).unwrap();
        assert!(!exists(&vault));
    }

    #[test]
    fn a_public_key_slipped_into_the_file_never_gets_the_next_key() {
        let d = tempfile::tempdir().unwrap();
        let vault = d.path().join("vault");
        let file = files::beside(&vault, files::TOUCH_ID);
        let (old, new) = ([1u8; KEY_LEN], [2u8; KEY_LEN]);
        store(&vault, Some(enclave().1), &old, &old).unwrap();
        let good = std::fs::read(&file).unwrap();
        let mut v: serde_json::Value = serde_json::from_slice(&good).unwrap();
        v["publicKey"] = enclave().1.public_key.into();
        std::fs::write(&file, v.to_string()).unwrap();
        assert_eq!(store(&vault, None, &old, &new).unwrap_err(), UNUSABLE);
        // A file made by a stranger from nothing: vouched for with a key that is not the store's.
        store(&vault, Some(enclave().1), &[9; KEY_LEN], &[9; KEY_LEN]).unwrap();
        assert_eq!(store(&vault, None, &old, &new).unwrap_err(), UNUSABLE);
        std::fs::write(&file, good).unwrap();
        store(&vault, None, &old, &new).unwrap();
        store(&vault, None, &new, &old).unwrap();
    }

    #[test]
    fn a_file_of_a_newer_muya_and_a_bad_public_key_are_refused() {
        let d = tempfile::tempdir().unwrap();
        let vault = d.path().join("vault");
        assert!(store(&vault, Some(EnclaveKey { enclave_key: "b".into(), public_key: "AAAA".into() }), &[1; KEY_LEN], &[1; KEY_LEN]).is_err() && !exists(&vault));
        store(&vault, Some(enclave().1), &[1; KEY_LEN], &[1; KEY_LEN]).unwrap();
        let file = files::beside(&vault, files::TOUCH_ID);
        let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        v["version"] = 2.into();
        std::fs::write(&file, v.to_string()).unwrap();
        assert_eq!(request(&vault).err().unwrap(), UNUSABLE);
    }
}
