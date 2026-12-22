# WP-2.2-10: syrp-audio-alsa: ALSA PCM backend

## Purpose
Wave 2.2 item 10: `syrp-audio-alsa`, the Linux ALSA backend from master plan §6, implementing the frozen `syrp-device-api` traits (WP-0.2-05) for JUCE's ALSA device type as the `AudioIODeviceType` documentation describes it. It uses alsa-lib's PCM API and runs its own real-time thread. Behaviour comes from JUCE's documentation and the public alsa-lib documentation. alsa-lib's own `null` and `file` plugins give CI a real PCM path with no sound card. This WP creates `syrp-audio-alsa`. Delivery: 3 PRs, each at most 1,200 changed lines (B1–B2, then B3–B4, then B5).

## Behaviour
- B1. Seam and errors: device logic (hardware and software parameter negotiation, the period loop, conversion between ALSA sample formats and `AudioBlock`s, xrun and suspend recovery, duplex handling) is written against a private `Pcm` trait. The Linux implementation calls alsa-lib; a `MockPcm` implements it on every OS. Errors carry the negative errno in an `AlsaError` (codes `SYRP-DEVICE-0400` to `SYRP-DEVICE-0499` in `errors/device.toml`) returned by inherent methods; trait methods map them to the nearest `DeviceError` variant (a contract gap, listed under "Known gaps"). Every `unsafe` block has a `// SAFETY:` comment.
- B2. `AlsaDeviceType` implements `AudioDeviceType` with the name the documentation gives, and lists devices the way the documentation describes (sound-card devices, and whether PCM plugin devices from the name hints are also listed; where the documentation leaves it open, pin Syrp's choice with a `b2_..._syrp_choice` test and list it under "Open questions" in the crate `AGENTS.md`). `DeviceId` is the ALSA device string plus the card's persistent id rather than its index; names come from the card and device names. Channel counts, rates and period sizes come from the hardware-parameter ranges; the period count is Syrp's choice (listed).
- B3. Open and run: interleaved read/write access, sample format by preference (float, 32-bit, 24-bit in 32, packed 24-bit, 16-bit), rate and period negotiated with nearest-value calls and checked against the request (a mismatch is `UnsupportedSetup`); input and output on the same card are linked so they start together, otherwise they run independently from the output's period clock with a pre-allocated input FIFO and a bounded drop-or-repeat drift rule (Syrp's, listed). `start` runs a `syrp-thread` real-time thread (falling back to normal priority with a logged warning when the process may not raise it); the loop never allocates or locks. Underruns and overruns are recovered and counted as xruns; a suspended device is resumed or re-prepared; a vanished device stops with `Disconnected` and its callback gets `stopped`. Latency is reported as the buffer size in frames plus the delay alsa-lib reports at start.
- B4. Hot-plug: card arrival and removal are watched off the audio thread (an inotify watch on the sound device directory, Syrp's mechanism, listed) and reach the `DeviceChangeNotifier` as `Added` and `Removed`.
- B5. Tests: `MockPcm` tests on every OS for B2–B4 (negotiation fallbacks, period-count choice, xrun and suspend recovery, duplex drift over a scripted clock offset) and the loop under the `syrp_rt::no_alloc` guard. On Linux CI, real alsa-lib tests that need no sound card: a device opened from a configuration string using the `file` plugin for capture (reading a raw file the test wrote) and playback (writing a raw file) proves the data path is exact for each sample format, and the `null` plugin proves start, run and stop for 100 periods. The tests skip with a message if alsa-lib is not installed; the PR files a change request for the CI image to install the alsa-lib development package if it is missing. Device-lab tests, `#[ignore = "device-lab"]`: hardware loopback latency within ±1 buffer of the measured value, USB unplug while running, and duplex on one card.

## Platforms
Linux is required; the backend exists only on Linux (Android uses AAudio later). On macOS and Windows the crate builds with only the OS-neutral logic and `MockPcm`, and B5's mock tests run there.

## Not in this WP
ALSA MIDI (WP-2.2-14), JACK and PipeWire (WP-2.2-11), memory-mapped PCM access, the ALSA mixer and `SystemAudioVolume`.

## Third-party crates (candidates)
The implementer verifies the current version, licence (against `deny.toml`'s allow list), maintenance and build needs of each before adding it, and records them in the crate `AGENTS.md`:
- `alsa` (Apache-2.0 OR MIT; master plan §4.1 names 0.12) over `alsa-sys` (MIT), target-gated to Linux. They link the system's alsa-lib (libasound, LGPL-2.1) dynamically; the crate `AGENTS.md` records this, and the PR flags it for the licence review against master plan §4 policy 1.
- `inotify` (ISC) for B4, or direct `libc` calls.

## Crate setup
Create `crates/audio/audio-alsa/` with `Cargo.toml` (inherit `version`, `edition`, `rust-version`, `repository`, `authors`, `publish` from the workspace; `[lints] workspace = true`), `[package.metadata.syrp] layer = "L3"` and `wp = "WP-2.2-10"`, an `AGENTS.md` following `docs/agents/crate-agents-template.md`, and `src/lib.rs`. Workspace members are globbed, so no root edit is needed. Dependencies: `syrp-device-api`, `syrp-audio-api`, `syrp-rt`, `syrp-thread`, `syrp-error`, and the target-gated crates above (explicit versions; list them in `deps_added`).
Licence: `license = "AGPL-3.0-only OR BUSL-1.1"`.

## Rules that apply to every WP
- Clean room: work only from this spec, the master plan (`docs/design/master-plan.md`) and public JUCE *documentation* for behaviour. Never fetch or recall JUCE source code.
- Name every test after the behaviour it proves, prefixed with its id, for example `b3_try_push_fails_when_full`.
- Run `cargo syrp wp show WP-2.2-10` first and `cargo syrp wp check WP-2.2-10` last. A PR is ready only when that command exits 0.
- Shared files (workspace `Cargo.toml`, CI, `deny.toml`) are not yours. If you need a new third-party dependency in `[workspace.dependencies]`, declare it with an explicit version in your crate's own `Cargo.toml` and list it in the PR front matter `deps_added`; the adversarial verifier reviews it.
