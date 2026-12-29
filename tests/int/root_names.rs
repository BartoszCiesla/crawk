//! A path led by a name that a top-level module of the crate has. Whether it
//! means that module depends on the edition, the extern crates and the imports.
//! The crates are written into tempdirs: a tempdir path would leak into the
//! header of an `insta` snapshot, so the assertions read the output directly.

use tempfile::TempDir;
use test_case::test_case;

use crate::common::crawk_stdout;
use crate::int::bin_names::{scratch_crate, write_rules};

/// Library `my_crate` of the given edition with the top-level modules `core`,
/// `error` and `user`, the last one holding `user`.
fn crate_with_user(edition: &str, user: &str) -> TempDir {
    let manifest =
        format!("[package]\nname = \"my_crate\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n");
    scratch_crate(
        "my_crate",
        &[
            ("Cargo.toml", manifest.as_str()),
            (
                "src/lib.rs",
                "pub mod core;\npub mod error;\npub mod user;\n",
            ),
            ("src/core.rs", "pub struct Mine;\n"),
            ("src/error.rs", "pub struct E;\n"),
            ("src/user.rs", user),
        ],
    )
}

#[test_case("mod child { pub struct X; }\nuse child::X;\npub fn g(_: X) {}\n", "user -> user::child [X]\n"; "child module")]
#[test_case("use super::*;\npub fn g(_: error::E) {}\n", "user -> error [E]\n"; "in place after a glob")]
#[test_case("use super::*;\nuse error::E;\npub fn g(_: E) {}\n", "user -> error [E]\n"; "use item after a glob")]
#[test_case("use super::*;\nuse error as e;\npub fn g(_: e::E) {}\n", "user -> error\n"; "lone name after a glob")]
#[test_case(
    "use super::*;\npub mod inner { use super::*; pub fn g(_: error::E) {} }\n",
    "user::inner -> error [E]\nuser::inner -> user\n";
    "through a chain of globs"
)]
fn a_module_in_scope_is_an_edge(user: &str, expected: &str) {
    let krate = crate_with_user("2024", user);
    assert_eq!(crawk_stdout(krate.path(), 0, &["deps", "-a"]), expected);
}

#[test_case("use error::E;\npub fn g(_: E) {}\n", "user -> error [E]\n"; "use item")]
#[test_case("use ::error::E;\npub fn g(_: E) {}\n", "user -> error [E]\n"; "use item behind a leading colon")]
#[test_case("pub fn g(_: ::error::E) {}\n", "user -> error [E]\n"; "in place behind a leading colon")]
#[test_case("use error as e;\npub fn g(_: e::E) {}\n", "user -> error\n"; "lone name")]
#[test_case("use core::Mine;\npub fn g(_: Mine) {}\n", "user -> core [Mine]\n"; "module named like a crate")]
fn edition_2015_reads_a_use_item_from_the_crate_root(user: &str, expected: &str) {
    let krate = crate_with_user("2015", user);
    assert_eq!(crawk_stdout(krate.path(), 0, &["deps", "-a"]), expected);
}

#[test_case("use core::fmt::Debug;\npub fn g(_: &dyn Debug) {}\n"; "use item")]
#[test_case("use {core::fmt::Debug};\npub fn g(_: &dyn Debug) {}\n"; "use item that starts with braces")]
#[test_case("use ::core::fmt::Debug;\npub fn g(_: &dyn Debug) {}\n"; "use item behind a leading colon")]
#[test_case("use ::{core::fmt::Debug};\npub fn g(_: &dyn Debug) {}\n"; "braces behind a leading colon")]
#[test_case("pub fn g(_: &dyn core::fmt::Debug) {}\n"; "type")]
#[test_case("pub fn g(_: &dyn ::core::fmt::Debug) {}\n"; "type behind a leading colon")]
#[test_case("pub fn g() { println!(\"{}\", core::mem::size_of::<u8>()) }\n"; "macro argument")]
#[test_case("pub fn g() { println!(\"{}\", ::core::mem::size_of::<u8>()) }\n"; "macro argument behind a leading colon")]
#[test_case("use std::error;\npub fn g(_: &dyn error::Error) {}\n"; "external import")]
#[test_case(
    "macro_rules! error { () => {} }\npub(crate) use error;\n";
    "macro exported by its lone name"
)]
fn a_crate_or_macro_named_like_a_module_is_no_edge(user: &str) {
    let krate = crate_with_user("2024", user);
    assert_eq!(crawk_stdout(krate.path(), 0, &["deps", "-a"]), "");
    assert_eq!(crawk_stdout(krate.path(), 0, &["use", "user", "-t"]), "");
    for module in ["core", "error"] {
        assert_eq!(
            crawk_stdout(krate.path(), 0, &["why", "user", module, "-t"]),
            ""
        );
    }
}

#[test]
fn check_passes_a_ban_on_a_module_named_like_a_crate() {
    let krate = crate_with_user(
        "2024",
        "use core::fmt::Debug;\nuse std::error;\n\
         pub fn g(_: &dyn Debug, _: &dyn error::Error) {}\n",
    );
    write_rules(
        krate.path(),
        "[check]\n\
         [[check.deny]]\nfrom = \"user\"\nto = \"core\"\n\
         [[check.deny]]\nfrom = \"user\"\nto = \"error\"\n",
    );
    assert_eq!(crawk_stdout(krate.path(), 0, &["check"]), "");
}

