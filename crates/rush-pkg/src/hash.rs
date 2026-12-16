//! Pure-Rust FIPS 180-4 SHA-256 and canonical Merkle source tree hashing.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

const INITIAL_STATE: [u32; 8] = [
    0x6a09_e667,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];

const K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

/// Streaming FIPS 180-4 SHA-256 hasher.
#[derive(Clone, Debug)]
pub struct Sha256 {
    state: [u32; 8],
    buffer: [u8; 64],
    buffer_len: usize,
    total_bits: u64,
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    /// Creates a new SHA-256 state.
    pub fn new() -> Self {
        Self {
            state: INITIAL_STATE,
            buffer: [0; 64],
            buffer_len: 0,
            total_bits: 0,
        }
    }

    /// Feeds bytes into the hasher.
    #[inline]
    pub fn update(&mut self, data: &[u8]) {
        self.total_bits = self
            .total_bits
            .wrapping_add((data.len() as u64).wrapping_mul(8));

        let mut offset = 0;
        if self.buffer_len > 0 {
            let need = 64 - self.buffer_len;
            let take = need.min(data.len());
            self.buffer[self.buffer_len..self.buffer_len + take].copy_from_slice(&data[..take]);
            self.buffer_len += take;
            offset += take;
            if self.buffer_len == 64 {
                let block = self.buffer;
                compress(&mut self.state, &block);
                self.buffer_len = 0;
            }
        }

        let (chunks, rem) = data[offset..].as_chunks::<64>();
        for block in chunks {
            compress(&mut self.state, block);
        }
        if !rem.is_empty() {
            self.buffer[..rem.len()].copy_from_slice(rem);
            self.buffer_len = rem.len();
        }
    }

    /// Finalizes the digest and returns 32 bytes.
    pub fn finalize(mut self) -> [u8; 32] {
        let len = self.buffer_len;
        self.buffer[len] = 0x80;
        if len + 1 > 56 {
            self.buffer[len + 1..64].fill(0);
            let block = self.buffer;
            compress(&mut self.state, &block);
            self.buffer.fill(0);
        } else {
            self.buffer[len + 1..56].fill(0);
        }

        self.buffer[56..64].copy_from_slice(&self.total_bits.to_be_bytes());
        let block = self.buffer;
        compress(&mut self.state, &block);

        let mut out = [0u8; 32];
        for (idx, word) in self.state.iter().enumerate() {
            out[idx * 4..idx * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    /// Computes SHA-256 of a byte slice in one shot.
    pub fn digest(data: &[u8]) -> [u8; 32] {
        let mut h = Self::new();
        h.update(data);
        h.finalize()
    }
}

#[inline]
fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = [0u32; 64];
    for (idx, chunk) in block.as_chunks::<4>().0.iter().enumerate() {
        w[idx] = u32::from_be_bytes(*chunk);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }

    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ ((!e) & g);
        let temp1 = h
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(K[i])
            .wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let temp2 = s0.wrapping_add(maj);

        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(temp1);
        d = c;
        c = b;
        b = a;
        a = temp1.wrapping_add(temp2);
    }

    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
    state[5] = state[5].wrapping_add(f);
    state[6] = state[6].wrapping_add(g);
    state[7] = state[7].wrapping_add(h);
}

/// Cryptographic SHA-256 content digest formatted as `sha256:<64-hex>`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContentHash([u8; 32]);

impl ContentHash {
    /// Creates a `ContentHash` from raw 32-byte digest bytes.
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Returns the underlying 32-byte SHA-256 digest.
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Formats the digest as 64 lowercase ASCII hex bytes on the stack.
    pub(crate) fn to_hex_bytes(self) -> [u8; 64] {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = [0u8; 64];
        for (i, &byte) in self.0.iter().enumerate() {
            out[i * 2] = HEX[(byte >> 4) as usize];
            out[i * 2 + 1] = HEX[(byte & 0x0f) as usize];
        }
        out
    }
}

impl fmt::Debug for ContentHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ContentHash({self})")
    }
}

impl fmt::Display for ContentHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let hex_bytes = self.to_hex_bytes();
        let hex = std::str::from_utf8(&hex_bytes).expect("ASCII hex");
        f.write_str("sha256:")?;
        f.write_str(hex)
    }
}

