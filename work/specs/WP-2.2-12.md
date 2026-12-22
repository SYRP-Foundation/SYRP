# WP-2.2-12: syrp-midi-coremidi: CoreMIDI backend with virtual ports and UMP

## Purpose
Wave 2.2 item 12: `syrp-midi-coremidi`, the macOS MIDI backend from master plan §6 ("CoreMIDI with UMP protocol"), implementing the frozen `syrp-device-api` MIDI traits (WP-0.2-05) for MIDI 1.0, as JUCE's `MidiInput`, `MidiOutput` and `MidiDeviceInfo` documentation describes them. The contract has no UMP endpoints or virtual ports yet (its "Known gaps"), so this crate also exposes them as inherent API in the shape this spec names, shared with WP-2.2-13 and 14, for a later `syrp-midi-io` and contract change to lift. Behaviour comes from JUCE's documentation and Apple's public CoreMIDI documentation. CoreMIDI's virtual endpoints work with no hardware, which gives CI real loopback tests. This WP creates `syrp-midi-coremidi`. Delivery: 3 PRs, each at most 1,200 changed lines (B1–B2, then B3, then B4–B5).

## Behaviour
- B1. OS-neutral core and errors: conversion between CoreMIDI event lists (UMP words) and `syrp_midi::MidiMessage`s, including SysEx7 reassembly across packets and lists and splitting large outgoing SysEx, and conversion between host time and seconds, is plain Rust tested on every OS with synthetic word streams; it uses the contract's UMP codecs rather than its own tables. Errors carry the `OSStatus` in a `CoreMidiError` (codes `SYRP-DEVICE-0700` to `SYRP-DEVICE-0799` in `errors/device.toml`); trait methods map them to the nearest `DeviceError` variant (a contract gap, listed under "Known gaps"). Every `unsafe` block has a `// SAFETY:` comment.
- B2. `CoreMidiDeviceType` implements `MidiDeviceType`: inputs are sources and outputs are destinations; `DeviceId` comes from the endpoint's unique id (persistent), the name from its display name, as JUCE's `MidiDeviceInfo` documentation describes the identifier and name. The client is created on first use. Inputs open with the MIDI 1.0 protocol and deliver timestamped messages on CoreMIDI's thread, with timestamps in seconds on the host clock; outputs send immediately. Setup notifications (endpoints added or removed) reach the `DeviceChangeNotifier` as `Added` and `Removed`; an open port whose endpoint disappears stops delivering and later sends return `Disconnected`.
- B3. Virtual ports (JUCE's `createNewDevice` for inputs and outputs): inherent `create_virtual_input(name)` makes a virtual destination that other apps send to and that delivers to a `MidiInputCallback`; `create_virtual_output(name)` makes a virtual source that other apps receive from. Both return objects implementing the contract's `MidiInput` / `MidiOutput` and are removed on drop.
- B4. UMP, inherent and named alike in WP-2.2-13 and 14: `ump_endpoints() -> Vec<UmpEndpointInfo>` (id, name, protocol, and the UMP endpoint and function-block information where the running macOS reports it, else `None`), `open_ump_input(id, callback receiving &UmpPacket plus a timestamp)`, `open_ump_output(id)` with `send(&UmpPacket)`, and `create_virtual_ump_endpoint(name, info)` where the running macOS supports it (checked at run time; the minimum version is UNVERIFIED and recorded once known; otherwise a coded "unsupported" error). Packets pass through unchanged: this crate does not translate between MIDI 1.0 and MIDI 2.0 protocols.
- B5. Tests: B1 conversion tests on every OS (SysEx split and reassembly at every boundary, running timestamps, malformed words give coded errors, never panics; proptest over random message sequences). On macOS CI, real CoreMIDI with no hardware: a virtual output opened by the backend's own input delivers every message kind and multi-packet SysEx exactly, a virtual input receives from the backend's own output, removing a virtual endpoint produces `Removed`, and the UMP path loops back MIDI 2.0 packets where virtual UMP endpoints are available. If the CoreMIDI client cannot be created on the runner, these skip with a message. Device-lab tests, `#[ignore = "device-lab"]`: a MIDI 2.0 device's endpoint and function-block information, a hardware loopback cable, and unplug while open.

## Platforms
macOS is required. iOS shares CoreMIDI and is compile-checked where the merge-queue cross-compile exists; BLE pairing UI is not here. On Linux and Windows the crate builds with only the B1 core, whose tests run there.

## Not in this WP
`syrp-midi-io`'s cross-platform front-ends and sessions, MIDI-CI (`syrp-midi-ci`, Wave 2.3), MIDI 1.0 to 2.0 protocol translation (WP-2.1-09), BLE MIDI and network sessions.

## Third-party crates (candidates)
The implementer verifies the current version, licence (against `deny.toml`'s allow list), maintenance and build needs of each before adding it, and records them in the crate `AGENTS.md`:
- `objc2-core-midi` and `objc2-core-foundation` (each Zlib OR Apache-2.0 OR MIT), target-gated to Apple platforms; preferred because they expose the event-list and UMP APIs.
- `coremidi` (MIT; master plan §4.2 names 0.9) only if it covers the event-list API; record the choice.

## Crate setup
Create `crates/audio/midi-coremidi/` with `Cargo.toml` (inherit `version`, `edition`, `rust-version`, `repository`, `authors`, `publish` from the workspace; `[lints] workspace = true`), `[package.metadata.syrp] layer = "L3"` and `wp = "WP-2.2-12"`, an `AGENTS.md` following `docs/agents/crate-agents-template.md`, and `src/lib.rs`. Workspace members are globbed, so no root edit is needed. Dependencies: `syrp-device-api`, `syrp-midi`, `syrp-error`, and the target-gated crates above (explicit versions; list them in `deps_added`).
Licence: `license = "AGPL-3.0-only OR BUSL-1.1"`.

## Rules that apply to every WP
- Clean room: work only from this spec, the master plan (`docs/design/master-plan.md`) and public JUCE *documentation* for behaviour. Never fetch or recall JUCE source code.
- Name every test after the behaviour it proves, prefixed with its id, for example `b3_try_push_fails_when_full`.
- Run `cargo syrp wp show WP-2.2-12` first and `cargo syrp wp check WP-2.2-12` last. A PR is ready only when that command exits 0.
- Shared files (workspace `Cargo.toml`, CI, `deny.toml`) are not yours. If you need a new third-party dependency in `[workspace.dependencies]`, declare it with an explicit version in your crate's own `Cargo.toml` and list it in the PR front matter `deps_added`; the adversarial verifier reviews it.
