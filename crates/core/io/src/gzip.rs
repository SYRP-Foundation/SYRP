//! Deflate-family compression: [`GzipCompressorOutputStream`] and [`GzipDecompressorInputStream`].

use std::io::{self, Read, Write};

use flate2::Compression;
use flate2::read::{DeflateDecoder, MultiGzDecoder, ZlibDecoder};
use flate2::write::{DeflateEncoder, GzEncoder, ZlibEncoder};

use crate::{InputStream, IoError, IoErrorKind, OutputStream};

/// Which container the deflate data is wrapped in.
///
/// ```
/// use syrp_io::GzipFormat;
/// assert_eq!(GzipFormat::default(), GzipFormat::Zlib);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
#[doc(alias = "windowBits")]
pub enum GzipFormat {
    /// The zlib container (RFC 1950): a two-byte header and an Adler-32 trailer. This is the
    /// default, as in JUCE.
    #[default]
    Zlib,
    /// The gzip container (RFC 1952): a header and a CRC-32 and length trailer.
    Gzip,
    /// Raw deflate data (RFC 1951) with no header or trailer.
    Deflate,
}

const SCRATCH: usize = 8192;

fn level(level: Option<u32>) -> Compression {
    match level {
        Some(l @ 0..=9) => Compression::new(l),
        _ => Compression::default(),
    }
}

enum Encoder<W: Write> {
    Zlib(ZlibEncoder<W>),
    Gzip(GzEncoder<W>),
    Deflate(DeflateEncoder<W>),
}

impl<W: Write> Encoder<W> {
    fn finish(self) -> io::Result<W> {
        match self {
            Self::Zlib(e) => e.finish(),
            Self::Gzip(e) => e.finish(),
            Self::Deflate(e) => e.finish(),
        }
    }
}

impl<W: Write> Write for Encoder<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Zlib(e) => e.write(buf),
            Self::Gzip(e) => e.write(buf),
            Self::Deflate(e) => e.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Zlib(e) => e.flush(),
            Self::Gzip(e) => e.flush(),
            Self::Deflate(e) => e.flush(),
        }
    }
}

/// A stream that compresses what is written to it into another [`OutputStream`]: JUCE's
/// `GZIPCompressorOutputStream`.
///
/// The compression level is 0 (stored) to 9 (smallest), or `None` for the library default; any
/// other number also means the default, as in JUCE. The format is zlib unless chosen.
///
/// Call [`finish`](Self::finish) when done: it writes the trailer and gives the inner stream
/// back. Dropping an unfinished stream finishes it too but ignores any error, so prefer
/// `finish()`.
///
/// [`flush`](std::io::Write::flush) writes a sync flush point, so everything written so far can
/// be decoded, and the stream stays usable. This differs from JUCE, where `flush()` closes the
/// data (Syrp's choice, per the work package). [`position`](OutputStream::position) counts
/// uncompressed bytes written; [`set_position`](OutputStream::set_position) only accepts the
/// current position, because compressed data cannot be rewritten.
///
/// ```
/// use std::io::Write;
/// use syrp_io::{
///     GzipCompressorOutputStream, GzipDecompressorInputStream, GzipFormat, InputStream,
///     MemoryInputStream, MemoryOutputStream,
/// };
/// let mut out = GzipCompressorOutputStream::with_options(
///     MemoryOutputStream::new(),
///     Some(9),
///     GzipFormat::Gzip,
/// );
/// out.write_all(b"hello hello hello hello")?;
/// let packed = out.finish()?.into_memory_block();
///
/// let mut input = GzipDecompressorInputStream::new(
///     MemoryInputStream::new(&packed),
///     GzipFormat::Gzip,
/// );
/// assert_eq!(input.read_entire_stream_as_string()?, "hello hello hello hello");
/// # Ok::<(), syrp_io::IoError>(())
/// ```
#[doc(alias = "juce::GZIPCompressorOutputStream")]
pub struct GzipCompressorOutputStream<W: OutputStream> {
    encoder: Option<Encoder<W>>,
    written: u64,
    new_line: String,
}

impl<W: OutputStream> GzipCompressorOutputStream<W> {
    /// Compresses into `dest` with zlib framing at the default level.
    ///
    /// ```
    /// use syrp_io::{GzipCompressorOutputStream, MemoryOutputStream};
    /// let out = GzipCompressorOutputStream::new(MemoryOutputStream::new());
    /// assert_eq!(out.position(), 0);
    /// # use syrp_io::OutputStream;
    /// ```
    pub fn new(dest: W) -> Self {
        Self::with_options(dest, None, GzipFormat::Zlib)
    }

