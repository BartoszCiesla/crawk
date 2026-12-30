//! A module declared once per platform or feature, under exclusive `#[cfg]`s:
//! every variant counts, in every command.
//!
//! The crates are written into tempdirs, so the assertions read the output
//! directly (see `bin_names`).

use tempfile::TempDir;
use test_case::test_case;

use super::bin_names::{crawk_output, lines, scratch_crate, write_rules};
use crate::common::crawk_stdout;

/// A library with `a::A` and `b::B`, `variants` in its root file, and `user`, which
/// globs `imp` and has an edge to `a` that no variant touches.
fn variants(variants: &str, more_files: &[(&str, &str)]) -> TempDir {
    let root = format!("pub mod a;\npub mod b;\npub mod user;\n{variants}\n");
    let mut files = vec![
        ("src/lib.rs", root.as_str()),
        ("src/a.rs", "pub struct A;\n"),
        ("src/b.rs", "pub struct B;\n"),
        (
            "src/user.rs",
            "pub use crate::a::A;\npub use crate::imp::*;\n",
        ),
    ];
    files.extend_from_slice(more_files);
    scratch_crate("variants", &files)
}

/// Both variants of `imp` are inline.
fn inline_and_inline() -> TempDir {
    variants(
        "#[cfg(unix)]\npub mod imp { pub use crate::a::A as X; }\n\
         #[cfg(not(unix))]\npub mod imp { pub use crate::b::B as Y; }",
        &[],
    )
}

/// One variant of `imp` is a file, the other is inline.
fn file_and_inline() -> TempDir {
    variants(
        "#[cfg(unix)]\npub mod imp;\n\
         #[cfg(not(unix))]\npub mod imp { pub use crate::b::B as Y; }",
        &[("src/imp.rs", "pub use crate::a::A as X;\n")],
    )
}

/// `imp` has the child `p` in one variant and `q` in the other.
fn different_children() -> TempDir {
    variants(
        "#[cfg(unix)]\npub mod imp { pub mod p { pub use crate::a::A; } }\n\
         #[cfg(not(unix))]\npub mod imp { pub mod q { pub use crate::b::B; } }",
        &[],
    )
}

/// As [`different_children`], with one variant and its child in files.
fn file_and_inline_with_children() -> TempDir {
    variants(
        "#[cfg(unix)]\npub mod imp;\n\
         #[cfg(not(unix))]\npub mod imp { pub mod q { pub use crate::b::B; } }",
        &[
            ("src/imp.rs", "pub mod p;\n"),
            ("src/imp/p.rs", "pub use crate::a::A;\n"),
        ],
    )
}

/// Variants inside variants: `imp::sys` has three bodies, one of them a file, and
/// the last variant of `imp` has none.
fn nested() -> TempDir {
    variants(
        "#[cfg(unix)]\npub mod imp {\n\
             #[cfg(target_os = \"linux\")]\npub mod sys { pub use crate::a::A as X; }\n\
             #[cfg(not(target_os = \"linux\"))]\npub mod sys { pub use crate::b::B as Y; }\n\
         }\n\
         #[cfg(windows)]\npub mod imp { pub mod sys; }\n\
         #[cfg(not(any(unix, windows)))]\npub mod imp { pub use crate::b::B as Z; }",
        &[
            ("src/imp/sys.rs", "pub use crate::c::C as W;\n"),
            ("src/c.rs", "pub struct C;\n"),
        ],
    )
}

/// The rows below give the references of `imp` and its subtree, whichever body
/// they stand in, and every command must tell the same story.
#[test_case(
    inline_and_inline, &["use", "imp"],
    "crate::a::A as X\ncrate::b::B as Y"; "inline and inline, use")]
#[test_case(
    inline_and_inline, &["why", "imp", "a"],
    "crate::a::A"; "inline and inline, why the first")]
#[test_case(
    inline_and_inline, &["why", "imp", "b"],
    "crate::b::B"; "inline and inline, why the last")]
