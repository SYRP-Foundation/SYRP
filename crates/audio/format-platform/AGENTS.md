# syrp-format-platform

## Purpose
Audio files decoded by the operating system behind the `syrp-format-api` contract: JUCE's
`CoreAudioFormat` (AudioToolbox, macOS and iOS) and `WindowsMediaAudioFormat` (Media Foundation,
Windows). On other targets the crate is empty. The format manager, DirectShow, encoding on
Windows and memory-mapped readers are out of scope.

| Module | What |
|---|---|
| `bridge.rs` | `StreamBridge`: a `ReadSeek` as positioned reads for OS callbacks |
| `error.rs` | `PlatformError`, codes `SYRP-FORMAT-0400` to `0406` (range reserved to `0449`) |
| `layout.rs` | Core Audio channel labels and `WAVEFORMATEXTENSIBLE` masks to a `ChannelSet` |

## Ledger rows
juce_audio_formats/CoreAudioFormat, juce_audio_formats/WindowsMediaAudioFormat (neither is
built yet).

## Invariants
- `StreamBridge` latches the first I/O error and refuses reads until `take_error`. A backend
  calls `take_error` after every OS call and reports that error instead of the OS status.
- A panic in the caller's stream never unwinds through OS frames: the bridge catches it.
- `FormatError` is frozen, so `PlatformError` converts into it with its own code at the start
  of the reason text (`Io` stays `FormatError::Io`). OS status codes are always kept.
- A file layout maps to a named `ChannelSet` only when its speakers match exactly, in any
  order; the reader then reorders. Anything else is discrete, in file order.

## Thread affinity
The bridge is `Send` and used by one thread at a time. Nothing here is RT-safe.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-format-platform
```
The tests of these modules run on every OS.

## Open questions (Syrp's choices, for the parity harness)
- Core Audio's surround pair (labels 5, 6) is the side pair, and the rear pair when a
  "surround direct" pair (10, 11) is present. Headphone left and right map to stereo.

## Known gaps
- Both formats: the next increments of WP-2.2-04 add AudioToolbox (B2, B3), then Media
  Foundation (B4), then the remaining tests and the parity scenarios (B5, B6).
