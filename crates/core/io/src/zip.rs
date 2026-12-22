//! Reading zip archives: [`ZipFile`] and [`ZipEntry`].

use std::io::{self, Read};
use std::sync::{Mutex, MutexGuard, PoisonError};

use syrp_sys::Time;

use crate::zip_crc::CrcCheckedStream;
use crate::{
    File, FileInputSource, GzipDecompressorInputStream, GzipFormat, InputSource, InputStream,
    IoError, SubregionStream,
};

const SIG_LOCAL: u32 = 0x0403_4b50;
const SIG_CENTRAL: u32 = 0x0201_4b50;
const SIG_EOCD: u32 = 0x0605_4b50;
const SIG_ZIP64_LOCATOR: u32 = 0x0706_4b50;
const SIG_ZIP64_EOCD: u32 = 0x0606_4b50;
const EOCD_LEN: usize = 22;
const MAX_COMMENT: u64 = 65_535;
const MAX_U32: u64 = 0xFFFF_FFFF;

fn le16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn le64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

fn truncated<T>(v: Option<T>) -> Result<T, IoError> {
    v.ok_or_else(|| IoError::malformed("the zip archive is truncated or corrupt"))
}

/// Converts a DOS date and time (local time, two-second resolution) to a [`Time`].
fn dos_to_time(date: u16, time: u16) -> Time {
    let year = 1980 + i32::from(date >> 9);
    let month0 = i32::from((date >> 5) & 15) - 1;
    let day = i32::from(date & 31);
    let (h, m, s) = (
        i32::from(time >> 11),
        i32::from((time >> 5) & 63),
        i32::from(time & 31) * 2,
    );
    Time::from_components(year, month0, day.max(1), h, m, s, 0, true)
}

/// One entry of a zip archive: JUCE's `ZipFile::ZipEntry`.
///
/// Entries are read-only and come from [`ZipFile::entry`].
///
/// ```
/// use syrp_io::{MemoryInputStream, ZipFile};
/// // an archive with no entries: just the end-of-central-directory record
/// let mut empty = vec![0x50, 0x4b, 0x05, 0x06];
/// empty.extend([0u8; 18]);
/// let zip = ZipFile::from_stream(Box::new(MemoryInputStream::from_vec(empty)))?;
/// assert_eq!(zip.num_entries(), 0);
/// assert!(zip.entry(0).is_none());
/// # Ok::<(), syrp_io::IoError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[doc(alias = "juce::ZipFile::ZipEntry")]
pub struct ZipEntry {
    file_name: String,
    uncompressed_size: u64,
    compressed_size: u64,
    modification_time: Time,
    is_symlink: bool,
    external_attributes: u32,
    /// The Unix mode, or 0 when the entry was not made on Unix.
    #[cfg_attr(not(unix), allow(dead_code))]
    unix_mode: u32,
    crc32: u32,
    method: u16,
    flags: u16,
    local_header_offset: u64,
}

impl ZipEntry {
    /// The stored name, with `/` as the separator (backslashes in the archive are converted).
    ///
    /// ```
    /// # fn f(e: &syrp_io::ZipEntry) { assert!(!e.file_name().contains('\\')); }
    /// ```
    #[must_use]
    pub fn file_name(&self) -> &str {
        &self.file_name
    }

    /// The size of the data once uncompressed.
    ///
    /// ```
    /// # fn f(e: &syrp_io::ZipEntry) -> u64 { e.uncompressed_size() }
    /// ```
    #[must_use]
    pub fn uncompressed_size(&self) -> u64 {
        self.uncompressed_size
    }

    /// The modification time, read as local time with the archive's two-second resolution.
    ///
    /// ```
    /// # fn f(e: &syrp_io::ZipEntry) -> syrp_sys::Time { e.modification_time() }
    /// ```
    #[must_use]
    pub fn modification_time(&self) -> Time {
        self.modification_time
    }

    /// Whether the archive marks this entry as a symbolic link (a Unix mode in the external
    /// attributes); its data is then the link's target text.
    ///
    /// ```
    /// # fn f(e: &syrp_io::ZipEntry) -> bool { e.is_symlink() }
    /// ```
    #[must_use]
    pub fn is_symlink(&self) -> bool {
        self.is_symlink
    }

    /// The raw external file attributes (for Unix archives, the mode is in the high 16 bits).
    ///
    /// ```
    /// # fn f(e: &syrp_io::ZipEntry) -> u32 { e.external_attributes() }
    /// ```
    #[must_use]
    pub fn external_attributes(&self) -> u32 {
        self.external_attributes
    }

