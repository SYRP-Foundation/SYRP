# syrp-process

## Purpose
The L2 process layer (master plan §5.2): `ChildProcess` launches a program and captures its
output, `InterProcessLock` excludes other processes of the same user, `DynamicLibrary` opens
shared libraries, `Process` controls the current process. Covers JUCE's ChildProcess,
InterProcessLock, DynamicLibrary and Process. Behaviour comes from the WP spec and the public
JUCE class documentation only.

## Ledger rows
juce_core/ChildProcess, juce_core/InterProcessLock, juce_core/DynamicLibrary, juce_core/Process

## Invariants
- A child's captured streams share one OS pipe, so their writes stay in order. A detached thread
  (`src/output.rs`) drains it from the start: no wait can deadlock on a full pipe.
- Dropping a `ChildProcess` never ends the child. The drain thread keeps discarding output, so
  the child sees no broken pipe, and on Unix a detached thread collects its exit status.
- `Child` is polled under a mutex that is never held across a sleep, so `kill` works during a wait.
- Command-line splitting (`src/command_line.rs`) is Syrp's own rule set, documented on
  `start_command_line` and pinned by a vector table.
- `InterProcessLock` excludes per object, not per thread: every `lock` on an object that is held
  succeeds and counts. Two objects of one name exclude each other, also inside one process. To
  get that on Windows, where a mutex belongs to a thread, each acquisition has its own thread.
- Lock names map to OS names one-to-one (`src/lock/mod.rs`, `os_name`; long names end in a hash).
  Lock files are never deleted: removing one would let two holders lock different files.
- `Symbol` borrows its `DynamicLibrary`, so the library outlives it.
- Every `unsafe` block has a `// SAFETY:` comment and sits in `src/lock/`, `src/library.rs` or
  `src/process/`.
- `Process::open_document` checks a path before it starts anything, so tests can reach its error
  path without launching an application. Never test it with something that exists.
- Errors are `ProcessError` (`SYRP-PROCESS-*`, `errors/process.toml`) and carry the OS message.

## Thread affinity
Any thread. Nothing here is RT-safe: everything allocates, blocks or makes system calls.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-process
cargo clippy -p syrp-process --all-targets --target x86_64-pc-windows-msvc
cargo clippy -p syrp-process --all-targets --target x86_64-apple-darwin
```
Tests never run a shell: they start their own binary again and land in the ignored test
`helper_main` (`tests/common/mod.rs`).

## Known gaps
On Linux the foreground functions do nothing, because this crate has no windowing connection.
Hiding the application, dock icon visibility and privilege changes are not here. `ChildProcessCoordinator` and `ChildProcessWorker` belong to `syrp-ipc`.
