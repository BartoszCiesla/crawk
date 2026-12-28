use crate::common::crawk_modules;
use insta_cmd::assert_cmd_snapshot;
use test_case::test_case;

#[test]
fn should_list_with_source() {
    assert_cmd_snapshot!(crawk_modules().arg("list").arg("-s"));
}

#[test]
fn should_list_with_include_tests() {
    assert_cmd_snapshot!(crawk_modules().arg("list").arg("-t"));
}

#[test_case("1"; "depth 1")]
#[test_case("2"; "depth 2")]
fn should_list_with_depth(depth: &str) {
    let snapshot_name = format!("depth_{depth}");
    assert_cmd_snapshot!(
        snapshot_name,
        crawk_modules().arg("list").arg("-d").arg(depth)
    );
}

#[test]
fn should_list_with_table_format() {
    assert_cmd_snapshot!(crawk_modules().arg("list").arg("--format").arg("table"));
}

#[test]
fn should_list_with_table_format_and_source() {
    assert_cmd_snapshot!(
        crawk_modules()
            .arg("list")
            .arg("--format")
            .arg("table")
            .arg("-s")
    );
}

#[test]
fn should_list_subtree_with_source() {
    assert_cmd_snapshot!(crawk_modules().arg("list").arg("nesting").arg("-s"));
}

#[test]
fn should_list_subtree_with_depth() {
    assert_cmd_snapshot!(
        crawk_modules()
            .arg("list")
            .arg("glob_showcase")
            .arg("-d")
            .arg("2")
    );
}

/// Depth counts from the crate root, not from the listed module.
#[test]
fn should_list_nothing_for_module_below_depth() {
    assert_cmd_snapshot!(
        crawk_modules()
            .arg("list")
            .arg("nesting::level1")
            .arg("-d")
            .arg("1")
    );
}

#[test]
fn should_list_with_visibility() {
    assert_cmd_snapshot!(crawk_modules().arg("list").arg("-i"));
}

// A private module used to get an empty visibility cell, so its line ended in
// the padding of the module column.
#[test_case(&["-i"]; "visibility")]
#[test_case(&["-i", "-T"]; "visibility and targets")]
#[test_case(&["-i", "-s"]; "visibility and source")]
fn should_list_visibility_without_trailing_whitespace(flags: &[&str]) {
    let output = crawk_modules()
        .arg("list")
        .args(flags)
        .output()
        .expect("run crawk list");
    let stdout = String::from_utf8(output.stdout).expect("utf8 stdout");

    assert!(stdout.contains("  private"), "{stdout}");
    let padded: Vec<_> = stdout.lines().filter(|l| l.ends_with(' ')).collect();
    assert!(padded.is_empty(), "{padded:?}");
}

#[test]
fn should_list_with_visibility_and_source() {
    assert_cmd_snapshot!(crawk_modules().arg("list").arg("-i").arg("-s"));
}

#[test]
fn should_list_with_table_format_and_visibility() {
    assert_cmd_snapshot!(
        crawk_modules()
            .arg("list")
            .arg("--format")
            .arg("table")
            .arg("-i")
    );
}

#[test]
fn should_list_subtree_with_visibility() {
    assert_cmd_snapshot!(crawk_modules().arg("list").arg("visibility").arg("-i"));
}

#[test]
fn should_list_root_with_source() {
    assert_cmd_snapshot!(crawk_modules().arg("list").arg("lib").arg("-s"));
}

#[test]
fn should_list_root_with_depth() {
    assert_cmd_snapshot!(crawk_modules().arg("list").arg("lib").arg("-d").arg("1"));
}

#[test]
fn should_list_root_in_table_format() {
    assert_cmd_snapshot!(
        crawk_modules()
            .arg("list")
            .arg("lib")
            .arg("--format")
            .arg("table")
    );
}

#[test]
fn should_list_root_with_visibility() {
    assert_cmd_snapshot!(crawk_modules().arg("list").arg("lib").arg("-i"));
}
