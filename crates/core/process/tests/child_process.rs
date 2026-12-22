// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B1: child processes, driven through this test binary's own helper mode.

mod common;

use std::io::Write;
use std::time::{Duration, Instant};

use common::{helper, helper_args, helper_mode};
use syrp_process::{ChildProcess, Diagnostic, ProcessError, Streams};

const STDOUT: Streams = Streams {
    stdout: true,
    stderr: false,
};
const STDERR: Streams = Streams {
    stdout: false,
    stderr: true,
};
/// Far longer than any pipe holds.
const LARGE: usize = 1 << 20;
/// Only reached by a test that is failing.
const PATIENCE: Option<Duration> = Some(Duration::from_secs(60));

fn out(bytes: &[u8]) {
    std::io::stdout().write_all(bytes).unwrap();
    std::io::stdout().flush().unwrap();
}

fn err(bytes: &[u8]) {
    std::io::stderr().write_all(bytes).unwrap();
}

#[test]
#[ignore = "the child side of the other tests"]
fn helper_main() {
    let Some((mode, args)) = helper_mode() else {
        return;
    };
    let code = match mode.as_str() {
        // The harness prints to stdout first, so stdout's real content sits in `<...>`.
        "both" => {
            out(b"<o1");
            err(b"e1");
            out(b"o2");
            err(b"e2>");
            0
        }
        "args" => {
            args.iter().for_each(|a| err(format!("[{a}]").as_bytes()));
            0
        }
        "bytes" => {
            err(b"a\xffb");
            0
        }
        "large" => {
            err(&vec![b'x'; LARGE]);
            out(&vec![b'y'; LARGE]);
            7
        }
        "exit" => args[0].parse().unwrap(),
        "sleep" => {
            err(b"ready");
            std::thread::sleep(Duration::from_secs(120));
            0
        }
        "outlive" => {
            // Written after the owner is gone: must neither block nor kill this process.
            std::thread::sleep(Duration::from_millis(300));
            err(&vec![b'x'; LARGE]);
            std::fs::write(&args[0], "alive").unwrap();
            0
        }
        other => panic!("unknown helper mode {other}"),
    };
    std::process::exit(code);
}

#[test]
fn b1_both_streams_arrive_interleaved_in_order() {
    let child = helper("both", &[], Streams::BOTH).unwrap();
    let text = child.read_all_process_output().unwrap();
    assert!(text.ends_with("<o1e1o2e2>"), "{text:?}");
    assert!(!child.is_running());
    assert_eq!(child.exit_code(), Some(0));
}

#[test]
fn b1_only_the_chosen_streams_are_captured() {
    let read = |streams| {
        let child = helper("both", &[], streams).unwrap();
        child.read_all_process_output().unwrap()
    };
    let stdout = read(STDOUT);
    assert!(stdout.ends_with("<o1o2"), "{stdout:?}");
    assert_eq!(read(STDERR), "e1e2>");
    assert_eq!(read(Streams::NONE), "");
}

