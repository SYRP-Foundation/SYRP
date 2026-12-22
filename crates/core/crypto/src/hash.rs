// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The message digests (B1): [`Md5`], [`Sha256`] and [`Whirlpool`].

use std::fmt;
use std::io::{self, Read};

use md5::Digest;
use syrp_io::{File, FileInputStream, InputStream, IoError};

use crate::CryptoError;

/// Bytes read from a stream at a time.
const CHUNK: usize = 8192;

/// Hashes up to `max_bytes` from the stream's current position.
fn hash_stream<D: Digest>(
    stream: &mut dyn InputStream,
    max_bytes: Option<u64>,
) -> Result<D, CryptoError> {
    let mut hasher = D::new();
    let mut limited = stream.take(max_bytes.unwrap_or(u64::MAX));
    let mut buf = [0u8; CHUNK];
    loop {
        match limited.read(&mut buf) {
            Ok(0) => return Ok(hasher),
            Ok(n) => hasher.update(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(IoError::from(e).into()),
        }
    }
}

/// Defines one digest type. The three types have the same API and differ only in algorithm and
/// size; the macro keeps their code and documentation identical.
macro_rules! digest_type {
    (
        $(#[$doc:meta])*
        $name:ident, $algorithm:ty, $len:literal, $abc:literal, $raw_alias:literal
    ) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash)]
        pub struct $name([u8; $len]);

        impl $name {
            /// The hash of `bytes`.
            ///
            /// ```
            #[doc = concat!("use syrp_crypto::", stringify!($name), ";")]
            #[doc = concat!("let hash = ", stringify!($name), "::from_bytes(b\"abc\");")]
            #[doc = concat!("assert!(hash.to_hex_string().starts_with(\"", $abc, "\"));")]
            /// ```
            pub fn from_bytes(bytes: &[u8]) -> Self {
                Self(<$algorithm>::digest(bytes).into())
            }

            /// The hash of the UTF-8 bytes of `text`, without a terminator.
            ///
            /// ```
            #[doc = concat!("use syrp_crypto::", stringify!($name), ";")]
            #[doc = concat!("assert_eq!(", stringify!($name), "::from_utf8(\"é\"), ",
                stringify!($name), "::from_bytes(&[0xC3, 0xA9]));")]
            /// ```
            pub fn from_utf8(text: &str) -> Self {
                Self::from_bytes(text.as_bytes())
            }

            /// The hash of a stream's bytes from its current position: at most `max_bytes` of
            /// them, or all that remain for `None`. The stream is left after the last byte
            /// hashed. A stream that ends before `max_bytes` is not an error.
            ///
            /// # Errors
            /// [`CryptoError::Read`] (`SYRP-CRYPTO-0001`) when a read fails.
            ///
            /// ```
            #[doc = concat!("use syrp_crypto::", stringify!($name), ";")]
            /// use syrp_io::MemoryInputStream;
            /// let mut stream = MemoryInputStream::new(b"abcdef");
            #[doc = concat!("let hash = ", stringify!($name),
                "::from_input_stream(&mut stream, Some(3))?;")]
            #[doc = concat!("assert_eq!(hash, ", stringify!($name), "::from_bytes(b\"abc\"));")]
            /// # Ok::<(), syrp_crypto::CryptoError>(())
            /// ```
            pub fn from_input_stream(
                stream: &mut dyn InputStream,
                max_bytes: Option<u64>,
            ) -> Result<Self, CryptoError> {
                let hasher = hash_stream::<$algorithm>(stream, max_bytes)?;
                Ok(Self(hasher.finalize().into()))
            }

            /// The hash of a whole file's contents.
            ///
            /// # Errors
            /// [`CryptoError::Read`] (`SYRP-CRYPTO-0001`) when the file cannot be opened or
            /// read. JUCE documents an all-zero hash for a file it cannot open.
            ///
            /// ```
            #[doc = concat!("use syrp_crypto::", stringify!($name), ";")]
            /// use syrp_io::File;
            /// let missing = File::new(std::env::temp_dir().join("syrp-no-such-file"))?;
            #[doc = concat!("assert!(", stringify!($name), "::from_file(&missing).is_err());")]
            /// # Ok::<(), syrp_io::IoError>(())
            /// ```
            pub fn from_file(file: &File) -> Result<Self, CryptoError> {
                Self::from_input_stream(&mut FileInputStream::new(file)?, None)
            }

            #[doc = concat!("The hash as ", stringify!($len), " bytes.")]
            ///
            /// ```
            #[doc = concat!("use syrp_crypto::", stringify!($name), ";")]
            #[doc = concat!("let raw: [u8; ", stringify!($len), "] = ", stringify!($name),
                "::from_bytes(b\"abc\").raw_data();")]
            #[doc = concat!("assert_eq!(raw[0], 0x", $abc, ");")]
            /// ```
            #[doc(alias = $raw_alias)]
            pub const fn raw_data(&self) -> [u8; $len] {
                self.0
            }

            /// The hash as lower-case hexadecimal, two digits per byte. The same text as
            /// [`Display`](fmt::Display).
            ///
            /// ```
            #[doc = concat!("use syrp_crypto::", stringify!($name), ";")]
            #[doc = concat!("let hash = ", stringify!($name), "::from_bytes(b\"abc\");")]
            #[doc = concat!("assert_eq!(hash.to_hex_string().len(), 2 * ", stringify!($len), ");")]
            /// assert_eq!(hash.to_hex_string(), hash.to_string());
            /// ```
            #[doc(alias = "toHexString")]
            pub fn to_hex_string(&self) -> String {
                self.to_string()
            }
        }

        impl Default for $name {
            /// All zeros, which is not the hash of empty data.
            fn default() -> Self {
                Self([0; $len])
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({})"), self)
            }
        }
    };
}

digest_type! {
    /// An MD5 checksum (RFC 1321), 16 bytes.
    ///
    /// MD5 collisions are easy to make, so use it only for compatibility or as a checksum
    /// against accidental damage, never to detect tampering.
    ///
    /// ```
    /// use syrp_crypto::Md5;
    /// assert_eq!(Md5::from_utf8("abc").to_string(), "900150983cd24fb0d6963f7d28e17f72");
    /// ```
    #[doc(alias = "juce::MD5")]
    Md5, md5::Md5, 16, "90", "getRawChecksumData"
}

digest_type! {
    /// A SHA-256 hash (FIPS 180-4), 32 bytes.
    ///
    /// ```
    /// use syrp_crypto::Sha256;
    /// assert_eq!(
    ///     Sha256::from_utf8("abc").to_string(),
    ///     "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    /// );
    /// ```
    #[doc(alias = "juce::SHA256")]
    Sha256, sha2::Sha256, 32, "ba", "getRawData"
}

digest_type! {
    /// A Whirlpool hash (the final version, ISO/IEC 10118-3), 64 bytes.
    ///
    /// ```
    /// use syrp_crypto::Whirlpool;
    /// assert!(Whirlpool::from_utf8("abc").to_string().starts_with("4e2448a4c6f486bb"));
    /// ```
    #[doc(alias = "juce::Whirlpool")]
    Whirlpool, whirlpool::Whirlpool, 64, "4e", "getRawData"
}
