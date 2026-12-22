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
| `info.rs` | Core Audio's info dictionary, markers and regions to `Metadata` |
| `apple/` | `CoreAudioFormat`; `sys.rs` holds the decoding calls, `meta.rs` the metadata calls |
| `windows/` | `WindowsMediaAudioFormat`; `api.rs` loads and starts Media Foundation, `stream.rs` is the COM stream, `tags.rs` the property store |

## Ledger rows
juce_audio_formats/CoreAudioFormat, juce_audio_formats/WindowsMediaAudioFormat. Scenarios:
`parity/scenarios/formats/platform/`, each for one OS.

## Bindings
| Crate | Version | Licence | Target |
|---|---|---|---|
| `objc2-audio-toolbox`, `objc2-core-audio-types`, `objc2-core-foundation` | 0.3.2 | Zlib OR Apache-2.0 OR MIT | macOS, iOS |
| `windows` 0.62.2, `windows-core` 0.62.2 | | MIT OR Apache-2.0 | Windows |

`windows::core::implement` (a macro of that crate) makes `ComStream` a COM object.

## Minimum OS versions
- macOS 10.4 and iOS 2.1: `ExtAudioFile` over `AudioFileOpenWithCallbacks`. Rust's own minimums
  are higher.
- Windows 7: the source reader. Media Foundation is loaded at run time, so an application still
  starts on editions without it, and opening a file fails with `SYRP-FORMAT-0406`.

## Invariants
- `StreamBridge` latches the first I/O error and refuses reads until `take_error`. A backend
  calls `take_error` after every OS call and reports that error instead of the OS status.
- A panic in the caller's stream never unwinds through OS frames: the bridge catches it.
- `FormatError` is frozen, so `PlatformError` converts into it with its own code at the start
  of the reason text (`Io` stays `FormatError::Io`). OS status codes are always kept.
- A file layout maps to a named `ChannelSet` only when its speakers match exactly, in any
  order; the reader then reorders. Anything else is discrete, in file order.
- A seek in a lossy codec starts early (10 packets on Apple, 0.25 s on Windows) and discards,
  so that the decoder's state at the target equals that of one long read.
- Media Foundation runs while any `Session` lives; the last one stops it.
- Media Foundation gives a source opened from a stream no property store, so `tags.rs` opens
  the property handler Windows registers for the kind of file on a stream of its own.

## CoreAudioFormat metadata keys
The class documentation names four keys. Each is reported when the file has it:

| Documented key | Where the contract has it |
|---|---|
| `midiDataBase64` | `MetadataItem::Other("midi", bytes)`: the CAF `midi` chunk, not Base64 |
| `tempo` | `Tag::Custom("tempo")` |
| `timeSig` | `Tag::Custom("time signature")` |
| `keySig` | `Tag::Custom("key signature")` |

## Thread affinity
Readers are `Send` and used by one thread at a time. Nothing here is RT-safe: reading decodes,
allocates and does I/O. Media Foundation reads the stream on its own worker threads.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-format-platform
```
The backends' tests run on macOS and Windows only, with files the OS itself encodes. On Linux,
`cargo clippy -p syrp-format-platform --all-targets --target x86_64-pc-windows-msvc` (or
`aarch64-apple-darwin`) type-checks them. Windows tests skip with a message when Media
Foundation is missing.

## Open questions (Syrp's choices, for the parity harness)
- Both: the format's name and extensions; a lossy codec reports 32-bit float.
- Core Audio's surround pair (labels 5, 6) is the side pair, and the rear pair when a
  "surround direct" pair (10, 11) is present; a rear pair (33, 34) without a side pair is the
  surround pair. Headphone left and right map to stereo.
- `CoreAudioFormat` is read-only, because its documentation lists no writable rates or depths
  (`b3_format_is_read_only_syrp_choice`).
- `can_read`: any `ftyp` header counts for Core Audio; Media Foundation is not asked, only the
  signatures (`b4_can_read_knows_the_signatures_syrp_choice`).
- A Core Audio region's last marker is the loop's last frame.
- Media Foundation's length is the source's duration rounded to the nearest frame
  (`b4_durations_round_to_the_nearest_frame_syrp_choice`).

## Known gaps
- Media Foundation reports whole packets for the MPEG-4 files it writes, so the length of such
  a file can exceed the encoded audio by up to one packet.
- Tags need a property handler: a Windows without one for the file's kind reports none.
- Windows' MPEG-4 property handler does not report the iTunes copyright item (`cprt`).
