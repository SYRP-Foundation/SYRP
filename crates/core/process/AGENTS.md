# syrp-process

## Purpose
The L2 process layer (master plan §5.2): `ChildProcess` launches a program and captures its
output. `InterProcessLock`, `DynamicLibrary` and `Process` follow. Covers JUCE's ChildProcess,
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
WP-1.1-08 increment 1 (B1). Still to come: `InterProcessLock` (B2), `DynamicLibrary` (B3) and
`Process` (B4). `ChildProcessCoordinator` and `ChildProcessWorker` belong to `syrp-ipc`.
