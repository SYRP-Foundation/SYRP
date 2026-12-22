//! Writing zip archives: [`ZipBuilder`].

use std::io::{self, Write};

use flate2::write::DeflateEncoder;
use flate2::{Compression, Crc};
use syrp_sys::Time;

use crate::{File, FileInputStream, InputStream, IoError, OutputStream};

const SIG_LOCAL: u32 = 0x0403_4b50;
const SIG_DESCRIPTOR: u32 = 0x0807_4b50;
const SIG_CENTRAL: u32 = 0x0201_4b50;
const SIG_EOCD: u32 = 0x0605_4b50;
const DEFAULT_LEVEL: u32 = 6;

enum Content {
    File(File),
    Stream(Box<dyn InputStream + Send>),
}

struct Item {
    content: Content,
    level: u32,
    name: String,
    time: Time,
    /// The permission bits of an added file, on Unix.
    mode: Option<u32>,
}

/// The permission bits of `file`, where the platform has them.
#[cfg(unix)]
fn file_mode(file: &File) -> Result<Option<u32>, IoError> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::metadata(file).map_err(|e| file.at(e))?;
    Ok(Some(meta.permissions().mode() & 0o777))
}

#[cfg(not(unix))]
fn file_mode(_file: &File) -> Result<Option<u32>, IoError> {
    Ok(None)
}

/// Counts what passes through to the archive stream.
struct Counting<'a> {
    out: &'a mut dyn OutputStream,
    written: u64,
}

impl Write for Counting<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.out.write(buf)?;
        self.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

enum Sink<'a, 'b> {
    Stored(&'a mut Counting<'b>),
    Deflate(DeflateEncoder<&'a mut Counting<'b>>),
}

/// Converts a time to a DOS `(date, time)` pair in local time, clamped to what DOS can hold.
fn time_to_dos(t: Time) -> (u16, u16) {
    let d = t.local();
    if d.year() < 1980 {
        return (1 | (1 << 5), 0);
    }
    if d.year() > 2107 {
        return (31 | (12 << 5) | (127 << 9), 23 << 11 | 59 << 5 | 29);
    }
    // The year is in 1980..=2107, so every field below fits its bit range.
    let date = (d.day_of_month() as u16)
        | ((d.month() as u16 + 1) << 5)
        | (((d.year() - 1980) as u16) << 9);
    let time = ((d.hours() as u16) << 11) | ((d.minutes() as u16) << 5) | (d.seconds() as u16 / 2);
    (date, time)
}

/// Checks and normalises a stored path: `\` becomes `/`, a leading `/` is dropped, and empty
/// paths and `..` components are refused so every archive built here extracts safely.
fn clean_name(name: &str) -> Result<String, IoError> {
    let name = name.replace('\\', "/");
    let name = name.trim_start_matches('/');
    let bad = name.is_empty()
        || name.contains('\0')
        || name.split('/').any(|c| c == "..")
        || name.as_bytes().get(1) == Some(&b':');
    if bad {
        return Err(IoError::malformed(
            "the stored path of a zip entry is not allowed",
        ));
    }
    Ok(name.to_owned())
}

fn too_big() -> IoError {
    IoError::not_supported("this archive needs Zip64, which Syrp does not write")
}

/// Builds a zip archive: JUCE's `ZipFile::Builder`.
///
/// Add files and streams, then write the whole archive to an [`OutputStream`]. The archive is
/// written in one pass without seeking, using data descriptors, so any output stream works. Each
/// entry is stored (level 0) or deflated (levels 1 to 9; any other number means level 6). Syrp
/// does not write Zip64, so more than 65,535 entries or any size or offset past 4 GiB fails with
/// `SYRP-IO-0006`. Stored paths use `/`, must not be empty or contain `..`, and a leading `/` is
/// dropped; anything else is `SYRP-IO-0004`.
///
/// ```
/// use syrp_io::{InputStream, MemoryInputStream, MemoryOutputStream, ZipBuilder, ZipFile};
/// use syrp_sys::Time;
/// let mut builder = ZipBuilder::new();
/// builder.add_entry(Box::new(MemoryInputStream::from_vec(vec![7; 1000])), 9, "a/b.bin", Time::now())?;
/// let mut out = MemoryOutputStream::new();
/// let mut seen = Vec::new();
/// builder.write_to_stream(&mut out, Some(&mut |p| seen.push(p)))?;
/// assert_eq!(seen, [1.0]);
/// let zip = ZipFile::from_stream(Box::new(MemoryInputStream::from_block(out.into_memory_block())))?;
/// assert_eq!(zip.entry(0).unwrap().file_name(), "a/b.bin");
/// assert_eq!(zip.create_stream_for_entry(0)?.read_entire_stream_as_string()?.len(), 1000);
/// # Ok::<(), syrp_io::IoError>(())
/// ```
#[derive(Default)]
#[doc(alias = "juce::ZipFile::Builder")]
pub struct ZipBuilder {
    items: Vec<Item>,
    omit_permissions: bool,
}

