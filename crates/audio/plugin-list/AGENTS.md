# syrp-plugin-list

## Purpose
The data side of plugin scanning (master plan §5.8). `PluginDescription` is one scanned plugin
(JUCE's PluginDescription), with an identifier string, a duplicate rule and conversion from the
contract's `PluginDescriptor`. It also has an XML form. `KnownPluginList` and the format trait and manager
follow in later increments. Directory scanning and the out-of-process scanner are WP-2.3-13.
Behaviour comes from the WP spec and public JUCE documentation only.

## Ledger rows
juce_audio_processors_headless/PluginDescription, juce_audio_processors/KnownPluginList,
juce_audio_processors_headless/AudioPluginFormat, juce_audio_processors_headless/AudioPluginFormatManager

## Class map
| JUCE | Syrp |
|---|---|
| PluginDescription | `PluginDescription` (private fields, `with_` builders) |
| KnownPluginList, AudioPluginFormat, AudioPluginFormatManager | later increments |

## Invariants
- Fields are private (ADR 0003 D3); read with getters, set with `with_` builders.
- `is_duplicate_of` ignores names, versions and times.
- Errors are `PluginListError` (`SYRP-PLUGIN-0100` to `0149`, `errors/plugin.toml`).

## Syrp choices (`syrp_choice`)
- `identifier_string()`: `format-name-filehash-uid`; name non-alphanumerics become `_`; file hash is
  FNV-1a 32 over the UTF-8 bytes as written; hash and uid are 8 lowercase hex digits. Pinned by
  `b1_identifier_string_syrp_choice`.
- `is_duplicate_of`: same format and file, and uids equal, or a non-zero deprecated uid equal to
  the other's uid or deprecated uid.
- `from_descriptor`: uid is FNV-1a of the descriptor id; channel counts stay 0.

- XML element and attribute names are Syrp's own, pinned by `tests/golden/description.xml`. Unknown
  attributes are ignored; `name`, `format`, `file` are required; times keep milliseconds.
- `from_descriptor` sets `descriptive_name` to the plain name; a longer description from the contract,
  if it gains one, belongs there.

## Open questions
- Whether a JUCE-compatible XML reader is worth adding: the parity scenario
  `parity/scenarios/processors/plugin-list/` asks JUCE for its XML so the ledger can show the gap.

## Thread affinity
Any thread. Nothing here is RT-safe.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-plugin-list
```

## Known gaps
Increments 1-2 (B1, B2). `KnownPluginList` (B3, B4) and the format trait, manager and `FakeFormat`
(B5, B6) follow.
