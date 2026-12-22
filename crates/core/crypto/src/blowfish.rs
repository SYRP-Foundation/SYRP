// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The Blowfish cipher (B2): [`BlowFish`].

use std::fmt;

use blowfish::Blowfish;
use blowfish::cipher::{Block, BlockCipherDecrypt};

use crate::CryptoError;

/// The cipher's block size in bytes.
const BLOCK: usize = 8;

/// The longest key: the key schedule mixes in at most 18 32-bit words.
const MAX_KEY: usize = 72;

/// The Blowfish block cipher with an expanded key.
///
/// Blowfish is obsolete: its 64-bit blocks leak information once a key has encrypted a few
/// gigabytes, and the buffer methods encrypt equal blocks to equal blocks and do not detect
/// tampering. Use it to read and write existing data, not to protect new data.
///
/// Buffers get PKCS#7 padding and are encrypted block by block (ECB), each block holding two
/// **little-endian** 32-bit words. This is the layout JUCE 9.0.4 was observed to use, so
/// buffers interchange with it. Most other Blowfish software uses big-endian words.
///
/// ```
/// use syrp_crypto::BlowFish;
/// let cipher = BlowFish::new(b"secret")?;
/// let mut data = b"hello".to_vec();
/// cipher.encrypt(&mut data)?;
/// assert_eq!(data.len(), 8);
/// cipher.decrypt(&mut data)?;
/// assert_eq!(data, b"hello");
/// # Ok::<(), syrp_crypto::CryptoError>(())
/// ```
#[doc(alias = "juce::BlowFish")]
#[derive(Clone)]
pub struct BlowFish {
    cipher: Blowfish,
}

impl BlowFish {
    /// A cipher for `key`, which must be 1 to 72 bytes long. JUCE documents the upper limit;
    /// rejecting an empty key is Syrp's choice.
    ///
    /// Shorter keys are repeated to fill the 72 bytes the algorithm uses, so `b"ab"` and
    /// `b"abab"` are the same key.
    ///
    /// # Errors
    /// [`CryptoError::InvalidKeyLength`] (`SYRP-CRYPTO-0002`) for any other length.
    ///
    /// ```
    /// use syrp_crypto::BlowFish;
    /// assert!(BlowFish::new(&[7; 72]).is_ok());
    /// assert!(BlowFish::new(&[7; 73]).is_err());
    /// ```
    pub fn new(key: &[u8]) -> Result<BlowFish, CryptoError> {
        if key.is_empty() || key.len() > MAX_KEY {
            return Err(CryptoError::InvalidKeyLength { length: key.len() });
        }
        let mut cipher = Blowfish::bc_init_state();
        cipher.bc_expand_key(key);
        Ok(Self { cipher })
    }

    /// Encrypts one block, given as its two 32-bit halves, in place.
    ///
    /// ```
    /// use syrp_crypto::BlowFish;
    /// let (mut left, mut right) = (0, 0);
    /// BlowFish::new(&[0; 8])?.encrypt_block(&mut left, &mut right);
    /// assert_eq!((left, right), (0x4EF9_9745, 0x6198_DD78));
    /// # Ok::<(), syrp_crypto::CryptoError>(())
    /// ```
    #[doc(alias = "encrypt")]
    pub fn encrypt_block(&self, left: &mut u32, right: &mut u32) {
        [*left, *right] = self.cipher.bc_encrypt([*left, *right]);
    }

    /// Decrypts one block, given as its two 32-bit halves, in place.
    ///
    /// ```
    /// use syrp_crypto::BlowFish;
    /// let (mut left, mut right) = (0x4EF9_9745, 0x6198_DD78);
    /// BlowFish::new(&[0; 8])?.decrypt_block(&mut left, &mut right);
    /// assert_eq!((left, right), (0, 0));
    /// # Ok::<(), syrp_crypto::CryptoError>(())
    /// ```
    #[doc(alias = "decrypt")]
    pub fn decrypt_block(&self, left: &mut u32, right: &mut u32) {
        // RustCrypto offers decryption only on bytes, which it reads as big-endian words.
        let joined = (u64::from(*left) << 32) | u64::from(*right);
        let mut block = Block::<Blowfish>::from(joined.to_be_bytes());
        BlockCipherDecrypt::decrypt_block(&self.cipher, &mut block);
        let out = u64::from_be_bytes(block.into());
        *left = (out >> 32) as u32;
        *right = out as u32;
    }

