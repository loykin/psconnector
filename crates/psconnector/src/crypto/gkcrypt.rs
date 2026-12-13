//! Encryption for the stream (Takion) stage.
//!
//! - Key exchange: secp256k1 ECDH. Public keys are exchanged with an HMAC signature keyed by handshake_key.
//! - Encryption: an AES-128 CTR-like key stream. Each packet uses it from the key_pos in its header.
//! - Authentication: the first 4 bytes of an AES-GCM tag (GMAC). The GMAC key is refreshed every 45000 bytes.
//!
//! The sending (local) and receiving (remote) directions are derived from the same secret with different
//! indices (2 and 3).

use aes::Aes128;
use aes::cipher::{BlockEncrypt, KeyInit, generic_array::GenericArray};
use aes_gcm::{AesGcm, aead::AeadInPlace, aes::cipher::consts::U16};
use hmac::{Hmac, Mac};
use k256::PublicKey;
use k256::ecdh::EphemeralSecret;
use k256::elliptic_curve::Generate;
use k256::elliptic_curve::sec1::ToSec1Point;
use sha2::{Digest, Sha256};

const GMAC_REFRESH_IV: u64 = 44910;
const GMAC_REFRESH_KEY_POS: u64 = 45000;

type Gcm16 = AesGcm<Aes128, U16>;

/// Treats the IV as a little-endian 128-bit integer and adds counter.
pub fn counter_add(counter: u64, iv: &[u8; 16]) -> [u8; 16] {
    u128::from_le_bytes(*iv).wrapping_add(counter as u128).to_le_bytes()
}

fn base_key_iv(secret: &[u8], handshake_key: &[u8; 16], index: u8) -> ([u8; 16], [u8; 16]) {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(secret).expect("HMAC key");
    mac.update(&[0x01, index, 0x00]);
    mac.update(handshake_key);
    mac.update(&[0x01, 0x00]);
    let h = mac.finalize().into_bytes();
    (h[..16].try_into().unwrap(), h[16..].try_into().unwrap())
}

fn gmac_key(index: u64, key: &[u8; 16], iv: &[u8; 16]) -> [u8; 16] {
    let mut sha = Sha256::new();
    sha.update(key);
    sha.update(counter_add(index * GMAC_REFRESH_IV, iv));
    let h = sha.finalize();
    let mut out = [0u8; 16];
    for i in 0..16 {
        out[i] = h[i] ^ h[16 + i];
    }
    out
}

/// Cipher for one direction (send or receive).
pub struct DirCipher {
    base_key: [u8; 16],
    base_iv: [u8; 16],
    base_gmac_key: [u8; 16],
    current_gmac_key: [u8; 16],
    gmac_index: u64,
    aes: Aes128,
}

impl DirCipher {
    fn new(secret: &[u8], handshake_key: &[u8; 16], index: u8) -> Self {
        let (base_key, base_iv) = base_key_iv(secret, handshake_key, index);
        let base_gmac_key = gmac_key(0, &base_key, &base_iv);
        Self {
            base_key,
            base_iv,
            base_gmac_key,
            current_gmac_key: base_gmac_key,
            gmac_index: 0,
            aes: Aes128::new(&base_key.into()),
        }
    }

    /// XORs with the key stream at key_pos (same operation for encrypt and decrypt).
    pub fn xor(&self, key_pos: u64, data: &mut [u8]) {
        let pad = (key_pos % 16) as usize;
        let first_block = key_pos / 16 + 1; // the stream starts at the next block
        let blocks = (pad + data.len()).div_ceil(16);
        let mut stream = Vec::with_capacity(blocks * 16);
        for b in 0..blocks as u64 {
            let mut block = GenericArray::from(counter_add(first_block + b, &self.base_iv));
            self.aes.encrypt_block(&mut block);
            stream.extend_from_slice(&block);
        }
        for (d, k) in data.iter_mut().zip(&stream[pad..]) {
            *d ^= k;
        }
    }

    /// 4-byte tag over the whole packet (with the gmac field zeroed).
    pub fn gmac(&mut self, data: &[u8], key_pos: u64) -> [u8; 4] {
        let iv = counter_add(key_pos / 16, &self.base_iv);
        let index = if key_pos > 0 { (key_pos - 1) / GMAC_REFRESH_KEY_POS } else { 0 };
        let key = if index > self.gmac_index {
            self.gmac_index = index;
            // like pyremoteplay, new keys are derived from base_gmac_key
            self.current_gmac_key = gmac_key(index, &self.base_gmac_key, &self.base_iv);
            self.current_gmac_key
        } else if index < self.gmac_index {
            gmac_key(index, &self.base_key, &self.base_iv)
        } else {
            self.current_gmac_key
        };
        let gcm = Gcm16::new(&key.into());
        let tag = gcm.encrypt_in_place_detached(GenericArray::from_slice(&iv), data, &mut []).expect("GMAC");
        tag[..4].try_into().unwrap()
    }
}

