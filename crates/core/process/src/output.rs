// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! The buffer between a child's output pipe and its readers.
//!
//! A background thread drains the pipe from the moment the child starts, so the child never
//! blocks on a full pipe, whatever the owner does or does not read.

use std::collections::VecDeque;
use std::io::{self, PipeReader, Read};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use crate::ProcessError;

/// How much the drain thread reads from the pipe at once.
const CHUNK: usize = 16 * 1024;

#[derive(Default)]
struct State {
    buffered: VecDeque<u8>,
    /// Set once the pipe has ended or failed: no more bytes will arrive.
    ended: bool,
    error: Option<ProcessError>,
    /// Set when the owner is gone: bytes are read and thrown away.
    abandoned: bool,
}

#[derive(Default)]
pub(crate) struct Output {
    state: Mutex<State>,
    changed: Condvar,
}

impl Output {
    /// An output that is already at its end, for a child with no captured stream.
    pub(crate) fn ended() -> Self {
        let output = Self::default();
        output.lock().ended = true;
        output
    }

    /// Starts the thread that drains `pipe` into a new buffer until the pipe's last writer
    /// has closed it.
    pub(crate) fn drain(pipe: PipeReader) -> Result<Arc<Self>, syrp_thread::ThreadError> {
        let output = Arc::new(Self::default());
        let shared = Arc::clone(&output);
        syrp_thread::Thread::launch(move || shared.run(pipe))?;
        Ok(output)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn run(&self, mut pipe: PipeReader) {
        let mut chunk = [0; CHUNK];
        let failure = loop {
            match pipe.read(&mut chunk) {
                Ok(0) => break None,
                Ok(n) => self.push(&chunk[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => break Some(output_failed(&e)),
            }
        };
        let mut state = self.lock();
        state.ended = true;
        if state.error.is_none() {
            state.error = failure;
        }
        self.changed.notify_all();
    }

    fn push(&self, bytes: &[u8]) {
        let mut state = self.lock();
        // After a failed reservation the output has a hole, so nothing later may be appended.
        if state.abandoned || state.error.is_some() {
            return;
        }
        if state.buffered.try_reserve(bytes.len()).is_err() {
            state.error = Some(output_failed(&io::ErrorKind::OutOfMemory.into()));
        } else {
            state.buffered.extend(bytes);
        }
        self.changed.notify_all();
    }

    /// Blocks for at least one byte. 0 means the end, or an empty `dest`.
    pub(crate) fn read(&self, dest: &mut [u8]) -> Result<usize, ProcessError> {
        if dest.is_empty() {
            return Ok(0);
        }
        let mut state = self.lock();
        while state.buffered.is_empty() && !state.ended && state.error.is_none() {
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        if state.buffered.is_empty()
            && let Some(e) = &state.error
        {
            return Err(e.clone());
        }
        // The ring buffer holds its bytes in up to two runs.
        let (front, back) = state.buffered.as_slices();
        let n = front.len().min(dest.len());
        dest[..n].copy_from_slice(&front[..n]);
        let m = back.len().min(dest.len() - n);
        dest[n..n + m].copy_from_slice(&back[..m]);
        state.buffered.drain(..n + m);
        Ok(n + m)
    }

    /// Blocks until the pipe ends, then takes everything not read yet.
    pub(crate) fn read_to_end(&self) -> Result<Vec<u8>, ProcessError> {
        let mut state = self.lock();
        while !state.ended {
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        match &state.error {
            Some(e) => Err(e.clone()),
            None => Ok(std::mem::take(&mut state.buffered).into()),
        }
    }

    /// Frees the buffer and discards whatever arrives from now on.
    pub(crate) fn abandon(&self) {
        let mut state = self.lock();
        state.abandoned = true;
        state.buffered = VecDeque::new();
    }
}

fn output_failed(e: &io::Error) -> ProcessError {
    ProcessError::OutputFailed {
        message: e.to_string(),
        os_error: e.raw_os_error(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b1_read_crosses_the_ring_buffer_seam() {
        let output = Output::default();
        let mut expected = VecDeque::new();
        let mut next = 0u8;
        // Uneven pushes and reads walk the seam through every position.
        for _ in 0..200 {
            let bytes: Vec<u8> = (0..7).map(|i| next.wrapping_add(i)).collect();
            next = next.wrapping_add(7);
            output.push(&bytes);
            expected.extend(bytes);
            let mut dest = [0; 5];
            let n = output.read(&mut dest).unwrap();
            assert_eq!(n, 5);
            assert!(dest.iter().copied().eq(expected.drain(..5)));
        }
        output.lock().ended = true;
        assert!(output.read_to_end().unwrap().into_iter().eq(expected));
    }

    #[test]
    fn b1_buffered_output_is_read_before_a_failure() {
        let output = Output::default();
        output.push(b"abc");
        let failure = output_failed(&io::Error::from_raw_os_error(5));
        output.lock().error = Some(failure.clone());
        output.push(b"lost");
        let mut dest = [0; 8];
        assert_eq!(output.read(&mut dest), Ok(3));
        assert_eq!(output.read(&mut dest), Err(failure));
    }
}
