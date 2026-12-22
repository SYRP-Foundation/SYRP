# WP-2.2-13: syrp-midi-windows: WinMM and Windows MIDI Services backends

## Purpose
Wave 2.2 item 13: `syrp-midi-windows`, the Windows MIDI backends from master plan §6 ("WinMM for MIDI 1.0, plus Windows MIDI Services (UMP, multi-client) through a WinRT projection"), implementing the frozen `syrp-device-api` MIDI traits (WP-0.2-05) for MIDI 1.0, as JUCE's `MidiInput`, `MidiOutput` and `MidiDeviceInfo` documentation describes them, plus the inherent UMP and virtual-device API in the shape WP-2.2-12 B4 names. Behaviour comes from JUCE's documentation and Microsoft's public WinMM and Windows MIDI Services documentation. This WP creates `syrp-midi-windows`. Delivery: 4 PRs, each at most 1,200 changed lines (B1–B2, then B3, then B4, then B5).

## Behaviour
- B1. OS-neutral core and errors: packing and unpacking WinMM short messages, the SysEx buffer cycle (a pool of pre-allocated buffers queued to the driver, refilled after each completes, and reassembly of messages split across buffers), conversion of WinMM's millisecond timestamps to seconds on one monotonic clock (based on the performance counter read at start), and the UMP plumbing shared with B4 are plain Rust behind a private `WinMmDriver` trait, with a mock driver tested on every OS. Errors carry the `MMRESULT` or `HRESULT` in a `WindowsMidiError` (codes `SYRP-DEVICE-0800` to `SYRP-DEVICE-0899` in `errors/device.toml`); trait methods map them to the nearest `DeviceError` variant (a contract gap, listed under "Known gaps"). Every `unsafe` block has a `// SAFETY:` comment.
- B2. `WinMmDeviceType` implements `MidiDeviceType`. `DeviceId` comes from the device interface path the driver reports (persistent), never the enumeration index (the contract's invariant); names come from the device capabilities, with duplicates made unique by a rule that is Syrp's choice (pin it with a `b2_..._syrp_choice` test and list it under "Open questions" in the crate `AGENTS.md`). Inputs deliver on the WinMM callback thread, which only forwards (WinMM forbids most calls there); outputs send short messages directly and SysEx through prepared long-message buffers. WinMM has no change notifications, so device-interface arrival and removal notifications drive `Added` and `Removed` (Syrp's mechanism, listed).
- B3. `MidiServicesDeviceType` implements `MidiDeviceType` over Windows MIDI Services when its runtime is installed (checked at run time; when it is absent, `inputs()` and `outputs()` are empty and an inherent `is_available()` is false). MIDI 1.0 messages travel as UMP through the service and are converted with the contract's codecs. Endpoint add, remove and update watching drives the notifier. Which type an app should prefer when both work is Syrp's documented recommendation (Windows MIDI Services when available, as the master plan intends), listed.
- B4. UMP and virtual devices, inherent and named as in WP-2.2-12 B4: `ump_endpoints()` with endpoint and function-block information from the service, `open_ump_input`, `open_ump_output`, and `create_virtual_ump_endpoint(name, info)` through the service's virtual-device support. JUCE's legacy virtual MIDI 1.0 ports (`create_virtual_input` / `create_virtual_output`) exist only through Windows MIDI Services; with WinMM alone they return a coded "unsupported" error, as WinMM has no virtual ports.
- B5. Tests: mock tests on every OS for B1–B2 (short-message packing for every status, SysEx across buffer boundaries with buffer recycling, timestamp conversion, duplicate-name rule) and proptests over random message sequences. On Windows CI: WinMM enumeration succeeds (not a count), and if an output exists, opening and sending succeeds; Windows MIDI Services tests run only when its runtime is installed, using its loopback endpoints for an exact round trip of MIDI 1.0 and MIDI 2.0 packets, and skip with a message otherwise. Device-lab tests, `#[ignore = "device-lab"]`: a hardware loopback cable through WinMM, a MIDI 2.0 device through the service, and unplug while open.

## Platforms
Windows is required; the backends exist only on Windows. On Linux and macOS the crate builds with only the B1 core and mocks, and their tests run there.

## Not in this WP
`syrp-midi-io`'s cross-platform front-ends, MIDI-CI, protocol translation (WP-2.1-09), the older WinRT `Windows.Devices.Midi` API, BLE MIDI.

## Third-party crates (candidates)
The implementer verifies the current version, licence (against `deny.toml`'s allow list), maintenance and build needs of each before adding it, and records them in the crate `AGENTS.md`:
- `windows` (MIT OR Apache-2.0) with the multimedia (WinMM), device-notification and WinRT features, target-gated to Windows.
- Windows MIDI Services is not in the `windows` crate's metadata (UNVERIFIED). If so, generate a projection with `windows-bindgen` (MIT OR Apache-2.0) from the metadata file Microsoft publishes with the Windows MIDI Services SDK (check that file's licence; record it), commit the generated code with its generator command, and load the runtime dynamically so machines without it still work.
- `midir` (MIT; master plan §4.2's MIDI 1.0 fallback) is not needed if B2 is native; do not add it unless the PR explains why.

## Crate setup
Create `crates/audio/midi-windows/` with `Cargo.toml` (inherit `version`, `edition`, `rust-version`, `repository`, `authors`, `publish` from the workspace; `[lints] workspace = true`), `[package.metadata.syrp] layer = "L3"` and `wp = "WP-2.2-13"`, an `AGENTS.md` following `docs/agents/crate-agents-template.md`, and `src/lib.rs`. Workspace members are globbed, so no root edit is needed. Dependencies: `syrp-device-api`, `syrp-midi`, `syrp-error`, and the target-gated crates above (explicit versions; list them in `deps_added`).
Licence: `license = "AGPL-3.0-only OR BUSL-1.1"`.

## Rules that apply to every WP
- Clean room: work only from this spec, the master plan (`docs/design/master-plan.md`) and public JUCE *documentation* for behaviour. Never fetch or recall JUCE source code.
- Name every test after the behaviour it proves, prefixed with its id, for example `b3_try_push_fails_when_full`.
- Run `cargo syrp wp show WP-2.2-13` first and `cargo syrp wp check WP-2.2-13` last. A PR is ready only when that command exits 0.
- Shared files (workspace `Cargo.toml`, CI, `deny.toml`) are not yours. If you need a new third-party dependency in `[workspace.dependencies]`, declare it with an explicit version in your crate's own `Cargo.toml` and list it in the PR front matter `deps_added`; the adversarial verifier reviews it.
