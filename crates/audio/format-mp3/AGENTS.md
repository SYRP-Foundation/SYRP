# syrp-format-mp3

## Purpose
MP3 files behind the `syrp-format-api` contract: `Mp3AudioFormat` (JUCE's `MP3AudioFormat`),
read-only. Layer III decoding wraps `symphonia-bundle-mp3` (MPL-2.0, unmodified); the frame
header parse, frame scan, Xing/Info/VBRI frame counts and random access are this crate's own.
ID3 metadata (B3) and the structure tests, fuzzing and scenarios (B4-B5) come in later increments.

Modules: `lib.rs` (format, `can_read`), `header.rs` (frame header, ID3v2 length), `scan.rs`
(resynchronising frame scan, Xing/Info/VBRI), `reader.rs` (decode, exact seek), `error.rs`
(`Mp3Error`, `SYRP-FORMAT-0200`..`0206`).

## Ledger rows
juce_audio_formats/MP3AudioFormat (scenarios in a later increment).

## Invariants
- Samples are `f32` in [-1, 1] straight from the decoder (spec: 32-bit float); `f64` reads widen.
- `FormatError` is frozen and cannot carry new codes, so `Mp3Error` converts into `InvalidData`
  or `Unsupported` with the `SYRP-FORMAT-02xx` code at the start of the reason.
- Open scans every frame header (no decoding), so cost is O(file size) I/O even when a Xing,
  Info or VBRI frame gives the count. `length() = min(declared, scanned) * samples_per_frame`.
- A frame is accepted when it follows the previous frame exactly and agrees with it, or when a
  second consistent header confirms it (resync after junk). Trailing partial frames are dropped.
- A seek decodes from far enough back that the bit reservoir (511 bytes of earlier frames) is
  full plus 2 settling frames; pre-roll decode errors are ignored. Reads after any seek equal
  one long read (property test).
- The frame index grows with `try_reserve`; nothing is sized from header fields.

## Syrp choices (pinned by `_syrp_choice` tests; the harness may revise them)
- Layer I and II are not read (`0203`). Free-format bitrate is `0201`. A change of MPEG
  version, rate or channel count is `0202`. Delay and padding are not trimmed.
- A Xing/Info/VBRI frame is not audio; a declared count above the frames present is clamped.
- `can_read` on fewer bytes than one frame plus a header decides on the first header alone.

## Open questions
Gapless trimming and Layer I/II support: settle against harness runs.

## Thread affinity
`Mp3AudioFormat` is `Send + Sync` and stateless. Readers are `Send`, used by one thread at a
time, and are not RT-safe (I/O and allocation).

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-format-mp3
```
`tests/corpus/` holds three ffmpeg/libmp3lame files (see its README); other streams are built
from the public frame layout in `tests/common/mod.rs`.

## Dependencies
- `symphonia-core` 0.6.1 and `symphonia-bundle-mp3` 0.6.1 (`mp3` feature only), MPL-2.0, used
  unmodified. If a fix is needed, carry a fork and say so in the PR.

## Known gaps
ID3 metadata (B3), structure and fuzz tests (B4), parity scenarios (B5).
