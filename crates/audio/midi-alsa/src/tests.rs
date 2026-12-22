// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! Tests that need no sequencer.

use crate::AlsaMidiError as E;
use crate::event::{Addr, SeqEvent, encode, kind};

mod backend;
mod convert;
#[cfg(target_os = "linux")]
mod numbers;
mod ump;
#[cfg(target_os = "linux")]
mod ump_loopback;

const KEYS: Addr = Addr {
    client: 20,
    port: 0,
};
const OTHER: Addr = Addr {
    client: 21,
    port: 3,
};

type Event = SeqEvent<Vec<u8>>;

fn events(bytes: &[u8]) -> Result<Vec<Event>, E> {
    let mut out = Vec::new();
    encode(bytes, |e| {
        out.push(own(&e));
        Ok(())
    })?;
    Ok(out)
}

fn own(e: &SeqEvent<&[u8]>) -> Event {
    SeqEvent {
        kind: e.kind,
        data: e.data,
        ext: e.ext.to_vec(),
    }
}

fn sysex(bytes: &[u8]) -> Event {
    SeqEvent {
        kind: kind::SYSEX,
        data: [0; 12],
        ext: bytes.to_vec(),
    }
}

fn control(kind: u8, channel: u8, param: u32, value: i32) -> Event {
    let mut data = [0; 12];
    data[0] = channel;
    data[4..8].copy_from_slice(&param.to_ne_bytes());
    data[8..].copy_from_slice(&value.to_ne_bytes());
    SeqEvent {
        kind,
        data,
        ext: Vec::new(),
    }
}
