use crate::common::{crawk_cycles, crawk_modules};
use insta::with_settings;
use insta_cmd::assert_cmd_snapshot;
use std::io::{Read, Result};
use std::path::PathBuf;
use test_case::test_case;

// Helper struct to manage log file creation and cleanup for tests
struct LogFile {
    path: PathBuf,
}

impl LogFile {
    fn new(filename: &str) -> Self {
        let temp_dir = std::env::temp_dir();
        let path = temp_dir.join(filename);
        Self { path }
    }

    fn read_content(&self) -> Result<String> {
        let mut content = String::new();
        std::fs::File::open(&self.path)?.read_to_string(&mut content)?;
        Ok(content)
    }

    fn cleanup(&self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

impl Drop for LogFile {
    fn drop(&mut self) {
        self.cleanup();
    }
}

// ============================================================================
// Verbosity flags (-v, -vv)
// ============================================================================
// These tests exercise cli.rs verbosity() match arms (INFO and DEBUG levels),
// and many info!/debug! logging statements across lib.rs, main.rs, analyzer.rs.
//
// Log output goes to stderr via MinimalFormat, so snapshots capture it.
// We use filters to strip non-deterministic content (absolute paths, etc.).
fn log_filters() -> Vec<(&'static str, &'static str)> {
    vec![
        // Strip version string
        (r"Running crawk v\d+\.\d+\.\d+", "Running crawk version"),
        // Strip absolute paths
        (r"/[^ ]+/modules/src/", "[MODULES]/src/"),
        (r"/[^ ]+/modules", "[MODULES]"),
        // Strip absolute paths in log file context
        (r"/[^ ]+/crawk/src/", "[CRAWK]/src/"),
    ]
}

#[test_case("-v"; "info verbosity")]
#[test_case("-vv"; "debug verbosity")]
fn should_run_with_verbosity(flag: &str) {
    let flag_name = flag.trim_start_matches('-');
    let snapshot_name = format!("verbosity_{flag_name}");

    with_settings!({
        filters => log_filters(),
    }, {
        assert_cmd_snapshot!(
            snapshot_name,
            crawk_modules().arg(flag).arg("use").arg("file_module")
        );
    });
}

#[test]
fn should_run_with_verbosity_recursive() {
    with_settings!({
        filters => log_filters(),
    }, {
        assert_cmd_snapshot!(
            crawk_modules()
                .arg("-v")
                .arg("use")
                .arg("nesting")
                .arg("-r")
                .arg("-e")
        );
    });
}

// Pins the stream contract directly (not via snapshot): data belongs to
// stdout, diagnostics — including everything routed through `tracing` — to
// stderr. Guards against the fmt subscriber's stdout default sneaking back in.
#[test]
fn logs_go_to_stderr_not_stdout() {
    let output = crawk_modules()
        .arg("-v")
        .arg("use")
        .arg("nesting")
        .output()
        .expect("process should run");

    assert!(output.status.success(), "crawk should succeed with -v");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stdout.contains("INFO"),
        "log lines must not pollute stdout, got: {stdout}"
    );
    assert!(
        stderr.contains("INFO"),
        "log lines should land on stderr, got: {stderr}"
    );
}

// Pins the colour contract: captured stderr is not a terminal, so console
// log output must be free of ANSI escapes. Guards the TTY/NO_COLOR gate
// against unconditional colouring sneaking back in.
#[test]
fn piped_logs_carry_no_ansi_escapes() {
    let output = crawk_modules()
        .arg("-v")
        .arg("use")
        .arg("nesting")
        .output()
        .expect("process should run");

    assert!(output.status.success(), "crawk should succeed with -v");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("INFO"),
        "expected log lines on stderr, got: {stderr}"
    );
    assert!(
        !stderr.contains('\u{1b}'),
        "piped stderr must not contain ANSI escapes, got: {stderr:?}"
    );
}

// ============================================================================
// Log file (--log-file / -l)
// ============================================================================
// Exercises cli.rs file_verbosity(), logger.rs configure_tracing() log file branch.
#[test]
fn should_write_to_log_file() {
    let log_file = LogFile::new("crawk_test_log.txt");

    let output = crawk_modules()
        .arg("-l")
        .arg(&log_file.path)
        .arg("use")
        .arg("file_module")
        .output();
    assert!(output.is_ok(), "Failed to execute crawk");
    let output = output.unwrap();

    assert!(
        output.status.success(),
        "crawk should succeed with --log-file"
    );

    // Verify log file was created and has content
    let log_content = log_file.read_content();
    assert!(log_content.is_ok());
    let log_content = log_content.unwrap();

    assert!(!log_content.is_empty(), "Log file should have content");
    assert!(
        log_content.contains("Analyzing module"),
        "Log file should contain analysis messages"
    );
}

