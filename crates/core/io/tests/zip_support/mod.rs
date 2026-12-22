//! Hand-assembled zip archives for tests: stored entries with any name, mode or method, and an
//! optional Zip64 layout, so the reader can be checked against shapes the builder never writes.
#![allow(dead_code)]

use flate2::Crc;

pub struct Raw<'a> {
    pub name: &'a str,
    pub data: &'a [u8],
    pub method: u16,
    pub made_by: u16,
    pub attrs: u32,
    pub flags: u16,
}

impl<'a> Raw<'a> {
    pub fn stored(name: &'a str, data: &'a [u8]) -> Self {
        Self {
            name,
            data,
            method: 0,
            made_by: 0x0314,
            attrs: 0o100_644 << 16,
            flags: 0,
        }
    }

    pub fn symlink(name: &'a str, target: &'a str) -> Self {
        Self {
            attrs: 0o120_777 << 16,
            ..Self::stored(name, target.as_bytes())
        }
    }
}

fn u16le(v: &mut Vec<u8>, x: u16) {
    v.extend(x.to_le_bytes());
}
fn u32le(v: &mut Vec<u8>, x: u32) {
    v.extend(x.to_le_bytes());
}
fn u64le(v: &mut Vec<u8>, x: u64) {
    v.extend(x.to_le_bytes());
}

/// DOS date and time for 2021-06-15 12:30:10.
pub const DOS_DATE: u16 = (41 << 9) | (6 << 5) | 15;
pub const DOS_TIME: u16 = (12 << 11) | (30 << 5) | 5;

pub fn build(entries: &[Raw<'_>], zip64: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for e in entries {
        let offset = out.len() as u64;
        let mut crc = Crc::new();
        crc.update(e.data);
        u32le(&mut out, 0x0403_4b50);
        u16le(&mut out, 20);
        u16le(&mut out, e.flags);
        u16le(&mut out, e.method);
        u16le(&mut out, DOS_TIME);
        u16le(&mut out, DOS_DATE);
        u32le(&mut out, crc.sum());
        u32le(&mut out, e.data.len() as u32);
        u32le(&mut out, e.data.len() as u32);
        u16le(&mut out, e.name.len() as u16);
        u16le(&mut out, 0);
        out.extend(e.name.as_bytes());
        out.extend(e.data);

        u32le(&mut central, 0x0201_4b50);
        u16le(&mut central, e.made_by);
        u16le(&mut central, 20);
        u16le(&mut central, e.flags);
        u16le(&mut central, e.method);
        u16le(&mut central, DOS_TIME);
        u16le(&mut central, DOS_DATE);
        u32le(&mut central, crc.sum());
        let big = if zip64 { u32::MAX } else { e.data.len() as u32 };
        u32le(&mut central, big);
        u32le(&mut central, big);
        u16le(&mut central, e.name.len() as u16);
        u16le(&mut central, if zip64 { 28 } else { 0 });
        u16le(&mut central, 0);
        u16le(&mut central, 0);
        u16le(&mut central, 0);
        u32le(&mut central, e.attrs);
        u32le(&mut central, if zip64 { u32::MAX } else { offset as u32 });
        central.extend(e.name.as_bytes());
        if zip64 {
            u16le(&mut central, 1);
            u16le(&mut central, 24);
            u64le(&mut central, e.data.len() as u64);
            u64le(&mut central, e.data.len() as u64);
            u64le(&mut central, offset);
        }
    }
    let dir_offset = out.len() as u64;
    out.extend(&central);
    if zip64 {
        let record_at = out.len() as u64;
        u32le(&mut out, 0x0606_4b50);
        u64le(&mut out, 44);
        u16le(&mut out, 45);
        u16le(&mut out, 45);
        u32le(&mut out, 0);
        u32le(&mut out, 0);
        u64le(&mut out, entries.len() as u64);
        u64le(&mut out, entries.len() as u64);
        u64le(&mut out, central.len() as u64);
        u64le(&mut out, dir_offset);
        u32le(&mut out, 0x0706_4b50);
        u32le(&mut out, 0);
        u64le(&mut out, record_at);
        u32le(&mut out, 1);
    }
    u32le(&mut out, 0x0605_4b50);
    u32le(&mut out, 0);
    let (n, size, off) = if zip64 {
        (0xFFFF, u32::MAX, u32::MAX)
    } else {
        (
            entries.len() as u16,
            central.len() as u32,
            dir_offset as u32,
        )
    };
    u16le(&mut out, n);
    u16le(&mut out, n);
    u32le(&mut out, size);
    u32le(&mut out, off);
    u16le(&mut out, 0);
    out
}
