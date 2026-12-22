# WP-1.1-17: syrp-io: zip entry CRC-32 checks on read and Unix permission bits on extraction

## Purpose
A small follow-up to WP-1.1-05 (`work/specs/WP-1.1-05.md`), whose crate `AGENTS.md` lists two gaps that matter for correctness: entry streams do not check the stored CRC-32, so a corrupt archive reads without an error, and extraction drops Unix permission bits, so extracted scripts lose their execute bit. Both are additive to `ZipFile` in `syrp-io`. Model: mechanical (Sonnet). Delivery: 1 PR, at most 1,200 changed lines.

## Behaviour
- B1. CRC on read: the stream returned by `create_stream_for_entry` computes CRC-32 over the decompressed bytes and, when the caller reads to the end, compares it with the entry's stored CRC; a mismatch makes that final read return a coded error (`SYRP-IO-0007`, new in `errors/io.toml`) instead of end-of-stream. A caller that stops early sees no error. `uncompress_to` and `uncompress_entry` read every entry to the end, so a corrupt entry fails extraction with that code, and the partially written file is removed. Tests: an archive whose stored CRC is altered by one bit fails; one whose data byte is altered fails; a valid Zip64 archive passes.
- B2. Unix permissions: when an entry's "version made by" says Unix and its external attributes carry a mode, extraction on Unix applies the permission bits (masked with `0o777`, never set-uid, set-gid or sticky) after writing the file; on other platforms, and for entries without a Unix mode, nothing changes. `ZipBuilder::add_file` on Unix records the file's mode in the external attributes. A builder option, `ZipBuilder::store_permissions(bool)` (default on), turns that off. Tests on Unix: an executable file survives a build and extract round trip with its execute bit; a set-uid bit in a crafted archive is not applied.
- B3. Docs: update `crates/core/io/AGENTS.md`: remove the two gaps from "Not done", describe the CRC rule and the permission mask, and add the new error code to the invariants.

## Not in this WP
Zip64 writing and encrypted entries (out of scope in WP-1.1-05), and checking JUCE's own behaviour on a bad CRC (an oracle scenario, listed on the board).

## Third-party crates (candidates)
`crc32fast` (MIT OR Apache-2.0) if `syrp-io` does not already have a CRC-32 through `flate2`; record the choice.

## Rules that apply to every WP
- Clean room: work only from this spec, the master plan (`docs/design/master-plan.md`) and public JUCE *documentation* for behaviour. Never fetch or recall JUCE source code.
- Name every test after the behaviour it proves, prefixed with its id, for example `b1_flipped_crc_bit_fails_at_end`.
- Run `cargo syrp wp show WP-1.1-17` first and `cargo syrp wp check WP-1.1-17` last. A PR is ready only when that command exits 0.
- Shared files (workspace `Cargo.toml`, CI, `deny.toml`) are not yours. If you need a new third-party dependency in `[workspace.dependencies]`, declare it with an explicit version in your crate's own `Cargo.toml` and list it in the PR front matter `deps_added`; the adversarial verifier reviews it.