/// Error returned when parsing a [`ContentHash`] string fails.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HashParseError {
    /// Human-readable reason.
    pub message: String,
}

impl fmt::Display for HashParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for HashParseError {}

impl FromStr for ContentHash {
    type Err = HashParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let hex = s.strip_prefix("sha256:").ok_or_else(|| HashParseError {
            message: format!("expected 'sha256:' prefix, got '{s}'"),
        })?;
        if hex.len() != 64 {
            return Err(HashParseError {
                message: format!("expected 64 hex chars after 'sha256:', got {}", hex.len()),
            });
        }
        let mut bytes = [0u8; 32];
        let raw = hex.as_bytes();
        for i in 0..32 {
            let hi = decode_hex(raw[i * 2])?;
            let lo = decode_hex(raw[i * 2 + 1])?;
            bytes[i] = (hi << 4) | lo;
        }
        Ok(Self(bytes))
    }
}

fn decode_hex(b: u8) -> Result<u8, HashParseError> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(HashParseError {
            message: format!("invalid hex byte '{}'", b as char),
        }),
    }
}

/// Hashes arbitrary bytes with an explicit domain separation tag.
pub fn hash_bytes(domain: &str, data: &[u8]) -> ContentHash {
    let mut hasher = Sha256::new();
    hasher.update(domain.as_bytes());
    hasher.update(&[0]);
    hasher.update(&(data.len() as u64).to_le_bytes());
    hasher.update(data);
    ContentHash(hasher.finalize())
}

/// Computes the canonical Merkle root of a package source tree.
///
/// Entries are sorted lexicographically by normalized UTF-8 relative path
/// (inherited from `BTreeMap`). Each file is hashed individually with domain
/// `"rush-pkg-blob-v1"` before combining `(len(path), path, blob_hash)` under
/// domain `"rush-pkg-tree-v1"`.
pub fn hash_source_tree(files: &BTreeMap<String, Vec<u8>>) -> ContentHash {
    let mut tree = Sha256::new();
    tree.update(b"rush-pkg-tree-v1\0");
    tree.update(&(files.len() as u64).to_le_bytes());
    for (path, content) in files {
        let blob = hash_bytes("rush-pkg-blob-v1", content);
        tree.update(&(path.len() as u64).to_le_bytes());
        tree.update(path.as_bytes());
        tree.update(blob.as_bytes());
    }
    ContentHash(tree.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_nist_fips_180_4_vectors() {
        assert_eq!(
            ContentHash::from_bytes(Sha256::digest(b"")).to_string(),
            "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            ContentHash::from_bytes(Sha256::digest(b"abc")).to_string(),
            "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            ContentHash::from_bytes(Sha256::digest(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            ))
            .to_string(),
            "sha256:248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn content_hash_round_trip_and_errors() {
        let h = hash_bytes("test", b"hello");
        let parsed: ContentHash = h.to_string().parse().expect("valid hash");
        assert_eq!(h, parsed);

        assert!("md5:1234".parse::<ContentHash>().is_err());
        assert!("sha256:1234".parse::<ContentHash>().is_err());
        let bad = format!("sha256:{}", "z".repeat(64));
        assert!(bad.parse::<ContentHash>().is_err());
    }

    #[test]
    fn source_tree_hash_is_deterministic_and_tamper_sensitive() {
        let mut tree_a = BTreeMap::new();
        tree_a.insert(
            "src/lib.r".to_string(),
            b"fn f() -> int { return 1 }".to_vec(),
        );
        tree_a.insert("rush.pkg".to_string(), b"[package]\nname=\"@a/b\"".to_vec());

        let mut tree_b = BTreeMap::new();
        tree_b.insert("rush.pkg".to_string(), b"[package]\nname=\"@a/b\"".to_vec());
        tree_b.insert(
            "src/lib.r".to_string(),
            b"fn f() -> int { return 1 }".to_vec(),
        );

        assert_eq!(hash_source_tree(&tree_a), hash_source_tree(&tree_b));

        tree_b.insert(
            "src/lib.r".to_string(),
            b"fn f() -> int { return 2 }".to_vec(),
        );
        assert_ne!(hash_source_tree(&tree_a), hash_source_tree(&tree_b));
    }
}
