// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B2: locks between processes, with this test binary as the other process.

mod common;

use std::time::{Duration, Instant};

use common::{helper, helper_mode};
use syrp_process::{ChildProcess, Diagnostic, InterProcessLock, ProcessError, Streams};

const GOT_IT: u32 = 20;
const TIMED_OUT: u32 = 21;
const STDERR: Streams = Streams {
    stdout: false,
    stderr: true,
};
/// Only reached by a test that is failing.
const PATIENCE: Duration = Duration::from_secs(60);
const NOW: Option<Duration> = Some(Duration::ZERO);

#[test]
#[ignore = "the child side of the other tests"]
fn helper_main() {
    let Some((mode, args)) = helper_mode() else {
        return;
    };
    let lock = InterProcessLock::new(args[0].as_str());
    let code = match mode.as_str() {
        "hold" => {
            let _guard = lock.lock(Some(PATIENCE)).unwrap();
            eprint!("held");
            std::thread::sleep(PATIENCE * 2);
            0
        }
        "try" => {
            let millis = args[1].parse().unwrap();
            eprint!("trying");
            match lock.lock(Some(Duration::from_millis(millis))) {
                Ok(_guard) => GOT_IT,
                Err(ProcessError::LockTimeout { .. }) => TIMED_OUT,
                Err(e) => panic!("{e}"),
            }
        }
        other => panic!("unknown helper mode {other}"),
    };
    std::process::exit(code.cast_signed());
}

fn name(test: &str) -> String {
    format!("syrp test/{test} {}", std::process::id())
}

/// Starts a helper and waits until it has written something.
fn started(mode: &str, args: &[&str]) -> ChildProcess {
    let child = helper(mode, args, STDERR).unwrap();
    assert!(child.read_process_output(&mut [0; 16]).unwrap() > 0);
    child
}

fn finish(child: &ChildProcess) -> Option<u32> {
    assert!(child.wait_for_process_to_finish(Some(PATIENCE)));
    child.exit_code()
}

fn is_timeout(result: Result<impl Sized, ProcessError>) -> bool {
    result.is_err_and(|e| e.code().as_str() == "SYRP-PROCESS-0007")
}

#[test]
fn b2_of_two_contending_processes_one_times_out() {
    let name = name("contend");
    let holder = started("hold", &[&name]);
    assert_eq!(finish(&started("try", &[&name, "80"])), Some(TIMED_OUT));
    assert!(is_timeout(InterProcessLock::new(name).lock(NOW)));
    holder.kill().unwrap();
}

#[test]
fn b2_a_killed_holder_releases_the_lock() {
    let name = name("killed");
    let holder = started("hold", &[&name]);
    let waiter = started("try", &[&name, "60000"]);
    std::thread::sleep(Duration::from_millis(50));
    assert!(waiter.is_running());
    holder.kill().unwrap();
    assert_eq!(finish(&waiter), Some(GOT_IT));
}

#[test]
fn b2_a_guard_here_excludes_another_process_until_dropped() {
    let name = name("guard");
    let lock = InterProcessLock::new(name.as_str());
    let guard = lock.lock(None).unwrap();
    assert_eq!(finish(&started("try", &[&name, "0"])), Some(TIMED_OUT));
    drop(guard);
    assert_eq!(finish(&started("try", &[&name, "0"])), Some(GOT_IT));
}

#[test]
fn b2_re_entrant_and_released_by_the_last_guard() {
    let (a, b) = (name("count"), name("count"));
    let (a, b) = (InterProcessLock::new(a), InterProcessLock::new(b));
    let first = a.lock(None).unwrap();
    let second = a.lock(NOW).unwrap();
    // A second object excludes even its own thread, on every platform.
    assert!(is_timeout(b.lock(NOW)));
    drop(first);
    assert!(is_timeout(b.lock(NOW)));
    drop(second);
    let _b = b.lock(NOW).unwrap();
    assert!(is_timeout(a.lock(NOW)));
}

#[test]
fn b2_guards_may_be_dropped_on_another_thread() {
    let (a, b) = (name("thread"), name("thread"));
    let (a, b) = (InterProcessLock::new(a), InterProcessLock::new(b));
    let guard = a.lock(None).unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| drop(guard));
    });
    drop(b.lock(NOW).unwrap());
}

#[test]
fn b2_threads_sharing_one_object_each_keep_their_own_timeout() {
    let (a, b) = (name("share"), name("share"));
    let (a, b) = (InterProcessLock::new(a), InterProcessLock::new(b));
    let guard = a.lock(None).unwrap();
    std::thread::scope(|scope| {
        // One thread waits in the OS while others ask for the same object.
        let patient = scope.spawn(|| b.lock(Some(PATIENCE)).is_ok());
        std::thread::sleep(Duration::from_millis(30));
        let (start, timeout) = (Instant::now(), Duration::from_millis(50));
        assert!(is_timeout(b.lock(Some(timeout))));
        assert!(start.elapsed() >= timeout);
        drop(guard);
        assert!(patient.join().unwrap());
    });
}

#[test]
fn b2_different_names_do_not_exclude_each_other() {
    let base = name("names");
    let locks = ["", "x", "X", "%58", "é"].map(|s| InterProcessLock::new(format!("{base}{s}")));
    let guards = locks.each_ref().map(|lock| lock.lock(NOW).unwrap());
    drop(guards);
}