impl ZipBuilder {
    /// An empty builder.
    ///
    /// ```
    /// assert_eq!(syrp_io::ZipBuilder::new().len(), 0);
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// How many entries have been added.
    ///
    /// ```
    /// assert!(syrp_io::ZipBuilder::new().is_empty());
    /// ```
    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether no entry has been added.
    ///
    /// ```
    /// assert!(syrp_io::ZipBuilder::new().is_empty());
    /// ```
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Whether [`add_file`](Self::add_file) entries carry the file's Unix permission bits
    /// (on by default). Turned off, and for stream entries and on other platforms, the archive
    /// records `0o644`. The setting at the time of writing applies to every entry.
    ///
    /// ```
    /// let mut b = syrp_io::ZipBuilder::new();
    /// b.store_permissions(false);
    /// ```
    pub fn store_permissions(&mut self, store: bool) {
        self.omit_permissions = !store;
    }

    /// Adds a file, read when the archive is written, under `stored_path` with its current
    /// modification time. Fails now if the file's time cannot be read or the path is not allowed.
    ///
    /// ```no_run
    /// let mut b = syrp_io::ZipBuilder::new();
    /// b.add_file(&syrp_io::File::from_cwd_relative("notes.txt")?, 9, "notes.txt")?;
    /// # Ok::<(), syrp_io::IoError>(())
    /// ```
    #[doc(alias = "addFile")]
    pub fn add_file(&mut self, file: &File, level: u32, stored_path: &str) -> Result<(), IoError> {
        let name = clean_name(stored_path)?;
        let time = file.last_modification_time()?;
        let mode = file_mode(file)?;
        self.items.push(Item {
            content: Content::File(file.clone()),
            level,
            name,
            time,
            mode,
        });
        Ok(())
    }

    /// Adds the whole contents of a stream under `stored_path` with the given modification time.
    /// The stream is read when the archive is written.
    ///
    /// ```
    /// use syrp_io::{MemoryInputStream, ZipBuilder};
    /// let mut b = ZipBuilder::new();
    /// b.add_entry(Box::new(MemoryInputStream::from_vec(vec![1])), 0, "x", syrp_sys::Time::now())?;
    /// assert!(b.add_entry(Box::new(MemoryInputStream::from_vec(vec![])), 0, "../x", syrp_sys::Time::now()).is_err());
    /// # Ok::<(), syrp_io::IoError>(())
    /// ```
    #[doc(alias = "addEntry")]
    pub fn add_entry(
        &mut self,
        stream: Box<dyn InputStream + Send>,
        level: u32,
        stored_path: &str,
        time: Time,
    ) -> Result<(), IoError> {
        let name = clean_name(stored_path)?;
        self.items.push(Item {
            content: Content::Stream(stream),
            level,
            name,
            time,
            mode: None,
        });
        Ok(())
    }

    /// Writes the archive to `out` and consumes the builder.
    ///
    /// `progress` is called after each entry with the fraction of entries written (the last call
    /// is `1.0`). Offsets in the archive are relative to `out`'s position when this is called.
    ///
    /// ```
    /// # fn f(b: syrp_io::ZipBuilder, out: &mut syrp_io::MemoryOutputStream) -> Result<(), syrp_io::IoError> {
    /// b.write_to_stream(out, None)
    /// # }
    /// ```
    #[doc(alias = "writeToStream")]
    pub fn write_to_stream(
        self,
        out: &mut dyn OutputStream,
        mut progress: Option<&mut dyn FnMut(f64)>,
    ) -> Result<(), IoError> {
        if self.items.len() > usize::from(u16::MAX) {
            return Err(too_big());
        }
        let base = out.position();
        let total = self.items.len();
        let mut central = Vec::new();
        for (i, mut item) in self.items.into_iter().enumerate() {
            if self.omit_permissions {
                item.mode = None;
            }
            let offset = out.position() - base;
            let record = write_entry(out, item, offset)?;
            central.extend_from_slice(&record);
            if let Some(p) = progress.as_mut() {
                p((i + 1) as f64 / total as f64);
            }
        }
        let dir_offset = out.position() - base;
        let dir_size = u32::try_from(central.len()).map_err(|_| too_big())?;
        if dir_offset > u64::from(u32::MAX) {
            return Err(too_big());
        }
        out.write_all(&central)?;
        let mut end = Vec::with_capacity(22);
        end.extend(SIG_EOCD.to_le_bytes());
        end.extend([0u8; 4]);
        end.extend((total as u16).to_le_bytes());
        end.extend((total as u16).to_le_bytes());
        end.extend(dir_size.to_le_bytes());
        end.extend((dir_offset as u32).to_le_bytes());
        end.extend([0u8; 2]);
        out.write_all(&end)?;
        out.flush()?;
        Ok(())
    }
}

