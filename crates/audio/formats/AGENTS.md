# syrp-formats

## Purpose
Layer L3 (WP-2.2-05, master plan §5.2): turns codecs into something an app plays. Covers JUCE's
`AudioFormatManager`, `AudioSubsectionReader` and `BufferingAudioReader`. Delivered in stacked
increments: (1) B1 manager; (2) B2 reader wrappers; (3) B3 sources; (4) B4 memory-mapped reader;
(5) B5–B6 sampler and parity scenarios.

| Path | What |
|---|---|
| `src/manager.rs` | `AudioFormatManager` (B1): registration, sniffing, `Loan` (gives the stream back when a format refuses it) |
| `src/subsection.rs` | `SubsectionReader` (B2) |
| `src/buffering_reader.rs` | `BufferingReader` (B2): direct-mapped block cache filled by a `TimeSliceClient` |
| `src/error.rs` | `FormatsError` (`SYRP-FORMAT-0500`..`0503`; `0500`..`0549` are reserved here) |

## Ledger rows
juce_audio_formats/AudioFormatManager, juce_audio_formats/AudioSubsectionReader,
juce_audio_formats/BufferingAudioReader

## Invariants
- The only codecs this crate knows are WAV, AIFF and FLAC, each behind a default feature. Others
  are added by the caller or by the `syrp` facade.
- Block `i` of a buffered file lives in slot `i % slots`. The window is `slots` consecutive
  blocks, so no two of its blocks share a slot.
- The background client owns the wrapped reader and calls it without holding the lock.
- A client is never removed by its owner: the `TimeSliceThread` is only borrowed at
  construction, so dropping the owner sets `closed` and the client returns `Slice::Done`.
- Sample memory is allocated at construction, and failure is `SYRP-FORMAT-0503`.

## Open questions (Syrp's choices, compare with the harness)
- Registering a name twice replaces the format in place and returns the old one
  (`b1_registering_a_name_twice_replaces_the_format_in_place_syrp_choice`).
- The header prefix is 4,096 bytes (`HEADER_PREFIX`). A format whose `can_read` says no is not
  tried, even when the extension matches.
- Content that a format recognises but none can open is `SYRP-FORMAT-0502`, where JUCE's
  documentation gives a null reader for every failure
  (`b1_unknown_content_is_none_and_damaged_content_is_an_error_syrp_choice`).
- `SubsectionReader` and `BufferingReader` pass metadata through unchanged, so cue positions
  still count from the start of the source file
  (`b2_wrappers_pass_the_spec_and_metadata_through_syrp_choice`).
- A buffered read that runs out of time returns `Ok` with silence and is counted by
  `timed_out_reads()`; JUCE's `readSamples` returns a `bool`
  (`b2_a_read_that_times_out_is_silent_and_counted_syrp_choice`).
- An error of the wrapped reader is returned once by the first read that needs the block, then
  the block is loaded again.

## Thread affinity
Any thread. Readers do I/O or take locks, so none is for the audio thread.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-formats
cargo syrp wp check WP-2.2-05
```
`tests/common/mod.rs` has a made-up reader with a hook that can block or fail a read.

## Known gaps
- The background client polls every 5 ms when idle, because a read cannot wake it; a jump is
  noticed up to that much later.
- Later increments of this WP: `ReaderSource`, `BufferingAudioSource`, `MemoryMappedReader`, the
  sampler and the parity scenarios. `AudioTransportSource` is WP-2.2-06.
