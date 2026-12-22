// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`MemoryMappedReader`].

use std::fmt;
use std::io::Cursor;
use std::ops::Range;
use std::path::Path;

use syrp_audio_api::AudioBlockMut;
use syrp_error::Diagnostic;
use syrp_format_api::{
    AnyBlockMut, AudioFormat, AudioReader, AudioSpec, FormatError, Metadata, ReadSeek,
};
use syrp_io::{File, MapMode, MemoryMappedFile};

use crate::FormatsError;

/// A reader over a file mapped into memory, for fast random access: a read is a copy (and a
/// decode) out of memory, with no system call.
///
/// It works with every [`AudioFormat`], because the format reads the mapped bytes as it would
/// read any stream. JUCE asks the format for a dedicated reader instead, which only some
/// formats have.
///
/// As in JUCE, choose what to read before reading it:
/// [`map_entire_file`](Self::map_entire_file) or [`map_section`](Self::map_section). Reading
/// frames of the file outside that section is an error that names `SYRP-FORMAT-0505`. The
/// section is a promise about which frames will be used, not a limit on address space: a
/// general format cannot say which bytes hold which frames, so the whole file is mapped from the
/// start. That costs no memory until pages are touched, but on a 32-bit system a file of some
/// gigabytes can fail to map.
///
/// The first read of a page waits for the disk, inside a plain memory access. Call
/// [`touch_sample`](Self::touch_sample) beforehand, on another thread, for frames that will be
/// needed soon.
///
/// # When another program changes the file
/// [`open`](Self::open) is `unsafe` because the caller must rule this out. On Linux and macOS,
/// reading a page that no longer exists because the file was shortened raises `SIGBUS`, which
/// ends the process unless it is handled. On Windows the system refuses to shorten a file while
/// it is mapped, but a mapped file on a network drive that goes away raises an exception with
/// the same effect. Bytes changed in place appear in later reads on every system.
///
/// ```
/// use std::path::Path;
/// use syrp_format_api::AudioFormat;
/// use syrp_formats::{FormatsError, MemoryMappedReader};
/// fn open_sample(format: &dyn AudioFormat, path: &Path) -> Result<MemoryMappedReader, FormatsError> {
///     // SAFETY: this library's sample files are never changed while it runs.
///     let mut reader = unsafe { MemoryMappedReader::open(path, format)? };
///     reader.map_entire_file();
///     Ok(reader)
/// }
/// ```
#[doc(alias("MemoryMappedAudioFormatReader", "createMemoryMappedReader"))]
pub struct MemoryMappedReader {
    reader: Box<dyn AudioReader>,
    section: Range<u64>,
}

impl fmt::Debug for MemoryMappedReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemoryMappedReader")
            .field("length", &self.reader.length())
            .field("section", &self.section)
            .finish_non_exhaustive()
    }
}

impl MemoryMappedReader {
    /// Maps the file at `path` read-only and opens it with `format`. No frames can be read until
    /// a section is mapped.
    ///
    /// Fails with `SYRP-FORMAT-0504` when the file cannot be mapped, and with the format's own
    /// error when it cannot read the content. See [`MemoryMappedReader`] for an example.
    ///
    /// # Safety
    /// While the reader lives, nothing may change the file's bytes or shorten it: not this
    /// process, through any handle or mapping, and not another one. A change behind a mapping is
    /// undefined behaviour, and touching a page past a shortened end can end the process.
    pub unsafe fn open(path: &Path, format: &dyn AudioFormat) -> Result<Self, FormatsError> {
        let failed = |source| FormatsError::Map {
            path: path.to_owned(),
            source,
        };
        let path = std::path::absolute(path).map_err(|e| failed(Box::new(e)))?;
        let file = File::new(&path).map_err(|e| failed(Box::new(e)))?;
        // SAFETY: the caller promises that nothing changes or shortens the file while the
        // reader, which owns the mapping, lives. This value never writes to it.
        let map = unsafe { MemoryMappedFile::open(&file, MapMode::ReadOnly, None, false) };
        let bytes = Bytes(map.map_err(|e| failed(Box::new(e)))?);
        let stream: Box<dyn ReadSeek> = Box::new(Cursor::new(bytes));
        let reader = format.create_reader(stream).map_err(FormatsError::Format)?;
        Ok(Self {
            reader,
            section: 0..0,
        })
    }

