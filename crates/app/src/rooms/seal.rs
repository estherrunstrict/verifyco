//! The room key, participant tokens, and the AES-256-GCM seal around a partner's input.

use std::fmt;
use std::fmt::Write;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Key};
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

pub const KEY_BYTES: usize = 32;
pub const NONCE_BYTES: usize = 12;
const TOKEN_BYTES: usize = 32;

/// The 32 random bytes that seal a room's first input. It travels only in the invite link's URL
/// fragment and in the body of a submit, so the server never stores it.
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct RoomKey([u8; KEY_BYTES]);

impl RoomKey {
    pub fn generate() -> Self {
        let mut bytes = [0u8; KEY_BYTES];
        rand::fill(&mut bytes);
        Self(bytes)
    }

    pub fn cipher(&self) -> RoomCipher {
        RoomCipher(Aes256Gcm::new(&Key::<Aes256Gcm>::from(self.0)))
    }

    pub fn to_hex(&self) -> String {
        hex(&self.0)
    }

    /// Only the exact lowercase hex form `to_hex` prints is accepted.
    pub fn parse(s: &str) -> Option<Self> {
        unhex(s).map(Self)
    }
}

#[derive(ZeroizeOnDrop)]
pub struct RoomCipher(Aes256Gcm);

impl RoomCipher {
    /// Encrypts `plaintext` under `self`. `aad` binds the ciphertext to its room and partner, so a
    /// ciphertext moved to another row does not open.
    pub fn seal(&self, aad: &[u8], plaintext: &[u8]) -> Sealed {
        let mut nonce = [0u8; NONCE_BYTES];
        rand::fill(&mut nonce);
        let ciphertext = self
            .0
            .encrypt(
                &nonce.into(),
                Payload {
                    msg: plaintext,
                    aad,
                },
            )
            // AES-GCM rejects only plaintexts larger than 64 GiB.
            .expect("AES-256-GCM rejects only plaintexts larger than 64 GiB");
        Sealed { nonce, ciphertext }
    }

    pub fn open(&self, aad: &[u8], sealed: &Sealed) -> Result<Zeroizing<Vec<u8>>, OpenError> {
        self.0
            .decrypt(
                &sealed.nonce.into(),
                Payload {
                    msg: &sealed.ciphertext,
                    aad,
                },
            )
            .map(Zeroizing::new)
            .map_err(|_| OpenError)
    }

    pub fn seal_packed(&self, aad: &[u8], plaintext: &[u8]) -> Vec<u8> {
        self.seal(aad, plaintext).to_bytes()
    }

    pub fn open_packed(&self, aad: &[u8], packed: &[u8]) -> Result<Zeroizing<Vec<u8>>, OpenError> {
        let (nonce, ciphertext) = packed.split_at_checked(NONCE_BYTES).ok_or(OpenError)?;
        if ciphertext.len() < 16 {
            return Err(OpenError);
        }
        let nonce: [u8; NONCE_BYTES] = nonce.try_into().map_err(|_| OpenError)?;
        self.0
            .decrypt(
                &nonce.into(),
                Payload {
                    msg: ciphertext,
                    aad,
                },
            )
            .map(Zeroizing::new)
            .map_err(|_| OpenError)
    }

    pub fn verify_key_check(&self, aad: &[u8], check: &[u8]) -> Result<(), OpenError> {
        self.open_packed(aad, check).map(|_| ())
    }
}

impl fmt::Debug for RoomKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RoomKey(..)")
    }
}

/// The secret that lets one partner submit to a room. Only its SHA-256 is stored.
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct ParticipantToken([u8; TOKEN_BYTES]);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenHash([u8; 32]);

impl TokenHash {
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl ParticipantToken {
    pub fn generate() -> Self {
        let mut bytes = [0u8; TOKEN_BYTES];
        rand::fill(&mut bytes);
        Self(bytes)
    }

    pub fn to_hex(&self) -> String {
        hex(&self.0)
    }

    pub fn parse(s: &str) -> Option<Self> {
        unhex(s).map(Self)
    }

    pub fn hash(&self) -> TokenHash {
        TokenHash(Sha256::digest(self.0).into())
    }
}

impl fmt::Debug for ParticipantToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ParticipantToken(..)")
    }
}

/// An input as stored: a fresh random nonce and the AES-256-GCM ciphertext with its tag.
#[derive(Clone, PartialEq, Eq)]
pub struct Sealed {
    pub nonce: [u8; NONCE_BYTES],
    pub ciphertext: Vec<u8>,
}

impl Sealed {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(NONCE_BYTES + self.ciphertext.len());
        out.extend_from_slice(&self.nonce);
        out.extend_from_slice(&self.ciphertext);
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, OpenError> {
        let (nonce, ciphertext) = bytes.split_at_checked(NONCE_BYTES).ok_or(OpenError)?;
        if ciphertext.len() < 16 {
            return Err(OpenError);
        }
        Ok(Self {
            nonce: nonce.try_into().map_err(|_| OpenError)?,
            ciphertext: ciphertext.to_vec(),
        })
    }
}

