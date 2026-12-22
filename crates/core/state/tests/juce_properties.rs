//! WP-1.2-08 B5: JUCE's settings files, against what JUCE 9.0.4 wrote and read.

use std::rc::Rc;

use proptest::prelude::*;
use syrp_io::{File, TemporaryFile};
use syrp_loop_api::ManualLoop;
use syrp_state::{
    PropertiesFile, PropertiesFileOptions, StateErrorKind, StorageFormat, StreamError,
};
use syrp_var::Var;

#[allow(dead_code)] // The tree builder is for the other two tests.
mod juce;
use juce::{field, is_recorded, items, steps, text, unhex, value};

const JUCE: [StorageFormat; 3] = [
    StorageFormat::JuceXml,
    StorageFormat::JuceBinary,
    StorageFormat::JuceCompressedBinary,
];

/// What JUCE 9.0.4 wrote for the `write_properties` steps of the scenario files, recorded like
/// `juce_trees.json`, with outputs over 1,300 bytes as their SHA-256.
const FIXTURES: &str = include_str!("fixtures/juce_properties.json");
const PROPERTIES_FILES: &str =
    include_str!("../../../../parity/scenarios/state/formats/properties_files.json");

type Pairs = Vec<(String, String)>;

fn open(file: &File, format: StorageFormat) -> PropertiesFile {
    let options = PropertiesFileOptions::new("App")
        .with_milliseconds_before_saving(-1)
        .with_storage_format(format);
    let lp = Rc::new(ManualLoop::new());
    lp.with_token(|mt| PropertiesFile::with_file(file.clone(), options, lp.clone(), mt))
}

/// The values in a file holding `bytes`, or `None` if it is not valid.
fn load(bytes: &[u8]) -> Option<Pairs> {
    let file = TemporaryFile::new(".settings", Default::default()).unwrap();
    file.file().replace_with_data(bytes).unwrap();
    let settings = open(file.file(), StorageFormat::Xml);
    settings
        .is_valid_file()
        .then(|| settings.properties().all_properties())
}

fn save(pairs: &Pairs, format: StorageFormat) -> Result<Vec<u8>, StreamError> {
    let file = TemporaryFile::new(".settings", Default::default()).unwrap();
    let settings = open(file.file(), format);
    for (key, value) in pairs {
        settings.properties().set_value(key, value);
    }
    settings.save()?;
    Ok(file.file().load_file_as_data().unwrap())
}

fn pairs(list: &[(&str, &str)]) -> Pairs {
    let owned = |(k, v): &(&str, &str)| ((*k).to_owned(), (*v).to_owned());
    list.iter().map(owned).collect()
}

/// Every fixture but the hashed one.
fn fixtures() -> Vec<(String, Var)> {
    let rows = items(&syrp_var::json::parse(FIXTURES).unwrap());
    let named = rows
        .into_iter()
        .map(|row| (text(&field(&row, "name")), row));
    named.filter(|(name, _)| name != "many").collect()
}

/// What follows `CPRP`, unpacked. The compressed bytes themselves depend on the compressor.
fn unpack(bytes: &[u8]) -> Vec<u8> {
    use std::io::Read;
    use syrp_io::{GzipDecompressorInputStream, GzipFormat, MemoryInputStream};
    let packed = bytes.strip_prefix(b"CPRP").unwrap();
    assert_eq!(packed[..2], [0x78, 0xda], "level 9 in a zlib container");
    let mut plain = Vec::new();
    GzipDecompressorInputStream::new(MemoryInputStream::new(packed), GzipFormat::Zlib)
        .read_to_end(&mut plain)
        .unwrap();
    plain
}

/// Values that JUCE cuts to an element because they start like one (`text_that_is_xml` and
/// `set_nearly_xml`). Syrp keeps them as text.
const JUCE_LOSES: [&str; 5] = ["broken", "text_after", "less", "less_space", "two"];

