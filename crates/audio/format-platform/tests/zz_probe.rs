//! Temporary measurements; never merged.
#![cfg(target_os = "macos")]
#[path = "core_audio.rs"]
mod core_audio;
use common::*;
#[path = "core_audio_metadata.rs"]
mod core_audio_metadata;
use core_audio::common;
use core_audio::common::apple::*;
use std::fmt::Write;
use std::io::Cursor;
use syrp_format_api::{AudioFormat, AudioReader};
use syrp_format_platform::{CoreAudioFormat, StreamKind};

#[test]
fn zz_probe() {
    let mut s = String::from("\nPROBE-BEGIN\n");
    let f = CoreAudioFormat::new();
    for ch in [1usize, 2, 6] {
        for kind in [Kind::AacM4a, Kind::Alac16M4a, Kind::CafF32] {
            let audio = tone16(ch, 50_001);
            let r = std::panic::catch_unwind(|| encode(kind, &audio));
            let Ok(b) = r else {
                writeln!(s, "{kind:?} {ch}: encode failed").unwrap();
                continue;
            };
            match f.open(Box::new(Cursor::new(b.clone()))) {
                Ok(mut r) => {
                    let n = r.length() as usize;
                    write!(
                        s,
                        "\n{kind:?} {ch}: {:?} len {n} bytes {}",
                        r.spec(),
                        b.len()
                    )
                    .unwrap();
                    let m = n.min(50_001);
                    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        read_at(&mut r, 0, m)
                    })) {
                        Ok(out) => {
                            let cut: Vec<Vec<f32>> =
                                audio.iter().map(|c| c[..m].to_vec()).collect();
                            write!(s, " snr {:.2}", snr(&cut, &out)).unwrap();
                            for start in [1usize, 1023, 1024, 5000, 20_000, 45_000] {
                                let p = read_at(&mut r, start as u64, 3000);
                                let bad = p
                                    .iter()
                                    .zip(&out)
                                    .filter_map(|(a, b)| {
                                        a.iter().zip(&b[start..]).position(|(x, y)| x != y)
                                    })
                                    .min();
                                let max = p
                                    .iter()
                                    .zip(&out)
                                    .flat_map(|(a, b)| {
                                        a.iter()
                                            .zip(b[start..].to_vec())
                                            .map(|(x, y)| (x - y).abs())
                                            .collect::<Vec<_>>()
                                    })
                                    .fold(0.0f32, f32::max);
                                write!(s, " ; seek {start}: first diff {bad:?} max {max:e}")
                                    .unwrap();
                            }
                        }
                        Err(_) => write!(s, " read failed").unwrap(),
                    }
                }
                Err(e) => write!(s, "\n{kind:?} {ch}: open {e}").unwrap(),
            }
            for n in [16, 64, 512, 4096, b.len() / 2, b.len() - 1] {
                let e = f.open(Box::new(Cursor::new(b[..n.min(b.len())].to_vec())));
                writeln!(
                    s,
                    "   first {n}: {}",
                    e.map_or_else(|e| e.to_string(), |r| format!("ok len {}", r.length()))
                )
                .unwrap();
            }
            for k in [StreamKind::M4a, StreamKind::Caf, StreamKind::Wave] {
                let e = CoreAudioFormat::with_hint(k).open(Box::new(Cursor::new(b[..64].to_vec())));
                writeln!(
                    s,
                    "   64 with hint {k:?}: {}",
                    e.map_or_else(|e| e.to_string(), |r| format!("ok len {}", r.length()))
                )
                .unwrap();
            }
        }
    }
    s.push('\n');
    for flags in [syrp_format_api::LoopKind::Forward] {
        use syrp_format_api::*;
        let mut m = Metadata::new();
        m.push(MetadataItem::Loop(SampleLoop::new(flags, 100, 199).unwrap()));
        m.push(MetadataItem::Cue(CuePoint::new(3, 500).with_label("hit")));
        m.set_tag(Tag::Title, "T");
        m.set_tag(Tag::Date, "2026-01-02");
        let spec = AudioSpec::new(RATE, syrp_audio_api::ChannelSet::mono(), 16, SampleKind::Int).unwrap();
        let path = std::env::temp_dir().join("syrp-probe.wav");
        let out = Box::new(std::fs::File::create(&path).unwrap());
        let mut w = syrp_format_wav::WavAudioFormat::new().create_writer(out, &WriterOptions::new(spec).with_metadata(m)).unwrap();
        w.write(syrp_audio_api::AudioBlock::new(&[0.0f32; 1000], 1, 1000, 1000).unwrap().into()).unwrap();
        w.finish().unwrap();
        let r = f.open(Box::new(std::fs::File::open(&path).unwrap()));
        writeln!(s, "wav loop 100..=199: {:?}", r.map(|r| r.metadata().clone())).unwrap();
    }
    let w = wav16(&tone16(2, 50_001));
    for n in [12, 44, 64, 512, 4096] {
        let e = f.open(Box::new(Cursor::new(w[..n].to_vec())));
        writeln!(
            s,
            "wav first {n}: {}",
            e.map_or_else(|e| e.to_string(), |r| format!("ok len {}", r.length()))
        )
        .unwrap();
    }
    for junk in [
        &b""[..],
        b"x",
        &[0; 64],
        &[0xFF; 64],
        &[0x55; 4096],
        b"plain text, long enough to look at",
        b"\xFF\xFB\x90\x00aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        b"ID3\x04\0\0\0\0\0\0aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        b"fLaC\0\0\0\x22aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    ] {
        let e = f.open(Box::new(Cursor::new(junk.to_vec())));
        writeln!(
            s,
            "junk {:?}: {} can_read {}",
            &junk[..junk.len().min(8)],
            e.map_or_else(|e| e.to_string(), |r| format!("ok len {}", r.length())),
            f.can_read(junk)
        )
        .unwrap();
    }
    s.push_str("PROBE-END\n");
    panic!("{s}");
}
