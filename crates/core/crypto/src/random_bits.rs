// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`RandomBits`]: the random numbers behind key generation.

use sha2::{Digest, Sha256};
use syrp_maths::{BigInteger, Random};

/// Generators used when no seeds are given.
const UNSEEDED: usize = 4;

/// Random big numbers from several [`Random`] generators.
///
/// One `Random` holds only 64 bits of state, too few for a key. Each output block here is the
/// SHA-256 of a counter and one word from every generator, so all their states contribute and
/// one output does not reveal the next.
pub(crate) struct RandomBits {
    generators: Vec<Random>,
    counter: u64,
}

impl RandomBits {
    /// One generator per seed, or generators seeded by the system when there are no seeds.
    pub(crate) fn new(seeds: &[i32]) -> Self {
        let generators = if seeds.is_empty() {
            (0..UNSEEDED).map(|_| Random::with_entropy()).collect()
        } else {
            // The index makes equal seeds start different sequences.
            (0u64..)
                .zip(seeds)
                .map(|(i, s)| Random::new((i << 32) | u64::from(s.cast_unsigned())))
                .collect()
        };
        Self {
            generators,
            counter: 0,
        }
    }

    /// The next 32 random bytes.
    fn block(&mut self) -> [u8; 32] {
        let mut hasher = Sha256::new();
        hasher.update(self.counter.to_le_bytes());
        for generator in &mut self.generators {
            hasher.update(generator.next_u64().to_le_bytes());
        }
        self.counter += 1;
        hasher.finalize().into()
    }

    /// A uniformly distributed number below `2^bits`.
    pub(crate) fn next_bits(&mut self, bits: u32) -> BigInteger {
        let len = bits.div_ceil(8) as usize;
        let mut bytes = Vec::with_capacity(len + 32);
        while bytes.len() < len {
            bytes.extend_from_slice(&self.block());
        }
        bytes.truncate(len);
        if let (Some(top), 1..) = (bytes.last_mut(), bits % 8) {
            *top &= (1 << (bits % 8)) - 1;
        }
        BigInteger::from_le_bytes(&bytes)
    }
}