/// Writes one entry and returns its central-directory record.
fn write_entry(out: &mut dyn OutputStream, item: Item, offset: u64) -> Result<Vec<u8>, IoError> {
    let Item {
        content,
        level,
        name,
        time,
        mode,
    } = item;
    let offset32 = u32::try_from(offset).map_err(|_| too_big())?;
    let mut input: Box<dyn InputStream + Send> = match content {
        Content::File(f) => Box::new(FileInputStream::new(&f)?),
        Content::Stream(s) => s,
    };
    let (date, dos_time) = time_to_dos(time);
    let flags: u16 = 0x0008 | if name.is_ascii() { 0 } else { 0x0800 };
    let method: u16 = if level == 0 { 0 } else { 8 };
    let level = if level > 9 { DEFAULT_LEVEL } else { level };
    let name_len = u16::try_from(name.len()).map_err(|_| too_big())?;

    let mut header = Vec::with_capacity(30 + name.len());
    header.extend(SIG_LOCAL.to_le_bytes());
    header.extend(20u16.to_le_bytes());
    header.extend(flags.to_le_bytes());
    header.extend(method.to_le_bytes());
    header.extend(dos_time.to_le_bytes());
    header.extend(date.to_le_bytes());
    header.extend([0u8; 12]); // crc and sizes follow the data
    header.extend(name_len.to_le_bytes());
    header.extend([0u8; 2]);
    header.extend(name.as_bytes());
    out.write_all(&header)?;

    let mut crc = Crc::new();
    let mut uncompressed = 0u64;
    let mut counting = Counting { out, written: 0 };
    {
        let mut sink = if method == 8 {
            Sink::Deflate(DeflateEncoder::new(&mut counting, Compression::new(level)))
        } else {
            Sink::Stored(&mut counting)
        };
        let mut buf = [0u8; 16 * 1024];
        loop {
            let n = match input.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.into()),
            };
            crc.update(&buf[..n]);
            uncompressed += n as u64;
            if uncompressed > u64::from(u32::MAX) {
                return Err(too_big());
            }
            match &mut sink {
                Sink::Deflate(e) => e.write_all(&buf[..n])?,
                Sink::Stored(c) => c.write_all(&buf[..n])?,
            }
        }
        if let Sink::Deflate(e) = sink {
            e.finish()?;
        }
    }
    let compressed = u32::try_from(counting.written).map_err(|_| too_big())?;
    let (crc32, size) = (crc.sum(), uncompressed as u32);

    let mut descriptor = Vec::with_capacity(16);
    descriptor.extend(SIG_DESCRIPTOR.to_le_bytes());
    descriptor.extend(crc32.to_le_bytes());
    descriptor.extend(compressed.to_le_bytes());
    descriptor.extend(size.to_le_bytes());
    out.write_all(&descriptor)?;

    let mut rec = Vec::with_capacity(46 + name.len());
    rec.extend(SIG_CENTRAL.to_le_bytes());
    rec.extend(0x0314u16.to_le_bytes()); // made by Unix, version 2.0
    rec.extend(20u16.to_le_bytes());
    rec.extend(flags.to_le_bytes());
    rec.extend(method.to_le_bytes());
    rec.extend(dos_time.to_le_bytes());
    rec.extend(date.to_le_bytes());
    rec.extend(crc32.to_le_bytes());
    rec.extend(compressed.to_le_bytes());
    rec.extend(size.to_le_bytes());
    rec.extend(name_len.to_le_bytes());
    rec.extend([0u8; 8]); // extra, comment, disk, internal attributes
    rec.extend(((0o100_000 | mode.unwrap_or(0o644)) << 16).to_le_bytes());
    rec.extend(offset32.to_le_bytes());
    rec.extend(name.as_bytes());
    Ok(rec)
}
