use super::temp_bare_crate;
use crate::common::{crate_root_filters, crawk, crawk_check, crawk_modules};
use insta::with_settings;
use insta_cmd::assert_cmd_snapshot;
use std::path::Path;
use std::process::Command;
use test_case::test_case;

// Explicit single-group config via -c is satisfied (exit 0).
#[test]
fn should_accept_explicit_clean_config() {
    assert_cmd_snapshot!(
        crawk_check()
            .arg("-c")
            .arg("fixtures/check/rules_clean.toml")
    );
}

// An explicit config path that does not exist is an operational error (exit 2).
#[test]
fn should_error_on_missing_explicit_config() {
    assert_cmd_snapshot!(
        crawk_check()
            .arg("-c")
            .arg("fixtures/check/does_not_exist.toml")
    );
}

// Auto-discovery against a crate with no config fails (exit 2) and points the
// user at `crawk check --init`. The absolute crate root is filtered out.
#[test]
fn missing_auto_config_hints_init() {
    with_settings!({
        filters => crate_root_filters(),
    }, {
        assert_cmd_snapshot!(crawk_modules().arg("check"));
    });
}

// Cargo finds the package from any directory inside it, so the config is looked
// up beside that package's `Cargo.toml`, not in the directory crawk was given.
#[test_case(|src| { let mut cmd = crawk(); cmd.arg("-p").arg(src); cmd }; "path option")]
#[test_case(|src| { let mut cmd = crawk(); cmd.current_dir(src); cmd }; "current directory")]
fn finds_package_config_from_a_subdirectory(crawk_in: fn(&Path) -> Command) {
    let dir = temp_bare_crate();
    std::fs::write(dir.path().join("crawk.toml"), "[check]\n").expect("write crawk.toml");

    let output = crawk_in(&dir.path().join("src"))
        .arg("check")
        .output()
        .expect("run crawk check");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
}
