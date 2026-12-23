# syrp-devices

## Purpose
Layer L3 (WP-2.2-06, master plan §5.2): the backend-neutral layer an app opens audio and MIDI
devices with. Covers JUCE's `AudioDeviceManager`, `MidiMessageCollector`, `AudioSourcePlayer` and
`AudioTransportSource`. It knows only the `syrp-device-api` traits; the app registers backends.

| Path | What |
|---|---|
| `src/manager.rs` | `AudioDeviceManager` (B1). `State` does the work, behind the `RefCell` of `Shared` |
| `src/setup.rs` | `DeviceSetup`: the contract's setup plus the device, with open fields; `resolve` fills them in |
| `src/wildcard.rs` | Device name patterns for `initialise` |
| `src/collector.rs` | `MidiMessageCollector` (any thread) and `MidiCollectorReader` (audio thread) (B4) |
| `src/exclusive.rs` | `Exclusive` (a lock the audio thread only tries) and `Swap`, used by the mixer, the player and the transport; the crate's only `unsafe` |
| `src/player.rs` | `AudioSourcePlayer` (the callback) and `PlayerHandle` (any other thread) (B6) |
| `src/transport.rs` | `AudioTransportSource` (audio thread) and `TransportHandle` (message thread) (B6). A `Deck` per source |
| `src/mixer.rs` | `Mixer` (message thread) and `Engine` (the one callback the device gets) (B2) |
| `src/midi.rs` | `Midi` state, `Forwarder` (the callback of each open input) and the manager's MIDI methods (B3) |
| `src/monitor.rs` | `Monitor` (CPU use, overruns, levels), `LevelMeter` and the test sound (B2) |
| `src/saved.rs` | `SavedState`, its XML format, and `create_state_xml` (B5) |
| `src/error.rs` | `DevicesError` (`SYRP-DEVICE-0600`..`0603`; `0600`..`0649` are reserved here) |

## Ledger rows
juce_audio_devices/AudioDeviceManager, juce_audio_devices/MidiMessageCollector,
juce_audio_devices/AudioSourcePlayer, juce_audio_devices/AudioTransportSource

## Invariants
- `State::device` is `Some` only while the device is open and running.
- A setup is resolved and checked against the new device before the old one is stopped.
- The same device keeps its handle when its settings change: some drivers load only once.
- Hot-plug changes reach `State` through a `Broadcaster` that is only ever sent to synchronously,
  so none are coalesced. Those that find the state borrowed wait in `Shared::unhandled`.
- A registered callback belongs to whoever set its `Slot::busy`. The audio thread tries once per
  block and otherwise leaves the callback out; the message thread waits. A removed callback is
  thus taken out synchronously, while the list that named it retires through the `Collector`.
- MIDI callbacks run under the lock on `Routes`, on the backends' MIDI threads. Never open, stop or
  drop a port while holding it.
- Collector messages cross the queue in 16-byte chunks. `Shared::sent` moves only after the last
  chunk of a message, so the audio thread never sees part of one. Its scratch message has room for
  the whole queue.
- Every start gets a new `Engine`, because a device drops the callback of a failed start.

## Open questions (Syrp's choices, compare with the harness)
JUCE's documentation is silent on all of these. "Compared with JUCE" below lists what a harness
run has answered.
- Default sample rate: the lowest from 44.1 kHz up. Default buffer size: the smallest from 480
  frames up. (`b1_a_setup_fills_in_defaults_and_changes_one_setting_at_a_time_syrp_choice`)
- A setup that cannot work leaves the current device playing.
- Changing the type opens the new type's default device if a device was open
  (`b1_changing_the_type_opens_its_default_device_syrp_choice`).
- Without a current type, `initialise` uses the first type that has a device. Name patterns ignore
  case.
- `select_default_on_failure` also covers a preferred setup; JUCE documents it for saved state.
- Saved state: element and attribute names are Syrp's own, listed in `src/saved.rs`
  (`b5_the_xml_has_this_form_syrp_choice`). It is not compatible with the XML JUCE writes. A saved
  device is found by id, or else by name if exactly one device of its type has it
  (`b5_a_device_whose_id_changed_is_found_by_name_syrp_choice`). A saved device that is missing
  stays the user's choice, is saved again, and is opened when it appears.
- When the open device is unplugged, the default device of its type opens. Settings it does not
  have get their defaults, each on its own
  (`b1_unplugging_moves_to_the_default_device_with_the_same_settings`).
