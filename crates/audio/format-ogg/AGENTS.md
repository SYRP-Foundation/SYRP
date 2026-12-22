# syrp-format-ogg

## Purpose
Ogg Vorbis files behind the `syrp-format-api` contract: `OggVorbisAudioFormat` (JUCE's
`OggVorbisAudioFormat`). Ogg pages are parsed here from RFC 3533; audio packets are decoded
by `lewton` 0.10; writing goes through `vorbis_rs` (libvorbis). Vorbis comments are read and
written as `Tag`s. Opus, FLAC in Ogg and the format manager are out of scope.

| Module | What |
|---|---|
| `lib.rs` | `OggVorbisAudioFormat`: name, extensions, writable rates and depths, `can_read` |
| `page.rs` | Page headers, resynchronisation, checksums, packet assembly |
| `reader.rs` | `OggReader`: headers, length by bisection, granule-aligned decoding |
| `writer.rs` | `OggWriter`: float blocks to `vorbis_rs` in 4,096-frame chunks, VBR quality, tags |
| `tags.rs` | Vorbis comment names to and from `Tag` |
| `setup_check.rs` | Size checks on setup-header codebooks before `lewton` allocates from them |
| `error.rs` | `OggError` (`SYRP-FORMAT-0100` to `0111`), converts to `FormatError` |

## Ledger rows
juce_audio_formats/OggVorbisAudioFormat. Scenarios: `parity/scenarios/formats/ogg/` (`read.json`
reads the writer-made files in `inputs/`; `write.json` has the reference write at quality
indices 0 to 11 and both implementations decode the result), at the `lossy-decode` profile with
length and tags compared exactly.

## Invariants
- Errors are `OggError` values carrying a code in `SYRP-FORMAT-0100..=0149` (or `0001` for I/O);
  converting to `FormatError` keeps the code at the start of the reason text. Never a panic:
  `lewton` calls are also guarded by `catch_unwind`.
- Positions are granule positions. `lewton` emits a long window's flat stretch before a short
  window early, so its output runs ahead of the granule position by up to
  `(long - short) / 4` frames at a page end; `OggReader::pending` accounts for it exactly.
- A page is checksum-checked before use; page sequence gaps are `0107`.
- `lewton` reserves memory from header counts before reading the data, and an allocation failure
  aborts the process. `setup_check.rs` (codebooks) and `comment_lengths_fit` (comments) refuse
  counts the header cannot hold, found by `tests/damaged.rs`'s fuzzing.
- Sizes are checked against the input length before allocating; growth uses `try_reserve`.

## Metadata keys (for WP-1.9's compat layer)
Every key the `OggVorbisAudioFormat` documentation names, and the contract item that carries it:

| JUCE key | Contract item | Vorbis field |
|---|---|---|
| `id3title` | `Tag::Title` | `TITLE` |
| `id3artist` | `Tag::Artist` | `ARTIST` |
| `id3album` | `Tag::Album` | `ALBUM` |
| `id3comment` | `Tag::Comment` | `COMMENT` (`DESCRIPTION` is read as `Comment` too) |
| `id3date` | `Tag::Date` | `DATE` |
| `id3genre` | `Tag::Genre` | `GENRE` |
| `id3trackNumber` | `Tag::TrackNumber` | `TRACKNUMBER` |
| `encoderName` | `Tag::Encoder` | `ENCODER` |

`Tag::Copyright` (`COPYRIGHT`) has no JUCE key; Syrp adds it. The vendor string is
`MetadataItem::Other("vendor", bytes)`, first in the list when reading (Syrp's choice); writing
leaves the vendor to libvorbis. Metadata other than tags is not written.

## Thread affinity
`OggVorbisAudioFormat` is `Send + Sync` and stateless. Readers are `Send`, used by one
background thread at a time, and not RT-safe (I/O and allocation).

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-format-ogg
SYRP_BLESS=1 cargo test -p syrp-format-ogg --test scenarios   # after a writer change
```
`tests/props.rs` (seeks), `tests/damaged.rs` (byte flips and truncation, with a counting global
allocator, so its own binary) and `tests/quality.rs` (SNR per quality) are the B5 tests.
Test streams come from `vorbis_rs` (dev-dependency) or RFC 3533's page layout.

## Dependencies
- `lewton` 0.10.2, MIT OR Apache-2.0 (decoding), default features off.
- `vorbis_rs` 0.5.6, BSD-3-Clause (encoding; its `-sys` crates `aotuv_lancer_vorbis_sys` and `ogg_next_sys` are BSD-3-Clause); builds libvorbis (aoTuV/Lancer) and libogg from C
  sources through BSD-3-Clause `-sys` crates, so a C compiler is needed on every CI OS.

## Open questions (Syrp's choices, for the parity harness)
- `name()` is `"Ogg-Vorbis file"`; writable rates, bit depths (16, 24, 32) and the quality list
  are Syrp's: the public `OggVorbisAudioFormat` documentation lists no values.
- Samples are reported as 32-bit float (`b2_bits_and_kind_are_float32_syrp_choice`).
- A stream that is a single page long starts at granule 0.
- Chained streams: only the first logical stream is read (`b2_chained_streams_read_the_first_only_syrp_choice`).

## Known gaps
- `lewton` sizes some setup tables from header fields; the damaged-input test bounds the total
  (16 MiB plus 64 times the input) but this crate cannot cap `lewton`'s own allocations.
- A page whose granule position is -1 (a packet spanning the whole page) is not used as a
  seek start; the bisection skips it.
