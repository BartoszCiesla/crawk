//! A path led by an imported name resolves through the import wherever it is
//! written, so `use`, `deps -a`, `why` and `check` see what the module uses, not
//! only what it imports. The crates are written into tempdirs: a tempdir path
//! would leak into the header of an `insta` snapshot, so the assertions read the
//! output directly.

use tempfile::TempDir;
use test_case::test_case;

use crate::common::crawk_stdout;
use crate::int::bin_names::{scratch_crate, write_rules};

/// Package `my_crate`: `user` and the binary reach modules by imported names,
/// and `reader` goes through an imported module into that module's child.
fn importing() -> TempDir {
    scratch_crate(
        "my_crate",
        &[
            (
                "src/lib.rs",
                "pub mod a;\npub mod reader;\npub mod render;\npub mod shapes;\npub mod user;\n",
            ),
            ("src/a.rs", "pub mod b;\npub mod io;\n"),
            ("src/a/b.rs", "pub struct X;\npub fn make() -> X { X }\n"),
            ("src/a/io.rs", "pub mod util;\n"),
            ("src/a/io/util.rs", "pub fn read() {}\n"),
            (
                "src/reader.rs",
                "use crate::a::io;\npub fn run() { io::util::read(); }\n",
            ),
            (
                "src/render.rs",
                "use crate::shapes::Circle;\npub const LABEL: &str = \"circle\";\n\
                 pub fn draw(_c: &Circle) {}\n",
            ),
            (
                "src/shapes.rs",
                "pub struct Circle;\nimpl Circle { pub fn new() -> Self { Self } }\n",
            ),
            (
                "src/user.rs",
                "use crate::{a::b::{self as made}, shapes::Circle};\n\
                 pub fn run() {\n    let _x: made::X = made::make();\n    \
                 let _c = Circle::new();\n}\n",
            ),
            (
                "src/main.rs",
                "use my_crate::render;\n\nfn main() {\n    \
                 let circle = my_crate::shapes::Circle;\n    render::draw(&circle);\n    \
                 println!(\"{}\", render::LABEL);\n}\n",
            ),
        ],
    )
}

#[test_case(
    &["use", "bin@my_crate"],
    "my_crate::render\nmy_crate::render::LABEL\nmy_crate::render::draw\nmy_crate::shapes::Circle\n";
    "use on a binary"
)]
#[test_case(
    &["why", "user", "a::b"],
    "crate::a::b\ncrate::a::b::X\ncrate::a::b::make\n";
    "why through an aliased self in a nested group"
)]
#[test_case(
    &["deps", "-a"],
    "bin@my_crate -> render [LABEL, draw]\n\
     bin@my_crate -> shapes [Circle]\n\
     reader -> a::io\n\
     reader -> a::io::util [read]\n\
     render -> shapes [Circle]\n\
     user -> a::b [X, make]\n\
     user -> shapes [Circle, Circle::new]\n";
    "deps with api names"
)]
fn imported_names_are_resolved(args: &[&str], expected: &str) {
    let krate = importing();
    assert_eq!(crawk_stdout(krate.path(), 0, args), expected);
}

// `reader` imports `a::io` only, but `io::util::read()` names its child.
#[test]
fn check_reports_a_banned_module_reached_through_its_imported_parent() {
    let krate = importing();
    write_rules(
        krate.path(),
        "[check]\n[[check.deny]]\nfrom = \"reader\"\nto = \"a::io::util\"\n",
    );
    let stdout = crawk_stdout(krate.path(), 1, &["check", "-a"]);
    assert!(
        stdout.contains("DENY reader -> a::io::util [read]"),
        "stdout:\n{stdout}"
    );
}