    /// Compresses into `dest` with the given level (`Some(0..=9)`, else the default) and format.
    ///
    /// ```
    /// use syrp_io::{GzipCompressorOutputStream, GzipFormat, MemoryOutputStream};
    /// let _ = GzipCompressorOutputStream::with_options(
    ///     MemoryOutputStream::new(),
    ///     Some(1),
    ///     GzipFormat::Deflate,
    /// );
    /// ```
    pub fn with_options(dest: W, compression_level: Option<u32>, format: GzipFormat) -> Self {
        let lvl = level(compression_level);
        let encoder = match format {
            GzipFormat::Zlib => Encoder::Zlib(ZlibEncoder::new(dest, lvl)),
            GzipFormat::Gzip => Encoder::Gzip(GzEncoder::new(dest, lvl)),
            GzipFormat::Deflate => Encoder::Deflate(DeflateEncoder::new(dest, lvl)),
        };
        Self {
            encoder: Some(encoder),
            written: 0,
            new_line: crate::DEFAULT_NEW_LINE.to_owned(),
        }
    }

    /// Writes the end of the compressed data (and the trailer, for zlib and gzip) and returns
    /// the inner stream.
    ///
    /// ```
    /// use std::io::Write;
    /// use syrp_io::{GzipCompressorOutputStream, MemoryOutputStream};
    /// let mut out = GzipCompressorOutputStream::new(MemoryOutputStream::new());
    /// out.write_all(b"abc")?;
    /// let inner = out.finish()?;
    /// assert!(!inner.is_empty());
    /// # Ok::<(), syrp_io::IoError>(())
    /// ```
    pub fn finish(mut self) -> Result<W, IoError> {
        match self.encoder.take() {
            Some(e) => Ok(e.finish()?),
            None => Err(IoError::new(IoErrorKind::Io)),
        }
    }

    fn encoder(&mut self) -> io::Result<&mut Encoder<W>> {
        self.encoder
            .as_mut()
            .ok_or_else(|| io::Error::other("the compressor has been finished"))
    }
}

impl<W: OutputStream> Write for GzipCompressorOutputStream<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.encoder()?.write(buf)?;
        self.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.encoder()?.flush()
    }
}

impl<W: OutputStream> OutputStream for GzipCompressorOutputStream<W> {
    fn position(&self) -> u64 {
        self.written
    }

    fn set_position(&mut self, position: u64) -> Result<(), IoError> {
        if position == self.written {
            Ok(())
        } else {
            Err(IoError::unsupported(io::Error::new(
                io::ErrorKind::Unsupported,
                "compressed output cannot seek",
            )))
        }
    }

    fn new_line(&self) -> &str {
        &self.new_line
    }

    fn set_new_line(&mut self, new_line: &str) {
        new_line.clone_into(&mut self.new_line);
    }
}

/// Feeds the first bytes (read while detecting the format) before the rest of the source.
struct Source<R: InputStream> {
    prefix: [u8; 2],
    prefix_len: usize,
    prefix_pos: usize,
    inner: R,
}

impl<R: InputStream> Read for Source<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.prefix_pos < self.prefix_len {
            let n = buf.len().min(self.prefix_len - self.prefix_pos);
            buf[..n].copy_from_slice(&self.prefix[self.prefix_pos..self.prefix_pos + n]);
            self.prefix_pos += n;
            return Ok(n);
        }
        self.inner.read(buf)
    }
}

enum Decoder<R: InputStream> {
    Zlib(ZlibDecoder<Source<R>>),
    Gzip(MultiGzDecoder<Source<R>>),
    Deflate(DeflateDecoder<Source<R>>),
}

impl<R: InputStream> Decoder<R> {
    fn new(format: GzipFormat, source: Source<R>) -> Self {
        match format {
            GzipFormat::Zlib => Self::Zlib(ZlibDecoder::new(source)),
            GzipFormat::Gzip => Self::Gzip(MultiGzDecoder::new(source)),
            GzipFormat::Deflate => Self::Deflate(DeflateDecoder::new(source)),
        }
    }

