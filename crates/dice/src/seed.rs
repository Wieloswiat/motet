use std::fmt;

use crate::eval::{Source, SourceError};

/// Identifies the seeded stream and rejection-sampling mapping in roll records.
pub const SEED_ALGORITHM_VERSION: &str = "motet-dice-chacha20/1";

/// Byte length of a dice seed (`ChaCha20` 256-bit key).
pub const SEED_LEN: usize = 32;

const STATE_WORDS: usize = 16;
const BLOCK_BYTES: usize = 64;
const CONSTANTS: [u32; 4] = [0x6170_7865, 0x3320_646e, 0x7962_2d32, 0x6b20_6574];

/// Deterministic [`Source`] backed by RFC 8439 §2.3 `ChaCha20` blocks (`nonce = 0`,
/// `counter = 0, 1, ...`, little-endian 32-bit words).
pub struct SeededSource {
    seed: [u8; SEED_LEN],
    next_counter: Option<u32>,
    words: [u32; STATE_WORDS],
    index: usize,
}

impl fmt::Debug for SeededSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SeededSource")
            .field("next_counter", &self.next_counter)
            .field("index", &self.index)
            .finish_non_exhaustive()
    }
}

impl SeededSource {
    #[must_use]
    pub const fn new(seed: [u8; SEED_LEN]) -> Self {
        Self {
            seed,
            next_counter: Some(0),
            words: [0; STATE_WORDS],
            index: STATE_WORDS,
        }
    }

    /// Next little-endian 32-bit word from the `ChaCha20` stream.
    pub fn next_u32(&mut self) -> Result<u32, SourceError> {
        if let Some(&word) = self.words.get(self.index) {
            self.index += 1;
            return Ok(word);
        }
        let counter = self.next_counter.ok_or(SourceError::Failed)?;
        self.next_counter = counter.checked_add(1);
        self.words = chacha20_words(&self.seed, counter, &[0; 12]);
        self.index = 1;
        let [first, ..] = self.words;
        Ok(first)
    }
}

impl Source for SeededSource {
    fn roll(&mut self, sides: u32, word_budget: &mut u32) -> Result<u32, SourceError> {
        uniform(sides, word_budget, || self.next_u32())
    }
}

/// Draws a uniform integer in `1..=sides` from 32-bit words by rejection.
///
/// Plain `word % sides` favors low faces whenever `sides` does not divide `2^32`.
/// Exhausting `word_budget` returns [`SourceError::EntropyBudgetExhausted`] without
/// falling back to biased remainder sampling.
pub fn uniform(
    sides: u32,
    word_budget: &mut u32,
    mut next_word: impl FnMut() -> Result<u32, SourceError>,
) -> Result<u32, SourceError> {
    if sides == 0 {
        return Err(SourceError::Failed);
    }
    let span = 1_u64 << 32;
    let limit = span - (span % u64::from(sides));
    loop {
        let remaining = word_budget.checked_sub(1).ok_or(SourceError::EntropyBudgetExhausted)?;
        *word_budget = remaining;
        let word = next_word()?;
        if u64::from(word) < limit {
            return Ok(word % sides + 1);
        }
    }
}

