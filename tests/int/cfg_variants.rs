//! A module declared once per platform or feature, under exclusive `#[cfg]`s.
//!
//! The crates are written into tempdirs, so the assertions read the output
//! directly (see `bin_names`).

use tempfile::TempDir;

use super::bin_names::{crawk_failure, scratch_crate, write_rules};

/// Bans the edge every crate here has between two modules the variants do not
/// touch.
const DENY_USER_A: &str = "[check]\n[[check.deny]]\nfrom = \"user\"\nto = \"a\"\n";

/// `imp` has the child `p` in one variant and `q` in the other.
fn different_children() -> TempDir {
    scratch_crate(
        "variants",
        &[
            (
                "src/lib.rs",
                "pub mod a;\npub mod b;\npub mod user;\n\
                 #[cfg(unix)]\npub mod imp { pub mod p { pub use crate::a::A; } }\n\
                 #[cfg(not(unix))]\npub mod imp { pub mod q { pub use crate::b::B; } }\n",
            ),
            ("src/a.rs", "pub struct A;\n"),
            ("src/b.rs", "pub struct B;\n"),
            ("src/user.rs", "pub use crate::a::A;\n"),
        ],
    )
}

/// A target that cannot be analysed used to leave the graph with no more than a
/// log line: `check` was clean although the rule is broken.
#[test]
fn check_fails_when_a_target_cannot_be_analysed() {
    let krate = different_children();
    write_rules(krate.path(), DENY_USER_A);
    let stderr = crawk_failure(krate.path(), 2, &["check"]);
    assert!(
        stderr.starts_with("Error: Error analyzing module 'imp::q'"),
        "{stderr}"
    );
}

#[test]
fn deps_fails_when_a_target_cannot_be_analysed() {
    let krate = different_children();
    let stderr = crawk_failure(krate.path(), 1, &["deps"]);
    assert!(
        stderr.starts_with("Error: Error analyzing module 'imp::q'"),
        "{stderr}"
    );
}

/// A baseline frozen from part of the graph would miss loops.
#[test]
fn check_init_writes_nothing_when_a_target_cannot_be_analysed() {
    let krate = different_children();
    crawk_failure(krate.path(), 2, &["check", "--init"]);
    assert!(!krate.path().join("crawk.toml").exists());
}
