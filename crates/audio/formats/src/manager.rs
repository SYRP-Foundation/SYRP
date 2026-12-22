// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! [`AudioFormatManager`].

use std::ffi::OsStr;
use std::fmt;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use syrp_format_api::{AudioFormat, AudioReader, FormatError, ReadSeek};

use crate::FormatsError;

/// How many bytes of a stream [`AudioFormatManager`] shows to
/// [`AudioFormat::can_read`]. The size is Syrp's choice: the contract asks for at least 64, and
/// 4 KiB lets formats without a magic number check more than one of their frames.
///
/// ```
/// assert!(syrp_formats::HEADER_PREFIX >= 64);
/// ```
pub const HEADER_PREFIX: usize = 4096;

/// The audio formats an app knows, and the way to open a file without knowing its format.
///
/// A new manager is empty: call [`register_basic_formats`](Self::register_basic_formats),
/// [`register_format`](Self::register_format) or both.
///
/// # How a file is opened
/// The manager reads the first [`HEADER_PREFIX`] bytes and asks formats whether they recognise
/// them, starting with those that list the file's extension, then the rest in the order they
/// were registered. The first format that recognises the content and opens it wins, so a file
/// with a wrong or missing extension still opens. The stream is rewound before each attempt.
///
/// - Content that no format recognises gives `Ok(None)`.
/// - Content that some format recognised but none could open is
///   [`FormatsError::Unreadable`], with the first such format's reason (Syrp's choice).
/// - An I/O failure ends the search with [`FormatsError::Stream`].
///
/// ```
/// use std::path::Path;
/// use syrp_format_api::AudioReader;
/// use syrp_formats::{AudioFormatManager, FormatsError};
/// fn open(path: &Path) -> Result<Option<Box<dyn AudioReader>>, FormatsError> {
///     let mut formats = AudioFormatManager::new();
///     formats.register_basic_formats();
///     formats.create_reader_for_path(path)
/// }
/// ```
#[derive(Default)]
pub struct AudioFormatManager {
    formats: Vec<Box<dyn AudioFormat>>,
    default: Option<usize>,
}

impl fmt::Debug for AudioFormatManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.formats.iter().map(|x| x.name()).collect();
        f.debug_struct("AudioFormatManager")
            .field("formats", &names)
            .field("default", &self.default_format().map(AudioFormat::name))
            .finish()
    }
}

impl AudioFormatManager {
    /// A manager that knows no formats.
    ///
    /// ```
    /// assert!(syrp_formats::AudioFormatManager::new().formats().is_empty());
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `format` to the end of the list, and makes it the default format if `make_default`.
    ///
    /// A format with the same [`name`](AudioFormat::name) as a registered one takes that one's
    /// place in the list, and its role as the default if it had it; the old one is returned
    /// (Syrp's choice). An app can so swap a built-in codec for its own.
    ///
    /// ```
    /// # #[cfg(feature = "wav")] {
    /// use syrp_format_wav::WavAudioFormat;
    /// let mut formats = syrp_formats::AudioFormatManager::new();
    /// assert!(formats.register_format(Box::new(WavAudioFormat::new()), true).is_none());
    /// assert!(formats.register_format(Box::new(WavAudioFormat::new()), false).is_some());
    /// assert_eq!(formats.formats().len(), 1);
    /// # }
    /// ```
    #[doc(alias = "registerFormat")]
    pub fn register_format(
        &mut self,
        format: Box<dyn AudioFormat>,
        make_default: bool,
    ) -> Option<Box<dyn AudioFormat>> {
        let place = self.formats.iter().position(|f| f.name() == format.name());
        let (index, old) = match place {
            Some(i) => (i, Some(std::mem::replace(&mut self.formats[i], format))),
            None => {
                self.formats.push(format);
                (self.formats.len() - 1, None)
            }
        };
        if make_default {
            self.default = Some(index);
        }
        old
    }

    /// Registers WAV, AIFF and FLAC, each when the crate feature `wav`, `aiff` or `flac` is on
    /// (all are by default), and makes WAV the default format.
    ///
    /// Other codecs are separate crates; add them with
    /// [`register_format`](Self::register_format).
    ///
    /// ```
    /// let mut formats = syrp_formats::AudioFormatManager::new();
    /// formats.register_basic_formats();
    /// # #[cfg(all(feature = "wav", feature = "aiff", feature = "flac"))]
    /// assert_eq!(formats.formats().len(), 3);
    /// ```
    #[doc(alias = "registerBasicFormats")]
    pub fn register_basic_formats(&mut self) {
        #[cfg(feature = "wav")]
        self.register_format(Box::new(syrp_format_wav::WavAudioFormat::new()), true);
        #[cfg(feature = "aiff")]
        self.register_format(Box::new(syrp_format_aiff::AiffAudioFormat::new()), false);
        #[cfg(feature = "flac")]
        self.register_format(Box::new(syrp_format_flac::FlacAudioFormat::new()), false);
    }

