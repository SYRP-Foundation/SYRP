# syrp-events

## Purpose
The owned desktop message loops (master plan §5.5, kind 1): `EventLoop`, the loop an app runs
on its main thread. It implements the frozen `syrp_loop_api::MessageLoop` contract through the
implementer hooks (`TaskSender::new`, `CallbackGuard::new`, `MessageThread::new_unchecked`) and
adds `run`, `run_for`, `dispatch_pending`, `with_token`, `now`, `QuitHandle`,
`vblank_driver` and, on Linux, `add_fd`. Covers JUCE's MessageManager (`callAsync`, `callFunctionOnMessageThread`,
`isThisTheMessageThread`), CallbackMessage, Message and MessageListener. Behaviour comes from
the WP spec and public JUCE documentation only. WP-1.2-01 adds owned objects that work on
any `MessageLoop`: `Timer` (= `TimedCallback`), `call_after_delay`, `MultiTimer`
(`src/timer.rs`), and the flushable coalescers `Updater` and `LockingUpdater`
(`src/updater.rs`; AsyncUpdater, LockingAsyncUpdater), and `Broadcaster<T>`
(`ChangeBroadcaster` = `Broadcaster<()>`) and `ActionBroadcaster` with `Subscription` guards
(`src/broadcast.rs`). Layout: `src/event_loop.rs` is the
platform-neutral core (queue, timer schedule, dispatch pass); `src/os/` holds the backends.

## Ledger rows
juce_events/MessageManager, juce_events/MessageManagerLock (not provided, §5.5),
juce_events/CallbackMessage, juce_events/Message, juce_events/MessageListener,
juce_events/Timer, juce_events/MultiTimer, juce_events/TimedCallback, juce_events/AsyncUpdater,
juce_events/LockingAsyncUpdater, juce_events/ChangeBroadcaster, juce_events/ChangeListener,
juce_events/ActionBroadcaster, juce_events/ActionListener

## Invariants
- At most one `EventLoop` per thread (thread-local flag, `SYRP-LOOP-0004`); it is `!Send`.
- Tokens are made only by the loop, on its thread, for one dispatch pass or one `with_token`
  call, around backend callbacks under a foreign driver, or one `VBlankDriver::fire`; every
  `new_unchecked` has a `// SAFETY:` comment.
- `post` only enqueues and wakes; a pass runs the tasks queued when it starts, in order.
- Timers: monotonic clock, absolute deadlines, (due, creation id) order, periods under 1 ms
  become 1 ms, first firing one period after creation. A late timer fires once and keeps its
  phase (`next_due`), unlike `ManualLoop::advance` (deliberate, tested `b3_..._syrp_choice`).
- While a `VBlankDriver` for a peer lives, that peer's VBlank slots stay out of the schedule
  (`Timers::driven`); the last driver's drop puts them back one refresh period later.
- No `RefCell` borrow or lock is held while a callback runs or is dropped (guards re-borrow).
- Dropping the loop drops queued tasks, which wakes `post_and_wait` callers with
  `SYRP-LOOP-0003`; senders and quit handles hold only weak references.
- `Timer`/`MultiTimer` own one contract `TimerGuard` per running timer; restart replaces it
  (new phase), stop or drop drops it. The callback sits in a slot that is emptied while it
  runs, so stop, restart or drop inside it is safe and a re-entrant firing is skipped.
- `Updater`: `pending` and `posted` atomics keep at most one task queued; the callback runs
  under its mutex with a `running` flag, so `flush` inside the callback is a no-op.
  `LockingUpdater::cancel` off the message thread takes that mutex to wait for a running call.
- Broadcasters are `Send + Sync` and hold only a registry key; listener lists live in a
  thread-local registry on the message thread (weak) and in their `Subscription`s (strong).
  A delivery snapshots the listener ids, takes each closure out while it runs and skips ids
  removed meanwhile. `Broadcaster::send` keeps one pending value and at most one queued task;
  `ActionBroadcaster` posts one task per message. Posted tasks hold weak references, so
  dropping a broadcaster drops undelivered values and messages.
