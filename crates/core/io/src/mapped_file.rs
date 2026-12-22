//! Memory-mapped files.

use crate::{File, IoError};
use memmap2::{Mmap, MmapMut, MmapOptions};
use std::fs;
use std::io;
use std::ops::Range;

/// What a [`MemoryMappedFile`] allows.
///
/// ```
/// assert_ne!(syrp_io::MapMode::ReadOnly, syrp_io::MapMode::ReadWrite);
/// ```
#[doc(alias = "AccessMode")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MapMode {
    /// The bytes can only be read.
    ReadOnly,
    /// Changes to the bytes are written to the file.
    ReadWrite,
}

#[derive(Debug)]
enum Mapping {
    /// Systems refuse to map nothing.
    Empty,
    ReadOnly(Mmap),
    ReadWrite(MmapMut),
}

/// The contents of a file, or of part of one, as a slice.
///
/// The system reads pages in as they are touched, so this suits large files read at random. That
/// also means that reading the slice can block on the disk: keep it off the audio thread.
///
/// ```
/// use syrp_io::{MapMode, MemoryMappedFile, TemporaryFile, TemporaryFileOptions};
/// let temporary = TemporaryFile::new(".raw", TemporaryFileOptions::default())?;
/// temporary.file().replace_with_data(b"0123456789")?;
/// // SAFETY: nothing else knows this file's random name.
/// let map = unsafe {
///     MemoryMappedFile::open(temporary.file(), MapMode::ReadOnly, Some(6..100), false)?
/// };
/// assert_eq!(map.data(), b"6789");
/// assert_eq!(map.range(), 6..10);
/// # Ok::<(), syrp_io::IoError>(())
/// ```
#[derive(Debug)]
pub struct MemoryMappedFile {
    // Declared first, so that the mapping goes before the handle that may hold a lock.
    mapping: Mapping,
    range: Range<u64>,
    writable: bool,
    _file: fs::File,
}

impl MemoryMappedFile {
    /// Maps an existing file. `range` counts bytes from the start of the file and is clipped to
    /// its length; `None` is the whole file. An empty file or range gives an empty slice.
    ///
    /// `exclusive` keeps others out while the mapping lives, and fails if that is impossible
    /// because the file is in use. On Windows nobody else can open the file. Elsewhere it takes
    /// an advisory lock (`flock`), which only stops programs that ask for one too.
    ///
    /// See [`MemoryMappedFile`] for an example.
    ///
    /// # Safety
    /// While the value lives, nothing may change the mapped bytes of the file except through
    /// [`data_mut`](Self::data_mut) of this value, and nothing may shorten the file. That covers
    /// other mappings and handles in this process as well as other processes, which can always do
    /// so where `exclusive` is only advisory. A change behind a live slice is undefined
    /// behaviour, and touching a page past a shortened end can kill the process.
    pub unsafe fn open(
        file: &File,
        mode: MapMode,
        range: Option<Range<u64>>,
        exclusive: bool,
    ) -> Result<Self, IoError> {
        // SAFETY: the caller keeps the promises that `map` needs.
        unsafe { map(file, mode, range, exclusive) }.map_err(|e| file.at(e))
    }

    /// The mapped bytes: exactly those of [`range`](Self::range). See [`MemoryMappedFile`].
    #[doc(alias = "getData")]
    pub fn data(&self) -> &[u8] {
        match &self.mapping {
            Mapping::Empty => &[],
            Mapping::ReadOnly(map) => map,
            Mapping::ReadWrite(map) => map,
        }
    }

    /// The mapped bytes for writing, or `None` if the mode is [`MapMode::ReadOnly`].
    ///
    /// The system writes changes to the file in its own time, at the latest some time after the
    /// value is dropped. Programs reading a local file see them at once.
    ///
    /// ```
    /// use syrp_io::{MapMode, MemoryMappedFile, TemporaryFile, TemporaryFileOptions};
    /// let temporary = TemporaryFile::new(".raw", TemporaryFileOptions::default())?;
    /// temporary.file().replace_with_data(b"abc")?;
    /// // SAFETY: nothing else knows this file's random name.
    /// let mut map =
    ///     unsafe { MemoryMappedFile::open(temporary.file(), MapMode::ReadWrite, None, false)? };
    /// map.data_mut().expect("opened for writing")[1] = b'-';
    /// drop(map);
    /// assert_eq!(temporary.file().load_file_as_data()?, b"a-c");
    /// # Ok::<(), syrp_io::IoError>(())
    /// ```
    pub fn data_mut(&mut self) -> Option<&mut [u8]> {
        match &mut self.mapping {
            Mapping::Empty if self.writable => Some(&mut []),
            Mapping::ReadWrite(map) => Some(map),
            _ => None,
        }
    }

    /// The part of the file that is mapped, in bytes from its start. See [`MemoryMappedFile`].
    #[doc(alias = "getRange")]
    pub fn range(&self) -> Range<u64> {
        self.range.clone()
    }
}

/// # Safety
/// As for [`MemoryMappedFile::open`].
unsafe fn map(
    file: &File,
    mode: MapMode,
    range: Option<Range<u64>>,
    exclusive: bool,
) -> io::Result<MemoryMappedFile> {
    let writable = mode == MapMode::ReadWrite;
    let mut options = fs::OpenOptions::new();
    options.read(true).write(writable);
    #[cfg(windows)]
    if exclusive {
        std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
    }
    let handle = options.open(file)?;
    #[cfg(not(windows))]
    if exclusive {
        handle.try_lock()?;
    }
    // Measured after locking, so that a cooperating writer has finished.
    let length = handle.metadata()?.len();
    let range = range.unwrap_or(0..length);
    let start = range.start.min(length);
    let range = start..range.end.clamp(start, length);
    let mapping = if range.is_empty() {
        Mapping::Empty
    } else {
        let size = usize::try_from(range.end - range.start)
            .map_err(|_| io::Error::from(io::ErrorKind::OutOfMemory))?;
        let mut options = MmapOptions::new();
        options.offset(range.start).len(size);
        // SAFETY: the range lies within the file, and the caller promises that the file keeps
        // its length and that nothing else changes these bytes.
        unsafe {
            if writable {
                Mapping::ReadWrite(options.map_mut(&handle)?)
            } else {
                Mapping::ReadOnly(options.map(&handle)?)
            }
        }
    };
    Ok(MemoryMappedFile {
        mapping,
        range,
        writable,
        _file: handle,
    })
}
