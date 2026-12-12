//! Positioned file streams.
use crate::{
    File, InputSource, InputStream, IoError, OutputStream, StdInputStream, StdOutputStream,
};
use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Read, Seek, SeekFrom, Write},
};

/// A seekable file reader.
/// ```no_run
/// let s = syrp_io::FileInputStream::new(&syrp_io::File::from_cwd_relative("data")?)?;
/// # Ok::<(), syrp_io::IoError>(())
/// ```
pub struct FileInputStream(StdInputStream<fs::File>, File);

impl FileInputStream {
    /// Opens a reader at byte zero. See [`FileInputStream`].
    pub fn new(file: &File) -> Result<Self, IoError> {
        let f = fs::File::open(file).map_err(|e| file.at(e))?;
        Ok(Self(StdInputStream::new(f)?, file.clone()))
    }
}
impl Read for FileInputStream {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.0.read(b).map_err(|e| self.1.at(e).into())
    }
}
impl InputStream for FileInputStream {
    fn position(&self) -> u64 {
        self.0.position()
    }
    fn total_length(&mut self) -> Option<u64> {
        self.0.total_length()
    }
    fn set_position(&mut self, p: u64) -> Result<(), IoError> {
        self.0.set_position(p).map_err(|e| self.1.at(e.into()))
    }
}

/// A writer initially positioned at the end. Seeking permits overwriting.
/// ```no_run
/// use syrp_io::{File, FileOutputStream, OutputStream};
/// let mut out = FileOutputStream::new(&File::from_cwd_relative("data")?)?;
/// out.set_position(0)?;
/// out.truncate()?;
/// # Ok::<(), syrp_io::IoError>(())
/// ```
pub struct FileOutputStream(StdOutputStream<fs::File>, File);
impl FileOutputStream {
    /// Opens or creates a file without truncating it. See [`FileOutputStream`].
    pub fn new(file: &File) -> Result<Self, IoError> {
        let mut f = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(file)
            .map_err(|e| file.at(e))?;
        f.seek(SeekFrom::End(0)).map_err(|e| file.at(e))?;
        Ok(Self(StdOutputStream::new(f)?, file.clone()))
    }
    /// Sets length to the current position. See [`FileOutputStream`].
    pub fn truncate(&mut self) -> Result<(), IoError> {
        self.0
            .get_ref()
            .set_len(self.position())
            .map_err(|e| self.1.at(e))
    }
}
impl Write for FileOutputStream {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.write(b).map_err(|e| self.1.at(e).into())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush().map_err(|e| self.1.at(e).into())
    }
}
impl OutputStream for FileOutputStream {
    fn position(&self) -> u64 {
        self.0.position()
    }
    fn set_position(&mut self, p: u64) -> Result<(), IoError> {
        self.0.set_position(p).map_err(|e| self.1.at(e.into()))
    }
    fn new_line(&self) -> &str {
        self.0.new_line()
    }
    fn set_new_line(&mut self, s: &str) {
        self.0.set_new_line(s)
    }
}

/// Opens independent readers for a file and its neighbours.
/// ```
/// let source = syrp_io::FileInputSource::new(syrp_io::File::from_cwd_relative("data")?);
/// # Ok::<(), syrp_io::IoError>(())
/// ```
pub struct FileInputSource(File);
impl FileInputSource {
    /// Creates a source without opening the file. See [`FileInputSource`].
    pub fn new(file: File) -> Self {
        Self(file)
    }
}
impl InputSource for FileInputSource {
    fn create_input_stream(&self) -> Result<Box<dyn InputStream + Send>, IoError> {
        Ok(Box::new(FileInputStream::new(&self.0)?))
    }
    fn create_input_stream_for(&self, path: &str) -> Result<Box<dyn InputStream + Send>, IoError> {
        Ok(Box::new(FileInputStream::new(&self.0.sibling_file(path))?))
    }
    fn hash_code(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.0.as_ref().hash(&mut h);
        h.finish()
    }
}