    /// Forgets every format.
    ///
    /// ```
    /// let mut formats = syrp_formats::AudioFormatManager::new();
    /// formats.register_basic_formats();
    /// formats.clear_formats();
    /// assert!(formats.default_format().is_none());
    /// ```
    #[doc(alias = "clearFormats")]
    pub fn clear_formats(&mut self) {
        self.formats.clear();
        self.default = None;
    }

    /// The registered formats, in order.
    ///
    /// ```
    /// let mut formats = syrp_formats::AudioFormatManager::new();
    /// formats.register_basic_formats();
    /// let names: Vec<&str> = formats.formats().iter().map(|f| f.name()).collect();
    /// # #[cfg(feature = "aiff")]
    /// assert!(names.contains(&"AIFF file"));
    /// ```
    #[doc(alias("getKnownFormat", "getNumKnownFormats"))]
    #[must_use]
    pub fn formats(&self) -> &[Box<dyn AudioFormat>] {
        &self.formats
    }

    /// The format registered as the default, or the first one if none was; `None` when the
    /// manager is empty. Meant for picking a format to write.
    ///
    /// ```
    /// assert!(syrp_formats::AudioFormatManager::new().default_format().is_none());
    /// ```
    #[doc(alias = "getDefaultFormat")]
    #[must_use]
    pub fn default_format(&self) -> Option<&dyn AudioFormat> {
        self.formats
            .get(self.default.unwrap_or(0))
            .map(|f| f.as_ref())
    }

    /// The first format that lists `extension`, ignoring ASCII case. The extension may start
    /// with a dot.
    ///
    /// ```
    /// let mut formats = syrp_formats::AudioFormatManager::new();
    /// formats.register_basic_formats();
    /// # #[cfg(feature = "wav")]
    /// assert!(formats.find_format_for_extension(".WAV").is_some());
    /// assert!(formats.find_format_for_extension("txt").is_none());
    /// ```
    #[doc(alias = "findFormatForFileExtension")]
    #[must_use]
    pub fn find_format_for_extension(&self, extension: &str) -> Option<&dyn AudioFormat> {
        self.formats
            .iter()
            .map(|f| f.as_ref())
            .find(|f| lists_extension(*f, extension))
    }

    /// Wildcards for every extension of every format, for a file chooser: `"*.wav;*.aiff"`.
    /// An extension that several formats list appears once.
    ///
    /// ```
    /// let mut formats = syrp_formats::AudioFormatManager::new();
    /// assert_eq!(formats.wildcard_for_all_formats(), "");
    /// formats.register_basic_formats();
    /// # #[cfg(all(feature = "wav", feature = "aiff", feature = "flac"))]
    /// assert_eq!(formats.wildcard_for_all_formats(), "*.wav;*.bwf;*.aiff;*.aif;*.aifc;*.flac");
    /// ```
    #[doc(alias = "getWildcardForAllFormats")]
    #[must_use]
    pub fn wildcard_for_all_formats(&self) -> String {
        let mut wildcards: Vec<String> = Vec::new();
        for extension in self.formats.iter().flat_map(|f| f.file_extensions()) {
            let wildcard = format!("*.{extension}");
            if !wildcards.contains(&wildcard) {
                wildcards.push(wildcard);
            }
        }
        wildcards.join(";")
    }

    /// Opens the audio file at `path` with whichever format recognises its content; see
    /// [the type's documentation](Self#how-a-file-is-opened).
    ///
    /// ```
    /// use syrp_formats::{AudioFormatManager, FormatsError};
    /// let formats = AudioFormatManager::new();
    /// let result = formats.create_reader_for_path("missing.wav".as_ref());
    /// assert!(matches!(result, Err(FormatsError::OpenFile { .. })));
    /// ```
    #[doc(alias = "createReaderFor")]
    pub fn create_reader_for_path(
        &self,
        path: &Path,
    ) -> Result<Option<Box<dyn AudioReader>>, FormatsError> {
        let file = File::open(path).map_err(|source| FormatsError::OpenFile {
            path: path.to_owned(),
            source,
        })?;
        let extension = path.extension().and_then(OsStr::to_str);
        self.open(Box::new(BufReader::new(file)), extension)
    }