    fn source_mut(&mut self) -> &mut Source<R> {
        match self {
            Self::Zlib(d) => d.get_mut(),
            Self::Gzip(d) => d.get_mut(),
            Self::Deflate(d) => d.get_mut(),
        }
    }

    fn into_source(self) -> Source<R> {
        match self {
            Self::Zlib(d) => d.into_inner(),
            Self::Gzip(d) => d.into_inner(),
            Self::Deflate(d) => d.into_inner(),
        }
    }
}

impl<R: InputStream> Read for Decoder<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Zlib(d) => d.read(buf),
            Self::Gzip(d) => d.read(buf),
            Self::Deflate(d) => d.read(buf),
        }
    }
}

/// A stream that decompresses zlib, gzip or raw deflate data read from another
/// [`InputStream`]: JUCE's `GZIPDecompressorInputStream`.
///
/// Corrupt or truncated data is [`IoErrorKind::InvalidData`] (`SYRP-IO-0004`) and never
/// panics; a failure of the source stream keeps its own error. [`total_length`] is the size
/// given to [`with_uncompressed_length`](Self::with_uncompressed_length), otherwise `None`.
///
/// [`set_position`] forward decodes and discards, stopping at the end of the data (Syrp clips
/// there, like the memory streams). Moving backward restarts decoding from where the source
/// was when this stream was created, which needs a source that can seek; otherwise it fails
/// with the source's error and the stream is unchanged. A gzip stream holding several members
/// in a row reads as their concatenation, as `gzip -d` does.
///
/// [`total_length`]: InputStream::total_length
/// [`set_position`]: InputStream::set_position
///
/// ```
/// use syrp_io::{GzipDecompressorInputStream, InputStream, MemoryInputStream};
/// // zlib stream of the bytes "abc"
/// let data = [0x78, 0x9c, 0x4b, 0x4c, 0x4a, 0x06, 0x00, 0x02, 0x4d, 0x01, 0x27];
/// let mut input = GzipDecompressorInputStream::auto_detect(MemoryInputStream::new(&data))?;
/// assert_eq!(input.read_entire_stream_as_string()?, "abc");
/// # Ok::<(), syrp_io::IoError>(())
/// ```
#[doc(alias = "juce::GZIPDecompressorInputStream")]
pub struct GzipDecompressorInputStream<R: InputStream> {
    decoder: Option<Decoder<R>>,
    format: GzipFormat,
    start: u64,
    position: u64,
    length: Option<u64>,
    finished: bool,
}

fn map_decode_error(err: io::Error) -> io::Error {
    // Errors from the source are wrapped `IoError`s and pass through; anything else came from
    // the decoder itself and means the data is bad.
    if err.get_ref().is_some_and(|inner| inner.is::<IoError>()) {
        return err;
    }
    match err.kind() {
        io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof | io::ErrorKind::InvalidInput => {
            IoError::invalid_data(err).into()
        }
        _ => err,
    }
}

impl<R: InputStream> GzipDecompressorInputStream<R> {
    /// Decompresses `source`, which holds data in `format`, from its current position.
    ///
    /// ```
    /// use syrp_io::{GzipDecompressorInputStream, GzipFormat, MemoryInputStream};
    /// let _ = GzipDecompressorInputStream::new(MemoryInputStream::new(&[]), GzipFormat::Zlib);
    /// ```
    pub fn new(source: R, format: GzipFormat) -> Self {
        let start = source.position();
        Self::build(
            Source {
                prefix: [0; 2],
                prefix_len: 0,
                prefix_pos: 0,
                inner: source,
            },
            format,
            start,
        )
    }