    /// The permission bits to give an extracted file: `0o777` of the Unix mode, else 0.
    #[cfg(unix)]
    pub(crate) fn unix_permissions(&self) -> u32 {
        self.unix_mode & 0o777
    }

    /// Whether the name ends in `/`, which marks a directory.
    ///
    /// ```
    /// # fn f(e: &syrp_io::ZipEntry) -> bool { e.is_directory() }
    /// ```
    #[must_use]
    pub fn is_directory(&self) -> bool {
        self.file_name.ends_with('/')
    }
}

enum Backing {
    /// One stream shared by every entry stream; reads are serialised and re-seek.
    Shared(Mutex<Box<dyn InputStream + Send>>),
    /// A source that opens a private stream per entry.
    Source(Box<dyn InputSource + Send + Sync>),
}

/// The raw bytes of an archive as one entry stream sees them.
enum Raw<'a> {
    Shared {
        lock: &'a Mutex<Box<dyn InputStream + Send>>,
        position: u64,
    },
    Owned(Box<dyn InputStream + Send>),
}

fn locked(m: &Mutex<Box<dyn InputStream + Send>>) -> MutexGuard<'_, Box<dyn InputStream + Send>> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Read for Raw<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Shared { lock, position } => {
                let mut s = locked(lock);
                s.set_position(*position)?;
                let n = s.read(buf)?;
                *position += n as u64;
                Ok(n)
            }
            Self::Owned(s) => s.read(buf),
        }
    }
}

impl InputStream for Raw<'_> {
    fn total_length(&mut self) -> Option<u64> {
        match self {
            Self::Shared { lock, .. } => locked(lock).total_length(),
            Self::Owned(s) => s.total_length(),
        }
    }

    fn position(&self) -> u64 {
        match self {
            Self::Shared { position, .. } => *position,
            Self::Owned(s) => s.position(),
        }
    }

    fn set_position(&mut self, to: u64) -> Result<(), IoError> {
        match self {
            Self::Shared { position, .. } => {
                *position = to;
                Ok(())
            }
            Self::Owned(s) => s.set_position(to),
        }
    }
}

/// A zip archive opened for reading: JUCE's `ZipFile`.
///
/// Open it from a [`File`], an [`InputSource`] or a seekable stream; the entry list is read once
/// up front, including Zip64 archives. Stored and deflate entries can be read; any other method,
/// and encrypted entries, are [`Unsupported`](crate::IoErrorKind::Unsupported) (`SYRP-IO-0006`).
/// Malformed archives are [`InvalidData`](crate::IoErrorKind::InvalidData) (`SYRP-IO-0004`).
///
/// A `ZipFile` built from a stream shares that stream between all its entry streams, one read at
/// a time, so they are safe to use from several threads but not parallel. One built from a file or
/// source opens a private stream per entry. Entry streams borrow the `ZipFile`, so it cannot be
/// dropped while one is alive.
///
/// ```
/// use syrp_io::{InputStream, MemoryOutputStream, ZipBuilder, ZipFile, MemoryInputStream};
/// let mut builder = ZipBuilder::new();
/// builder.add_entry(
///     Box::new(MemoryInputStream::from_vec(b"hello zip".to_vec())),
///     6,
///     "docs/hello.txt",
///     syrp_sys::Time::from_millis(1_700_000_000_000),
/// )?;
/// let mut out = MemoryOutputStream::new();
/// builder.write_to_stream(&mut out, None)?;
///
/// let zip = ZipFile::from_stream(Box::new(MemoryInputStream::from_block(out.into_memory_block())))?;
/// assert_eq!(zip.num_entries(), 1);
/// let index = zip.index_of_file_name("DOCS/HELLO.TXT", true).unwrap();
/// let mut stream = zip.create_stream_for_entry(index)?;
/// assert_eq!(stream.read_entire_stream_as_string()?, "hello zip");
/// # Ok::<(), syrp_io::IoError>(())
/// ```
#[doc(alias = "juce::ZipFile")]
pub struct ZipFile {
    backing: Backing,
    entries: Vec<ZipEntry>,
}

impl ZipFile {
    /// Opens the archive in a file.
    ///
    /// ```no_run
    /// let zip = syrp_io::ZipFile::from_file(&syrp_io::File::from_cwd_relative("a.zip")?)?;
    /// println!("{} entries", zip.num_entries());
    /// # Ok::<(), syrp_io::IoError>(())
    /// ```
    pub fn from_file(file: &File) -> Result<Self, IoError> {
        Self::from_source(Box::new(FileInputSource::new(file.clone())))
    }

