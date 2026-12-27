use crate::common::{crawk, crawk_cycles, crawk_modules};
use insta_cmd::assert_cmd_snapshot;
use test_case::test_case;

// ============================================================================
// Orphans — cycles fixture (standalone has no incoming edges)
// ============================================================================

#[test]
fn should_orphans_for_cycles_fixture() {
    assert_cmd_snapshot!(crawk_cycles().arg("deps").arg("--orphans"));
}

#[test]
fn should_orphans_with_depth_1_for_cycles_fixture() {
    assert_cmd_snapshot!(
        crawk_cycles()
            .arg("deps")
            .arg("--orphans")
            .arg("-d")
            .arg("1")
    );
}

// ============================================================================
// Orphans — modules fixture
// ============================================================================

#[test]
fn should_orphans_for_modules_fixture() {
    assert_cmd_snapshot!(crawk_modules().arg("deps").arg("--orphans"));
}

// ============================================================================
// Orphans — own crate
// ============================================================================

#[test]
fn should_orphans_for_own_crate() {
    assert_cmd_snapshot!(crawk().arg("deps").arg("--orphans"));
}

// ============================================================================
// Orphans with --include-tests
// ============================================================================

#[test]
fn should_orphans_with_include_tests_for_cycles_fixture() {
    assert_cmd_snapshot!(crawk_cycles().arg("deps").arg("--orphans").arg("-t"));
}

// ============================================================================
// Mutual exclusivity with --cycles
// ============================================================================

#[test]
fn should_error_orphans_with_cycles() {
    assert_cmd_snapshot!(crawk_cycles().arg("deps").arg("--orphans").arg("--cycles"));
}

// ============================================================================
// Flags without effect on a plain list of modules are errors, not ignored
// ============================================================================

#[test]
fn should_error_orphans_with_show_apis() {
    assert_cmd_snapshot!(crawk_cycles().arg("deps").arg("--orphans").arg("-a"));
}

#[test_case("dot")]
#[test_case("grouped")]
fn should_error_orphans_with_format(format: &str) {
    assert_cmd_snapshot!(
        format!("should_error_orphans_with_format_{format}"),
        crawk_cycles()
            .arg("deps")
            .arg("--orphans")
            .arg("-f")
            .arg(format)
    );
}

#[test]
fn should_orphans_accept_plain_format() {
    let output = crawk_cycles()
        .args(["deps", "--orphans", "-f", "plain"])
        .output()
        .unwrap();

    assert!(output.status.success());
    assert_eq!(output.stdout, b"lib\nstandalone\n");
}
