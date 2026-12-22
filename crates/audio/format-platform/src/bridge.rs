// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! `StreamBridge`: the contract's `ReadSeek` behind the "read n bytes at offset p" callbacks
//! operating systems want.

use std::io::{self, SeekFrom};
use std::panic::{AssertUnwindSafe, catch_unwind};

use syrp_format_api::ReadSeek;

/// The stream failed; the cause waits in [`StreamBridge::take_error`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Failed;

/// Positioned reads over a [`ReadSeek`], safe to call from an OS callback.
///
/// - Short reads and `Interrupted` are retried until the request is full or the stream ends.
/// - The first I/O error is latched: later reads fail at once, without touching the stream,
///   until [`take_error`](Self::take_error) collects it. OS decoders report such a failure as
///   some status of their own, so the reader asks here for the real cause.
/// - A panic in the stream is caught and latched as an error, because it must not unwind
///   through OS frames.
pub(crate) struct StreamBridge {
    input: Box<dyn ReadSeek>,
    /// Length in bytes, measured once when opened.
    len: u64,
    /// The stream's own position, or `None` when a failure made it unknown.
    pos: Option<u64>,
    error: Option<io::Error>,
}

/// Runs a stream operation, turning a panic into an error.
fn guard<T>(f: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    catch_unwind(AssertUnwindSafe(f))
        .unwrap_or_else(|_| Err(io::Error::other("the audio stream panicked")))
}

impl StreamBridge {
    /// Measures `input`, wherever it is positioned.
    pub(crate) fn new(mut input: Box<dyn ReadSeek>) -> io::Result<Self> {
        let len = guard(|| input.seek(SeekFrom::End(0)))?;
        Ok(Self {
            input,
            len,
            pos: Some(len),
            error: None,
        })
    }

    pub(crate) fn len(&self) -> u64 {
        self.len
    }

    /// Reads at `offset` into `buf` and returns the byte count, which is below `buf.len()` only
    /// when the stream ends first; an offset at or past the end reads 0 bytes.
    pub(crate) fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, Failed> {
        if self.error.is_some() {
            return Err(Failed);
        }
        let left = self.len.saturating_sub(offset);
        let want = usize::try_from(left).unwrap_or(usize::MAX).min(buf.len());
        if want == 0 {
            return Ok(0);
        }
        let at = self.pos.take();
        let input = &mut self.input;
        let result = guard(|| {
            if at != Some(offset) {
                input.seek(SeekFrom::Start(offset))?;
            }
            fill(input, &mut buf[..want])
        });
        match result {
            Ok(n) => {
                self.pos = Some(offset + n as u64);
                Ok(n)
            }
            Err(e) => {
                self.error = Some(e);
                Err(Failed)
            }
        }
    }

    /// Takes the latched error, if any; the next read seeks and tries the stream again.
    pub(crate) fn take_error(&mut self) -> Option<io::Error> {
        self.error.take()
    }
}

fn fill(input: &mut dyn ReadSeek, buf: &mut [u8]) -> io::Result<usize> {
    let mut done = 0;
    while done < buf.len() {
        match input.read(&mut buf[done..]) {
            Ok(0) => break,
            Ok(n) if n > buf.len() - done => {
                return Err(io::Error::other(
                    "the audio stream reported an impossible read",
                ));
            }
            Ok(n) => done += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Seek};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[derive(Clone, Copy, PartialEq)]
    enum Fault {
        None,
        Error,
        Panic,
        TooMany,
    }

    /// Returns at most 3 bytes a read, interrupts every other call, and fails at `bad_from`.
    struct Awkward {
        inner: io::Cursor<Vec<u8>>,
        calls: Arc<AtomicU32>,
        fault: Fault,
        bad_from: u64,
    }

    impl Read for Awkward {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let calls = self.calls.fetch_add(1, Ordering::Relaxed);
            if self.inner.position() >= self.bad_from {
                match self.fault {
                    Fault::None => {}
                    Fault::Error => return Err(io::Error::other("unplugged")),
                    Fault::Panic => panic!("stream bug"),
                    Fault::TooMany => return Ok(buf.len() + 1),
                }
            }
            if calls.is_multiple_of(2) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let n = buf.len().min(3);
            self.inner.read(&mut buf[..n])
        }
    }

    impl Seek for Awkward {
        fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
            self.inner.seek(pos)
        }
    }

    fn bridge(fault: Fault) -> (StreamBridge, Arc<AtomicU32>) {
        let calls = Arc::new(AtomicU32::new(0));
        let stream = Awkward {
            inner: io::Cursor::new((0..100).collect()),
            calls: Arc::clone(&calls),
            fault,
            bad_from: 50,
        };
        (StreamBridge::new(Box::new(stream)).unwrap(), calls)
    }

    #[test]
    fn b1_short_and_interrupted_reads_fill_the_request() {
        let (mut b, _) = bridge(Fault::None);
        assert_eq!(b.len(), 100);
        let mut buf = [0; 40];
        assert_eq!(b.read_at(5, &mut buf), Ok(40));
        assert!(buf.iter().copied().eq(5..45));
        // Sequential, backwards and forwards.
        for offset in [45, 0, 60] {
            assert_eq!(b.read_at(offset, &mut buf), Ok(40));
            assert_eq!(u64::from(buf[0]), offset);
        }
    }

    #[test]
    fn b1_reads_at_the_end_are_short_and_past_it_empty() {
        let (mut b, _) = bridge(Fault::None);
        let mut buf = [0; 40];
        assert_eq!(b.read_at(90, &mut buf), Ok(10));
        assert_eq!(buf[9], 99);
        for offset in [100, 101, u64::MAX] {
            assert_eq!(b.read_at(offset, &mut buf), Ok(0));
        }
        assert_eq!(b.read_at(0, &mut []), Ok(0));
        assert!(b.take_error().is_none());
    }

    #[test]
    fn b1_the_first_error_is_latched_until_taken() {
        let (mut b, calls) = bridge(Fault::Error);
        let mut buf = [0; 10];
        assert_eq!(b.read_at(48, &mut buf), Err(Failed));
        let seen = calls.load(Ordering::Relaxed);
        assert_eq!(b.read_at(0, &mut buf), Err(Failed));
        assert_eq!(
            calls.load(Ordering::Relaxed),
            seen,
            "a latched bridge reads nothing"
        );
        assert_eq!(b.take_error().unwrap().to_string(), "unplugged");
        assert!(b.take_error().is_none());
        assert_eq!(b.read_at(0, &mut buf), Ok(10));
        assert_eq!(buf[0], 0);
    }

    #[test]
    fn b1_panics_and_impossible_counts_become_errors() {
        for (fault, text) in [(Fault::Panic, "panicked"), (Fault::TooMany, "impossible")] {
            let (mut b, _) = bridge(fault);
            assert_eq!(b.read_at(50, &mut [0; 4]), Err(Failed));
            let e = b.take_error().unwrap().to_string();
            assert!(e.contains(text), "{e}");
        }
    }
}