impl fmt::Debug for Sealed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Sealed({} bytes)", self.ciphertext.len())
    }
}

/// The key, the associated data, or the ciphertext is not the one that was sealed. AES-GCM cannot
/// tell these apart, and neither does this error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the room key does not open the sealed input")]
pub struct OpenError;

/// Encrypts `plaintext` under `key`. `aad` binds the ciphertext to its room and partner, so a
/// ciphertext moved to another row does not open.
pub fn seal(key: &RoomKey, aad: &[u8], plaintext: &[u8]) -> Sealed {
    key.cipher().seal(aad, plaintext)
}

pub fn open(key: &RoomKey, aad: &[u8], sealed: &Sealed) -> Result<Zeroizing<Vec<u8>>, OpenError> {
    key.cipher().open(aad, sealed)
}

/// A nonce and an AES-GCM tag over an empty message, which only `key` reproduces. It reveals
/// nothing about the key and lets a submit be checked before anything is sealed.
pub fn key_check(key: &RoomKey, aad: &[u8]) -> Vec<u8> {
    key.cipher().seal_packed(aad, b"")
}

pub fn open_packed(
    key: &RoomKey,
    aad: &[u8],
    packed: &[u8],
) -> Result<Zeroizing<Vec<u8>>, OpenError> {
    key.cipher().open_packed(aad, packed)
}

pub fn seal_packed(key: &RoomKey, aad: &[u8], plaintext: &[u8]) -> Vec<u8> {
    key.cipher().seal_packed(aad, plaintext)
}

pub fn verify_key_check(key: &RoomKey, aad: &[u8], check: &[u8]) -> Result<(), OpenError> {
    key.cipher().verify_key_check(aad, check)
}

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

fn unhex<const N: usize>(s: &str) -> Option<[u8; N]> {
    if s.len() != N * 2 || !s.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let mut bytes = [0u8; N];
    for (byte, pair) in bytes.iter_mut().zip(s.as_bytes().chunks(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_input_opens_with_its_key_and_aad() {
        let key = RoomKey::generate();
        let sealed = seal(&key, b"room:a", b"{\"net\":1}");
        assert_eq!(
            open(&key, b"room:a", &sealed).unwrap().as_slice(),
            b"{\"net\":1}"
        );
    }

    #[test]
    fn a_key_one_byte_off_does_not_open() {
        let key = RoomKey::generate();
        let sealed = seal(&key, b"room:a", b"secret");
        let mut other = key.0;
        other[0] ^= 1;
        assert_eq!(open(&RoomKey(other), b"room:a", &sealed), Err(OpenError));
    }

    #[test]
    fn other_aad_does_not_open() {
        let key = RoomKey::generate();
        let sealed = seal(&key, b"room:a", b"secret");
        assert_eq!(open(&key, b"room:b", &sealed), Err(OpenError));
    }

    #[test]
    fn ciphertext_does_not_hold_the_plaintext() {
        let key = RoomKey::generate();
        let sealed = seal(&key, b"", b"123456789");
        assert!(!sealed.ciphertext.windows(9).any(|w| w == b"123456789"));
    }

    #[test]
    fn key_check_accepts_only_its_key_and_aad() {
        let key = RoomKey::generate();
        let check = key_check(&key, b"room");
        assert_eq!(check.len(), NONCE_BYTES + 16);
        assert_eq!(verify_key_check(&key, b"room", &check), Ok(()));
        assert_eq!(verify_key_check(&key, b"other", &check), Err(OpenError));
        let mut other = key.0;
        other[31] ^= 0x80;
        assert_eq!(
            verify_key_check(&RoomKey(other), b"room", &check),
            Err(OpenError)
        );
        assert_eq!(verify_key_check(&key, b"room", &check[..5]), Err(OpenError));
    }

    #[test]
    fn key_round_trips_through_hex_and_rejects_other_forms() {
        let key = RoomKey::generate();
        assert_eq!(RoomKey::parse(&key.to_hex()), Some(key.clone()));
        assert_eq!(RoomKey::parse(&key.to_hex().to_uppercase()), None);
        assert_eq!(RoomKey::parse(&key.to_hex()[2..]), None);
        assert_eq!(format!("{key:?}"), "RoomKey(..)");
    }

    #[test]
    fn token_hash_is_sha256_of_the_bytes() {
        let token = ParticipantToken::parse(&"00".repeat(32)).unwrap();
        assert_eq!(
            hex(token.hash().as_bytes()),
            "66687aadf862bd776c8fc18b8e9f8e20089714856ee233b3902a591d0d5f2925"
        );
        assert_eq!(format!("{token:?}"), "ParticipantToken(..)");
    }

    #[test]
    fn room_key_cipher_and_token_implement_zeroize_on_drop() {
        fn assert_zeroize<T: ZeroizeOnDrop>() {}
        assert_zeroize::<RoomKey>();
        assert_zeroize::<RoomCipher>();
        assert_zeroize::<ParticipantToken>();
    }
}
