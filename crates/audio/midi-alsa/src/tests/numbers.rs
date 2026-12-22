// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1: this crate's numbers against alsa-lib's.

use alsa_sys as alsa;

use crate::event::kind;
use crate::ports::caps;

#[test]
fn b1_event_numbers_match_alsa_lib() {
    let ours = [
        kind::NOTE_ON,
        kind::NOTE_OFF,
        kind::KEY_PRESSURE,
        kind::CONTROLLER,
        kind::PROGRAM_CHANGE,
        kind::CHANNEL_PRESSURE,
        kind::PITCH_BEND,
        kind::CONTROL_14,
        kind::NRPN,
        kind::RPN,
        kind::SONG_POSITION,
        kind::SONG_SELECT,
        kind::QUARTER_FRAME,
        kind::START,
        kind::CONTINUE,
        kind::STOP,
        kind::CLOCK,
        kind::TUNE_REQUEST,
        kind::RESET,
        kind::SENSING,
        kind::CLIENT_START,
        kind::CLIENT_EXIT,
        kind::CLIENT_CHANGE,
        kind::PORT_START,
        kind::PORT_EXIT,
        kind::PORT_CHANGE,
        kind::SYSEX,
    ];
    let theirs = [
        alsa::SND_SEQ_EVENT_NOTEON,
        alsa::SND_SEQ_EVENT_NOTEOFF,
        alsa::SND_SEQ_EVENT_KEYPRESS,
        alsa::SND_SEQ_EVENT_CONTROLLER,
        alsa::SND_SEQ_EVENT_PGMCHANGE,
        alsa::SND_SEQ_EVENT_CHANPRESS,
        alsa::SND_SEQ_EVENT_PITCHBEND,
        alsa::SND_SEQ_EVENT_CONTROL14,
        alsa::SND_SEQ_EVENT_NONREGPARAM,
        alsa::SND_SEQ_EVENT_REGPARAM,
        alsa::SND_SEQ_EVENT_SONGPOS,
        alsa::SND_SEQ_EVENT_SONGSEL,
        alsa::SND_SEQ_EVENT_QFRAME,
        alsa::SND_SEQ_EVENT_START,
        alsa::SND_SEQ_EVENT_CONTINUE,
        alsa::SND_SEQ_EVENT_STOP,
        alsa::SND_SEQ_EVENT_CLOCK,
        alsa::SND_SEQ_EVENT_TUNE_REQUEST,
        alsa::SND_SEQ_EVENT_RESET,
        alsa::SND_SEQ_EVENT_SENSING,
        alsa::SND_SEQ_EVENT_CLIENT_START,
        alsa::SND_SEQ_EVENT_CLIENT_EXIT,
        alsa::SND_SEQ_EVENT_CLIENT_CHANGE,
        alsa::SND_SEQ_EVENT_PORT_START,
        alsa::SND_SEQ_EVENT_PORT_EXIT,
        alsa::SND_SEQ_EVENT_PORT_CHANGE,
        alsa::SND_SEQ_EVENT_SYSEX,
    ];
    assert_eq!(ours.map(u32::from), theirs);
    let ours = [
        caps::READ,
        caps::WRITE,
        caps::SUBS_READ,
        caps::SUBS_WRITE,
        caps::NO_EXPORT,
        caps::INACTIVE,
        caps::UMP_ENDPOINT,
    ];
    let theirs = [
        alsa::SND_SEQ_PORT_CAP_READ,
        alsa::SND_SEQ_PORT_CAP_WRITE,
        alsa::SND_SEQ_PORT_CAP_SUBS_READ,
        alsa::SND_SEQ_PORT_CAP_SUBS_WRITE,
        alsa::SND_SEQ_PORT_CAP_NO_EXPORT,
        alsa::SND_SEQ_PORT_CAP_INACTIVE,
        alsa::SND_SEQ_PORT_CAP_UMP_ENDPOINT,
    ];
    assert_eq!(ours, theirs);
}
