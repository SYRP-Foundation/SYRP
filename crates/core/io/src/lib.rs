//! Syrp's stream layer (master plan §5.2, L2 Core): JUCE's `InputStream`, `OutputStream` and
//! `MemoryBlock`.
//!
//! - [`InputStream`] and [`OutputStream`]: positioned byte streams built on [`std::io::Read`]
//!   and [`std::io::Write`], with typed little- and big-endian readers and writers, compressed
//!   integers, NUL-terminated strings and text.
//! - [`StdInputStream`] and [`StdOutputStream`]: adapters that give any `Read + Seek` or
//!   `Write + Seek` value those traits.
//! - [`MemoryInputStream`] and [`MemoryOutputStream`]: streams over bytes in memory, borrowed
//!   or owned, growing or fixed-size.
//! - [`BufferedInputStream`] and [`SubregionStream`]: a read-ahead buffer over another stream,
//!   and a window onto part of one.
//! - [`InputSource`]: something that opens fresh input streams on demand.
//! - [`MemoryBlock`]: an owned, growable byte block.
//! - [`File`]: an absolute path and the operations on what it names, including standard folders
//!   ([`SpecialLocation`]). [`FileInputStream`] and [`FileOutputStream`] stream its contents.
//! - [`RangedDirectoryIterator`], [`FileFilter`] and [`FileSearchPath`]: finding files.
//! - [`TemporaryFile`]: a file deleted on drop, or moved over a target in one step.
//! - [`MemoryMappedFile`]: a file's bytes as a slice.
//! - [`GzipCompressorOutputStream`] and [`GzipDecompressorInputStream`]: zlib, gzip and raw
//!   deflate streams.
//! - [`ZipFile`], [`ZipEntry`] and [`ZipBuilder`]: reading, extracting and writing zip archives.
//! - [`IoError`]: the error type, with `SYRP-IO-*` codes, convertible to and from
//!   [`std::io::Error`].
//!
//! This is cold-path code: everything may allocate and none of it is real-time safe.
//!
//! ```
//! use syrp_io::{InputStream, OutputStream, StdInputStream, StdOutputStream};
//! let mut out = StdOutputStream::new(std::io::Cursor::new(Vec::new()))?;
//! out.write_f64_be(0.5)?;
//! out.write_compressed_int(-70000)?;
//! let mut inp = StdInputStream::new(std::io::Cursor::new(out.into_inner().into_inner()))?;
//! assert_eq!(inp.read_f64_be()?, 0.5);
//! assert_eq!(inp.read_compressed_int()?, -70000);
//! # Ok::<(), syrp_io::IoError>(())
//! ```

mod buffered;
mod directory;
mod error;
mod file;
mod file_filter;
mod file_stream;
mod gzip;
mod input;
mod locations;
mod mapped_file;
mod memory_block;
mod memory_stream;
mod output;
mod search_path;
mod source;
mod subregion;
mod temporary_file;
mod volume;
mod zip;
mod zip_builder;
mod zip_crc;
mod zip_extract;

pub use buffered::BufferedInputStream;
pub use directory::{DirectoryEntry, FileKinds, RangedDirectoryIterator};
pub use error::{IoError, IoErrorKind};
pub use file::File;
pub use file_filter::{FileFilter, WildcardFileFilter};
pub use file_stream::{FileInputSource, FileInputStream, FileOutputStream};
pub use gzip::{GzipCompressorOutputStream, GzipDecompressorInputStream, GzipFormat};
pub use input::{InputStream, StdInputStream};
pub use locations::SpecialLocation;
pub use mapped_file::{MapMode, MemoryMappedFile};
pub use memory_block::MemoryBlock;
pub use memory_stream::{MemoryInputStream, MemoryOutputStream};
pub use output::{DEFAULT_NEW_LINE, OutputStream, StdOutputStream};
pub use search_path::FileSearchPath;
pub use source::InputSource;
pub use subregion::SubregionStream;
pub use temporary_file::{TemporaryFile, TemporaryFileOptions};
pub use zip::{ZipEntry, ZipFile};
pub use zip_builder::ZipBuilder;
pub use zip_extract::{FollowSymlinks, OverwriteFiles};
