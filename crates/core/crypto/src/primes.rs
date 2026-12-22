// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Prime generation and testing (B4): [`Primes`].

use syrp_maths::BigInteger;

use crate::random_bits::RandomBits;

/// The odd primes whose product fits in a `u64`, for trial division.
const SMALL: [u64; 15] = [3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37, 41, 43, 47, 53];

/// The product of [`SMALL`].
const SMALL_PRODUCT: u64 = {
    let mut product = 1;
    let mut i = 0;
    while i < SMALL.len() {
        product *= SMALL[i];
        i += 1;
    }
    product
};

/// Creates and tests prime numbers.
///
/// ```
/// use syrp_crypto::Primes;
/// let prime = Primes::create_probable_prime(64, 20, &[1, 2, 3]);
/// assert_eq!(prime.highest_bit(), Some(63));
/// assert!(Primes::is_probably_prime(&prime, 20));
/// ```
#[doc(alias = "juce::Primes")]
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct Primes;

impl Primes {
    /// A random number of exactly `bit_length` bits (its top bit is set) that passes
    /// [`is_probably_prime`](Self::is_probably_prime) with `certainty` rounds. JUCE's
    /// documentation suggests a certainty of 20 to 30.
    ///
    /// The same `random_seeds`, in the same order, always give the same prime, so seeds meant
    /// for a secret key must themselves be secret and unpredictable: each one adds at most 32
    /// bits. With no seeds the numbers come from [`Random::with_entropy`], which is not a
    /// cryptographic generator.
    ///
    /// A `bit_length` below 2 is treated as 2 (Syrp's choice; no prime is shorter). The result
    /// is always odd. The time grows quickly with `bit_length`.
    ///
    /// [`Random::with_entropy`]: syrp_maths::Random::with_entropy
    ///
    /// ```
    /// use syrp_crypto::Primes;
    /// let a = Primes::create_probable_prime(48, 20, &[7, 8, 9]);
    /// assert_eq!(a, Primes::create_probable_prime(48, 20, &[7, 8, 9]));
    /// assert_ne!(a, Primes::create_probable_prime(48, 20, &[9, 8, 7]));
    /// ```
    #[doc(alias = "createProbablePrime")]
    pub fn create_probable_prime(
        bit_length: u32,
        certainty: u32,
        random_seeds: &[i32],
    ) -> BigInteger {
        probable_prime(bit_length, certainty, &mut RandomBits::new(random_seeds))
    }

    /// Whether `number` is probably prime: trial division by small primes, then `certainty`
    /// Miller–Rabin rounds with random bases (at least one).
    ///
    /// `false` is always right. `true` is wrong for a composite number with a probability of
    /// at most 1 in 4 per round. Numbers below 2, negative ones included, are not prime.
    ///
    /// ```
    /// use syrp_crypto::Primes;
    /// use syrp_maths::BigInteger;
    /// assert!(Primes::is_probably_prime(&BigInteger::from(65_537), 20));
    /// assert!(!Primes::is_probably_prime(&BigInteger::from(65_539 * 65_543_i64), 20));
    /// ```
    #[doc(alias = "isProbablyPrime")]
    pub fn is_probably_prime(number: &BigInteger, certainty: u32) -> bool {
        passes(number, certainty, &mut RandomBits::new(&[]))
    }
}

/// [`Primes::create_probable_prime`] drawing from `random`.
pub(crate) fn probable_prime(
    bit_length: u32,
    certainty: u32,
    random: &mut RandomBits,
) -> BigInteger {
    let bits = bit_length.max(2);
    loop {
        let mut candidate = random.next_bits(bits);
        candidate.set_bit(bits - 1, true);
        candidate.set_bit(0, true);
        if passes(&candidate, certainty, random) {
            return candidate;
        }
    }
}

/// Trial division, then Miller–Rabin with bases from `random`.
fn passes(n: &BigInteger, certainty: u32, random: &mut RandomBits) -> bool {
    let two = BigInteger::from(2);
    if *n <= two {
        return *n == two;
    }
    if !n.bit(0) {
        return false;
    }
    // One big division gives every small remainder. It is below 2^64, so the conversion holds.
    let rest = (n % &BigInteger::from(SMALL_PRODUCT)).to_u64().unwrap_or(0);
    if let Some(p) = SMALL.into_iter().find(|p| rest.is_multiple_of(*p)) {
        return *n == BigInteger::from(p);
    }

    // n - 1 = odd * 2^twos.
    let one = BigInteger::from(1);
    let minus_one = n - &one;
    let twos = minus_one.find_next_set_bit(0).unwrap_or(0);
    let odd = &minus_one >> twos;
    let bits = n.highest_bit().unwrap_or(0) + 1;
    (0..certainty.max(1)).all(|_| {
        // n is at least 59 here, so 2..n-1 is not empty.
        let base = loop {
            let base = random.next_bits(bits);
            if base >= two && base < minus_one {
                break base;
            }
        };
        let mut x = base.exponent_modulo(&odd, n);
        if x == one || x == minus_one {
            return true;
        }
        for _ in 1..twos {
            x = &(&x * &x) % n;
            if x == minus_one {
                return true;
            }
        }
        false
    })
}