/// The entries of an XML file with their keys.
fn entries(xml: &str) -> Vec<(&str, &str)> {
    let start = "\r\n  <VALUE name=\"";
    let entry = |e: &str| -> usize { e.find('"').unwrap() };
    let entries = xml.split(start).skip(1);
    entries.map(|e| e.split_at(entry(e))).collect()
}

#[test]
fn b5_saved_files_are_what_juce_saved() {
    for (name, row) in fixtures() {
        let binary = unhex(&text(&field(&row, "binary")));
        // JUCE's own binary file has the values before any of them became an element.
        let values = load(&binary).unwrap();
        let ours = |format| save(&values, format).unwrap();
        assert_eq!(ours(StorageFormat::JuceBinary), binary, "{name}");
        let compressed = unhex(&text(&field(&row, "compressed")));
        let ours_compressed = ours(StorageFormat::JuceCompressedBinary);
        assert_eq!(unpack(&ours_compressed), unpack(&compressed), "{name}");
        assert_eq!(unpack(&compressed), binary[4..], "{name}");
        let xml = String::from_utf8(ours(StorageFormat::JuceXml)).unwrap();
        let recorded = text(&field(&row, "xml"));
        if !values.iter().any(|(k, _)| JUCE_LOSES.contains(&&**k)) {
            assert_eq!(xml, recorded, "{name}");
            continue;
        }
        let (xml, recorded) = (entries(&xml), entries(&recorded));
        assert_eq!(xml.len(), recorded.len());
        for (ours, juce) in xml.iter().zip(&recorded) {
            if JUCE_LOSES.contains(&ours.0) {
                assert!(ours.1.starts_with("\" val=\"&lt;"), "{name}: {ours:?}");
            } else {
                assert_eq!(ours, juce, "{name}");
            }
        }
    }
}

#[test]
fn b5_a_large_file_is_what_juce_saved() {
    let rows = items(&syrp_var::json::parse(FIXTURES).unwrap());
    let is_many = |row: &&Var| text(&field(row, "name")) == "many";
    let row = rows.iter().find(is_many).unwrap();
    let step = steps(PROPERTIES_FILES);
    let sets = items(&field(step.iter().find(is_many).unwrap(), "sets"));
    let pair = |set: &Var| {
        let set = items(set);
        (text(&set[0]), text(&value(&set[1], false)))
    };
    let values: Pairs = sets.iter().map(pair).collect();
    for (format, name) in [
        (StorageFormat::JuceXml, "xml"),
        (StorageFormat::JuceBinary, "binary"),
    ] {
        let ours = save(&values, format).unwrap();
        let recorded = text(&field(row, name));
        assert!(recorded.starts_with("sha256:"));
        assert!(is_recorded(&ours, &recorded, |_| String::new()), "{name}");
    }
}

#[test]
fn b5_files_from_juce_open_with_the_same_values() {
    for (name, row) in fixtures() {
        let binary = load(&unhex(&text(&field(&row, "binary")))).unwrap();
        let compressed = load(&unhex(&text(&field(&row, "compressed")))).unwrap();
        assert_eq!(compressed, binary, "{name}");
        // JUCE made `<3/>` of `<3`; only the lenient names read that tag.
        let xml = load(text(&field(&row, "xml")).as_bytes()).unwrap();
        let keys = |pairs: &Pairs| pairs.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>();
        assert_eq!(keys(&xml), keys(&binary), "{name}");
        // Saved and read again, nothing changes any more.
        for format in JUCE {
            assert_eq!(load(&save(&xml, format).unwrap()).unwrap(), xml, "{name}");
        }
    }
}