- `contracts/` and `syrp-loop-api` are never changed here.

## Deviations from the spec
- B5 (macOS): timers do not use `CFRunLoopTimer`s. Timer deadlines come from a one-shot
  `EVFILT_TIMER` with `NOTE_CRITICAL` on a kqueue, added to the run loop as a
  `CFFileDescriptor` run-loop source (common modes). Reason: Darwin coalesces ordinary timed
  waits (increment 1 measured condvar and plain `kevent` timeouts overshooting a 10 ms period
  on CI), run-loop timers are armed as ordinary kernel timers, and critical kqueue timers are
  exempt. Delivery under a foreign run-loop driver is unchanged. Posted tasks do use a
  `CFRunLoopSource`, as specified.

## Thread affinity
`EventLoop` and its guards and callbacks live on the message thread. `TaskSender` and
`QuitHandle` are any-thread. `Timer` and `MultiTimer` are `!Send` message-thread objects.
`Updater` and `LockingUpdater` are `Send + Sync`: `trigger`, `cancel` and `is_pending` work from
any thread, `flush` takes the token. `Broadcaster::send` and
`ActionBroadcaster::send_action_message` are any-thread; `subscribe`, `send_now` and
`dispatch_pending` take the token and panic on another loop's thread. Nothing here is RT-safe.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-events
cargo check -p syrp-events --target x86_64-apple-darwin
cargo check -p syrp-events --target x86_64-pc-windows-msvc
```
`tests/windows.rs` (B6) and `tests/macos_main_thread.rs` (B5) run only on their OS.
`tests/common/mod.rs` holds the `Driver` trait (ManualLoop: exact counts; EventLoop: loose
bounds). `tests/conformance.rs` (WP-1.1-14 B2), `tests/timers.rs`, `tests/updaters.rs` and
`tests/broadcasters.rs` (WP-1.2-01 B1-B6) run every case on both loops; add cases there, never in two places. Timing
tests use loose bounds or clock comparisons (macOS coalesces, Windows ticks at ~15.6 ms).

## Known gaps
WP-1.2-01 complete (B1-B7, increments 1-3); its migration page is
`docs/migration/timers-and-broadcasters.md`, also not yet linked from `docs/SUMMARY.md`.
WP-1.1-14 complete (B1-B9, increments 1-4). Backends: `src/os/epoll.rs` (Linux: eventfd
wake, `epoll_wait` timeout rounded up to whole ms, `add_fd`), `src/os/cfrunloop.rs` (macOS:
a `CFRunLoopSource` for wakes; timer deadlines from a `NOTE_CRITICAL` kqueue timer surfaced
through a `CFFileDescriptor`, not a `CFRunLoopTimer`, because Darwin coalesces ordinary timed
waits), `src/os/win32.rs` (message-only window, `MsgWaitForMultipleObjectsEx` under
`timeBeginPeriod(1)`), `src/os/unsupported.rs` (other targets). Backends whose OS loop can be
driven by someone else call the core back through `Poller::attach`; `Poller::arm` tells them
the next deadline (on Windows a coarse `SetTimer`, so timers also run under a modal or
nested pump; the loop's own wait takes its `WM_WAKE`/`WM_TIMER` inline and uses the precise
timeout). `add_fd` is Linux only. macOS and Windows code is compile-checked locally and run
only on CI; `tests/macos_main_thread.rs` (`harness = false`) needs the process main thread.
`on_vblank` uses a 60 Hz fallback timer per callback until `vblank_driver(peer)` takes the
peer over (`src/vblank.rs`). The migration page is `docs/migration/message-manager.md`; it is
not yet linked from `docs/SUMMARY.md`. `errors/loop.toml` codes 0004-0006 are in the existing
domain. The crate still needs adding to the nightly TSan job.
