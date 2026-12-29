//! A path led by a name that a top-level module of the crate has. Whether it
//! means that module depends on the edition, the extern crates and the imports.
//! The crates are written into tempdirs: a tempdir path would leak into the
//! header of an `insta` snapshot, so the assertions read the output directly.

use tempfile::TempDir;
use test_case::test_case;

use crate::common::crawk_stdout;
use crate::int::bin_names::scratch_crate;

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
