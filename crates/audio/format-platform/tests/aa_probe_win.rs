//! Temporary measurements; never merged.
#![cfg(windows)]
mod common;
use common::*;
use std::fmt::Write;
use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};
use syrp_format_api::{AudioFormat, AudioReader};
use syrp_format_platform::WindowsMediaAudioFormat;

#[test]
fn zz_probe() {
    let mut s = String::from("\nPROBE-BEGIN\n");
    writeln!(s, "available {}", common::windows::available()).unwrap();
    let f = WindowsMediaAudioFormat::new();
    for ch in [1usize, 2, 6] {
        for aac in [false, true] {
            let audio = tone16(ch, 50_001);
            let r = catch_unwind(|| {
                if aac {
                    common::windows::encode_aac(&audio)
                } else {
                    wav16(&audio)
                }
            });
            let b = match r {
                Ok(b) => b,
                Err(e) => {
                    writeln!(
                        s,
                        "aac {aac} {ch}: encode failed {:?}",
                        e.downcast_ref::<String>()
                    )
                    .unwrap();
                    continue;
                }
            };
            match f.open(Box::new(Cursor::new(b.clone()))) {
                Ok(mut r) => {
                    let n = r.length() as usize;
                    write!(
                        s,
                        "aac {aac} {ch}: {:?} len {n} meta {:?}",
                        r.spec(),
                        r.metadata()
                    )
                    .unwrap();
                    let mut out = vec![Vec::new(); ch];
                    let mut at = 0u64;
                    while at < 60_000 {
                        let mut flat = vec![0.0f32; ch * 100];
                        let bl =
                            syrp_audio_api::AudioBlockMut::new(&mut flat, ch, 100, 100).unwrap();
                        if let Err(e) = r.read_samples(bl.into(), at) {
                            write!(s, " ; stop {at}: {e}").unwrap();
                            break;
                        }
                        for (o, c) in out.iter_mut().zip(flat.chunks(100)) {
                            o.extend_from_slice(c);
                        }
                        at += 100;
                    }
                    let m = out[0].len().min(50_001);
                    for lag in [0usize, 1024, 2048, 2112, 1600] {
                        if m <= lag {
                            continue;
                        }
                        let a: Vec<Vec<f32>> =
                            audio.iter().map(|c| c[..m - lag].to_vec()).collect();
                        let o: Vec<Vec<f32>> = out.iter().map(|c| c[lag..m].to_vec()).collect();
                        write!(s, " ; lag {lag} snr {:.1}", snr(&a, &o)).unwrap();
                    }
                    let first: Vec<String> = out[0]
                        .iter()
                        .zip(&audio[0])
                        .take(4)
                        .map(|(a, b)| format!("{a:e}/{b:e}"))
                        .collect();
                    write!(s, " ; first {first:?}").unwrap();
                    for start in [1usize, 1023, 5000, 20_000, 45_000] {
                        let r2 =
                            catch_unwind(AssertUnwindSafe(|| read_at(&mut r, start as u64, 3000)));
                        match r2 {
                            Ok(p) => {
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
                                write!(s, " ; seek {start}: {bad:?} max {max:e}").unwrap();
                            }
                            Err(e) => {
                                write!(s, " ; seek {start}: {:?}", e.downcast_ref::<String>())
                                    .unwrap()
                            }
                        }
                    }
                    s.push('\n');
                }
                Err(e) => writeln!(s, "aac {aac} {ch}: open {e}").unwrap(),
            }
            for n in [64, 4096, b.len() / 2, b.len() - 1] {
                let e = f.open(Box::new(Cursor::new(b[..n].to_vec())));
                write!(
                    s,
                    "first {n}: {} ; ",
                    e.map_or_else(|e| e.to_string(), |r| format!("ok len {}", r.length()))
                )
                .unwrap();
            }
            s.push('\n');
        }
    }
    for junk in [&b""[..], &[0; 64], &[0xFF; 4096], &[0x55; 4096]] {
        let e = f.open(Box::new(Cursor::new(junk.to_vec())));
        writeln!(
            s,
            "junk {:?}: {}",
            &junk[..junk.len().min(8)],
            e.map_or_else(|e| e.to_string(), |r| format!("ok len {}", r.length()))
        )
        .unwrap();
    }
    panic!("{s}PROBE-END\n");
}