/// The values JUCE read are in the outputs for the steps in the comments.
#[test]
fn b5_other_xml_reads_as_juce_reads_it() {
    let b2 = [("b", "2")];
    let cases: [(&str, &[(&str, &str)]); 12] = [
        // load_xml_no_name, load_xml_empty_name
        ("<VALUE val=\"1\"/><VALUE name=\"b\" val=\"2\"/>", &b2),
        (
            "<VALUE name=\"\" val=\"1\"/><VALUE name=\"b\" val=\"2\"/>",
            &b2,
        ),
        // load_xml_no_val
        ("<VALUE name=\"a\"/>", &[("a", "")]),
        // load_xml_other_tags, load_xml_other_attribute
        (
            "<OTHER name=\"a\" val=\"1\"/>text<VALUE name=\"b\" val=\"2\"/>",
            &b2,
        ),
        ("<VALUE name=\"b\" val=\"2\" x=\"y\"/>", &b2),
        // load_xml_val_and_child, load_xml_two_children
        ("<VALUE name=\"b\" val=\"2\"><A/></VALUE>", &[("b", "<A/>")]),
        ("<VALUE name=\"b\"><A/><B/></VALUE>", &[("b", "<A/>")]),
        // load_xml_text_child, load_xml_text_then_child
        ("<VALUE name=\"b\">text</VALUE>", &[("b", "text")]),
        ("<VALUE name=\"b\">text<A/></VALUE>", &[("b", "text")]),
        // load_xml_name_twice
        (
            "<VALUE name=\"b\" val=\"1\"/><VALUE name=\"c\" val=\"2\"/><VALUE name=\"b\" val=\"3\"/>",
            &[("b", "3"), ("c", "2")],
        ),
        // text_unicode and nested_text, in line_wrapping.json
        (
            "<VALUE name=\"e\"><A>\u{e9} &#1; \t\n \" '</A></VALUE>",
            &[("e", "<A>&#233; &#1; &#9;\n &quot; '</A>")],
        ),
        (
            "<VALUE name=\"e\">\n <A>\n  <B><C/>x<D><E/></D></B>\n  <F> </F>\n </A>\n</VALUE>",
            &[("e", "<A><B><C/>x<D><E/></D></B><F/></A>")],
        ),
    ];
    for (inner, expected) in cases {
        let xml = format!("<PROPERTIES>{inner}</PROPERTIES>");
        assert_eq!(load(xml.as_bytes()), Some(pairs(expected)), "{inner}");
    }
}

#[test]
fn b5_other_binary_files_read_as_juce_reads_them() {
    // load_bin_key_twice, load_bin_key_empty
    let twice = b"PROP\x03\0\0\0a\x001\0b\x002\0a\x003\0";
    assert_eq!(load(twice), Some(pairs(&[("a", "3"), ("b", "2")])));
    let empty = b"PROP\x02\0\0\0\x001\0b\x002\0";
    assert_eq!(load(empty), Some(pairs(&[("b", "2")])));
    // load_bin_count_small, load_trailing_binary
    let small = b"PROP\x01\0\0\0a\x001\0b\x002\0";
    assert_eq!(load(small), Some(pairs(&[("a", "1")])));
}

/// JUCE calls the first three invalid too. It reads the others in part.
#[test]
fn b5_damaged_files_are_invalid() {
    let cases: [&[u8]; 11] = [
        b"prop\x01\0\0\0a\x001\0",
        b"<PROPERTIES><VALUE name=\"b\" val=\"1\"/>",
        b"<OTHER><VALUE name=\"a\" val=\"b\"/></OTHER>",
        b"",
        b"PROP",
        b"PROP\x01\0\0\0a\x001",
        b"PROP\x05\0\0\0a\x001\0",
        b"PROP\xff\xff\xff\x7fa\x001\0",
        b"PROP\xff\xff\xff\xffa\x001\0",
        b"PROP\x01\0\0\0a\xff\0\xe9\0",
        b"CPRPhello world",
    ];
    for bytes in cases {
        assert_eq!(load(bytes), None, "{bytes:?}");
    }
}