#[test_case(
    inline_and_inline, &["use", "user", "-G"],
    "crate::a::A\ncrate::imp::X\ncrate::imp::Y"; "inline and inline, glob")]
#[test_case(
    inline_and_inline, &["deps"],
    "imp -> a\nimp -> b\nuser -> a\nuser -> imp"; "inline and inline, deps")]
#[test_case(
    inline_and_inline, &["list"],
    "a\nb\nimp\nlib\nuser"; "inline and inline, list")]
#[test_case(
    file_and_inline, &["use", "imp"],
    "crate::a::A as X\ncrate::b::B as Y"; "file and inline, use")]
#[test_case(
    file_and_inline, &["use", "imp", "-r"],
    "crate::a::A as X\ncrate::b::B as Y"; "file and inline, use recursive")]
#[test_case(
    file_and_inline, &["why", "imp", "a"],
    "crate::a::A"; "file and inline, why the file")]
#[test_case(
    file_and_inline, &["why", "imp", "b"],
    "crate::b::B"; "file and inline, why the inline one")]
#[test_case(
    file_and_inline, &["use", "user", "-G"],
    "crate::a::A\ncrate::imp::X\ncrate::imp::Y"; "file and inline, glob")]
#[test_case(
    file_and_inline, &["deps"],
    "imp -> a\nimp -> b\nuser -> a\nuser -> imp"; "file and inline, deps")]
#[test_case(
    different_children, &["use", "imp::q"],
    "crate::b::B"; "different children, use the second")]
#[test_case(
    different_children, &["use", "imp", "-r"],
    "crate::a::A\ncrate::b::B"; "different children, use recursive")]
#[test_case(
    different_children, &["why", "imp", "b", "-r"],
    "crate::b::B"; "different children, why")]
#[test_case(
    different_children, &["use", "user", "-G"],
    "crate::a::A\ncrate::imp::p\ncrate::imp::q"; "different children, glob")]
#[test_case(
    different_children, &["deps"],
    "imp::p -> a\nimp::q -> b\nuser -> a\nuser -> imp"; "different children, deps")]
#[test_case(
    different_children, &["list", "imp", "-i"],
    "imp     pub\nimp::p  pub\nimp::q  pub"; "different children, list a subtree")]
#[test_case(
    different_children, &["list", "imp::q", "-i"],
    "imp::q  pub"; "different children, list the second")]
#[test_case(
    file_and_inline_with_children, &["use", "imp::p"],
    "crate::a::A"; "file and inline with children, use the file's")]
#[test_case(
    file_and_inline_with_children, &["use", "imp::q"],
    "crate::b::B"; "file and inline with children, use the inline one's")]
#[test_case(
    file_and_inline_with_children, &["use", "imp", "-r"],
    "crate::a::A\ncrate::b::B"; "file and inline with children, use recursive")]
#[test_case(
    file_and_inline_with_children, &["list", "imp"],
    "imp\nimp::p\nimp::q"; "file and inline with children, list")]
#[test_case(
    file_and_inline_with_children, &["use", "user", "-G"],
    "crate::a::A\ncrate::imp::p\ncrate::imp::q"; "file and inline with children, glob")]
#[test_case(
    nested, &["use", "imp"],
    "crate::b::B as Z"; "nested, use the outer one")]
#[test_case(
    nested, &["use", "imp::sys"],
    "crate::a::A as X\ncrate::b::B as Y\ncrate::c::C as W"; "nested, use")]
#[test_case(
    nested, &["use", "imp", "-r"],
    "crate::a::A as X\ncrate::b::B as Y\ncrate::b::B as Z\ncrate::c::C as W"; "nested, use recursive")]
#[test_case(
    nested, &["use", "user", "-G"],
    "crate::a::A\ncrate::imp::Z\ncrate::imp::sys"; "nested, glob")]
