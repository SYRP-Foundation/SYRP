# syrp-audio-workgroup

## Purpose
Audio workgroups and real-time scheduling for audio threads (master plan §4.10, §5.4). Covers
JUCE's `AudioWorkgroup` and `WorkgroupToken` as their class documentation describes them, and
promotes threads that `syrp-thread` did not spawn, with a way back.

| Module | What |
|---|---|
| `workgroup.rs` | `AudioWorkgroup`, `WorkgroupToken` |
| `promote.rs` | `RealtimeRequest`, `promote_current_thread`, `RtPromotion`, `SchedulingGrant` |
| `worker.rs` | `spawn_audio_worker`, `AudioWorkgroupContext`, `WorkgroupSubscription`, `WorkgroupMembership` |
| `os/rtkit.rs`, `os/rtkit_bus.rs` | What to ask rtkit, over the private `RtKitBus` trait; its D-Bus client |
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
- rtkit is asked only after `SCHED_FIFO` gave `EPERM`, only at promotion time, and from a thread
  of its own because `zbus::block_on` panics inside zbus's runtime.
- rtkit refuses a process whose soft or hard `RLIMIT_RTTIME` is above its maximum, so both are
  lowered first, for good.
- A worker changes workgroup only in `WorkgroupMembership::refresh`, never by itself: leave, then
  join. `Shared::generation` changes only under the lock, so a refresh cannot miss a change.
- The priority mappings are `syrp_thread::priority`'s; keep them in step.

## Thread affinity
Any thread; a token or promotion belongs to the thread that made it. Joining, leaving, promoting
and undoing are not RT-safe, though only joining and promoting may allocate (`tests/no_alloc.rs`).
`AudioWorkgroupContext` changes on the message thread; `refresh` is one atomic load when nothing
changed.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-audio-workgroup
cargo clippy -p syrp-audio-workgroup --all-targets --target aarch64-apple-darwin -- -D warnings
cargo clippy -p syrp-audio-workgroup --all-targets --target x86_64-pc-windows-msvc -- -D warnings
```
Scheduling tests skip with a message where the OS refuses real-time scheduling. As root on Linux
they all run, with `SCHED_FIFO` rather than rtkit. `b4_a_real_rtkit_...` needs a system bus with
rtkit and a policy that allows the user; without them it skips with the reason.
`tests/apple_workgroup.rs` needs macOS but no audio device.

On a real machine: `cargo test -p syrp-audio-workgroup --test device_lab -- --ignored`.

## Dependencies
- `libc` (MIT OR Apache-2.0): scheduler calls, Mach thread policies and `dlsym`.
- `zbus` 6.8.0 (MIT, Rust 1.89, active), Linux only: the rtkit call. Pure Rust, no system library.
  Only its `comms` and `default-rt` features: no proxies, services or Tokio. `serde` (MIT OR
  Apache-2.0) only names a bound in its API.
- `windows-sys` (MIT OR Apache-2.0): MMCSS.

## Open questions (Syrp's choices, for the parity harness)
- An empty workgroup's `max_parallel_threads()` is 0, "no recommendation".
- An empty workgroup in a `RealtimeRequest` is ignored on every OS.
- When rtkit refuses real-time, the nice level asked for is -10, or rtkit's minimum if higher.
- `RealtimeRequest::for_audio` expects half a block of work per block.
- Joining a second workgroup on one thread is an error; JUCE's `join` with an engaged token
  leaves the first one instead. Here, drop the first token.

## Known gaps
- In a container with its own process ids rtkit does not know the thread, and refuses. The
  desktop portal's Realtime interface, for sandboxed apps, is not used.
- WP-2.3-11 is complete (B1-B7). The device-lab tests have not run on real hardware yet.
- `syrp-device-api` and `syrp-plugin-api` cannot hand a workgroup to a callback or processor yet;
  backends expose it inherently until a contract-change WP adds it.
- macOS drops the QoS class of a promoted thread, and it does not come back.
