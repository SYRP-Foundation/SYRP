---
juce: juce::ValueTree::writeToStream
syrp: syrp_state::juce_compat
notes: "Turn on syrp-state's juce-compat feature. New data goes in syrp_state::persist; juce_compat reads what JUCE saved."
status: done
---

# Saved sessions and settings files

A plugin or application ported from JUCE has users with saved sessions and settings. The
`juce-compat` feature of `syrp-state` reads and writes the files JUCE 9.0.4 made:

```toml
[dependencies]
syrp-state = { version = "0.0.1", features = ["juce-compat"] }
```

| JUCE | Syrp |
|---|---|
| `tree.writeToStream (out)` | `juce_compat::write_binary(&store, &node)` |
| `ValueTree::readFromStream (in)`, `readFromData (data, size)` | `juce_compat::read_binary(&store, mt, bytes, ReadLimits::new())` |
| `ValueTree::readFromGZIPData (data, size)` | `juce_compat::read_binary_gzip(&store, mt, bytes, ReadLimits::new())` |
| `tree.toXmlString()` | `juce_compat::to_xml_string(&store, &node)` |
| `tree.createXml()`, `ValueTree::fromXml (xml)` | `juce_compat::to_xml(&store, &node)`, `juce_compat::from_xml(&store, mt, &xml)` |
| `PropertiesFile::storeAsXML` | `StorageFormat::JuceXml` |
| `PropertiesFile::storeAsBinary` | `StorageFormat::JuceBinary` |
| `PropertiesFile::storeAsCompressedBinary` | `StorageFormat::JuceCompressedBinary` |

The `juce_compat` module documentation describes the layouts and every difference from JUCE. Open it
with `cargo doc -p syrp-state --features juce-compat --open`.

## Load old sessions, save new ones

Syrp's own format in `syrp_state::persist` starts with a magic word, so one function can read both:

```rust
use syrp_loop_api::MessageThread;
use syrp_state::persist::{self, ReadLimits};
use syrp_state::{NodeRef, StateError, StateErrorKind, Store, juce_compat};

fn load(store: &Store, mt: &MessageThread<'_>, bytes: &[u8]) -> Result<Option<NodeRef>, StateError> {
    let limits = ReadLimits::new();
    if bytes.starts_with(b"SyrpTree") {
        return persist::from_bytes(store, mt, bytes, limits).map(Some);
    }
    match juce_compat::read_binary(store, mt, bytes, limits) {
        Ok(root) => Ok(Some(root)),
        // The JUCE version saved an invalid ValueTree: start from the defaults, as it would.
        Err(e) if e.kind() == StateErrorKind::NoJuceTree => Ok(None),
        Err(e) => Err(e),
    }
}
```

Save with `persist::to_bytes` once users no longer go back to the JUCE version. While both versions
are in use, save with `juce_compat::write_binary`, whose bytes are the ones JUCE writes.

JUCE lists properties in the order they were added, and `persist` does not keep that order. A tree
that went through `persist` still opens in JUCE, but `juce_compat` writes its properties in another
order than the original file had.

If the JUCE version saved XML text, parse it with `XmlDocument::parse` and pass the element to
`juce_compat::from_xml`. Parse it with `XmlDocument::new(text).allow_juce_names(true)`, because
JUCE writes names that start with a digit (see [XML](xml.md#names-that-start-with-a-digit)).

## Properties read from XML are text

JUCE's XML does not say what type a property had. After `from_xml` every property is a string,
except memory blocks, exactly as after `ValueTree::fromXml`. JUCE converts a string when you read
it as a number, and `Var::as_f64` and its relatives do the same. Compare converted values, not the
`Var`s: `Var::from("3.0")` is not `Var::from(3.0)`. The binary form keeps types.

Arrays are lost in XML, and an object cannot be written at all.

## Settings files

With the feature on, `PropertiesFile` recognises a JUCE file by its contents, whatever format the
options name. Give the options the format to *save* in:

- `StorageFormat::JuceXml` and its relatives keep the file readable by the JUCE version.
- `StorageFormat::Xml`, `Binary` or `CompressedBinary` move the file to Syrp's format at the next
  save. The JUCE version cannot read it after that.

Check where the file is. JUCE and Syrp do not agree on every default folder, so pass the old path
to `PropertiesFile::with_file` if the default differs.

## Damaged files

JUCE returns as much of a damaged file as it can. Syrp returns an error or, for a settings file,
`is_valid_file()` is false, so your code decides what to do. Keep a copy of the bytes before you
overwrite them.

JUCE writes a property or element name that starts with a digit into XML, although XML does not
allow it, and reads it back. Settings files with such names open. `juce_compat::to_xml` does not
write them; save such a tree with `juce_compat::write_binary` while the JUCE version needs it.

## Not covered yet

- The wrapper that `AudioProcessor::copyXmlToBinary` puts around XML in a plugin's state. It will
  come with the plugin crates.
- `var` values written straight to a stream, outside a `ValueTree`.