#[test]
fn b5_zero_characters_are_an_error_and_keep_the_old_file() {
    let file = TemporaryFile::new(".settings", Default::default()).unwrap();
    for format in JUCE {
        let settings = open(file.file(), format);
        settings.properties().clear();
        settings.properties().set_value("a", "1");
        settings.save().unwrap();
        settings.properties().set_value("b", "x\0y");
        match settings.save() {
            Err(StreamError::State(e)) => {
                assert_eq!(e.kind(), StateErrorKind::UnsupportedJuceValue);
            }
            other => panic!("{other:?}"),
        }
        let kept = open(file.file(), format).properties().all_properties();
        assert_eq!(kept, pairs(&[("a", "1")]));
    }
}

/// The options name a format to save in, not the only one to read.
#[test]
fn b5_a_juce_file_moves_to_a_syrp_format_at_the_next_save() {
    let file = TemporaryFile::new(".settings", Default::default()).unwrap();
    let old = b"PROP\x01\0\0\0gain\x000.5\0";
    file.file().replace_with_data(old).unwrap();
    let settings = open(file.file(), StorageFormat::Binary);
    assert_eq!(settings.properties().value("gain").as_deref(), Some("0.5"));
    settings.save().unwrap();
    let new = file.file().load_file_as_data().unwrap();
    assert!(new.starts_with(b"SyrpProp"));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn b5_random_sets_round_trip(
        values in prop::collection::btree_map("[^\0]{1,6}", "[^\0]{0,6}|<[ab/]{1,3}>x?", 0..8),
        pick in 0..3usize,
    ) {
        let values: Pairs = values.into_iter().collect();
        let back = load(&save(&values, JUCE[pick]).unwrap()).unwrap();
        let is_element = |v: &str| syrp_var::XmlDocument::parse(v).is_ok();
        prop_assert_eq!(back.len(), values.len());
        for (ours, back) in values.iter().zip(&back) {
            // Only a value that is an element may be written differently.
            prop_assert!(ours == back || JUCE[pick] == JUCE[0] && is_element(&ours.1));
        }
    }

    #[test]
    fn b5_damaged_files_never_panic(
        at in any::<prop::sample::Index>(),
        flip in 1u8..,
        cut in any::<prop::sample::Index>(),
        pick in 0..3usize,
    ) {
        let values = pairs(&[("gain", "0.5"), ("window", "<W x=\"1\"/>"), ("name", "\u{e9}")]);
        let whole = save(&values, JUCE[pick]).unwrap();
        let mut flipped = whole.clone();
        flipped[at.index(whole.len())] ^= flip;
        let _ = load(&flipped);
        let end = cut.index(whole.len());
        // Only the line end after the XML root may be missing.
        prop_assert!(load(&whole[..end]).is_none() || pick == 0 && end + 2 >= whole.len());
    }
}

#[test]
fn b3_a_settings_file_with_digit_first_names_in_nested_xml_opens() {
    let file = TemporaryFile::new(".settings", Default::default()).unwrap();
    let bytes = "<PROPERTIES><VALUE name=\"1stTrack\"><T 1a=\"1\"/></VALUE></PROPERTIES>";
    file.file().replace_with_data(bytes.as_bytes()).unwrap();
    let settings = open(file.file(), StorageFormat::JuceXml);
    assert!(settings.is_valid_file());
    let properties = settings.properties();
    assert_eq!(
        properties.value("1stTrack").as_deref(),
        Some("<T 1a=\"1\"/>")
    );
    let nested = properties.xml_value("1stTrack").expect("lenient");
    assert_eq!(nested.string_attribute("1a"), Some("1"));

    // Saved again, the value is nested as before, not escaped.
    let saved = save(&properties.all_properties(), StorageFormat::JuceXml).unwrap();
    assert!(String::from_utf8(saved).unwrap().contains("<T 1a=\"1\"/>"));
}

#[test]
fn b3_syrp_layouts_stay_strict() {
    let file = "<properties><value name=\"a\" val=\"1\"/><1x/></properties>";
    assert_eq!(load(file.as_bytes()), None);
}
