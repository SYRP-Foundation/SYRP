# syrp-audio-workgroup

## Purpose
Audio workgroups for audio threads (master plan §4.10, §5.4). Covers JUCE's `AudioWorkgroup` and
`WorkgroupToken` as their class documentation describes them.

| Module | What |
|---|---|
| `workgroup.rs` | `AudioWorkgroup`, `WorkgroupToken` |
| `os/` | One backend per OS: the only `unsafe` code |

## Ledger rows
juce_audio_basics/AudioWorkgroup, juce_audio_basics/WorkgroupToken

## Invariants
- Off Apple systems `RawWorkgroup` and `RawToken` have no values, so workgroups are empty by
  construction and callers need no platform branches.
- The `os_workgroup` functions are found with `dlsym`: linking them would stop programs from
  starting before macOS 11. A missing function means every workgroup is empty.
- Tokens stay on their thread (`!Send`): the OS aborts the process when another
  thread leaves, or when a thread exits while joined.

## Thread affinity
Any thread; a token belongs to the thread that made it. Joining and leaving are not RT-safe.
Cloning an `AudioWorkgroup` does not allocate.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-audio-workgroup
cargo clippy -p syrp-audio-workgroup --all-targets --target aarch64-apple-darwin -- -D warnings
```
`tests/apple_workgroup.rs` needs macOS but no audio device.

## Dependencies
- `libc` (MIT OR Apache-2.0): `dlsym` and error numbers, on Apple systems.

## Open questions (Syrp's choices, for the parity harness)
- An empty workgroup's `max_parallel_threads()` is 0, "no recommendation".
- Joining a second workgroup on one thread is an error; JUCE's `join` with an engaged token
  leaves the first one instead. Here, drop the first token.

## Known gaps
- Later increments of WP-2.3-11: promoting a running thread (B3, B5), the rtkit fallback on Linux
  (B4), worker threads and `AudioWorkgroupContext` (B6), allocation and device-lab tests (B7).
- `syrp-device-api` and `syrp-plugin-api` cannot hand a workgroup to a callback or processor yet;
  backends expose it inherently until a contract-change WP adds it.
