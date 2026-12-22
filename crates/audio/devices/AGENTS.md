# syrp-devices

## Purpose
Layer L3 (WP-2.2-06, master plan §5.2): the backend-neutral layer an app opens audio and MIDI
devices with. Covers JUCE's `AudioDeviceManager`, `MidiMessageCollector`, `AudioSourcePlayer` and
`AudioTransportSource`. It knows only the `syrp-device-api` traits; the app registers backends.
Delivered in stacked increments: (1) opening, changing and closing a device (B1); (2) hot-plugging,
changing the type and `initialise` (B1); (3) callback mixing, meters, CPU use and the test sound
(B2); then B3 to B6.

| Path | What |
|---|---|
| `src/manager.rs` | `AudioDeviceManager` (B1). `State` does the work, behind the `RefCell` of `Shared` |
| `src/setup.rs` | `DeviceSetup`: the contract's setup plus the device, with open fields; `resolve` fills them in |
| `src/wildcard.rs` | Device name patterns for `initialise` |
| `src/error.rs` | `DevicesError` (`SYRP-DEVICE-0600`..`0602`; `0600`..`0649` are reserved here) |

## Ledger rows
juce_audio_devices/AudioDeviceManager, juce_audio_devices/MidiMessageCollector,
juce_audio_devices/AudioSourcePlayer, juce_audio_devices/AudioTransportSource

## Invariants
- `State::device` is `Some` only while the device is open and running.
- A setup is resolved and checked against the new device before the old one is stopped.
- The same device keeps its handle when its settings change: some drivers load only once.
- Hot-plug changes reach `State` through a `Broadcaster` that is only ever sent to synchronously,
  so none are coalesced. Those that find the state borrowed wait in `Shared::unhandled`.

## Open questions (Syrp's choices, compare with the harness)
JUCE's documentation is silent on all of these.
- Default sample rate: the lowest from 44.1 kHz up. Default buffer size: the smallest from 480
  frames up. (`b1_a_setup_fills_in_defaults_and_changes_one_setting_at_a_time_syrp_choice`)
- A setup that cannot work leaves the current device playing.
- Changing the type opens the new type's default device if a device was open
  (`b1_changing_the_type_opens_its_default_device_syrp_choice`).
- Without a current type, `initialise` uses the first type that has a device. Name patterns ignore
  case.
- `select_default_on_failure` also covers a preferred setup; JUCE documents it for saved state.
- Only a device the user chose is reopened after a replug, and not if the app closed it meanwhile.
- Change messages are also sent when the list of devices changes.

## Thread affinity
`AudioDeviceManager` lives on the message thread and is `!Send`.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-devices
cargo syrp wp check WP-2.2-06
```
`tests/common/mod.rs` has a named fake backend that hands out its driver.

## Known gaps
- One device serves input and output, because the contract's `AudioDevice` does. JUCE can name a
  separate input device.
- Later increments of this WP: audio callbacks (the device plays silence), meters, CPU use, the
  test sound, MIDI, saved state, the player and the transport.
- `AudioWorkgroup` access is Wave 2.3's.
