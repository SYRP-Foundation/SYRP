# syrp-crypto

## Purpose
Hashes and compatibility ciphers (master plan §4.13, L2 Headless extras): JUCE's MD5 (`Md5`),
SHA256 (`Sha256`), Whirlpool (`Whirlpool`) and BlowFish (`BlowFish`) over RustCrypto crates, and
Primes (`Primes`) and RSAKey (`RsaKey`) over `syrp_maths::BigInteger`.
Behaviour comes from the public JUCE class documentation only.

## Ledger rows
juce_cryptography/MD5, juce_cryptography/SHA256, juce_cryptography/Whirlpool,
juce_cryptography/BlowFish, juce_cryptography/Primes, juce_cryptography/RSAKey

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
- Every big number in the API is a `syrp_maths::BigInteger`; no other bignum dependency.
- Seeded primes and key pairs are deterministic, pinned by `b4_seeded_primes_are_pinned`: do
  not change how `RandomBits` turns seeds into bits. It hashes the output of one `Random` per
  seed with SHA-256, because a single `Random` holds only 64 bits.
- `RsaKey` is raw RSA for key files, never network-facing. Its `Debug` hides the numbers.
- `apply_to_value` works digit by digit in base "modulus", least significant first, joining
  the results in the opposite order (JUCE's documented example code does the same). Multiples
  of the modulus therefore do not round-trip; values below it do.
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
- `from_file` on the digests waits for `syrp_io`'s `File` (WP-1.1-04).
- JUCE's `MD5::fromUTF32`, documented as being for backward compatibility only, is left out.

## Open questions
For the differential harness (WP-0.1-11); the JUCE documentation does not say.
- `BlowFish` buffer padding: PKCS#7 is Syrp's choice, pinned by
  `b2_buffer_padding_is_pkcs7_syrp_choice`.
- `BlowFish` buffer layout: ECB with big-endian words is Syrp's choice, pinned by
  `b2_buffer_blocks_are_big_endian_ecb_syrp_choice`.
- `BlowFish` with an empty key is an error here.
- `RsaKey` text is `exponent,modulus` in lower-case hex: the comma and the order are Syrp's
  choice, pinned by `b5_key_text_is_exponent_comma_modulus_syrp_choice`. WP-1.2-12 needs this
  settled before it reads JUCE keys.
- `RsaKey::create_key_pair`'s public exponent (65537) and 16-bit minimum are Syrp's choices.