    /// Pads `data` to a multiple of 8 bytes and encrypts it in place. It always grows, by 1 to
    /// 8 bytes, each holding the number of bytes added (PKCS#7).
    ///
    /// # Errors
    /// [`CryptoError::OutOfMemory`] (`SYRP-CRYPTO-0004`) when `data` cannot grow; it is then
    /// unchanged.
    ///
    /// ```
    /// use syrp_crypto::BlowFish;
    /// let mut data = vec![1; 16];
    /// BlowFish::new(b"key")?.encrypt(&mut data)?;
    /// assert_eq!(data.len(), 24);
    /// # Ok::<(), syrp_crypto::CryptoError>(())
    /// ```
    pub fn encrypt(&self, data: &mut Vec<u8>) -> Result<(), CryptoError> {
        let padding = BLOCK - data.len() % BLOCK;
        data.try_reserve(padding)
            .map_err(|_| CryptoError::OutOfMemory)?;
        data.resize(data.len() + padding, padding as u8);
        let (blocks, _) = data.as_chunks_mut::<BLOCK>();
        for block in blocks {
            let (mut left, mut right) = words(*block);
            self.encrypt_block(&mut left, &mut right);
            *block = bytes(left, right);
        }
        Ok(())
    }

    /// Decrypts `data` in place and removes the padding that [`encrypt`](Self::encrypt) added.
    ///
    /// A wrong key is usually, but not always, detected: about one wrong key in 256 happens to
    /// produce valid padding. Check the decrypted content yourself.
    ///
    /// # Errors
    /// [`CryptoError::InvalidCiphertext`] (`SYRP-CRYPTO-0003`) when `data` is empty, is not a
    /// multiple of 8 bytes long, or does not end in valid padding; it is then unchanged
    /// (JUCE was observed to overwrite it when the padding is wrong).
    ///
    /// ```
    /// use syrp_crypto::BlowFish;
    /// let mut data = vec![0; 7];
    /// assert!(BlowFish::new(b"key")?.decrypt(&mut data).is_err());
    /// assert_eq!(data, [0; 7]);
    /// # Ok::<(), syrp_crypto::CryptoError>(())
    /// ```
    pub fn decrypt(&self, data: &mut Vec<u8>) -> Result<(), CryptoError> {
        let (blocks, []) = data.as_chunks_mut::<BLOCK>() else {
            return Err(CryptoError::InvalidCiphertext);
        };
        let Some((last, rest)) = blocks.split_last_mut() else {
            return Err(CryptoError::InvalidCiphertext);
        };
        // The padding is checked before anything is written, so a failure changes nothing.
        let tail = self.decrypted(*last);
        let padding = usize::from(tail[BLOCK - 1]);
        if !(1..=BLOCK).contains(&padding)
            || tail[BLOCK - padding..]
                .iter()
                .any(|&b| usize::from(b) != padding)
        {
            return Err(CryptoError::InvalidCiphertext);
        }
        *last = tail;
        for block in rest {
            *block = self.decrypted(*block);
        }
        data.truncate(data.len() - padding);
        Ok(())
    }

    /// One buffer block decrypted.
    fn decrypted(&self, block: [u8; BLOCK]) -> [u8; BLOCK] {
        let (mut left, mut right) = words(block);
        self.decrypt_block(&mut left, &mut right);
        bytes(left, right)
    }
}

/// The two little-endian words of a buffer block.
fn words(block: [u8; BLOCK]) -> (u32, u32) {
    let joined = u64::from_le_bytes(block);
    (joined as u32, (joined >> 32) as u32)
}

/// The inverse of [`words`].
fn bytes(left: u32, right: u32) -> [u8; BLOCK] {
    ((u64::from(right) << 32) | u64::from(left)).to_le_bytes()
}

impl fmt::Debug for BlowFish {
    /// Does not show the key.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BlowFish").finish_non_exhaustive()
    }
}