    /// Opens the archive an [`InputSource`] provides.
    ///
    /// ```
    /// use syrp_io::{FileInputSource, File, ZipFile};
    /// # let f = File::from_cwd_relative("missing.zip")?;
    /// assert!(ZipFile::from_source(Box::new(FileInputSource::new(f))).is_err());
    /// # Ok::<(), syrp_io::IoError>(())
    /// ```
    pub fn from_source(source: Box<dyn InputSource + Send + Sync>) -> Result<Self, IoError> {
        let mut stream = source.create_input_stream()?;
        let entries = read_directory(&mut *stream)?;
        Ok(Self {
            backing: Backing::Source(source),
            entries,
        })
    }

    /// Opens the archive in a seekable stream, which the `ZipFile` then owns.
    ///
    /// The stream must know its length; otherwise this is `SYRP-IO-0004`.
    ///
    /// ```
    /// use syrp_io::{MemoryInputStream, ZipFile};
    /// assert!(ZipFile::from_stream(Box::new(MemoryInputStream::from_vec(vec![1, 2, 3]))).is_err());
    /// ```
    pub fn from_stream(mut stream: Box<dyn InputStream + Send>) -> Result<Self, IoError> {
        let entries = read_directory(&mut *stream)?;
        Ok(Self {
            backing: Backing::Shared(Mutex::new(stream)),
            entries,
        })
    }

    /// The number of entries.
    ///
    /// ```
    /// # fn f(z: &syrp_io::ZipFile) -> usize { z.num_entries() }
    /// ```
    #[must_use]
    #[doc(alias = "getNumEntries")]
    pub fn num_entries(&self) -> usize {
        self.entries.len()
    }

    /// The entry at `index`, or `None` when out of range.
    ///
    /// ```
    /// # fn f(z: &syrp_io::ZipFile) { assert!(z.entry(usize::MAX).is_none()); }
    /// ```
    #[must_use]
    #[doc(alias = "getEntry")]
    pub fn entry(&self, index: usize) -> Option<&ZipEntry> {
        self.entries.get(index)
    }

    /// The index of the first entry named `name`, comparing case-insensitively (by Unicode
    /// lower-casing) when `ignore_case` is true.
    ///
    /// ```
    /// # fn f(z: &syrp_io::ZipFile) { let _ = z.index_of_file_name("a.txt", false); }
    /// ```
    #[must_use]
    #[doc(alias = "getIndexOfFileName")]
    pub fn index_of_file_name(&self, name: &str, ignore_case: bool) -> Option<usize> {
        if ignore_case {
            let wanted = name.to_lowercase();
            self.entries
                .iter()
                .position(|e| e.file_name.to_lowercase() == wanted)
        } else {
            self.entries.iter().position(|e| e.file_name == name)
        }
    }

    /// The first entry named `name`, as [`index_of_file_name`](Self::index_of_file_name) finds it.
    ///
    /// ```
    /// # fn f(z: &syrp_io::ZipFile) { let _ = z.entry_by_name("a.txt", true); }
    /// ```
    #[must_use]
    pub fn entry_by_name(&self, name: &str, ignore_case: bool) -> Option<&ZipEntry> {
        self.index_of_file_name(name, ignore_case)
            .and_then(|i| self.entries.get(i))
    }

    /// Sorts the entries by name, comparing code points (Syrp's choice; JUCE's documentation
    /// does not say how). The sort is stable and indexes change with it.
    ///
    /// ```
    /// # fn f(z: &mut syrp_io::ZipFile) { z.sort_entries_by_filename(); }
    /// ```
    #[doc(alias = "sortEntriesByFilename")]
    pub fn sort_entries_by_filename(&mut self) {
        self.entries.sort_by(|a, b| a.file_name.cmp(&b.file_name));
    }

