// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B5: the inputs under `parity/scenarios/formats/mp3/inputs` are exactly what this file builds
//! from the corpus. Run with `SYRP_BLESS=1` to regenerate them.

mod common;

use std::path::PathBuf;

use common::*;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../parity/scenarios/formats/mp3")
}

/// An ID3v2.3 tag holding a title and an artist frame, in Latin-1.
fn tag_v23() -> Vec<u8> {
    let frame = |id: &str, text: &str| {
        let mut f = id.as_bytes().to_vec();
        f.extend((text.len() as u32 + 1).to_be_bytes());
        f.extend([0, 0, 0]);
        f.extend(text.as_bytes());
        f
    };
    let body = [frame("TIT2", "Ramp"), frame("TPE1", "Syrp")].concat();
    let mut t = b"ID3\x03\x00\x00".to_vec();
    t.extend([0, 0, 0, body.len() as u8]);
    t.extend(body);
    t
}

fn id3v1() -> Vec<u8> {
    let mut v = vec![0u8; 128];
    v[..3].copy_from_slice(b"TAG");
    v[3..7].copy_from_slice(b"Ramp");
    v[33..37].copy_from_slice(b"Syrp");
    v
}

fn inputs() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("stereo44k.mp3", STEREO_44K.to_vec()),
        ("mono22k.mp3", MONO_22K.to_vec()),
        ("mono8k.mp3", MONO_8K.to_vec()),
        ("tagged_v23.mp3", [tag_v23(), MONO_22K.to_vec()].concat()),
        ("tagged_v1.mp3", [STEREO_44K.to_vec(), id3v1()].concat()),
        (
            "leading_junk.mp3",
            [vec![0u8; 37], MONO_22K.to_vec()].concat(),
        ),
    ]
}

#[test]
fn b5_scenario_inputs_are_what_the_tests_build() {
    let bless = std::env::var_os("SYRP_BLESS").is_some();
    for (name, bytes) in inputs() {
        let path = dir().join("inputs").join(name);
        if bless {
            std::fs::write(&path, &bytes).unwrap();
        }
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "{name}");
        assert!(open(bytes).is_ok(), "{name} must open");
    }
}

#[test]
fn b5_scenario_files_list_only_existing_inputs() {
    for scenario in ["read.json"] {
        let text = std::fs::read_to_string(dir().join(scenario)).unwrap();
        for line in text.lines().filter_map(|l| l.split("\"inputs/").nth(1)) {
            let name = line.split('"').next().unwrap();
            assert!(dir().join("inputs").join(name).exists(), "{name}");
        }
    }
}
