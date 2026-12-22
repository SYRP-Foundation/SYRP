// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Raw RSA (B5): [`RsaKey`].

use std::fmt;

use syrp_maths::BigInteger;

use crate::CryptoError;
use crate::primes::probable_prime;
use crate::random_bits::RandomBits;

/// Miller–Rabin rounds for each prime of a key.
const CERTAINTY: u32 = 30;

/// The shortest modulus [`RsaKey::create_key_pair`] makes.
const MIN_BITS: u32 = 16;

/// One half of a raw ("textbook") RSA key pair, **for key files and compatibility only, never
/// for network-facing use**: there is no padding, no message check and no constant-time
/// arithmetic, so timing leaks the private key and related messages can be recovered or forged.
/// For a new licensing scheme, sign with Ed25519 instead (the `ed25519-dalek` crate).
///
/// A key is an exponent and a modulus. Public and private keys have the same form: what one key
/// of a pair encodes, the other decodes.
///
/// ```
/// use syrp_crypto::RsaKey;
/// use syrp_maths::BigInteger;
/// let (public, private) = RsaKey::create_key_pair(128, &[11, 22, 33]);
/// let mut value = BigInteger::from(123_456_789);
/// private.apply_to_value(&mut value)?;
/// assert_ne!(value, BigInteger::from(123_456_789));
/// public.apply_to_value(&mut value)?;
/// assert_eq!(value, BigInteger::from(123_456_789));
/// # Ok::<(), syrp_crypto::CryptoError>(())
/// ```
#[doc(alias = "juce::RSAKey")]
#[derive(Clone, PartialEq, Eq, Default)]
pub struct RsaKey {
    exponent: BigInteger,
    modulus: BigInteger,
}

impl RsaKey {
    /// Reads a key from the text its [`Display`](fmt::Display) form (`to_string()`) gives: the
    /// exponent and the modulus in hexadecimal, separated by a comma, as in `"5,23"`.
    ///
    /// This is the form JUCE 9.0.4 was observed to write, so its key strings load here. Either
    /// case and leading zeros are accepted. JUCE also reads some malformed text, such as extra
    /// spaces or a missing number; that is an error here.
    ///
    /// # Errors
    /// [`CryptoError::InvalidKeyText`] (`SYRP-CRYPTO-0005`) unless the text is two hexadecimal
    /// numbers with an exponent of at least 1 and a modulus of at least 2.
    ///
    /// ```
    /// use syrp_crypto::RsaKey;
    /// let key = RsaKey::from_string("5,23")?;
    /// assert_eq!(key.to_string(), "5,23");
    /// assert!(RsaKey::from_string("not a key").is_err());
    /// # Ok::<(), syrp_crypto::CryptoError>(())
    /// ```
    pub fn from_string(text: &str) -> Result<RsaKey, CryptoError> {
        let number = |digits: &str| BigInteger::parse(digits, 16).ok();
        let key = text
            .split_once(',')
            .and_then(|(exponent, modulus)| {
                Some(Self {
                    exponent: number(exponent)?,
                    modulus: number(modulus)?,
                })
            })
            .filter(|_| !text.contains('-'));
        match key {
            Some(key) if key.is_valid() => Ok(key),
            _ => Err(CryptoError::InvalidKeyText),
        }
    }

    /// Whether this is a usable key. Only the [`Default`] key is not.
    ///
    /// ```
    /// use syrp_crypto::RsaKey;
    /// assert!(!RsaKey::default().is_valid());
    /// assert!(RsaKey::from_string("5,23")?.is_valid());
    /// # Ok::<(), syrp_crypto::CryptoError>(())
    /// ```
    #[doc(alias = "isValid")]
    pub fn is_valid(&self) -> bool {
        !self.exponent.is_zero() && self.modulus > BigInteger::from(1)
    }

