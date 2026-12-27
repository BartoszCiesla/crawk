//! A reader that closes crawk's stdout or stderr early (`crawk deps | head`,
//! quitting `less`, `2>&1 | head`) ends the run with its usual exit code
//! instead of a panic; any other failure to write the output is an error.
//!
//! The read end of each pipe is closed before crawk starts, so its first write
//! fails with `EPIPE` deterministically, whatever the size of the output.

use crate::common::crawk;
use std::io::pipe;
use std::process::{Command, Output, Stdio};
use tempfile::TempDir;
use test_case::test_case;

fn crawk_on(root: &str, args: &[&str]) -> Command {
    let mut cmd = crawk();
    cmd.arg("-p").arg(root).args(args);
    cmd
}

/// Runs crawk with stdout connected to a pipe nobody reads any more.
fn run_with_closed_stdout(root: &str, args: &[&str]) -> Output {
    let (reader, writer) = pipe().unwrap();
    drop(reader);
    crawk_on(root, args)
        .stdout(writer)
        .stderr(Stdio::piped())
        .output()
        .unwrap()
}

/// Runs crawk with stderr connected to a pipe nobody reads any more.
fn run_with_closed_stderr(root: &str, args: &[&str]) -> Output {
    let (reader, writer) = pipe().unwrap();
    drop(reader);
    crawk_on(root, args)
        .stdout(Stdio::null())
        .stderr(writer)
        .output()
        .unwrap()
}

#[test_case("fixtures/modules", &["list"], 0 ; "list")]
#[test_case("fixtures/modules", &["use", "dir_module"], 0 ; "use")]
#[test_case("fixtures/modules", &["deps"], 0 ; "deps")]
#[test_case("fixtures/modules", &["why", "dir_module", "inline_modules::nested::deep"], 0 ; "why")]
#[test_case(
    "fixtures/check", &["check", "-c", "fixtures/check/rules_deny_violated.toml"], 1 ;
    "check with violations"
)]
fn closed_stdout_keeps_the_exit_code(root: &str, args: &[&str], code: i32) {
    let normal = crawk_on(root, args).output().unwrap();
    assert!(!normal.stdout.is_empty(), "the case must write to stdout");

    let out = run_with_closed_stdout(root, args);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(code), "stderr: {stderr}");
    assert!(!stderr.contains("panicked"), "stderr: {stderr}");
}

#[test_case("fixtures/check", &["deps", "--cycles"], 0 ; "no cycles notice")]
#[test_case("fixtures/paths", &["deps", "--route", "leaf", "a"], 0 ; "no path notice")]
#[test_case("fixtures/modules", &["check", "-c", "missing.toml"], 2 ; "check error")]
fn closed_stderr_keeps_the_exit_code(root: &str, args: &[&str], code: i32) {
    let normal = crawk_on(root, args).output().unwrap();
    assert!(!normal.stderr.is_empty(), "the case must write to stderr");

    let out = run_with_closed_stderr(root, args);
    assert_eq!(out.status.code(), Some(code));
}

#[test]
fn closed_stderr_does_not_stop_check_init() {
    let dir = TempDir::new().unwrap();
    let config = dir.path().join("crawk.toml");
    let config = config.to_str().unwrap();

    let out = run_with_closed_stderr("fixtures/check", &["check", "--init", "-c", config]);
    assert_eq!(out.status.code(), Some(0));
    assert!(dir.path().join("crawk.toml").is_file());
}

/// `/dev/full` fails every write with `ENOSPC`: not a gone reader, so the run
/// fails, through the usual error path rather than a panic.
#[cfg(target_os = "linux")]
#[test_case(&["list"], 1 ; "list")]
#[test_case(&["check", "-c", "fixtures/check/rules_deny_violated.toml"], 2 ; "check")]
fn failed_stdout_write_is_an_error(args: &[&str], code: i32) {
    let full = std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap();
    let out = crawk_on("fixtures/check", args)
        .stdout(full)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(code), "stderr: {stderr}");
    assert!(
        stderr.contains("Error: failed to write output"),
        "stderr: {stderr}"
    );
    assert!(!stderr.contains("panicked"), "stderr: {stderr}");
}
