---
juce: juce::Timer
syrp: syrp_events::Timer
notes: "Also MultiTimer, TimedCallback, Timer::callAfterDelay, AsyncUpdater, LockingAsyncUpdater, ChangeBroadcaster/ChangeListener and ActionBroadcaster/ActionListener. Timers take a loop and a MessageThread token; listeners are closures held by a Subscription guard."
status: done
---

# Timers, updaters and broadcasters

These types live in `syrp_events` and work on any `syrp_loop_api::MessageLoop`: the app's
`EventLoop`, a plugin host's loop, or `ManualLoop` in tests. They are built only on the
frozen loop contract (`MessageLoop::timer`, `TaskSender`), so code that uses them behaves the
same on all three.

| JUCE | Syrp | Notes |
|---|---|---|
| `Timer` (override `timerCallback`) | `Timer::new(closure)` | The closure is the callback. Owned, restartable, `!Send`. |
| `Timer::startTimer (ms)` | `timer.start(&lp, mt, Duration)` | Restarting resets the phase; a zero interval stops it. |
| `Timer::startTimerHz (hz)` | `timer.start_hz(&lp, mt, hz)` | `0` stops it. |
| `Timer::stopTimer()` | `timer.stop(mt)` | Inside the callback: no further call. Dropping the timer also stops it. |
| `isTimerRunning()`, `getTimerInterval()` | `is_running()`, `interval() -> Option<Duration>` | `None` while stopped, where JUCE reports 0. |
| `TimedCallback` | `TimedCallback` (an alias of `Timer`) | Every Syrp timer already takes a closure. |
| `Timer::callAfterDelay (ms, fn)` | `call_after_delay(&lp, mt, delay, f) -> TimerGuard` | Keep the guard until it fires: dropping it cancels the call (JUCE's cannot be cancelled). |
| `MultiTimer` (override `timerCallback (int id)`) | `MultiTimer::new(\|mt, id\| ...)` | `start(&lp, mt, id, interval)`, `stop(mt, id)`, `stop_all(mt)`, `is_running(id)`, `interval(id)`. Ids due together fire in start order. |
| `AsyncUpdater` | `Updater::new(sender, f)` | `trigger()` (any thread, coalesced), `cancel()`, `is_pending()`, `flush(mt)` for `handleUpdateNowIfNeeded`. Dropping cancels. |
| `AsyncUpdater` without a flush | `syrp_loop_api::Coalescer` | The contract's minimal form: trigger, cancel, is_pending. |
| `LockingAsyncUpdater` | `LockingUpdater::new(sender, f)` | After `cancel()` returns on another thread, no callback runs or starts. On the message thread it returns at once. |
| `ChangeBroadcaster` | `Broadcaster<()>` (`ChangeBroadcaster`), or `Broadcaster<T>` to carry a value | `send(value)` from any thread coalesces and delivers the last value; `send_now(mt, v)` is `sendSynchronousChangeMessage`; `dispatch_pending(mt)` is `dispatchPendingMessages`. |
| `ChangeListener`, `addChangeListener`, `removeChangeListener` | `broadcaster.subscribe(mt, \|mt, v\| ...) -> Subscription` | Dropping the `Subscription` removes the listener, also from inside its own callback. |
| `ActionBroadcaster::sendActionMessage` | `ActionBroadcaster::send_action_message(s)` | Every message is delivered, in send order; nothing coalesces. |
| `ActionListener` | `actions.subscribe(mt, \|mt, message: &str\| ...)` | Same subscription rules as `Broadcaster`. |

## Why a Syrp timer needs a loop and a token

A JUCE `Timer` reaches a global message manager behind the scenes, so `startTimer` takes only
an interval. Syrp has no global loop: the loop is a value (an app's `EventLoop`, the host's
loop in a plugin, a `ManualLoop` in a test), and several can exist in one process. Passing
`&dyn MessageLoop` says which loop schedules the timer, so a test can run it on virtual time
and a plugin never touches the host app's state by accident.

The `&MessageThread` token is the proof, checked at compile time, that the caller is on that
loop's message thread. JUCE runs timer callbacks on the message thread; Syrp also requires
starting and stopping timers there (Syrp's choice) and makes it a type requirement rather than
a convention. Code already on the
message thread has a token from its callback; tests get one with `with_token`.

```rust
use std::time::Duration;
use syrp_events::Timer;
use syrp_loop_api::ManualLoop;

let lp = ManualLoop::new();
let blink = Timer::new(|_mt| println!("blink"));
lp.with_token(|mt| blink.start(&lp, mt, Duration::from_millis(500)));
assert_eq!(lp.advance(Duration::from_secs(2)), 4);
```

## Listeners are closures

JUCE listeners are objects that implement an interface and must be removed before they are
deleted. A Syrp listener is a closure, and the `Subscription` returned by `subscribe` owns the
registration: store it next to the state the closure uses, and dropping that state removes the
listener. Listeners need not be `Send`, even though `send` works from any thread: deliveries
are posted to the message thread, where the listeners live.

Listeners run in subscription order. One added during a delivery misses that delivery; one
removed during a delivery is not called after its removal.