/// A glob that names the crate root beats a crate of the same name, so `core` is
/// the module here.
#[test_case("use super::*;\npub fn g(_: core::Mine) {}\n"; "super glob")]
#[test_case("use crate::*;\npub fn g(_: core::Mine) {}\n"; "crate glob")]
#[test_case("use crate::core;\npub fn g(_: core::Mine) {}\n"; "explicit import")]
fn a_module_in_scope_wins_over_a_crate_of_its_name(user: &str) {
    let krate = crate_with_user("2024", user);
    assert_eq!(
        crawk_stdout(krate.path(), 0, &["deps", "-a"]),
        "user -> core [Mine]\n"
    );
}

/// Library `my_crate` with a dependency known in source as `dep`: the package
/// `dep` itself, or the package `other` renamed. It has a module `dep` too, and
/// `user` holds `user`.
fn crate_with_dependency(dependency: &str, package: &str, user: &str) -> TempDir {
    let manifest = format!(
        "[package]\nname = \"my_crate\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
         [dependencies]\n{dependency}\n"
    );
    let dep_manifest =
        format!("[package]\nname = \"{package}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n");
    scratch_crate(
        "my_crate",
        &[
            ("Cargo.toml", manifest.as_str()),
            ("src/lib.rs", "pub mod dep;\npub mod user;\n"),
            ("src/dep.rs", "pub struct Mine;\n"),
            ("src/user.rs", user),
            ("vendor/Cargo.toml", dep_manifest.as_str()),
            ("vendor/src/lib.rs", "pub struct Theirs;\n"),
        ],
    )
}

#[test_case("dep = { path = \"vendor\" }", "dep"; "dependency named like the module")]
#[test_case(
    "dep = { path = \"vendor\", package = \"other\" }", "other";
    "dependency renamed to the module name"
)]
fn a_dependency_wins_over_a_module_of_its_name(dependency: &str, package: &str) {
    for user in [
        "use dep::Theirs;\npub fn g(_: Theirs) {}\n",
        "pub fn g(_: dep::Theirs) {}\n",
    ] {
        let krate = crate_with_dependency(dependency, package, user);
        assert_eq!(crawk_stdout(krate.path(), 0, &["deps", "-a"]), "", "{user}");
    }
}

#[test]
fn a_module_is_an_edge_when_the_renamed_package_has_its_name() {
    // The package is `dep`, but source knows it as `other`: `dep` is the module.
    let krate = crate_with_dependency(
        "other = { path = \"vendor\", package = \"dep\" }",
        "dep",
        "use super::*;\npub fn g(_: dep::Mine) {}\n",
    );
    assert_eq!(
        crawk_stdout(krate.path(), 0, &["deps", "-a"]),
        "user -> dep [Mine]\n"
    );
}

/// `alloc` is a crate only under `extern crate alloc;`, which cannot stand beside
/// a module `alloc`, so with one the name is the module.
#[test]
fn a_module_named_like_an_undeclared_sysroot_crate_is_an_edge() {
    let krate = scratch_crate(
        "my_crate",
        &[
            ("src/lib.rs", "pub mod alloc;\npub mod user;\n"),
            ("src/alloc.rs", "pub struct Pool;\n"),
            (
                "src/user.rs",
                "use super::*;\npub fn g(_: alloc::Pool) {}\n",
            ),
        ],
    );
    assert_eq!(
        crawk_stdout(krate.path(), 0, &["deps", "-a"]),
        "user -> alloc [Pool]\n"
    );
}

#[test]
fn a_binary_reaches_the_library_behind_a_leading_colon() {
    let krate = scratch_crate(
        "my_crate",
        &[
            ("src/lib.rs", "pub mod a;\n"),
            ("src/a.rs", "pub struct X;\n"),
            (
                "src/main.rs",
                "mod my_crate { pub struct Own; }\nmod user;\n\
                 fn main() { let _ = my_crate::Own; user::f(); }\n",
            ),
            (
                "src/user.rs",
                "use ::my_crate::a::X;\nuse my_crate::a::X as Y;\n\
                 pub fn f() { let _: (X, Y) = (X, ::my_crate::a::X); }\n",
            ),
        ],
    );
    assert_eq!(
        crawk_stdout(krate.path(), 0, &["deps", "-a"]),
        "bin@my_crate -> bin@my_crate::my_crate [Own]\n\
         bin@my_crate -> bin@my_crate::user [f]\n\
         bin@my_crate::user -> a [X]\n"
    );
}

#[test]
fn the_edition_is_read_per_target() {
    // The library is 2015, so `use core::…` starts at its root; the binary is
    // 2024, so the same path is the crate.
    let library_user = "use core::fmt::D;\npub fn g(_: D) {}\n";
    let binary_user = "use core::fmt::Debug;\npub fn g(_: &dyn Debug) {}\n";
    let krate = scratch_crate(
        "my_crate",
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"my_crate\"\nversion = \"0.1.0\"\nedition = \"2015\"\n\n\
                 [[bin]]\nname = \"tool\"\npath = \"src/tool.rs\"\nedition = \"2024\"\n",
            ),
            ("src/lib.rs", "pub mod core;\npub mod user;\n"),
            ("src/core.rs", "pub mod fmt { pub struct D; }\n"),
            ("src/user.rs", library_user),
            (
                "src/tool.rs",
                "mod core { }\nmod tool_user;\nfn main() { }\n",
            ),
            ("src/tool_user.rs", binary_user),
        ],
    );
    assert_eq!(
        crawk_stdout(krate.path(), 0, &["deps", "-a"]),
        "user -> core::fmt [D]\n"
    );
}
