# syrp-audio-workgroup

## Purpose
Audio workgroups and real-time scheduling for audio threads (master plan §4.10, §5.4). Covers
JUCE's `AudioWorkgroup` and `WorkgroupToken` as their class documentation describes them, and
promotes threads that `syrp-thread` did not spawn, with a way back.

| Module | What |
|---|---|
| `workgroup.rs` | `AudioWorkgroup`, `WorkgroupToken` |
| `promote.rs` | `RealtimeRequest`, `promote_current_thread`, `RtPromotion`, `SchedulingGrant` |
| `os/` | One backend per OS: the only `unsafe` code |

## Ledger rows
juce_audio_basics/AudioWorkgroup, juce_audio_basics/WorkgroupToken

## Invariants
- Off Apple systems `RawWorkgroup` and `RawToken` have no values, so workgroups are empty by
  construction and callers need no platform branches.
- The `os_workgroup` functions are found with `dlsym`: linking them would stop programs from
  starting before macOS 11. A missing function means every workgroup is empty.
- Tokens and promotions stay on their thread (`!Send`): the OS aborts the process when another
  thread leaves, or when a thread exits while joined.
- `RtPromotion` leaves the workgroup before it restores the scheduling (field order).
- A scheduling refusal is a grant value; a failed workgroup join is an error, and then the
  scheduling is undone too.
- Linux never lowers a thread that is already real-time, and carries `SCHED_RESET_ON_FORK` over:
  clearing it needs a privilege.
- The priority mappings are `syrp_thread::priority`'s; keep them in step.

## Thread affinity
Any thread; a token or promotion belongs to the thread that made it. Joining, leaving, promoting
and undoing are not RT-safe. Cloning an `AudioWorkgroup` does not allocate.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-audio-workgroup
cargo clippy -p syrp-audio-workgroup --all-targets --target aarch64-apple-darwin -- -D warnings
cargo clippy -p syrp-audio-workgroup --all-targets --target x86_64-pc-windows-msvc -- -D warnings
```
Scheduling tests skip with a message where the OS refuses real-time scheduling. As root on Linux
they all run. `tests/apple_workgroup.rs` needs macOS but no audio device.

## Dependencies
- `libc` (MIT OR Apache-2.0): scheduler calls, Mach thread policies and `dlsym`.
- `windows-sys` (MIT OR Apache-2.0): MMCSS.

## Open questions (Syrp's choices, for the parity harness)
- An empty workgroup's `max_parallel_threads()` is 0, "no recommendation".
- An empty workgroup in a `RealtimeRequest` is ignored on every OS.
- `RealtimeRequest::for_audio` expects half a block of work per block.
- Joining a second workgroup on one thread is an error; JUCE's `join` with an engaged token
  leaves the first one instead. Here, drop the first token.

## Known gaps
- Later increments of WP-2.3-11: the rtkit fallback on Linux (B4), worker threads and
  `AudioWorkgroupContext` (B6), allocation and device-lab tests (B7).
- `syrp-device-api` and `syrp-plugin-api` cannot hand a workgroup to a callback or processor yet;
  backends expose it inherently until a contract-change WP adds it.
- macOS drops the QoS class of a promoted thread, and it does not come back.