- Only a device the user chose is reopened after a replug, and not if the app closed it meanwhile.
- CPU use is smoothed with a time constant of 0.3 s. A level is the peak over all channels, rises
  at once and falls with the same time constant.
- The test sound is 0.5 s of 440 Hz at 0.25, faded over 10 ms at both ends
  (`b2_the_test_sound_is_a_short_beep_syrp_choice`). JUCE's documentation only says "a beep".
- An enabled MIDI input or selected output that is missing or fails to open stays wanted, and is
  opened when a port appears (`b3_wanted_ports_open_when_they_appear_syrp_choice`).
- `AudioSourcePlayer` hands its source the device's input in the block to fill
  (`b6_a_source_can_process_the_input_syrp_choice`), and gives a replaced source back released. A
  gain change moves linearly over one block, and not at all while nothing plays.
- Transport: `stop` fades out over up to 256 frames, by which the position moves on
  (`b6_stopping_fades_out_syrp_choice`). The stream has finished at the end of the block that
  reaches its length. Starting again at the end finishes again; the position is not reset. As a
  `PositionableAudioSource` it counts output frames. It goes on playing after a device restart.
- Transport: JUCE's read-ahead arguments are replaced by composition. The caller wraps the source
  in `syrp_formats::BufferingAudioSource` first, which keeps this crate off `syrp-formats`.
- Transport: the end of the stream reaches the listeners through a timer that runs while it plays,
  every 20 ms, because posting a message is not RT-safe. So `start` takes the loop.
- Collector: a block covers its own length of time up to now. If more has passed since the last
  block or reset, it covers all of it, compressed, as JUCE does
  (`b4_a_backlog_is_compressed_into_the_block_syrp_choice`). A full queue drops the newest message
  (`b4_a_full_queue_drops_the_newest_syrp_choice`), as does a block without room; both are counted.
- Collector clocks: the device contract gives every MIDI backend its own clock, so timestamps only
  count relative to each other, lined up by the least delayed message. JUCE's timestamps are on a
  known clock.
- Change messages are also sent when the list of devices changes.

## Compared with JUCE
JUCE 9.0.4 ran the scenarios (issue #446). The transport's were run on this crate too and compared
frame by frame, the others by reading. Whatever is not in this table agreed. Each difference is
on purpose; the first two follow the spec:

| Case | JUCE | Here |
|---|---|---|
| Open device unplugged | the default device opens with its own defaults | it opens with the same settings, as far as it has them |
| Chosen device plugged in again | nothing until the next `initialise` | it opens |
| `initialise` without saved state after a choice | the choice is still saved | it is forgotten |
| Chosen setup equal to the one in use | not saved | saved |
| Gain set before the first block | ramps from 1 | starts at that gain |
| `stop` | position moves by the whole block | by the frames that were heard |
| Seek after `stop` | fades out the sound at the new position | fades out what was playing |
| New source while playing | no change message; one fading block of the new source | a message; starts at its first frame |
| Seek before 0 or past the end | reported as given | clamped to the source |
| Looping | position grows past the length | wraps |
| Prepared again | position goes back to 0 | playing goes on from there |
| Before the first prepare, no source rate | times assume 44.1 kHz | times are 0 |
| Rate correction | position up to 3 frames ahead; a short glitch after a seek | exact; none |
| `has_stream_finished` | follows the position, also without a source | whether playing stopped at the end |
| Collector, long gap and short block | drops old messages | keeps all, compressed |
| Collector, several late messages | ordered by timestamp | in order of arrival |

## Thread affinity
`AudioDeviceManager` lives on the message thread and is `!Send`. Registered callbacks run on the
device's audio thread; their `about_to_start` and `stopped` run on the message thread. MIDI input
callbacks run on the backend's MIDI thread, one at a time across all inputs.
`TransportHandle` lives on the message thread too; `PlayerHandle` is for all but the audio thread.
`MidiCollectorReader` is RT-safe; `MidiMessageCollector` locks and is for all other threads.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-devices
cargo syrp wp check WP-2.2-06
```
`tests/common/mod.rs` has a named fake backend that hands out its driver, and a logging callback.

## Known gaps
- One device serves input and output, because the contract's `AudioDevice` does. JUCE can name a
  separate input device.
- `MidiMessageCollector` does not listen to an on-screen keyboard's state, as JUCE's does. Forward
  its notes with `add_message_to_queue`.
- The scenarios in `parity/scenarios/devices/` have run on JUCE on Linux only. No tool
  compares the results with this crate automatically yet.
- `AudioWorkgroup` access is Wave 2.3's.
