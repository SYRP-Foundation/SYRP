# syrp-crypto

## Purpose
Hashes and compatibility ciphers (master plan §4.13, L2 Headless extras): JUCE's MD5 (`Md5`),
SHA256 (`Sha256`), Whirlpool (`Whirlpool`) and BlowFish (`BlowFish`), over RustCrypto crates.
Behaviour comes from the public JUCE class documentation only.

## Ledger rows
juce_cryptography/MD5, juce_cryptography/SHA256, juce_cryptography/Whirlpool,
juce_cryptography/BlowFish

## Invariants
- No RustCrypto type appears in the public API.
- The digests are plain `Copy` values. `Default` is all zeros, as JUCE documents for its
  default constructors; it is not the hash of empty data.
- Stream hashing starts at the current position, retries `Interrupted` reads, and returns no
  partial hash after a failure.
- `BlowFish` accepts 1 to 72 key bytes. RustCrypto's own constructor stops at 56, so the key
  schedule goes through its `bcrypt` feature, which adds no dependency.
- `encrypt` always pads (1 to 8 bytes). `decrypt` checks the padding before it writes, so a
  failed call leaves the buffer unchanged.
- No `unsafe`; never depend on `rsa`, `ring` or `aws-lc-rs`.

## Thread affinity
Everything is any-thread (`Send + Sync`). Nothing is meant for the audio thread. Not
constant-time.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-crypto
```

## Known gaps
- `Primes` and `RSAKey` (B3 to B5) come in this WP's next increment.
- `from_file` on the digests waits for `syrp_io`'s `File` (WP-1.1-04).
- JUCE's `MD5::fromUTF32`, documented as being for backward compatibility only, is left out.

## Observed JUCE behaviour
From the differential harness (WP-0.1-11, SYRP issue 217), JUCE 9.0.4:
- `BlowFish` buffers are ECB with PKCS#7 padding and little-endian words, pinned by
  `b2_buffers_match_observed_juce_output`.
- Divergence: a failed `decrypt` for bad padding leaves the buffer unchanged here; JUCE
  overwrites it.

## Open questions
- `BlowFish` with an empty key is an error here; JUCE's behaviour has not been observed.
