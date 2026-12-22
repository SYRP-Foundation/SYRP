// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B5: Callgrind instruction counts for translating 1,024 mixed channel voice messages.
//!
//! `cargo bench -p syrp-midi-utils --bench ump` re-runs this binary under
//! `valgrind --tool=callgrind` once per case, counting only the instructions inside
//! `measured_region`. It skips (exit 0) when Valgrind is missing. Cases:
//!
//! - `midi1_to_midi2`: `Midi1ToMidi2Translator` over the MIDI 1.0 packets.
//! - `midi2_to_midi1`: `midi2_to_midi1` over that translation's output.
//!
//! The bench fails above [`MAX_PER_MESSAGE`] instructions a message, far over the expected
//! cost: that would mean translation no longer runs in constant time per message.

use std::hint::black_box;
use std::process::{Command, ExitCode};

use syrp_midi::UmpPacket;
use syrp_midi_utils::ump::{Midi1ToMidi2Translator, midi2_to_midi1};

const MESSAGES: usize = 1024;
const CASES: [&str; 2] = ["midi1_to_midi2", "midi2_to_midi1"];
const MAX_PER_MESSAGE: u64 = 1_000;

/// Notes, pressure, controllers, RPNs, banks, programs and pitch bend over all channels.
fn mixed_messages() -> Vec<UmpPacket> {
    const PATTERN: [(u8, u8, u8); 16] = [
        (0x90, 60, 100),
        (0xB0, 7, 90),
        (0xE0, 3, 70),
        (0xB0, 101, 0),
        (0xB0, 100, 0),
        (0xB0, 6, 2),
        (0xB0, 38, 0),
        (0xA0, 60, 80),
        (0xD0, 33, 0),
        (0x90, 60, 0),
        (0xB0, 0, 1),
        (0xB0, 32, 2),
        (0xC0, 9, 0),
        (0x80, 64, 12),
        (0xB0, 1, 127),
        (0xE0, 0, 64),
    ];
    (0..MESSAGES)
        .map(|i| {
            let (status, d1, d2) = PATTERN[i % PATTERN.len()];
            let channel = (i / PATTERN.len() % 16) as u8;
            UmpPacket::midi1_channel_voice(0, status | channel, d1, d2).expect("valid fields")
        })
        .collect()
}

/// Callgrind collects only inside this function (its name is the toggle pattern).
#[inline(never)]
fn measured_region(case: &str, midi1: &[UmpPacket], midi2: &[UmpPacket]) {
    let mut sum = 0_u32;
    let mut add = |p: UmpPacket| sum = sum.wrapping_add(p.words()[0]);
    match case {
        "midi1_to_midi2" => {
            let mut translator = Midi1ToMidi2Translator::new();
            midi1
                .iter()
                .for_each(|p| translator.translate(*p, &mut add));
        }
        "midi2_to_midi1" => midi2.iter().for_each(|p| midi2_to_midi1(*p, &mut add)),
        _ => unreachable!("unknown case {case}"),
    }
    black_box(sum);
}

fn child(case: &str) {
    let midi1 = mixed_messages();
    let mut translator = Midi1ToMidi2Translator::new();
    let mut midi2 = Vec::new();
    for p in &midi1 {
        translator.translate(*p, |q| midi2.push(q));
    }
    measured_region(black_box(case), black_box(&midi1), black_box(&midi2));
}

/// Instructions Callgrind collected for one case.
fn measure(case: &str) -> u64 {
    let exe = std::env::current_exe().expect("bench executable path");
    let out = Command::new("valgrind")
        .args([
            "--tool=callgrind",
            "--callgrind-out-file=/dev/null",
            "--collect-atstart=no",
            "--toggle-collect=ump::measured_region",
        ])
        .arg(exe)
        .args(["--child", case])
        .output()
        .expect("valgrind runs");
    assert!(out.status.success(), "{case} failed: {out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    stderr
        .lines()
        .find(|l| l.contains("Collected :"))
        .and_then(|l| l.rsplit(' ').next())
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("no Callgrind total for {case}:\n{stderr}"))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if let [_, flag, case] = &args[..]
        && flag == "--child"
    {
        child(case);
        return ExitCode::SUCCESS;
    }
    if Command::new("valgrind").arg("--version").output().is_err() {
        eprintln!("syrp-midi-utils ump bench: valgrind not found, skipping");
        return ExitCode::SUCCESS;
    }
    println!("{:<18}{:>14}{:>14}", "ump", "instructions", "per message");
    let mut ok = true;
    for case in CASES {
        let total = measure(case);
        let each = total / MESSAGES as u64;
        println!("{case:<18}{total:>14}{each:>14}");
        if total == 0 || each > MAX_PER_MESSAGE {
            eprintln!("{case}: {each} instructions a message is outside 1 to {MAX_PER_MESSAGE}");
            ok = false;
        }
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