    /// Makes every frame of the file readable.
    ///
    /// ```
    /// use syrp_format_api::AudioReader;
    /// use syrp_formats::MemoryMappedReader;
    /// fn all(r: &mut MemoryMappedReader) {
    ///     r.map_entire_file();
    ///     assert_eq!(r.mapped_section(), 0..r.length());
    /// }
    /// ```
    #[doc(alias = "mapEntireFile")]
    pub fn map_entire_file(&mut self) {
        self.section = 0..self.reader.length();
    }

    /// Makes the frames in `frames` readable, in place of the section before. The range is cut
    /// to the file; [`mapped_section`](Self::mapped_section) says what is left of it.
    ///
    /// ```
    /// use syrp_formats::MemoryMappedReader;
    /// fn second_half(r: &mut MemoryMappedReader, middle: u64) { r.map_section(middle..u64::MAX) }
    /// ```
    #[doc(alias = "mapSectionOfFile")]
    pub fn map_section(&mut self, frames: Range<u64>) {
        let start = frames.start.min(self.reader.length());
        self.section = start..frames.end.clamp(start, self.reader.length());
    }

    /// The frames that can be read now.
    ///
    /// ```
    /// use syrp_formats::MemoryMappedReader;
    /// fn is_ready(r: &MemoryMappedReader) -> bool { !r.mapped_section().is_empty() }
    /// ```
    #[doc(alias = "getMappedSection")]
    #[must_use]
    pub fn mapped_section(&self) -> Range<u64> {
        self.section.clone()
    }

    /// Reads frame `frame` and forgets it, so that its page is in memory for a later read. Call
    /// it for one frame every few hundred to warm a range, off the audio thread: it may wait for
    /// the disk. The frame must lie in the mapped section.
    ///
    /// ```
    /// use syrp_format_api::FormatError;
    /// use syrp_formats::MemoryMappedReader;
    /// fn warm(r: &mut MemoryMappedReader) -> Result<(), FormatError> {
    ///     r.mapped_section().step_by(256).try_for_each(|frame| r.touch_sample(frame))
    /// }
    /// ```
    #[doc(alias = "touchSample")]
    pub fn touch_sample(&mut self, frame: u64) -> Result<(), FormatError> {
        if !self.section.contains(&frame) {
            return Err(self.not_mapped(frame..frame.saturating_add(1)));
        }
        let mut sample = [0.0_f32];
        let block = AudioBlockMut::new(&mut sample, 1, 1, 1)
            .map_err(|e| FormatError::invalid_data(e.to_string()))?;
        self.reader.read_samples(block.into(), frame)
    }

    fn not_mapped(&self, wanted: Range<u64>) -> FormatError {
        let error = FormatsError::NotMapped {
            wanted,
            mapped: self.section.clone(),
        };
        FormatError::invalid_data(format!("{}: {error}", error.code().as_str()))
    }
}

impl AudioReader for MemoryMappedReader {
    fn spec(&self) -> &AudioSpec {
        self.reader.spec()
    }

    /// The length of the whole file, whatever is mapped.
    fn length(&self) -> u64 {
        self.reader.length()
    }

    fn metadata(&self) -> &Metadata {
        self.reader.metadata()
    }

    fn read_samples(&mut self, dest: AnyBlockMut<'_>, start: u64) -> Result<(), FormatError> {
        let wanted = start..start.saturating_add(dest.frames() as u64);
        if wanted.start < self.section.start || wanted.end > self.section.end {
            return Err(self.not_mapped(wanted));
        }
        self.reader.read_samples(dest, start)
    }
}

/// The mapping as a byte container for [`Cursor`].
struct Bytes(MemoryMappedFile);

impl AsRef<[u8]> for Bytes {
    fn as_ref(&self) -> &[u8] {
        self.0.data()
    }
}
