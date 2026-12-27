use crate::common::{backtrace_filters, crawk_cycles, crawk_modules, crawk_paths};
use insta::with_settings;
use insta_cmd::assert_cmd_snapshot;
use test_case::test_case;

// ============================================================================
// Paths — fixtures/paths
// Graph structure (DAG, no cycles):
//   lib → a → {leaf, leaf_via_a, deep_a → deep}
//   lib → b → {leaf, deep_b → deep}
// Shortest paths: lib→leaf (2 paths, len=2), lib→deep (2 paths, len=3)
// Edge cases: direct edge (a→leaf_via_a), no path (leaf→a), self-loop (a→a)
// ============================================================================

#[test]
fn should_path_direct_edge_for_paths_fixture() {
    assert_cmd_snapshot!(
        crawk_paths()
            .arg("deps")
            .arg("--route")
            .arg("a")
            .arg("leaf_via_a")
    );
}

#[test]
fn should_path_transitive_for_paths_fixture() {
    assert_cmd_snapshot!(
        crawk_paths()
            .arg("deps")
            .arg("--route")
            .arg("a")
            .arg("deep")
    );
}

#[test]
fn should_path_length_3_multiple_paths_for_paths_fixture() {
    assert_cmd_snapshot!(
        crawk_paths()
            .arg("deps")
            .arg("--route")
            .arg("lib")
            .arg("deep")
    );
}

#[test]
fn should_path_multiple_shortest_diamond_for_paths_fixture() {
    assert_cmd_snapshot!(
        crawk_paths()
            .arg("deps")
            .arg("--route")
            .arg("lib")
            .arg("leaf")
    );
}

#[test]
fn should_path_no_path_for_paths_fixture() {
    assert_cmd_snapshot!(
        crawk_paths()
            .arg("deps")
            .arg("--route")
            .arg("leaf")
            .arg("a")
    );
}

#[test]
fn should_path_source_equals_target() {
    assert_cmd_snapshot!(crawk_paths().arg("deps").arg("--route").arg("a").arg("a"));
}

#[test]
fn should_path_error_unknown_source_for_paths_fixture() {
    with_settings!({
        filters => backtrace_filters(),
    }, {
        assert_cmd_snapshot!(
            crawk_paths().arg("deps").arg("--route").arg("nonexistent").arg("leaf")
        );
    });
}

#[test]
fn should_path_error_unknown_target_for_paths_fixture() {
    with_settings!({
        filters => backtrace_filters(),
    }, {
        assert_cmd_snapshot!(
            crawk_paths().arg("deps").arg("--route").arg("lib").arg("nonexistent")
        );
    });
}

#[test]
fn should_path_depth_1_dedup_for_paths_fixture() {
    assert_cmd_snapshot!(
        crawk_paths()
            .arg("deps")
            .arg("--route")
            .arg("lib")
            .arg("leaf")
            .arg("-d")
            .arg("1")
    );
}

// `--depth` must not truncate the module set the SOURCE/TARGET lookup runs
// against — only the rendered nodes. `nesting::level1::level2::level3` exists
// solely at full granularity.
#[test]
fn should_path_depth_1_with_nested_modules_for_modules_fixture() {
    assert_cmd_snapshot!(
        crawk_modules()
            .arg("deps")
            .arg("--route")
            .arg("bin@modules-cli")
            .arg("nesting::level1::level2::level3")
            .arg("-d")
            .arg("1")
    );
}

#[test]
fn should_path_depth_1_dot_truncates_edges_for_modules_fixture() {
    assert_cmd_snapshot!(
        crawk_modules()
            .arg("deps")
            .arg("--route")
            .arg("bin@modules-cli")
            .arg("nesting::level1::level2::level3")
            .arg("-d")
            .arg("1")
            .arg("-f")
            .arg("dot")
    );
}

#[test_case("plain", "lib", "leaf", "should_path_plain_format_for_paths_fixture"; "plain format")]
#[test_case("grouped", "lib", "leaf", "should_path_grouped_format_for_paths_fixture"; "grouped format")]
#[test_case("dot", "lib", "leaf", "should_path_dot_format_for_paths_fixture"; "dot format with paths")]
#[test_case("dot", "leaf", "a", "should_path_dot_no_path_for_paths_fixture"; "dot format no path")]
fn should_path_format_for_paths_fixture(format: &str, source: &str, target: &str, snapshot: &str) {
    assert_cmd_snapshot!(
        snapshot,
        crawk_paths()
            .arg("deps")
            .arg("--route")
            .arg(source)
            .arg(target)
            .arg("-f")
            .arg(format)
    );
}

// ============================================================================
// Conflict errors — --route cannot combine with --cycles / --orphans / -a
// ============================================================================

#[test]
fn should_error_path_with_cycles() {
    assert_cmd_snapshot!(
        crawk_cycles()
            .arg("deps")
            .arg("--route")
            .arg("alpha")
            .arg("beta")
            .arg("--cycles")
    );
}

#[test]
fn should_error_path_with_orphans() {
    assert_cmd_snapshot!(
        crawk_cycles()
            .arg("deps")
            .arg("--route")
            .arg("alpha")
            .arg("beta")
            .arg("--orphans")
    );
}

#[test]
fn should_error_path_with_show_apis() {
    assert_cmd_snapshot!(
        crawk_cycles()
            .arg("deps")
            .arg("--route")
            .arg("alpha")
            .arg("beta")
            .arg("-a")
    );
}

// ============================================================================
// --include-tests flag
// ============================================================================

#[test]
fn should_path_with_include_tests_for_paths_fixture() {
    assert_cmd_snapshot!(
        crawk_paths()
            .arg("deps")
            .arg("--route")
            .arg("lib")
            .arg("leaf")
            .arg("-t")
    );
}

// ============================================================================
// Flag name — `--path` is the crate root everywhere, never the route
// ============================================================================

#[test]
fn should_deps_not_redefine_global_path() {
    let output = crawk_paths().args(["deps", "--help"]).output().unwrap();
    let help = String::from_utf8(output.stdout).unwrap();

    assert!(help.contains("--route <SOURCE> <TARGET>"), "{help}");
    assert!(!help.contains("--path <SOURCE> <TARGET>"), "{help}");
}

// The error text is clap's and not pinned; what matters is that the former
// spelling fails instead of printing some other graph.
#[test]
fn should_reject_former_path_flag() {
    let output = crawk_paths()
        .args(["deps", "--path", "a", "leaf"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert_eq!(String::from_utf8(output.stdout).unwrap(), "");
}