/// Pair of send (local) and receive (remote) ciphers. Also tracks the send-side key_pos.
pub struct StreamCipher {
    pub local: DirCipher,
    pub remote: DirCipher,
    pub key_pos: u64,
    /// The highest key position the console's packets have reached, in full (see [`Self::decrypt`])
    remote_pos: u64,
    /// Added to every decrypt position (diagnostics only; 0 otherwise)
    skew: u64,
}

impl StreamCipher {
    pub fn new(secret: &[u8], handshake_key: &[u8; 16]) -> Self {
        Self {
            local: DirCipher::new(secret, handshake_key, 2),
            remote: DirCipher::new(secret, handshake_key, 3),
            key_pos: 0,
            remote_pos: 0,
            skew: 0,
        }
    }

    /// Decrypts a packet from the console (video, audio, haptics). Its header carries only the low 32 bits of
    /// the key position: past 4 GiB of stream (about 40 minutes of play at 15 Mbit/s) they start over while
    /// the console's keystream goes on, and taking them as the position turns every packet after that into
    /// noise. The full position is the one nearest the highest seen.
    pub fn decrypt(&mut self, wire_key_pos: u64, data: &mut [u8]) {
        let pos = extend_key_pos(&mut self.remote_pos, wire_key_pos as u32);
        self.remote.xor(pos + self.skew, data);
    }

    /// Diagnostics: decrypts `by` bytes off from now on (`PSCONNECTOR_SKEW_KEYSTREAM`).
    pub(crate) fn skew(&mut self, by: u64) {
        self.skew = by;
    }
}

/// The full key position for a 32-bit `wire` value: the one nearest `highest`, the highest seen so far
/// (packets arrive a little out of order, on either side of a wrap). Raises `highest`.
fn extend_key_pos(highest: &mut u64, wire: u32) -> u64 {
    const SPAN: u64 = 1 << 32;
    let mut pos = (*highest & !(SPAN - 1)) | u64::from(wire);
    if pos + SPAN / 2 < *highest {
        pos += SPAN;
    } else if pos > *highest + SPAN / 2 && pos >= SPAN {
        pos -= SPAN;
    }
    if pos > *highest {
        if pos / SPAN > *highest / SPAN {
            log::info!("stream key position passed {} GiB", pos / SPAN * 4);
        }
        *highest = pos;
    }
    pos
}

/// ECDH key exchange state.
pub struct Ecdh {
    pub handshake_key: [u8; 16],
    secret: EphemeralSecret,
    pub public_key: Vec<u8>,
    pub public_sig: Vec<u8>,
}

pub(crate) fn sig(key: &[u8; 16], data: &[u8]) -> Vec<u8> {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC key");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

impl Ecdh {
    pub fn new() -> Self {
        let handshake_key: [u8; 16] = rand::random();
        let secret = EphemeralSecret::generate();
        let public_key = secret.public_key().to_sec1_point(false).as_bytes().to_vec();
        let public_sig = sig(&handshake_key, &public_key);
        Self { handshake_key, secret, public_key, public_sig }
    }

    /// Verifies the console public key signature and derives the shared secret (32-byte x coordinate).
    pub fn shared_secret(&self, remote_key: &[u8], remote_sig: &[u8]) -> crate::Result<Vec<u8>> {
        if sig(&self.handshake_key, remote_key) != remote_sig {
            return Err(crate::error::protocol("console public key signature mismatch"));
        }
        let remote = PublicKey::from_sec1_bytes(remote_key)
            .map_err(|_| crate::error::protocol("unexpected console public key format"))?;
        Ok(self.secret.diffie_hellman(&remote).raw_secret_bytes().to_vec())
    }
}

impl Default for Ecdh {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod key_pos_tests {
    use super::extend_key_pos;

    #[test]
    fn a_new_stream_and_reordered_packets_keep_their_positions() {
        let mut high = 0;
        assert_eq!(extend_key_pos(&mut high, 0), 0);
        assert_eq!(extend_key_pos(&mut high, 1400), 1400);
        // an earlier packet arriving late
        assert_eq!(extend_key_pos(&mut high, 200), 200);
        assert_eq!(high, 1400);
    }

    #[test]
    fn the_position_goes_on_past_each_4_gib() {
        let mut high = 0;
        for wire in [0x4000_0000u32, 0x8000_0000, 0xC000_0000, 0xFFFF_FF00] {
            assert_eq!(extend_key_pos(&mut high, wire), u64::from(wire));
        }
        // wrapped on the wire
        assert_eq!(extend_key_pos(&mut high, 0x10), (1 << 32) + 0x10);
        // a late packet from just before the wrap stays before it
        assert_eq!(extend_key_pos(&mut high, 0xFFFF_FFF0), 0xFFFF_FFF0);
        assert_eq!(high, (1 << 32) + 0x10);
        // and the second wrap, reached in steps
        for wire in [0x4000_0000u32, 0x8000_0000, 0xC000_0000, 0xFFFF_0000] {
            assert_eq!(extend_key_pos(&mut high, wire), (1 << 32) + u64::from(wire));
        }
        assert_eq!(extend_key_pos(&mut high, 5), (2 << 32) + 5);
    }
}