    /// Opens `stream` with whichever format recognises its content; see
    /// [the type's documentation](Self#how-a-file-is-opened). The audio file must start at the
    /// stream's byte 0; where the stream is positioned does not matter.
    ///
    /// ```
    /// use std::io::Cursor;
    /// use syrp_formats::{AudioFormatManager, FormatsError};
    /// let formats = AudioFormatManager::new();
    /// assert!(formats.create_reader_for_stream(Box::new(Cursor::new([0_u8; 9])))?.is_none());
    /// # Ok::<(), FormatsError>(())
    /// ```
    #[doc(alias = "createReaderFor")]
    pub fn create_reader_for_stream(
        &self,
        stream: Box<dyn ReadSeek>,
    ) -> Result<Option<Box<dyn AudioReader>>, FormatsError> {
        self.open(stream, None)
    }

    fn open(
        &self,
        mut stream: Box<dyn ReadSeek>,
        extension: Option<&str>,
    ) -> Result<Option<Box<dyn AudioReader>>, FormatsError> {
        stream.rewind().map_err(FormatsError::Stream)?;
        let mut header = Vec::with_capacity(HEADER_PREFIX);
        stream
            .by_ref()
            .take(HEADER_PREFIX as u64)
            .read_to_end(&mut header)
            .map_err(FormatsError::Stream)?;

        let listed = |f: &&dyn AudioFormat| extension.is_some_and(|e| lists_extension(*f, e));
        let all = || self.formats.iter().map(|f| f.as_ref());
        let candidates = all().filter(listed).chain(all().filter(|f| !listed(f)));

        let mut refused = None;
        for format in candidates.filter(|f| f.can_read(&header)) {
            stream.rewind().map_err(FormatsError::Stream)?;
            let (loan, back) = Loan::new(stream);
            let error = match format.create_reader(Box::new(loan)) {
                Ok(reader) => return Ok(Some(reader)),
                Err(FormatError::Io(e)) if e.kind() != io::ErrorKind::UnexpectedEof => {
                    return Err(FormatsError::Stream(e));
                }
                Err(e) => e,
            };
            refused.get_or_insert_with(|| FormatsError::Unreadable {
                format: format.name().to_owned(),
                source: error,
            });
            // The failed attempt dropped its loan, which put the stream back. A format that
            // kept it (none should) ends the search.
            let returned = back.lock().unwrap_or_else(PoisonError::into_inner).take();
            match returned {
                Some(s) => stream = s,
                None => break,
            }
        }
        refused.map_or(Ok(None), Err)
    }
}

fn lists_extension(format: &dyn AudioFormat, extension: &str) -> bool {
    let bare = extension.strip_prefix('.').unwrap_or(extension);
    format
        .file_extensions()
        .iter()
        .any(|e| e.eq_ignore_ascii_case(bare))
}

/// Where a dropped [`Loan`] leaves its stream.
type Return = Mutex<Option<Box<dyn ReadSeek>>>;

/// The stream while a format tries it. `create_reader` takes the stream by value, so a failed
/// attempt would lose it; dropping a loan hands it back instead. Once the manager has gone, a
/// loan is an ordinary owned stream, with no lock on the way to a read.
struct Loan {
    stream: Option<Box<dyn ReadSeek>>,
    back: Weak<Return>,
}

impl Loan {
    fn new(stream: Box<dyn ReadSeek>) -> (Self, Arc<Return>) {
        let back = Arc::new(Mutex::new(None));
        let loan = Self {
            stream: Some(stream),
            back: Arc::downgrade(&back),
        };
        (loan, back)
    }

    fn stream(&mut self) -> io::Result<&mut Box<dyn ReadSeek>> {
        self.stream
            .as_mut()
            .ok_or_else(|| io::Error::other("the stream was handed back"))
    }
}

impl Drop for Loan {
    fn drop(&mut self) {
        if let Some(back) = self.back.upgrade() {
            *back.lock().unwrap_or_else(PoisonError::into_inner) = self.stream.take();
        }
    }
}

impl Read for Loan {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.stream()?.read(buf)
    }

    fn read_exact(&mut self, buf: &mut [u8]) -> io::Result<()> {
        self.stream()?.read_exact(buf)
    }
}

impl Seek for Loan {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.stream()?.seek(pos)
    }

    fn seek_relative(&mut self, offset: i64) -> io::Result<()> {
        self.stream()?.seek_relative(offset)
    }

    fn stream_position(&mut self) -> io::Result<u64> {
        self.stream()?.stream_position()
    }
}
