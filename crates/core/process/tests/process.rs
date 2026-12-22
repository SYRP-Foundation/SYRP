// SPDX-License-Identifier: AGPL-3.0-only OR BUSL-1.1
//! B4: control of the current process. Whatever changes the process happens in a child.

mod common;

use common::{helper, helper_mode};
use syrp_process::{Diagnostic, Process, ProcessError, ProcessPriority, Streams};

const REFUSED: i32 = 30;

#[test]
#[ignore = "the child side of the other tests"]
fn helper_main() {
    let Some((mode, args)) = helper_mode() else {
        return;
    };
    let code = match mode.as_str() {
        "priority" => {
            // A second thread, which the priority must reach as well.
            std::thread::spawn(std::thread::park);
            let priority = match args[0].as_str() {
                "low" => ProcessPriority::Low,
                "normal" => ProcessPriority::Normal,
                "high" => ProcessPriority::High,
                _ => ProcessPriority::Realtime,
            };
            match Process::set_priority(priority) {
                Ok(()) => {
                    #[cfg(target_os = "linux")]
                    assert_every_thread_has_nice(args[1].parse().unwrap());
                    0
                }
                Err(e @ ProcessError::PriorityRefused { .. }) => {
                    assert_eq!(e.code().as_str(), "SYRP-PROCESS-0011");
                    REFUSED
                }
                Err(e) => panic!("{e}"),
            }
        }
        "terminate" => {
            struct Loud;
            impl Drop for Loud {
                fn drop(&mut self) {
                    eprint!("dropped");
                }
            }
            let _loud = Loud;
            Process::terminate();
        }
        other => panic!("unknown helper mode {other}"),
    };
    std::process::exit(code);
}

#[cfg(target_os = "linux")]
fn assert_every_thread_has_nice(nice: i32) {
    let mut threads = 0;
    for task in std::fs::read_dir("/proc/self/task").unwrap() {
        let stat = std::fs::read_to_string(task.unwrap().path().join("stat")).unwrap();
        // Field 19, counted from the state (field 3), which follows the name in parentheses.
        let (_, fields) = stat.rsplit_once(") ").unwrap();
        let value: i32 = fields.split(' ').nth(16).unwrap().parse().unwrap();
        assert_eq!(value, nice);
        threads += 1;
    }
    assert!(threads >= 2);
}

fn exit_code_of(mode: &str, args: &[&str]) -> (i32, String) {
    let streams = Streams {
        stdout: false,
        stderr: true,
    };
    let child = helper(mode, args, streams).unwrap();
    let text = child.read_all_process_output().unwrap();
    (child.exit_code().unwrap().cast_signed(), text)
}

#[test]
fn b4_lowering_the_priority_is_always_allowed() {
    assert_eq!(exit_code_of("priority", &["low", "10"]), (0, String::new()));
}

#[test]
fn b4_raising_the_priority_works_or_is_reported_as_refused() {
    for args in [["normal", "0"], ["high", "-10"], ["realtime", "-20"]] {
        let (code, text) = exit_code_of("priority", &args);
        assert!(code == 0 || code == REFUSED, "{args:?}: {code} {text}");
    }
}

#[test]
fn b4_terminate_exits_at_once_with_the_documented_code() {
    let (code, text) = exit_code_of("terminate", &[]);
    assert_eq!(code, i32::from(Process::TERMINATE_EXIT_CODE), "{text}");
    assert_eq!(text, "", "no destructor may run");
}

#[test]
fn b4_foreground_functions_answer_without_a_window() {
    let foreground = Process::is_foreground_process();
    if cfg!(target_os = "linux") {
        assert!(foreground);
        assert!(!Process::make_foreground_process());
    }
    if cfg!(windows) {
        // This process has no window to bring forward.
        assert!(!Process::make_foreground_process());
    }
}

#[test]
fn b4_no_debugger_is_seen_in_a_plain_run() {
    assert!(!Process::is_running_under_debugger());
}

/// Only ever ask for things that do not exist: anything else would start an application.
#[test]
fn b4_open_document_reports_what_does_not_exist() {
    for document in [
        "",
        "/no/such/syrp-document.txt",
        "no-such-syrp-document",
        "a\0b",
    ] {
        let err = Process::open_document(document, "").unwrap_err();
        assert_eq!(err.code().as_str(), "SYRP-PROCESS-0012", "{document:?}");
    }
    let missing = Process::open_document("/no/such/syrp-document.txt", "").unwrap_err();
    let os = std::io::Error::from_raw_os_error(missing.os_error().unwrap());
    assert!(missing.to_string().contains(&os.to_string()), "{missing}");
    let quote = Process::open_document("/no/such/syrp-document.txt", "\"a").unwrap_err();
    assert_eq!(quote.code().as_str(), "SYRP-PROCESS-0002");
}