#[test_case(
    nested, &["deps"],
    "imp -> b\nimp::sys -> a\nimp::sys -> b\nimp::sys -> lib\nuser -> a\nuser -> imp"; "nested, deps")]
fn every_variant_counts(krate: fn() -> TempDir, args: &[&str], expected: &str) {
    let krate = krate();
    let stdout = crawk_stdout(krate.path(), 0, args);
    assert_eq!(lines(&stdout), lines(expected), "{args:?}");
}

/// The gate must not pass on a broken rule, whichever variant breaks it. The last
/// two rows ban an edge no variant touches: with `p` and `q` apart, the whole
/// library used to be missing from the graph.
#[test_case(inline_and_inline, "imp", "a"; "inline and inline, the first")]
#[test_case(inline_and_inline, "imp", "b"; "inline and inline, the last")]
#[test_case(file_and_inline, "imp", "a"; "file and inline, the file")]
#[test_case(file_and_inline, "imp", "b"; "file and inline, the inline one")]
#[test_case(different_children, "imp::p", "a"; "different children, the first")]
#[test_case(different_children, "imp::q", "b"; "different children, the last")]
#[test_case(nested, "imp::sys", "a"; "nested, the first")]
#[test_case(nested, "imp::sys", "b"; "nested, the second")]
#[test_case(different_children, "user", "a"; "different children, an unrelated edge")]
#[test_case(file_and_inline_with_children, "user", "a"; "file and inline with children, an unrelated edge")]
fn check_reports_a_rule_broken_in_any_variant(krate: fn() -> TempDir, from: &str, to: &str) {
    let krate = krate();
    write_rules(
        krate.path(),
        &format!("[check]\n[[check.deny]]\nfrom = \"{from}\"\nto = \"{to}\"\n"),
    );
    let stdout = crawk_stdout(krate.path(), 1, &["check"]);
    assert!(stdout.contains(&format!("DENY {from} -> {to}")), "{stdout}");
}

/// The mock of a test build is test code, wherever it stands in the file.
#[test_case(&["use", "imp"], "crate::b::B as Y"; "use")]
#[test_case(&["use", "imp", "-t"], "crate::a::A as X\ncrate::b::B as Y"; "use with tests")]
#[test_case(&["use", "user", "-G"], "crate::a::A\ncrate::imp::Y"; "glob")]
#[test_case(&["use", "user", "-G", "-t"], "crate::a::A\ncrate::imp::X\ncrate::imp::Y"; "glob with tests")]
#[test_case(&["deps"], "imp -> b\nuser -> a\nuser -> imp"; "deps")]
#[test_case(&["deps", "-t"], "imp -> a\nimp -> b\nuser -> a\nuser -> imp"; "deps with tests")]
fn a_test_variant_counts_with_tests_only(args: &[&str], expected: &str) {
    let krate = variants(
        "#[cfg(test)]\npub mod imp { pub use crate::a::A as X; }\n\
         #[cfg(not(test))]\npub mod imp { pub use crate::b::B as Y; }",
        &[],
    );
    let stdout = crawk_stdout(krate.path(), 0, args);
    assert_eq!(lines(&stdout), lines(expected), "{args:?}");
}

/// A child belongs to the variant declaring it. In the other one, the same bare
/// name is the top-level module the glob brings in.
#[test]
fn a_child_of_one_variant_does_not_name_a_module_in_the_other() {
    let krate = variants(
        "pub mod p { pub struct Top; }\n\
         #[cfg(unix)]\npub mod imp { pub mod p { pub struct Own; } pub fn f() -> p::Own { p::Own } }\n\
         #[cfg(not(unix))]\npub mod imp { use super::*; pub fn f() -> p::Top { p::Top } }",
        &[],
    );
    let stdout = crawk_stdout(krate.path(), 0, &["deps", "-a"]);
    let edges: Vec<&str> = lines(&stdout)
        .into_iter()
        .filter(|line| line.starts_with("imp ->"))
        .collect();
    assert_eq!(edges, ["imp -> imp::p [Own]", "imp -> p [Top]"]);
}