    /// Opens a stream over the uncompressed data of entry `index`.
    ///
    /// Stored and deflate entries work; the stream knows its uncompressed length, and seeks like
    /// [`GzipDecompressorInputStream`] does (forward by skipping, backward by restarting). A bad
    /// index is `SYRP-IO-0004`.
    ///
    /// The stream computes the CRC-32 of what it reads. When the data ends and does not match the
    /// stored value, the read that would have returned end-of-stream fails with `SYRP-IO-0007`,
    /// and so does every read after it. A caller that stops early sees no error, including one
    /// that reads exactly [`uncompressed_size`](ZipEntry::uncompressed_size) bytes and asks for
    /// no more. After a forward seek, the skipped bytes are read back at the end to check them.
    ///
    /// ```
    /// # fn f(z: &syrp_io::ZipFile) -> Result<(), syrp_io::IoError> {
    /// let mut s = z.create_stream_for_entry(0)?;
    /// let _text = syrp_io::InputStream::read_entire_stream_as_string(&mut s)?;
    /// # Ok(()) }
    /// ```
    #[doc(alias = "createStreamForEntry")]
    pub fn create_stream_for_entry(
        &self,
        index: usize,
    ) -> Result<Box<dyn InputStream + '_>, IoError> {
        let entry = self
            .entries
            .get(index)
            .ok_or_else(|| IoError::malformed("there is no zip entry with that index"))?;
        if entry.flags & 1 != 0 {
            return Err(IoError::not_supported(
                "encrypted zip entries are not supported",
            ));
        }
        let raw = self.open_raw(entry)?;
        match entry.method {
            0 => {
                if entry.compressed_size != entry.uncompressed_size {
                    return Err(IoError::malformed(
                        "a stored zip entry has two different sizes",
                    ));
                }
                Ok(Box::new(CrcCheckedStream::new(raw, entry.crc32)))
            }
            8 => Ok(Box::new(CrcCheckedStream::new(
                GzipDecompressorInputStream::new(raw, GzipFormat::Deflate)
                    .with_uncompressed_length(entry.uncompressed_size),
                entry.crc32,
            ))),
            _ => Err(IoError::not_supported(
                "this zip compression method is not supported (only stored and deflate)",
            )),
        }
    }

    fn open_raw(&self, entry: &ZipEntry) -> Result<SubregionStream<Raw<'_>>, IoError> {
        let mut raw = match &self.backing {
            Backing::Shared(lock) => Raw::Shared { lock, position: 0 },
            Backing::Source(source) => Raw::Owned(source.create_input_stream()?),
        };
        raw.set_position(entry.local_header_offset)?;
        let mut header = [0u8; 30];
        raw.read_exact(&mut header)
            .map_err(|_| IoError::malformed("a zip entry's local header is missing"))?;
        if le32(&header, 0) != Some(SIG_LOCAL) {
            return Err(IoError::malformed("a zip entry's local header is invalid"));
        }
        let (name_len, extra_len) = (
            u64::from(truncated(le16(&header, 26))?),
            u64::from(truncated(le16(&header, 28))?),
        );
        let start = entry
            .local_header_offset
            .saturating_add(30 + name_len + extra_len);
        if raw
            .total_length()
            .is_some_and(|len| start.saturating_add(entry.compressed_size) > len)
        {
            return Err(IoError::malformed(
                "a zip entry's data runs past the end of the archive",
            ));
        }
        SubregionStream::new(raw, start, Some(entry.compressed_size))
    }
}

/// Finds and parses the central directory of an archive in `stream`.
fn read_directory(stream: &mut dyn InputStream) -> Result<Vec<ZipEntry>, IoError> {
    let len = stream
        .total_length()
        .ok_or_else(|| IoError::malformed("a zip archive needs a stream of known length"))?;
    let tail_len = len.min(EOCD_LEN as u64 + MAX_COMMENT);
    let tail_start = len - tail_len;
    let tail = read_at(stream, tail_start, tail_len)?;
    let eocd = (0..=tail.len().saturating_sub(EOCD_LEN))
        .rev()
        .find(|&i| {
            le32(&tail, i) == Some(SIG_EOCD)
                && le16(&tail, i + 20).is_some_and(|c| i + EOCD_LEN + usize::from(c) <= tail.len())
        })
        .ok_or_else(|| IoError::malformed("no zip end-of-central-directory record was found"))?;
    let eocd_at = tail_start + eocd as u64;
    let mut count = u64::from(truncated(le16(&tail, eocd + 10))?);
    let mut dir_size = u64::from(truncated(le32(&tail, eocd + 12))?);
    let mut dir_offset = u64::from(truncated(le32(&tail, eocd + 16))?);
    let needs_zip64 = count == 0xFFFF || dir_size == MAX_U32 || dir_offset == MAX_U32;
    if needs_zip64 && let Some(at) = eocd_at.checked_sub(20) {
        let loc = read_at(stream, at, 20)?;
        if le32(&loc, 0) == Some(SIG_ZIP64_LOCATOR) {
            let rec_at = truncated(le64(&loc, 8))?;
            let rec = read_at(stream, rec_at, 56)?;
            if le32(&rec, 0) != Some(SIG_ZIP64_EOCD) {
                return Err(IoError::malformed("the zip64 end record is invalid"));
            }
            count = truncated(le64(&rec, 32))?;
            dir_size = truncated(le64(&rec, 40))?;
            dir_offset = truncated(le64(&rec, 48))?;
        }
    }
    if dir_offset.checked_add(dir_size).is_none_or(|end| end > len) || count > dir_size / 46 {
        return Err(IoError::malformed(
            "the zip central directory is out of range",
        ));
    }
    let dir = read_at(stream, dir_offset, dir_size)?;
    let mut entries = Vec::new();
    entries
        .try_reserve_exact(usize::try_from(count).unwrap_or(0))
        .map_err(|_| IoError::new(crate::IoErrorKind::OutOfMemory))?;
    let mut at = 0usize;
    for _ in 0..count {
        let (entry, next) = parse_central_entry(&dir, at)?;
        entries.push(entry);
        at = next;
    }
    Ok(entries)
}