// A log file takes the log, not the warnings: those still reach the console
// (and are written to the file as well), so `-l` never hides config rot.
#[test_case(
    &["check", "-c", "fixtures/cycles/rules_allow_cycle_stale.toml"],
    "allow-cycle [delta, standalone] (untangled in #2) covers no detected cycle";
    "stale allow-cycle entry"
)]
#[test_case(
    &["deps", "--cycles", "highlight", "-f", "plain"],
    "--cycles highlight has no effect with plain format, showing cycles only";
    "cycles highlight without dot"
)]
fn should_print_warnings_on_stderr_with_log_file(args: &[&str], warning: &str) {
    let log_file = LogFile::new(&format!(
        "crawk_test_warn_log_{}.txt",
        args.first().unwrap()
    ));

    let output = crawk_cycles()
        .env_remove("RUST_LOG")
        .arg("-l")
        .arg(&log_file.path)
        .args(args)
        .output()
        .expect("process should run");

    assert!(output.status.success(), "a warning must not fail the run");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(&format!("WARN {warning}")),
        "warning must reach stderr under -l, got: {stderr:?}"
    );
    // The file keeps tracing's full format (`<time>  WARN <target>: <message>`).
    let log_content = log_file.read_content().unwrap();
    assert!(
        log_content
            .lines()
            .any(|line| line.contains("WARN") && line.contains(warning)),
        "warning must reach the log file too, got: {log_content:?}"
    );
}

// The console copy under `-l` is warnings only: info lines stay in the file.
#[test]
fn should_keep_info_out_of_stderr_with_log_file() {
    let log_file = LogFile::new("crawk_test_info_log.txt");

    let output = crawk_modules()
        .env_remove("RUST_LOG")
        .arg("-l")
        .arg(&log_file.path)
        .arg("use")
        .arg("file_module")
        .output()
        .expect("process should run");

    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.is_empty(),
        "nothing below WARN may reach stderr under -l, got: {stderr:?}"
    );
    let log_content = log_file.read_content().unwrap();
    assert!(
        log_content.contains("Analyzing module"),
        "info lines must still reach the log file, got: {log_content:?}"
    );
}

#[test]
fn should_fail_when_log_file_path_is_invalid() {
    let output = crawk_modules()
        .arg("-l")
        .arg("/no_such_directory/crawk_test.log")
        .arg("use")
        .arg("file_module")
        .output()
        .expect("process should run");

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Failed to create log file"),
        "should report log file creation failure, got: {stderr}"
    );
}

#[test]
fn should_write_debug_to_log_file_with_vv() {
    let log_file = LogFile::new("crawk_test_debug_log.txt");

    let output = crawk_modules()
        .arg("-vv")
        .arg("-l")
        .arg(&log_file.path)
        .arg("use")
        .arg("nesting")
        .arg("-r")
        .arg("-e")
        .output();
    assert!(output.is_ok(), "Failed to execute crawk");
    let output = output.unwrap();

    assert!(
        output.status.success(),
        "crawk should succeed with -vv --log-file"
    );

    // Verify log file contains debug-level content
    let log_content = log_file.read_content();
    assert!(log_content.is_ok());
    let log_content = log_content.unwrap();

    assert!(!log_content.is_empty(), "Log file should have content");
    assert!(
        log_content.contains("DEBUG") || log_content.contains("Analyzing module"),
        "Log file should contain debug or analysis messages"
    );
}

// ============================================================================
// Placement after the subcommand
// ============================================================================
#[test]
fn should_log_with_verbosity_after_subcommand() {
    let output = crawk_modules()
        .env_remove("RUST_LOG")
        .args(["use", "file_module", "-v"])
        .output()
        .unwrap();

    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("INFO"), "got: {stderr}");
}

#[test]
fn should_write_to_log_file_given_after_subcommand() {
    let log_file = LogFile::new("crawk_test_trailing_log.txt");

    let output = crawk_modules()
        .env_remove("RUST_LOG")
        .args(["use", "file_module", "-l"])
        .arg(&log_file.path)
        .output()
        .unwrap();

    assert!(output.status.success());
    let log_content = log_file.read_content().unwrap();
    assert!(
        log_content.contains("Analyzing module"),
        "got: {log_content:?}"
    );
}
