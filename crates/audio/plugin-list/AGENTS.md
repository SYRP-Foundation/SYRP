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
| KnownPluginList | `KnownPluginList` (internal `Mutex`, `Send + Sync`), `SortMethod`, `PluginTree` |
| AudioPluginFormat | `PluginFormatHandler` (not `PluginFormat`: the contract's enum has that name) |
| AudioPluginFormatManager | `FormatManager` |
| (test double) | `FakeFormat`, feature `test-support` |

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

- `KnownPluginList`: `add_type` replaces a duplicate in place; change callbacks (`on_change`) run once
  per changing call, on the calling thread, after the lock is released (a callback may use the list; a callback already running is skipped for
  changes made inside it, so it cannot deadlock). `==` copies one side out before locking the other.
  Sorting compares case-insensitively; default order is by name; most-recently-used is by
  `last_info_update_time`, newest first; ties keep their order, backwards reverses the comparison.
- `create_tree` does not reorder the list; its indices point into `types()`. Plugins with no folder
  or an empty key go to a folder `Unknown` (category, manufacturer, format) or the root (path).
- Saved list: `KNOWNPLUGINS` with `PLUGIN` and `BLACKLISTED file=` children, golden `known_list.xml`.
  A bad root or child leaves the list unchanged.

- `PluginFormatHandler` has no instance creation: the host crates (WP-2.3-06 to 2.3-10) add it and
  return their own `HostedPlugin`. `FormatManager::find_all_types_for_file` skips blacklisted files,
  tries each format whose `file_might_contain_plugins` says yes, adds what it finds to the list, and
  returns the first failure only when nothing was found.
- `FakeFormat` scripts descriptions, failures (`SYRP-PLUGIN-0104`), delays and crashes (a panic) per
  file; it counts scans. Tree goldens: `tests/golden/tree_*.json`, rewritten by `SYRP_BLESS=1`.

## Split with WP-2.3-13
This crate is the data and the format trait. WP-2.3-13 adds `scan` (directory walking, the
dead-man's-pedal file, the scanner process) on top of `PluginFormatHandler`, `KnownPluginList`
and `FakeFormat`; it should reuse `PluginListError::ScanFailed` and add its own codes from 0105.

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
Complete after increment 4 (B1-B6). Creating plugin instances, directory scanning and the scanner
process are other WPs.