fn read_at(stream: &mut dyn InputStream, at: u64, len: u64) -> Result<Vec<u8>, IoError> {
    let n = usize::try_from(len).map_err(|_| IoError::new(crate::IoErrorKind::OutOfMemory))?;
    let mut buf = Vec::new();
    buf.try_reserve_exact(n)
        .map_err(|_| IoError::new(crate::IoErrorKind::OutOfMemory))?;
    buf.resize(n, 0);
    stream.set_position(at)?;
    stream
        .read_exact(&mut buf)
        .map_err(|_| IoError::malformed("the zip archive is truncated"))?;
    Ok(buf)
}

fn parse_central_entry(dir: &[u8], at: usize) -> Result<(ZipEntry, usize), IoError> {
    if le32(dir, at) != Some(SIG_CENTRAL) {
        return Err(IoError::malformed(
            "a zip central directory entry is invalid",
        ));
    }
    let made_by = truncated(le16(dir, at + 4))?;
    let flags = truncated(le16(dir, at + 8))?;
    let method = truncated(le16(dir, at + 10))?;
    let (time, date) = (
        truncated(le16(dir, at + 12))?,
        truncated(le16(dir, at + 14))?,
    );
    let crc32 = truncated(le32(dir, at + 16))?;
    let mut compressed = u64::from(truncated(le32(dir, at + 20))?);
    let mut uncompressed = u64::from(truncated(le32(dir, at + 24))?);
    let name_len = usize::from(truncated(le16(dir, at + 28))?);
    let extra_len = usize::from(truncated(le16(dir, at + 30))?);
    let comment_len = usize::from(truncated(le16(dir, at + 32))?);
    let external_attributes = truncated(le32(dir, at + 38))?;
    let mut offset = u64::from(truncated(le32(dir, at + 42))?);
    let name_at = at + 46;
    let extra_at = name_at + name_len;
    let next = extra_at + extra_len + comment_len;
    let name = truncated(dir.get(name_at..extra_at))?;
    let mut extra = truncated(dir.get(extra_at..extra_at + extra_len))?;
    if next > dir.len() {
        return Err(IoError::malformed(
            "a zip central directory entry is truncated",
        ));
    }
    let (big_uncompressed, big_compressed, big_offset) = (
        uncompressed == MAX_U32,
        compressed == MAX_U32,
        offset == MAX_U32,
    );
    while let (Some(id), Some(size)) = (le16(extra, 0), le16(extra, 2)) {
        let body = truncated(extra.get(4..4 + usize::from(size)))?;
        if id == 1 {
            let mut field = 0usize;
            for (needed, value) in [
                (big_uncompressed, &mut uncompressed),
                (big_compressed, &mut compressed),
                (big_offset, &mut offset),
            ] {
                if needed {
                    *value = truncated(le64(body, field))?;
                    field += 8;
                }
            }
        }
        extra = &extra[4 + usize::from(size)..];
    }
    let file_name = if flags & 0x800 != 0 {
        String::from_utf8_lossy(name).into_owned()
    } else {
        match std::str::from_utf8(name) {
            Ok(s) => s.to_owned(),
            Err(_) => name.iter().map(|&b| char::from(b)).collect(),
        }
    }
    .replace('\\', "/");
    let unix_mode = if made_by >> 8 == 3 {
        external_attributes >> 16
    } else {
        0
    };
    Ok((
        ZipEntry {
            file_name,
            uncompressed_size: uncompressed,
            compressed_size: compressed,
            modification_time: dos_to_time(date, time),
            is_symlink: unix_mode & 0o170_000 == 0o120_000,
            external_attributes,
            unix_mode,
            crc32,
            method,
            flags,
            local_header_offset: offset,
        },
        next,
    ))
}
