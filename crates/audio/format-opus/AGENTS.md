# syrp-format-opus

## Purpose
Ogg Opus files behind the `syrp-format-api` contract: `OpusAudioFormat` (JUCE's
`OpusAudioFormat`, new in JUCE 9.0.3). Ogg pages (RFC 3533) and `OpusHead` (RFC 7845) are parsed
here; decoding and encoding will use libopus (WP-2.2-03 increments 2 and 3). Opus in
Matroska/WebM, raw Opus packets, Ogg Vorbis (WP-2.2-01) and the format manager (WP-2.2-05) are
out of scope.

Modules: `lib.rs` (the format: name, extension, writable rates, `can_read`), `error.rs`
(`OpusError`, codes `SYRP-FORMAT-0300` to `0305`), `ogg.rs` (pages, CRC, resync, packets),
`head.rs` (`OpusHead`), `toc.rs` (packet duration from the table of contents), `reader.rs`
(spec and length; no decoding yet).

## Ledger rows
juce_audio_formats/OpusAudioFormat. Scenarios (last increment): `parity/scenarios/formats/opus/`.

## Invariants
- Reported rate is 48 kHz, 32-bit float, whatever `OpusHead`'s input rate says.
- `length = last granule - start offset - pre_skip`; the start offset is the first audio page's
  granule less its own packets' duration (RFC 7845 section 4.5), saturating at 0.
- Header packets end on a page boundary; the first audio page does not continue a packet.
- Sizes from the file are bounded by the input length or a cap (header packets 16 MiB, audio
  packets 1 MiB) and allocated with `try_reserve_exact`.
- Errors are `OpusError`, codes `SYRP-FORMAT-0300` to `0349`; `FormatError` is frozen, so the
  code leads the reason text. Never a panic on damaged input.

## Thread affinity
Any thread; readers are `Send`.

## Stability
experimental.

## How to test
`cargo syrp test --crate syrp-format-opus`.

## Syrp choices (`syrp_choice`)
- Reader rate 48 kHz (the public docs say an Opus stream always decodes at 48000 Hz).
- Name `"Opus"`, extension `opus`, the bitrate list in `quality_options()`, writer rates
  8/12/16/24/48 kHz and 32-bit float only: the public documentation lists none of these.
- Only the first logical stream is read. A first audio page with granule -1 gives start offset 0.

## Open questions
Whether JUCE's reader trims the pre-skip and applies the output gain (the public documentation
is silent); Syrp will do both, as RFC 7845 requires.

## Known gaps
Decoding and seeking (increment 2), tags and the encoder (increment 3), the remaining tests and
parity scenarios (increment 4). Until then `create_reader` reads no samples and `create_writer`
is refused.
