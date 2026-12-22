# syrp-format-opus

## Purpose
Ogg Opus files behind the `syrp-format-api` contract: `OpusAudioFormat` (JUCE's
`OpusAudioFormat`, new in JUCE 9.0.3). Ogg pages (RFC 3533) and `OpusHead` (RFC 7845) are parsed
here; decoding and encoding use libopus through `opus-codec`. Opus in
Matroska/WebM, raw Opus packets, Ogg Vorbis (WP-2.2-01) and the format manager (WP-2.2-05) are
out of scope.

Modules: `lib.rs` (the format: name, extension, writable rates, `can_read`), `error.rs`
(`OpusError`, codes `SYRP-FORMAT-0300` to `0307`), `ogg.rs` (pages, CRC, resync, packets),
`head.rs` (`OpusHead`), `toc.rs` (packet duration from the table of contents), `reader.rs`
(spec, length, decoding, seeking, lost-page concealment), `tags.rs` (`OpusTags` and base64),
`writer.rs` (20 ms frames, paged output).

## Metadata mapping
JUCE's `OpusAudioFormat` documentation names these metadata keys; Syrp reads and writes them as
Vorbis comment fields (names case-insensitive on read):

| JUCE key | Contract item | Field |
|---|---|---|
| `id3title` | `Tag::Title` | `TITLE` |
| `id3artist` | `Tag::Artist` | `ARTIST` |
| `id3album` | `Tag::Album` | `ALBUM` |
| `id3comment` | `Tag::Comment` | `COMMENT` (`DESCRIPTION` also read) |
| `id3date` | `Tag::Date` | `DATE` |
| `id3genre` | `Tag::Genre` | `GENRE` |
| `id3trackNumber` | `Tag::TrackNumber` | `TRACKNUMBER` |
| `encoder` | `Tag::Encoder` | `ENCODER` |

`COPYRIGHT` maps to `Tag::Copyright`; other fields (including `R128_TRACK_GAIN` and
`R128_ALBUM_GAIN`, kept, not applied) are `Tag::Custom`; `METADATA_BLOCK_PICTURE` is
`Other` holding the decoded block; the vendor string is `Other("vendor", bytes)`, first.

## Ledger rows
juce_audio_formats/OpusAudioFormat. Scenarios: `parity/scenarios/formats/opus/` (`read.json`, `write.json`, inputs written by
`tests/scenarios.rs`; `SYRP_BLESS=1` regenerates them). Tolerance `lossy-decode`; sample rate,
channels, length and metadata exact.

## Invariants
- Granule positions are the coordinate: the first sample of the first audio packet is at the
  start offset, output starts `pre_skip` after it. A seek lands on a page boundary that starts
  with a whole packet at least 240 ms (11,520 samples; RFC 7845 asks for 80 ms, which measured only 20 to 26 dB against a long read) before the target; a read within 1 s after
  the decoder position decodes forward instead of seeking.
- A page-sequence gap is concealed by libopus for up to 120 ms, then silence; the position comes
  from the next page's granule, so the length never changes.
- Reported rate is 48 kHz, 32-bit float, whatever `OpusHead`'s input rate says.
- `length = last granule - start offset - pre_skip`; the start offset is the first audio page's
  granule less its own packets' duration (RFC 7845 section 4.5), saturating at 0.
- Header packets end on a page boundary; the first audio page does not continue a packet.
- Sizes from the file are bounded by the input length or a cap (header packets 16 MiB, audio
  packets 1 MiB) and allocated with `try_reserve_exact`.
- Errors are `OpusError`, codes `SYRP-FORMAT-0300` to `0349`; `FormatError` is frozen, so the
  code leads the reason text. Never a panic on damaged input.

## Dependencies and licences
`opus-codec` 0.2.0 (MIT OR Apache-2.0) replaces the spec's candidate `opus` 0.4 +
`audiopus_sys` (board ruling, 2026-12-22): the safe `opus` wrapper has no multistream decoder
or encoder, which families 1 and 255 need, and `audiopus_sys` directly would add `unsafe`. It
builds the bundled libopus (BSD-3-Clause) with CMake; its build script needs `bindgen`
(BSD-3-Clause, libclang), `cmake`, `pkg-config` and `sha2`. No `unsafe` in this crate.

## Thread affinity
Any thread; readers are `Send`. No RT-safety claim: decoding allocates per page.

## Stability
experimental.

## How to test
`cargo syrp test --crate syrp-format-opus`.

## Syrp choices (`syrp_choice`)
- Reader rate 48 kHz (the public docs say an Opus stream always decodes at 48000 Hz).
- Writer: a stream serial fixed at `SYRP`, bitrate list, a tag Vorbis cannot name is skipped, a
  field without `=` is skipped on read, tags are lossy UTF-8, R128 gains not applied.
- Name `"Opus"`, extension `opus`, the bitrate list in `quality_options()`, writer rates
  8/12/16/24/48 kHz and 32-bit float only: the public documentation lists none of these.
- Seeks land within a lossy-decode tolerance (SNR above 20 dB against a long read), not exactly.
- Only the first logical stream is read. A first audio page with granule -1 gives start offset 0.

## Open questions
Whether JUCE's reader trims the pre-skip and applies the output gain (the public documentation
is silent); Syrp will do both, as RFC 7845 requires.

## Known gaps
JUCE's public documentation says its
writer resamples input to 48 kHz; this crate rejects rates libopus cannot encode instead (board
ruling), and resampling can follow once a resampler crate exists. The harness scenario will show
the difference.
