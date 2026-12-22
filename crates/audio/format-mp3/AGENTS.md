# syrp-format-mp3

## Purpose
MP3 files behind the `syrp-format-api` contract: `Mp3AudioFormat` (JUCE's `MP3AudioFormat`),
read-only. Layer III decoding wraps `symphonia-bundle-mp3` (MPL-2.0, unmodified); the frame
header parse, frame scan, Xing/Info/VBRI frame counts and random access are this crate's own.
Metadata (`id3.rs`) is parsed here too.

Modules: `lib.rs` (format, `can_read`), `header.rs` (frame header, ID3v2 length), `scan.rs`
(resynchronising frame scan, Xing/Info/VBRI), `reader.rs` (decode, exact seek), `id3.rs` (ID3v2/v1/APE), `error.rs`
(`Mp3Error`, `SYRP-FORMAT-0200`..`0208`).

## Ledger rows
juce_audio_formats/MP3AudioFormat. Scenario: `parity/scenarios/formats/mp3/read.json` (inputs are the corpus plus three variants
`tests/scenarios.rs` builds; samples at `lossy-decode`, rate, channels, length and metadata `exact`;
`SYRP_BLESS=1 cargo test -p syrp-format-mp3 --test scenarios` regenerates the inputs).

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

## Metadata
The public `MP3AudioFormat` docs name no metadata keys, so the map is Syrp's: ID3v2.4/2.3/2.2
`TIT2`/`TT2` Title, `TPE1`/`TP1` Artist, `TALB`/`TAL` Album, `TCON`/`TCO` Genre,
`TDRC`/`TYER`/`TYE` Date, `COMM`/`COM` Comment, `TRCK`/`TRK` TrackNumber, `TCOP`/`TCR` Copyright,
`TSSE`/`TENC`/`TSS`/`TEN` Encoder; `TXXX` becomes `Custom(description)`, other `T***` frames
`Custom(frame id)`, every other frame `Other(id, data)` unchanged (compressed or encrypted frames
too). Several NUL-separated values join with `/`. Genre stays as written (no number-to-name table).
ID3v1 is read only when there is no ID3v2 tag (genre byte as a number, 255 omitted); an APEv2 tag
is kept whole as `Other("APE", bytes)`. Malformed tags are `0207`; a compressed v2.2 tag is `0208`.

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
`tests/fuzz.rs` flips and truncates streams under a counting allocator (peak <= 32 x input + 1 MiB).
`tests/corpus/` holds three ffmpeg/libmp3lame files (see its README); other streams are built
from the public frame layout in `tests/common/mod.rs`.

## Dependencies
- `symphonia-core` 0.6.1 and `symphonia-bundle-mp3` 0.6.1 (`mp3` feature only), MPL-2.0, used
  unmodified. If a fix is needed, carry a fork and say so in the PR.

## Known gaps
None for WP-2.2-02. Gapless trimming is an open question (above) for the harness to settle.