    /// Encodes or decodes `value` in place.
    ///
    /// A value below the modulus is raised to the exponent, modulo the modulus. A larger one is
    /// first split into digits in base "modulus", as the example code in JUCE's documentation
    /// does: each digit is raised separately, and the results are joined in the opposite order,
    /// which the other key's call reverses. Zero stays zero
    /// (JUCE was observed to report failure for it). A value that is a multiple of the
    /// modulus **does not survive** the round trip, because its lowest digit is zero and becomes
    /// a leading zero; keep values below the modulus to avoid this.
    ///
    /// Success does not mean that the key was the right one: check the decoded value.
    ///
    /// # Errors
    /// [`CryptoError::InvalidRsaOperation`] (`SYRP-CRYPTO-0006`) when this key is not
    /// [valid](Self::is_valid) or `value` is negative; `value` is then unchanged.
    ///
    /// ```
    /// use syrp_crypto::RsaKey;
    /// use syrp_maths::BigInteger;
    /// // Exponent 5, modulus 0x23 = 35: 2^5 = 32.
    /// let mut value = BigInteger::from(2);
    /// RsaKey::from_string("5,23")?.apply_to_value(&mut value)?;
    /// assert_eq!(value, BigInteger::from(32));
    /// # Ok::<(), syrp_crypto::CryptoError>(())
    /// ```
    #[doc(alias = "applyToValue")]
    pub fn apply_to_value(&self, value: &mut BigInteger) -> Result<(), CryptoError> {
        if !self.is_valid() || value.is_negative() {
            return Err(CryptoError::InvalidRsaOperation);
        }
        let mut rest = std::mem::take(value);
        while !rest.is_zero() {
            let (quotient, digit) = rest.div_rem(&self.modulus);
            let coded = digit.exponent_modulo(&self.exponent, &self.modulus);
            *value = &(&*value * &self.modulus) + &coded;
            rest = quotient;
        }
        Ok(())
    }

    /// Makes a matching pair, `(public, private)`, whose modulus has exactly `num_bits` bits.
    ///
    /// The same `random_seeds`, in the same order, always give the same pair, so anyone who can
    /// guess the seeds has the private key: each one adds at most 32 bits. JUCE's documentation
    /// asks for more than two. With no seeds the primes come from [`Random::with_entropy`],
    /// which is not a cryptographic generator; make keys that matter with a dedicated tool.
    ///
    /// Syrp's choices: fewer than 16 bits are treated as 16, and the public exponent is 65537
    /// or the next odd number that works (from 3 for a modulus of 32 bits or fewer). More bits
    /// are safer and much slower.
    ///
    /// [`Random::with_entropy`]: syrp_maths::Random::with_entropy
    ///
    /// ```
    /// use syrp_crypto::RsaKey;
    /// let (public, private) = RsaKey::create_key_pair(128, &[1, 2, 3]);
    /// assert!(public.is_valid() && private.is_valid() && public != private);
    /// assert_eq!(RsaKey::create_key_pair(128, &[1, 2, 3]), (public, private));
    /// ```
    #[doc(alias = "createKeyPair")]
    pub fn create_key_pair(num_bits: u32, random_seeds: &[i32]) -> (RsaKey, RsaKey) {
        let bits = num_bits.max(MIN_BITS);
        let one = BigInteger::from(1);
        let two = BigInteger::from(2);
        let mut random = RandomBits::new(random_seeds);
        loop {
            let p = probable_prime(bits.div_ceil(2), CERTAINTY, &mut random);
            let q = probable_prime(bits / 2, CERTAINTY, &mut random);
            let modulus = &p * &q;
            if p == q || modulus.highest_bit() != Some(bits - 1) {
                continue;
            }
            let totient = &(&p - &one) * &(&q - &one);
            let mut exponent = BigInteger::from(if bits > 32 { 65_537 } else { 3 });
            // An inverse exists exactly when the exponent shares no factor with the totient.
            let inverse = loop {
                match exponent.inverse_modulo(&totient) {
                    Some(inverse) => break inverse,
                    None => exponent = &exponent + &two,
                }
            };
            let key = |exponent| RsaKey {
                exponent,
                modulus: modulus.clone(),
            };
            return (key(exponent), key(inverse));
        }
    }
}

impl fmt::Display for RsaKey {
    /// The text [`RsaKey::from_string`] reads. For a private key this is the secret itself.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:x},{:x}", self.exponent, self.modulus)
    }
}

impl fmt::Debug for RsaKey {
    /// Shows only the modulus size, because the key may be private.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let bits = self.modulus.highest_bit().map_or(0, |b| b + 1);
        f.debug_struct("RsaKey")
            .field("modulus_bits", &bits)
            .finish_non_exhaustive()
    }
}
