//! Temporary measurements; never merged.
#![cfg(target_os = "macos")]
#[path = "core_audio.rs"]
mod core_audio;
use common::*;
use core_audio::common;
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
