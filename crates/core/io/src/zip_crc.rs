//! Checking a zip entry's CRC-32 as its stream is read.

use std::io::{self, Read};

use flate2::Crc;

use crate::{InputStream, IoError, IoErrorKind};

/// An entry stream that fails, instead of ending, when the data does not match the stored CRC.
///
/// The checksum covers the longest prefix read so far. A caller that jumps forward leaves a gap,
/// which is read back when the end is reached, so seeking never skips the check.
pub(crate) struct CrcCheckedStream<S: InputStream> {
    inner: S,
    crc: Crc,
    /// How many bytes from the start of the entry are in `crc`.
    hashed: u64,
    expected: u32,
}

impl<S: InputStream> CrcCheckedStream<S> {
    pub(crate) fn new(inner: S, expected: u32) -> Self {
        Self {
            inner,
            crc: Crc::new(),
            hashed: 0,
            expected,
        }
    }

    /// Adds whatever part of `bytes`, read at position `at`, extends the hashed prefix.
    fn hash(&mut self, at: u64, bytes: &[u8]) {
        let end = at + bytes.len() as u64;
        if at <= self.hashed && end > self.hashed {
            // `hashed - at` is below `bytes.len()`, so it fits a `usize`.
            self.crc.update(&bytes[(self.hashed - at) as usize..]);
            self.hashed = end;
        }
    }

    /// Called at the end of the data: hashes any gap, then compares.
    fn verify(&mut self) -> io::Result<()> {
        if self.hashed < self.inner.position() {
            self.inner.set_position(self.hashed)?;
            let mut scratch = [0u8; 8192];
            loop {
                let at = self.inner.position();
                let n = self.inner.read(&mut scratch)?;
                if n == 0 {
                    break;
                }
                self.hash(at, &scratch[..n]);
            }
        }
        if self.crc.sum() == self.expected {
            Ok(())
        } else {
            Err(IoError::new(IoErrorKind::ChecksumMismatch).into())
        }
    }
}

impl<S: InputStream> Read for CrcCheckedStream<S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let at = self.inner.position();
        let n = self.inner.read(buf)?;
        if n == 0 {
            self.verify()?;
        } else {
            self.hash(at, &buf[..n]);
        }
        Ok(n)
    }
}

impl<S: InputStream> InputStream for CrcCheckedStream<S> {
    fn total_length(&mut self) -> Option<u64> {
        self.inner.total_length()
    }

    fn position(&self) -> u64 {
        self.inner.position()
    }

    fn set_position(&mut self, position: u64) -> Result<(), IoError> {
        self.inner.set_position(position)
    }

    fn is_exhausted(&mut self) -> bool {
        self.inner.is_exhausted()
    }
}
