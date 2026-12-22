//! Syrp's three layouts of a settings file, tabled in the
//! [`PropertiesFile`](crate::PropertiesFile) documentation. JUCE's are in `juce_properties.rs`.

use std::io::{Read, Write};

use syrp_io::{
    GzipCompressorOutputStream, GzipDecompressorInputStream, GzipFormat, IoError,
    MemoryInputStream, MemoryOutputStream,
};
use syrp_var::{TextFormat, XmlDocument};

use crate::binary::{Reader, put_blob, put_count, reserved};
#[cfg(feature = "juce-compat")]
use crate::juce_properties;
use crate::persist::ReadLimits;
use crate::property_set::{Pairs, check_keys, pairs_from_xml, pairs_to_xml};
use crate::{StateError, StateErrorKind, StorageFormat, StreamError};

const MAGIC: [u8; 8] = *b"SyrpProp";
const VERSION: u16 = 1;
const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];
const ROOT_TAG: &str = "properties";

pub(crate) const INVALID: StateError = StateError::new(StateErrorKind::InvalidProperties);

/// The longest file that is read, before and after decompression.
pub(crate) const MAX_BYTES: usize = ReadLimits::new().max_bytes();

pub(crate) fn too_long(len: usize) -> Result<(), StateError> {
    if len > MAX_BYTES {
        return Err(StateError::new(StateErrorKind::ReadLimitExceeded));
    }
    Ok(())
}

pub(crate) fn encode(pairs: &Pairs, format: StorageFormat) -> Result<Vec<u8>, StreamError> {
    // What could not be read back is not written, so a save cannot lose the last good file.
    match format {
        StorageFormat::Xml => {
            let xml = pairs_to_xml(pairs, ROOT_TAG)?;
            let text = xml.to_string(&TextFormat::new());
            too_long(text.len())?;
            Ok(text.into_bytes())
        }
        StorageFormat::Binary => {
            let bytes = encode_binary(pairs);
            too_long(bytes.len())?;
            Ok(bytes)
        }
        StorageFormat::CompressedBinary => {
            let bytes = encode_binary(pairs);
            too_long(bytes.len())?;
            let out = MemoryOutputStream::new();
            let mut gzip = GzipCompressorOutputStream::with_options(out, None, GzipFormat::Gzip);
            gzip.write_all(&bytes).map_err(IoError::from)?;
            Ok(gzip.finish()?.data().to_vec())
        }
        #[cfg(feature = "juce-compat")]
        StorageFormat::JuceXml => {
            let bytes = juce_properties::encode_xml(pairs)?;
            too_long(bytes.len())?;
            Ok(bytes)
        }
        #[cfg(feature = "juce-compat")]
        StorageFormat::JuceBinary => Ok(juce_properties::encode_binary(pairs)?),
        #[cfg(feature = "juce-compat")]
        StorageFormat::JuceCompressedBinary => juce_properties::encode_compressed(pairs),
    }
}

fn encode_binary(pairs: &Pairs) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    put_count(&mut out, pairs.len());
    for (key, value) in pairs {
        put_blob(&mut out, key.as_bytes());
        put_blob(&mut out, value.as_bytes());
    }
    out
}

/// Reads any of the layouts, told apart by their first bytes. The keys are not empty and differ.
pub(crate) fn decode(bytes: &[u8]) -> Result<Pairs, StateError> {
    too_long(bytes.len())?;
    #[cfg(feature = "juce-compat")]
    if let Some(pairs) = juce_properties::decode_binary(bytes) {
        return pairs;
    }
    let pairs = if bytes.starts_with(&GZIP_MAGIC) {
        let source = MemoryInputStream::new(bytes);
        let gzip = GzipDecompressorInputStream::new(source, GzipFormat::Gzip);
        let mut plain = Vec::new();
        gzip.take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut plain)
            .map_err(|_| INVALID)?;
        too_long(plain.len())?;
        decode_binary(&plain)?
    } else if bytes.starts_with(&MAGIC) {
        decode_binary(bytes)?
    } else {
        let xml = XmlDocument::parse_bytes(bytes);
        // JUCE's layout may hold nested XML with names that only JUCE allows. Syrp's own layout
        // stays strict.
        #[cfg(feature = "juce-compat")]
        if let Some(pairs) = match &xml {
            Ok(xml) => juce_properties::decode_xml(xml),
            Err(_) => juce_properties::parse_bytes(bytes)
                .ok()
                .and_then(|xml| juce_properties::decode_xml(&xml)),
        } {
            return Ok(pairs);
        }
        let xml = xml.map_err(|_| INVALID)?;
        if !xml.has_tag_name(ROOT_TAG) {
            return Err(INVALID);
        }
        pairs_from_xml(&xml)?
    };
    check_keys(&pairs)?;
    Ok(pairs)
}

fn decode_binary(bytes: &[u8]) -> Result<Pairs, StateError> {
    let rest = bytes.strip_prefix(&MAGIC).ok_or(INVALID)?;
    read_pairs(rest).map_err(|e| match e.kind() {
        // The reader is shared with the state tree format, which has its own code.
        StateErrorKind::InvalidBinary => INVALID,
        _ => e,
    })
}

fn read_pairs(bytes: &[u8]) -> Result<Pairs, StateError> {
    let mut reader = Reader::bare(bytes, ReadLimits::new())?;
    if u16::from_le_bytes(reader.array()?) != VERSION {
        return Err(StateError::new(StateErrorKind::UnsupportedBinaryVersion));
    }
    let count = reader.value_count(2)?;
    let mut pairs = reserved(count)?;
    for _ in 0..count {
        pairs.push((reader.text()?.to_owned(), reader.text()?.to_owned()));
    }
    reader.finish()?;
    Ok(pairs)
}
