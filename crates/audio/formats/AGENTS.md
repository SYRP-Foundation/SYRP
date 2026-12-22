# syrp-formats

## Purpose
Layer L3 (WP-2.2-05, master plan §5.2): turns codecs into something an app plays. Covers JUCE's
`AudioFormatManager`, `AudioSubsectionReader`, `BufferingAudioReader`,
`MemoryMappedAudioFormatReader`, `AudioFormatReaderSource`, `BufferingAudioSource`,
`SamplerSound` and `SamplerVoice`.
Delivered in stacked increments: (1) B1 manager; (2) B2 reader wrappers; (3) B4 memory-mapped reader and
`ReaderSource`; (4) `BufferingAudioSource` (rest of B3); (5) B5 sampler; (6) the
parity scenarios of B6 (its tests come with each increment).

| Path | What |
|---|---|
| `src/manager.rs` | `AudioFormatManager` (B1): registration, sniffing, `Loan` (gives the stream back when a format refuses it) |
| `src/subsection.rs` | `SubsectionReader` (B2) |
| `src/buffering_reader.rs` | `BufferingReader` (B2): direct-mapped block cache filled by a `TimeSliceClient` |
| `src/mapped.rs` | `MemoryMappedReader` (B4) over `syrp_io::MemoryMappedFile` |
| `src/reader_source.rs` | `ReaderSource` (B3) |
| `src/buffering_source.rs` | `BufferingAudioSource` (B3): the same cache as sequence locks over atomics (`Ring`) |
| `src/sampler.rs` | `NoteSet`, `SamplerSound`, `Sampler`, `SamplerVoice<S>` (B5) for `VoicePool` |
| `src/error.rs` | `FormatsError` (`SYRP-FORMAT-0500`..`0506`; `0500`..`0549` are reserved here) |

## Ledger rows
juce_audio_formats/AudioFormatManager, juce_audio_formats/AudioSubsectionReader,
juce_audio_formats/BufferingAudioReader, juce_audio_formats/MemoryMappedAudioFormatReader,
juce_audio_formats/AudioFormatReaderSource,
juce_audio_basics/BufferingAudioSource, juce_audio_formats/SamplerSound,
juce_audio_formats/SamplerVoice

## Invariants
- The only codecs this crate knows are WAV, AIFF and FLAC, each behind a default feature. Others
  are added by the caller or by the `syrp` facade.
- Block `i` of a buffered file lives in slot `i % slots`. The window is `slots` consecutive
  blocks, so no two of its blocks share a slot.
- The background client owns the wrapped reader and calls it without holding the lock.
- A client is never removed by its owner: the `TimeSliceThread` is only borrowed at
  construction, so dropping the owner sets `closed` and the client returns `Slice::Done`.
- `BufferingAudioSource`: only the client writes a slot. A slot is playable when its sequence is
  even, its index is the wanted block, its generation is that of the last prepare, and its loop
  mode matches (or the block lies inside the source). The audio thread checks the sequence again
  after copying and plays silence if it moved. No `unsafe`: samples are `AtomicU32` bits.
- Sample memory is allocated at construction, and failure is `SYRP-FORMAT-0503` (`0506` for a
  sampler sound).
- `SamplerVoice<S>` does the interpolation in `S`. Position (`f64`) and envelope (`Adsr<f32>`) are
  per lane: an `Adsr` pack cannot return one lane to silence when its voice is stolen. Voices find
  their sound by index, so starting a note touches no reference count.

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
- `ReaderSource` copies the file's last channel into extra output channels
  (`b3_reader_source_copies_the_last_channel_into_extra_ones_syrp_choice`), and stops its position
  at the end when not looping, as `MemoryAudioSource` does.
- `MemoryMappedReader` differs in mechanism: JUCE asks the format for a dedicated reader
  (`createMemoryMappedReader`), and the contract has no such hook, so any format reads the mapped
  bytes as a stream. The whole file is mapped at once, and the section only says which frames may
  be read. Opening is `unsafe`, as `MemoryMappedFile::open` is: nobody may change the file.
- `BufferingAudioSource` moves its position on past frames that were not loaded in time, and does
  not move it while unprepared. Prefilling waits for the first block, not the whole buffer, and
  for at most five seconds.
- Sampler: the first sound with the note plays
  (`b5_the_first_sound_with_the_note_plays_syrp_choice`), only one sound per note; the first two
  channels of a file are used; a single output gets the mean of a stereo sound
  (`b5_one_output_gets_the_mean_of_a_stereo_sound_syrp_choice`); the velocity (0 to 1) is the gain;
  the last frame is interpolated towards silence; the pitch wheel does nothing. JUCE's
  documentation is silent on all of these.

## Thread affinity
- Audio thread: `BufferingAudioSource::{get_next_audio_block, set_next_read_position,
  set_looping}` and its getters; `SamplerVoice` except `prepare`, creation and dropping.
- Everything else: any thread but the audio thread. Readers and `ReaderSource` do I/O or lock.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-formats
cargo syrp wp check WP-2.2-05
```
`tests/common/mod.rs` has a made-up reader with a hook that can block or fail a read. Parity
scenarios (inputs only) are in `parity/scenarios/formats/manager/` and `.../sampler/`, each
described by its `scenario.schema.json`; `SYRP_BLESS=1 cargo test -p syrp-formats --test scenarios`
writes their input files again.

## Known gaps
- The background client polls every 5 ms when idle, because nothing can wake it (the audio
  thread must not lock); a jump is noticed up to that much later.
- The scenarios have no harness results yet. If JUCE's sampler interpolates differently, the
  sampler scenarios change to the `resample` tolerance and the gap is listed here.
- `Ring` has a stress test but no loom model.
- `AudioTransportSource` is WP-2.2-06.
