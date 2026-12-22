# syrp-formats

## Purpose
Layer L3 (WP-2.2-05, master plan §5.2): turns codecs into something an app plays. Covers JUCE's
`AudioFormatManager`. Delivered in stacked increments: (1) B1 manager; (2) B2 reader wrappers;
(3) B3 sources; (4) B4 memory-mapped reader; (5) B5–B6 sampler and parity scenarios.

| Path | What |
|---|---|
| `src/manager.rs` | `AudioFormatManager` (B1): registration, sniffing, `Loan` (gives the stream back when a format refuses it) |
| `src/error.rs` | `FormatsError` (`SYRP-FORMAT-0500`..`0502`; `0500`..`0549` are reserved here) |

## Ledger rows
juce_audio_formats/AudioFormatManager

## Invariants
- The only codecs this crate knows are WAV, AIFF and FLAC, each behind a default feature. Others
  are added by the caller or by the `syrp` facade.

## Open questions (Syrp's choices, compare with the harness)
- Registering a name twice replaces the format in place and returns the old one
  (`b1_registering_a_name_twice_replaces_the_format_in_place_syrp_choice`).
- The header prefix is 4,096 bytes (`HEADER_PREFIX`). A format whose `can_read` says no is not
  tried, even when the extension matches.
- Content that a format recognises but none can open is `SYRP-FORMAT-0502`, where JUCE's
  documentation gives a null reader for every failure
  (`b1_unknown_content_is_none_and_damaged_content_is_an_error_syrp_choice`).

## Thread affinity
Any thread. Readers do I/O, so none is for the audio thread.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-formats
cargo syrp wp check WP-2.2-05
```
`tests/common/mod.rs` has a made-up reader with a hook that can block or fail a read.

## Known gaps
- Later increments of this WP: the subsection and buffering readers, `ReaderSource`,
  `BufferingAudioSource`, `MemoryMappedReader`, the sampler and the parity scenarios. `AudioTransportSource` is WP-2.2-06.