/// Computes one 64-byte RFC 8439 §2.3 `ChaCha20` block.
#[must_use]
pub fn chacha20_block(key: &[u8; SEED_LEN], counter: u32, nonce: &[u8; 12]) -> [u8; BLOCK_BYTES] {
    let words = chacha20_words(key, counter, nonce);
    let mut out = [0_u8; BLOCK_BYTES];
    for (chunk, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(words) {
        *chunk = word.to_le_bytes();
    }
    out
}

const fn quarter_round(a: &mut u32, b: &mut u32, c: &mut u32, d: &mut u32) {
    *a = a.wrapping_add(*b);
    *d ^= *a;
    *d = d.rotate_left(16);

    *c = c.wrapping_add(*d);
    *b ^= *c;
    *b = b.rotate_left(12);

    *a = a.wrapping_add(*b);
    *d ^= *a;
    *d = d.rotate_left(8);

    *c = c.wrapping_add(*d);
    *b ^= *c;
    *b = b.rotate_left(7);
}

const fn key_words(key: &[u8; SEED_LEN]) -> [u32; 8] {
    let [
        k0,
        k1,
        k2,
        k3,
        k4,
        k5,
        k6,
        k7,
        k8,
        k9,
        k10,
        k11,
        k12,
        k13,
        k14,
        k15,
        k16,
        k17,
        k18,
        k19,
        k20,
        k21,
        k22,
        k23,
        k24,
        k25,
        k26,
        k27,
        k28,
        k29,
        k30,
        k31,
    ] = *key;
    [
        u32::from_le_bytes([k0, k1, k2, k3]),
        u32::from_le_bytes([k4, k5, k6, k7]),
        u32::from_le_bytes([k8, k9, k10, k11]),
        u32::from_le_bytes([k12, k13, k14, k15]),
        u32::from_le_bytes([k16, k17, k18, k19]),
        u32::from_le_bytes([k20, k21, k22, k23]),
        u32::from_le_bytes([k24, k25, k26, k27]),
        u32::from_le_bytes([k28, k29, k30, k31]),
    ]
}

const fn nonce_words(nonce: &[u8; 12]) -> [u32; 3] {
    let [n0, n1, n2, n3, n4, n5, n6, n7, n8, n9, n10, n11] = *nonce;
    [
        u32::from_le_bytes([n0, n1, n2, n3]),
        u32::from_le_bytes([n4, n5, n6, n7]),
        u32::from_le_bytes([n8, n9, n10, n11]),
    ]
}

const fn chacha20_words(key: &[u8; SEED_LEN], counter: u32, nonce: &[u8; 12]) -> [u32; STATE_WORDS] {
    let [c0, c1, c2, c3] = CONSTANTS;
    let [k0, k1, k2, k3, k4, k5, k6, k7] = key_words(key);
    let [n0, n1, n2] = nonce_words(nonce);
    let initial = [c0, c1, c2, c3, k0, k1, k2, k3, k4, k5, k6, k7, counter, n0, n1, n2];
    let [
        mut s0,
        mut s1,
        mut s2,
        mut s3,
        mut s4,
        mut s5,
        mut s6,
        mut s7,
        mut s8,
        mut s9,
        mut s10,
        mut s11,
        mut s12,
        mut s13,
        mut s14,
        mut s15,
    ] = initial;

    let mut round = 0;
    while round < 10 {
        quarter_round(&mut s0, &mut s4, &mut s8, &mut s12);
        quarter_round(&mut s1, &mut s5, &mut s9, &mut s13);
        quarter_round(&mut s2, &mut s6, &mut s10, &mut s14);
        quarter_round(&mut s3, &mut s7, &mut s11, &mut s15);

        quarter_round(&mut s0, &mut s5, &mut s10, &mut s15);
        quarter_round(&mut s1, &mut s6, &mut s11, &mut s12);
        quarter_round(&mut s2, &mut s7, &mut s8, &mut s13);
        quarter_round(&mut s3, &mut s4, &mut s9, &mut s14);

        round += 1;
    }

    let [i0, i1, i2, i3, i4, i5, i6, i7, i8, i9, i10, i11, i12, i13, i14, i15] = initial;
    [
        s0.wrapping_add(i0),
        s1.wrapping_add(i1),
        s2.wrapping_add(i2),
        s3.wrapping_add(i3),
        s4.wrapping_add(i4),
        s5.wrapping_add(i5),
        s6.wrapping_add(i6),
        s7.wrapping_add(i7),
        s8.wrapping_add(i8),
        s9.wrapping_add(i9),
        s10.wrapping_add(i10),
        s11.wrapping_add(i11),
        s12.wrapping_add(i12),
        s13.wrapping_add(i13),
        s14.wrapping_add(i14),
        s15.wrapping_add(i15),
    ]
}

#[cfg(test)]
mod tests {
    use super::{SEED_LEN, SeededSource, SourceError};

    /// Exhausting the 32-bit `ChaCha20` block counter fails cleanly instead of wrapping.
    /// Catches unchecked `counter + 1` reusing block 0's keystream.
    #[test]
    fn exhausted_block_counter_fails_without_wrapping() {
        let mut source = SeededSource {
            seed: [7; SEED_LEN],
            next_counter: Some(u32::MAX),
            words: [0; 16],
            index: 16,
        };
        for _ in 0..16 {
            assert!(source.next_u32().is_ok());
        }
        assert_eq!(source.next_u32(), Err(SourceError::Failed));
    }
}
