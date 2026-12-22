# syrp-thread

## Purpose
The L2 threading layer (master plan §5.2, §5.4): named threads with cooperative exit
signalling, notification and timed stop, priorities and realtime scheduling, `WaitableEvent`,
`SpinLock`, `ThreadPool`, `HighResolutionTimer` and `TimeSliceThread`. Covers JUCE's Thread,
ThreadPool, WaitableEvent, SpinLock, HighResolutionTimer, TimeSliceThread and TimeSliceClient;
JUCE's other locks map to `std` (`docs/migration/locks.md`). Platform code is in
`src/os/` (one module per OS: `linux.rs`, `apple.rs`, `windows.rs`, plus `other.rs`, which
refuses everything). Behaviour comes from the WP spec and the public JUCE class documentation only.

## Ledger rows
juce_core/Thread, juce_core/ThreadPool, juce_core/ThreadPoolJob, juce_core/ThreadPoolOptions,
juce_core/WaitableEvent, juce_core/SpinLock, juce_core/CriticalSection, juce_core/ReadWriteLock,
juce_core/ThreadLocalValue, juce_core/HighResolutionTimer, juce_core/TimeSliceThread,
juce_core/TimeSliceClient

## Invariants
- A thread is never killed. `ThreadHandle::stop` signals, waits, joins; on timeout it returns
  `SYRP-THREAD-0001` and detaches. `Drop` does the same with the builder's drop timeout
  (`DEFAULT_DROP_TIMEOUT`, 5 s) and reports nothing.
- `finished` is set by a guard on the spawned thread, so it also flips when the body panics.
- Once the exit signal is raised, `ThreadContext::wait` returns `true` immediately. Notifications
  do not queue: one flag, consumed by the next wait.
- Priority and realtime requests are applied on the new thread before its body runs; `spawn`
  waits for the outcome. Refusals become `SchedulingStatus::Refused`, never a spawn failure.
- The per-OS mapping table lives in the `priority` module rustdoc; keep it in step with
  `src/os/`.
- Every `unsafe` block has a `// SAFETY:` comment (clippy `undocumented_unsafe_blocks`).
- `WaitableEvent` and `SpinLock` take their atomics, mutex, condvar and cell from `src/sync.rs`,
  which swaps in `loom` under `--cfg loom`, so the models check the shipped code. `loom` is
  only a dependency under `cfg(loom)`.
- `WaitableEvent` is one `bool` behind a mutex: signals do not count, auto-reset clears it in
  the wait that returns `true`, `signal` notifies one waiter (auto) or all (manual).
- `ThreadPool` keeps every job in one map behind one mutex; a worker takes the job out of its
  entry while running it, which is what stops a job running on two threads at once. Remove
  calls on a running job only mark it (`removed`, plus the interrupt flag); the worker drops
  it when it returns. Jobs and user closures are dropped and filtered with the lock released.
- Dropping a `ThreadPool` waits for running jobs with no time limit (workers use
  `drop_timeout(Duration::MAX)`); a job that ignores `should_exit` hangs the drop.
- `HighResolutionTimer` keeps one thread for its whole life; `stop` pauses it and
  `set_interval` restarts it. Deadline arithmetic is the pure `hires::Schedule` (tick `k` at
  `anchor + k × interval`; after a callback, jump to the first deadline after now, skipping
  the missed ones); keep it pure so its unit tests stay deterministic. Every `stop` and
  `set_interval` bumps a generation counter that makes the thread re-anchor. The thread waits on
  a condvar until 25 ms before a deadline, then on `os::PreciseSleeper` (not interruptible).
  `in_callback` is cleared by the thread, or by `AliveGuard` if the callback panics, so `stop`
  from another thread can wait on it without hanging. Drop on the timer thread detaches.
- `TimeSliceThread` keeps clients in one `Vec` (add order) behind one mutex; the worker picks
  the minimum `(due is None, due, rank)` among entries that hold their client, so `rank` (add
  order, or negative after `move_to_front`) breaks ties. Like `ThreadPool`, the worker takes the
  client out of its entry while it runs; `remove_client` on a running client marks it and
  waits for the worker to hand it back through `returned`. Clients are dropped with the lock
  released. `stop` and drop bump `epoch`; a worker exits once the epoch is not the one it
  started with, so a worker left behind by a timed-out stop never runs beside a new one.
  With an injected clock (`with_clock`, doc-hidden) the worker re-reads time every 1 ms.
- `SpinLock::try_lock` is one compare-and-swap and must stay free of system calls; `lock`
  spins with doubling backoff for 7 rounds, then yields. It is not re-entrant.

## Thread affinity
Any thread. Nothing here is RT-safe except `ThreadContext::thread_should_exit` (one atomic
load) and `SpinLock::try_lock` (one compare-and-swap, but a spin lock still blocks a realtime
thread behind a preempted holder); `notify`, `wait`, `is_running` and every `WaitableEvent`
call take a short mutex, as do all `ThreadPool` methods. `ThreadPool` methods may be called
from inside a job, except waiting on that same job. `set_current_thread_*` act on the calling
thread only. `HighResolutionTimer` methods may be called from any thread, including its own
callback; `stop` from another thread blocks until a running callback returns.
`TimeSliceThread` methods may be called from any thread, including its clients;
`remove_client` from another thread blocks while that client is mid-slice.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-thread
cargo clippy -p syrp-thread --all-targets --target x86_64-apple-darwin
cargo clippy -p syrp-thread --all-targets --target x86_64-pc-windows-msvc
# loom models of WaitableEvent (B3) and SpinLock (B5):
RUSTFLAGS="--cfg loom" CARGO_TARGET_DIR=target/loom cargo test -p syrp-thread --release --test loom
# HighResolutionTimer jitter benchmark (B3; not run by CI):
cargo test -p syrp-thread --release --test hires -- --ignored --nocapture
```
Recorded jitter (10 ms timer, 5 s, lateness from a grid that starts just before the timer's
anchor, so the minimum is mostly thread start-up):

| Platform | Date | Min | Median | p99 |
|---|---|---|---|---|
| Linux (container, 4 cores, shared, root so `SCHED_FIFO` granted) | 2026-12-22 | 135-258 µs | 165-317 µs | 356-422 µs |
| macOS | not measured yet | | | |
| Windows | not measured yet | | | |

Realtime, raised-priority and affinity tests accept "granted" or the documented refusal, since
CI runners usually lack `RLIMIT_RTPRIO` and `CAP_SYS_NICE`. Timer tests use loose bounds
(B3 of WP-1.1-07) because macOS coalesces ordinary waits and Windows rounds them to ~15.6 ms.

## Known gaps
WP-1.1-06 is complete (B1-B6, codes 0001-0007). `syrp-rt` is not a dependency: nothing here
needs its lock-free types yet. The loom models are not wired into CI yet, and the migration pages
are not linked from `docs/SUMMARY.md` (a shared file).
`errors/thread.toml` is not yet in the CLI's embedded catalogue.
WP-1.1-07 is complete (B1-B6; no new codes: `TimeSliceThread` reuses 0001 and 0002). The
timer's realtime request uses the starting interval and is not renewed by `set_interval`. macOS
and Windows jitter numbers are not recorded yet. `remove_client` has no timeout: a slice that
never returns blocks it.