/// An import in one variant is no import in the other.
#[test]
fn an_import_of_one_variant_does_not_reach_the_other() {
    let krate = variants(
        "#[cfg(unix)]\npub mod imp { use crate::a as sys; pub fn f() -> sys::A { sys::A } }\n\
         #[cfg(not(unix))]\npub mod imp { use std::fmt as sys; pub fn f() -> sys::Error { sys::Error } }",
        &[],
    );
    let stdout = crawk_stdout(krate.path(), 0, &["use", "imp"]);
    assert_eq!(lines(&stdout), ["crate::a as sys", "crate::a::A"]);
}

/// Variants in a binary are read like the library's.
#[test_case(&["use", "bin@tool::imp"], "crate::x::X\ncrate::y::Y"; "use")]
#[test_case(&["use", "bin@tool::imp::q"], "crate::y::Y"; "use a child of the second")]
#[test_case(
    &["deps"],
    "bin@tool::imp -> bin@tool::x\nbin@tool::imp -> bin@tool::y\nbin@tool::imp::q -> bin@tool::y";
    "deps"
)]
fn variants_in_a_binary(args: &[&str], expected: &str) {
    let krate = scratch_crate(
        "variants",
        &[
            (
                "src/bin/tool.rs",
                "mod x { pub struct X; }\nmod y { pub struct Y; }\n\
                 #[cfg(unix)]\nmod imp;\n\
                 #[cfg(not(unix))]\nmod imp { use crate::y::Y; mod q { use crate::y::Y; } }\n\
                 fn main() {}\n",
            ),
            ("src/bin/imp.rs", "use crate::x::X;\n"),
        ],
    );
    let stdout = crawk_stdout(krate.path(), 0, args);
    assert_eq!(lines(&stdout), lines(expected), "{args:?}");
}

/// Only an inline `mod imp` is declared: the file spelled like it is no part of the
/// crate, though it stands where `mod imp;` would look.
#[test]
fn a_file_nobody_declares_is_not_taken_for_an_inline_module() {
    let krate = variants(
        "pub mod imp { pub use crate::b::B as Y; }",
        &[("src/imp.rs", "pub use crate::a::A as X;\n")],
    );
    let used = crawk_stdout(krate.path(), 0, &["use", "imp"]);
    assert_eq!(lines(&used), ["crate::b::B as Y"]);
    let globbed = crawk_stdout(krate.path(), 0, &["use", "user", "-G"]);
    assert_eq!(lines(&globbed), ["crate::a::A", "crate::imp::Y"]);
}

/// crawk does not expand macros, so discovery misses a `mod` inside `cfg_if!`, but
/// its file can still be asked for by name.
#[test]
fn a_module_declared_by_a_macro_is_still_found_by_its_file() {
    let krate = scratch_crate(
        "variants",
        &[
            (
                "src/lib.rs",
                "pub mod a { pub struct A; }\ncfg_if! { if #[cfg(unix)] { mod sys; } }\n",
            ),
            (
                "src/sys.rs",
                "mod deep;\npub mod inner { pub use crate::a::A as I; }\n",
            ),
            ("src/sys/deep.rs", "pub use crate::a::A as D;\n"),
        ],
    );
    for (module, expected) in [
        ("sys::deep", "crate::a::A as D"),
        ("lib::sys::inner", "crate::a::A as I"),
    ] {
        let stdout = crawk_stdout(krate.path(), 0, &["use", module]);
        assert_eq!(lines(&stdout), [expected], "{module}");
    }
    let listed = crawk_output(krate.path(), &["list", "sys"]);
    assert_eq!(
        lines(&String::from_utf8_lossy(&listed.stdout)),
        ["sys", "sys::deep", "sys::inner"]
    );
}