#[test]
fn b1_arguments_arrive_unchanged() {
    let args = ["a b", "", "q\"q", r"C:\dir\", "ü", "$HOME", "*", "'"];
    let child = helper("args", &args, STDERR).unwrap();
    let expected: String = args.iter().map(|a| format!("[{a}]")).collect();
    assert_eq!(child.read_all_process_output().unwrap(), expected);
}

#[test]
fn b1_start_command_line_splits_and_runs() {
    let mut line: String = helper_args("args", &[])
        .iter()
        .map(|a| format!("\"{a}\" "))
        .collect();
    line.push_str(r#"  one "two  three" fo"u r" "" "#);
    let child = ChildProcess::start_command_line(&line, STDERR).unwrap();
    let text = child.read_all_process_output().unwrap();
    assert_eq!(text, "[one][two  three][fou r][]");
}

#[test]
fn b1_read_process_output_reads_in_pieces_until_the_end() {
    let child = helper("both", &[], STDERR).unwrap();
    assert_eq!(child.read_process_output(&mut []), Ok(0));
    let (mut all, mut piece) = (Vec::new(), [0; 2]);
    loop {
        match child.read_process_output(&mut piece).unwrap() {
            0 => break,
            n => all.extend_from_slice(&piece[..n]),
        }
    }
    assert_eq!(all, b"e1e2>");
    assert_eq!(child.read_process_output(&mut piece), Ok(0));
    assert_eq!(child.read_all_process_output().unwrap(), "");
}

#[test]
fn b1_output_that_is_not_utf8_is_replaced() {
    let child = helper("bytes", &[], STDERR).unwrap();
    assert_eq!(child.read_all_process_output().unwrap(), "a\u{fffd}b");
}

#[test]
fn b1_waiting_without_reading_does_not_deadlock_on_large_output() {
    let child = helper("large", &[], Streams::BOTH).unwrap();
    assert!(child.wait_for_process_to_finish(PATIENCE));
    assert_eq!(child.exit_code(), Some(7));
    let text = child.read_all_process_output().unwrap();
    assert_eq!(text.matches('x').count(), LARGE);
    assert!(text.ends_with(&"y".repeat(LARGE)));
}

#[test]
fn b1_exit_codes_are_reported() {
    for code in [0u32, 1, 42, 255] {
        let child = helper("exit", &[&code.to_string()], Streams::NONE).unwrap();
        assert!(child.wait_for_process_to_finish(PATIENCE));
        assert_eq!(child.exit_code(), Some(code));
        assert!(!child.is_running());
    }
}

#[test]
fn b1_wait_times_out_then_kill_ends_the_child() {
    let child = helper("sleep", &[], STDERR).unwrap();
    let mut ready = [0; 5];
    assert!(child.read_process_output(&mut ready).unwrap() > 0);

    assert!(!child.wait_for_process_to_finish(Some(Duration::ZERO)));
    let (start, timeout) = (Instant::now(), Duration::from_millis(60));
    assert!(!child.wait_for_process_to_finish(Some(timeout)));
    assert!(start.elapsed() >= timeout);
    assert!(child.is_running());
    assert_eq!(child.exit_code(), None);

    child.kill().unwrap();
    assert!(child.wait_for_process_to_finish(PATIENCE));
    assert!(!child.is_running());
    let killed = if cfg!(unix) { 128 + 9 } else { 1 };
    assert_eq!(child.exit_code(), Some(killed));
    // Killing a finished child is not an error.
    child.kill().unwrap();
}

#[test]
fn b1_another_thread_can_kill_during_an_endless_wait() {
    let child = helper("sleep", &[], Streams::NONE).unwrap();
    std::thread::scope(|scope| {
        let waiter = scope.spawn(|| child.wait_for_process_to_finish(None));
        std::thread::sleep(Duration::from_millis(30));
        child.kill().unwrap();
        assert!(waiter.join().unwrap());
    });
}

#[test]
fn b1_dropping_does_not_end_the_child() {
    let name = format!("syrp-process-outlive-{}", std::process::id());
    let path = std::env::temp_dir().join(name);
    let _ = std::fs::remove_file(&path);
    drop(helper("outlive", &[path.to_str().unwrap()], Streams::BOTH).unwrap());
    let start = Instant::now();
    while !std::fs::read(&path).is_ok_and(|t| t == b"alive") {
        assert!(start.elapsed() < PATIENCE.unwrap(), "the child was ended");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn b1_start_failures_are_coded() {
    let code = |r: Result<ChildProcess, ProcessError>| r.unwrap_err().code().as_str().to_owned();
    let none: [&str; 0] = [];
    assert_eq!(
        code(ChildProcess::start(&none, STDOUT)),
        "SYRP-PROCESS-0001"
    );
    assert_eq!(
        code(ChildProcess::start(&[""], STDOUT)),
        "SYRP-PROCESS-0001"
    );
    let line = |l| ChildProcess::start_command_line(l, STDOUT);
    assert_eq!(code(line("  ")), "SYRP-PROCESS-0001");
    assert_eq!(code(line("prog \"a")), "SYRP-PROCESS-0002");

    let missing = ChildProcess::start(&["/no/such/syrp-program"], STDOUT).unwrap_err();
    assert_eq!(missing.code().as_str(), "SYRP-PROCESS-0003");
    let os = std::io::Error::from_raw_os_error(missing.os_error().unwrap());
    assert!(missing.to_string().contains(&os.to_string()), "{missing}");
}
