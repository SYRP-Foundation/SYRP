# syrp-unlock

## Purpose
Licence key files (master plan §5.2, L2 Headless extras): JUCE's `KeyGeneration`
(`key_generation`), and the offline half of `OnlineUnlockStatus::applyKeyFile`
(`decode_key_file`, `KeyFileDetails::unlocks`), which Wave 5.1's `OnlineUnlockStatus` reuses.

## Ledger rows
juce_product_unlocking/KeyGeneration

## Invariants
- The key-file layout is JUCE's, because products in the field decode the files with JUCE. It
  is written down in the `key_generation` module documentation. Every fact there comes from
  output of JUCE 9.0.4 recorded in SYRP issue 275; never add one from memory.
- `tests/data/juce_9_0_4_generated.jsonl` is recorded JUCE output, one line per step of
  `parity/scenarios/unlock/key_file/generate.json`. Never edit it to make a test pass.
- The encoded XML has its own writer, because JUCE writes characters outside ASCII as decimal
  references and `syrp_var::xml` does not. Decoding uses `syrp_var::xml`.
- Only the text after the last `#` counts when decoding; the readable lines are never trusted.
- `unlocks` checks machine and expiry, not the product: callers compare `app_name`.
- `KeyFileDetails` and `UnlockError` never hold or show a key.

## Thread affinity
Everything is any-thread (`Send + Sync`). Nothing is meant for the audio thread.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-unlock
```

## Known gaps
- `OnlineUnlockStatus`, `OnlineUnlockForm`, `TracktionMarketplaceStatus`, machine-id discovery
  and all network access: Wave 5.1.
- JUCE's `keyGenerationAppMain` has no equivalent function.
- The JUCE runs behind the tests were made on Linux only.

## Divergences from observed JUCE behaviour
`tests/apply.rs` lists them step by step (`DIVERGES`).
- `unlocks` is false once an expiring file is out of date. JUCE accepts the file and leaves the
  check to the application.
- JUCE refuses a file whose user name or e-mail address is empty; it decodes here.
- JUCE skips stray characters in the block and accepts another XML tag, a missing `app`, a
  missing or malformed `date`, and `mach` with `expiryTime`; these are errors here.