    /// Decompresses `source`, working out from its first two bytes whether it holds gzip or
    /// zlib data. Raw deflate has no header and cannot be detected; use
    /// [`new`](Self::new) with [`GzipFormat::Deflate`] for it.
    ///
    /// Fails with [`IoErrorKind::InvalidData`] when the header is neither (or the source has
    /// fewer than two bytes).
    ///
    /// ```
    /// use syrp_io::{GzipDecompressorInputStream, MemoryInputStream};
    /// assert!(GzipDecompressorInputStream::auto_detect(MemoryInputStream::new(b"plain")).is_err());
    /// ```
    pub fn auto_detect(mut source: R) -> Result<Self, IoError> {
        let start = source.position();
        let mut prefix = [0u8; 2];
        let mut got = 0;
        while got < 2 {
            match source.read(&mut prefix[got..]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.into()),
            }
        }
        let format = match prefix {
            [0x1f, 0x8b] if got == 2 => GzipFormat::Gzip,
            [cmf, flg]
                if got == 2
                    && cmf & 0x0f == 8
                    && cmf >> 4 <= 7
                    && (u16::from(cmf) << 8 | u16::from(flg)) % 31 == 0 =>
            {
                GzipFormat::Zlib
            }
            _ => {
                return Err(IoError::invalid_data(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "the data starts with neither a gzip nor a zlib header",
                )));
            }
        };
        Ok(Self::build(
            Source {
                prefix,
                prefix_len: got,
                prefix_pos: 0,
                inner: source,
            },
            format,
            start,
        ))
    }

    fn build(source: Source<R>, format: GzipFormat, start: u64) -> Self {
        Self {
            decoder: Some(Decoder::new(format, source)),
            format,
            start,
            position: 0,
            length: None,
            finished: false,
        }
    }

    /// Declares the uncompressed size, which [`total_length`](InputStream::total_length) then
    /// reports. The stream does not check it against the data.
    ///
    /// ```
    /// use syrp_io::{GzipDecompressorInputStream, GzipFormat, InputStream, MemoryInputStream};
    /// let mut s = GzipDecompressorInputStream::new(MemoryInputStream::new(&[]), GzipFormat::Zlib)
    ///     .with_uncompressed_length(42);
    /// assert_eq!(s.total_length(), Some(42));
    /// ```
    #[must_use]
    pub fn with_uncompressed_length(mut self, length: u64) -> Self {
        self.length = Some(length);
        self
    }

    /// The format being decoded (the detected one after [`auto_detect`](Self::auto_detect)).
    ///
    /// ```
    /// use syrp_io::{GzipDecompressorInputStream, GzipFormat, MemoryInputStream};
    /// let s = GzipDecompressorInputStream::new(MemoryInputStream::new(&[]), GzipFormat::Gzip);
    /// assert_eq!(s.format(), GzipFormat::Gzip);
    /// ```
    pub fn format(&self) -> GzipFormat {
        self.format
    }

    /// Gives the source stream back, left wherever decoding stopped reading it. The decoder
    /// reads ahead, so the source can be positioned past the end of the compressed data.
    ///
    /// ```
    /// use syrp_io::{GzipDecompressorInputStream, GzipFormat, MemoryInputStream};
    /// let s = GzipDecompressorInputStream::new(MemoryInputStream::new(&[1]), GzipFormat::Zlib);
    /// let _source = s.into_inner();
    /// ```
    pub fn into_inner(self) -> R {
        self.decoder
            .expect("the decoder is only absent inside restart")
            .into_source()
            .inner
    }

    fn decoder(&mut self) -> &mut Decoder<R> {
        self.decoder
            .as_mut()
            .expect("the decoder is only absent inside restart")
    }

    fn restart(&mut self) -> Result<(), IoError> {
        let start = self.start;
        self.decoder().source_mut().inner.set_position(start)?;
        let mut source = self
            .decoder
            .take()
            .expect("the decoder is only absent inside restart")
            .into_source();
        // The source is back at the start, so the header bytes come from it again.
        source.prefix_len = 0;
        source.prefix_pos = 0;
        self.decoder = Some(Decoder::new(self.format, source));
        self.position = 0;
        self.finished = false;
        Ok(())
    }
}

impl<R: InputStream> Read for GzipDecompressorInputStream<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let n = self.decoder().read(buf).map_err(map_decode_error)?;
        if n == 0 {
            self.finished = true;
        }
        self.position += n as u64;
        Ok(n)
    }
}

impl<R: InputStream> InputStream for GzipDecompressorInputStream<R> {
    fn total_length(&mut self) -> Option<u64> {
        self.length
    }

    fn position(&self) -> u64 {
        self.position
    }

    fn set_position(&mut self, position: u64) -> Result<(), IoError> {
        if position < self.position {
            self.restart()?;
        }
        let mut scratch = [0u8; SCRATCH];
        while self.position < position {
            let want =
                usize::try_from(position - self.position).map_or(SCRATCH, |left| left.min(SCRATCH));
            if self.read(&mut scratch[..want])? == 0 {
                break;
            }
        }
        Ok(())
    }

    fn is_exhausted(&mut self) -> bool {
        self.finished || self.length.is_some_and(|len| self.position >= len)
    }
}
