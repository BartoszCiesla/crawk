use super::{temp_bare_crate, temp_bare_crate_named, temp_cycle_crate};
use crate::common::crawk;
use insta::with_settings;
use insta_cmd::assert_cmd_snapshot;

// `--init` on a crate with no existing config: writes `crawk.toml`, exits 0,
// and prints the friendly next-steps message (the one users actually read).
// The temp dir path is filtered out since it's machine/run-specific.
#[test]
fn init_writes_config_and_prints_next_steps() {
    let dir = temp_bare_crate();
    let root = dir.path().to_str().expect("utf8 path");
    let filters = vec![(root, "[ROOT]")];

    with_settings!({
        filters => filters,
    }, {
        assert_cmd_snapshot!(
            crawk()
                .arg("-p")
                .arg(root)
                .arg("check")
                .arg("--init")
        );
    });

    let written = std::fs::read_to_string(dir.path().join("crawk.toml")).expect("read crawk.toml");
    assert!(written.contains("[[check.layers]]"));
    assert!(written.contains("name = \"init_fixture\""));
}

// `--init` reports no violations, so `--show-apis` has nothing to annotate: a
// usage error, and no config is written.
#[test]
fn init_rejects_show_apis() {
    let dir = temp_bare_crate();
    let output = crawk()
        .arg("-p")
        .arg(dir.path())
        .args(["check", "--init", "-a"])
        .output()
        .expect("run crawk");

    assert_eq!(output.status.code(), Some(2));
    assert_eq!(output.stdout, b"");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("'--init' cannot be used with '--show-apis'"),
        "{stderr}"
    );
    assert!(!dir.path().join("crawk.toml").exists());
}

// With `--config`, the scaffold goes to that path instead of the crate root, so
// a `crawk.toml` already there neither blocks it nor gets touched.
#[test]
fn init_with_config_writes_only_to_that_path() {
    let dir = temp_bare_crate();
    let default_config = dir.path().join("crawk.toml");
    let target = dir.path().join("arch.toml");
    std::fs::write(&default_config, "[check]\n").expect("write crawk.toml");

    let status = crawk()
        .arg("-p")
        .arg(dir.path())
        .args(["check", "--init", "--config"])
        .arg(&target)
        .status()
        .expect("run crawk check --init --config");
    assert!(status.success());

    let written = std::fs::read_to_string(&target).expect("read arch.toml");
    assert!(written.contains("[[check.layers]]"), "{written}");
    let untouched = std::fs::read_to_string(&default_config).expect("read crawk.toml");
    assert_eq!(untouched, "[check]\n");
}

// The layer group's name is a label for people, so it stays the package name
// as `Cargo.toml` spells it — not the crate name Rust paths use for the library.
#[test]
fn init_names_the_layer_group_after_the_package() {
    let dir = temp_bare_crate_named("init-fixture");

    let status = crawk()
        .arg("-p")
        .arg(dir.path())
        .arg("check")
        .arg("--init")
        .status()
        .expect("run crawk check --init");
    assert!(status.success());

    let written = std::fs::read_to_string(dir.path().join("crawk.toml")).expect("read crawk.toml");
    assert!(written.contains("name = \"init-fixture\""), "{written}");
}

// `--init` on a crate that already has a loop freezes it: the scaffold turns
// `deny-cycles` on and grandfathers the existing cycle, so the rule starts green
// and ratchets from there. The message says how many loops were frozen.
#[test]
fn init_freezes_existing_cycles() {
    let dir = temp_cycle_crate();
    let root = dir.path().to_str().expect("utf8 path");
    let filters = vec![(root, "[ROOT]")];

    with_settings!({
        filters => filters,
    }, {
        assert_cmd_snapshot!(crawk().arg("-p").arg(root).arg("check").arg("--init"));
    });

    let written = std::fs::read_to_string(dir.path().join("crawk.toml")).expect("read crawk.toml");
    assert!(written.contains("deny-cycles = true"), "{written}");
    assert!(
        written.contains(r#"modules = ["alpha", "beta"]"#),
        "{written}"
    );
}

// The frozen loop must actually be exempt afterwards. The scaffolded layer order
// is a guess, so `check` still reports LAYER rows — but no CYCLE row.
#[test]
fn init_baseline_silences_the_cycle() {
    let dir = temp_cycle_crate();
    let root = dir.path().to_str().expect("utf8 path");

    let init_status = crawk()
        .arg("-p")
        .arg(root)
        .arg("check")
        .arg("--init")
        .status()
        .expect("run crawk check --init");
    assert!(init_status.success());

    let output = crawk()
        .arg("-p")
        .arg(root)
        .arg("check")
        .output()
        .expect("run crawk check");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("CYCLE"), "{stdout}");
}

// `--init` followed by a plain `check` proves the scaffolded config is valid
// and auto-discovered — not just well-formatted text.
#[test]
fn init_then_check_is_clean() {
    let dir = temp_bare_crate();
    let root = dir.path().to_str().expect("utf8 path");

    let init_status = crawk()
        .arg("-p")
        .arg(root)
        .arg("check")
        .arg("--init")
        .status()
        .expect("run crawk check --init");
    assert!(init_status.success());

    let check_status = crawk()
        .arg("-p")
        .arg(root)
        .arg("check")
        .status()
        .expect("run crawk check");
    assert!(check_status.success());
}

// Run from a subdirectory, `--init` still writes beside the package's
// `Cargo.toml`, where a later `crawk check` looks for it.
#[test]
fn init_from_a_subdirectory_writes_to_the_package_root() {
    let dir = temp_bare_crate();
    let src = dir.path().join("src");

    let output = crawk()
        .current_dir(&src)
        .args(["check", "--init"])
        .output()
        .expect("run crawk check --init");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert!(dir.path().join("crawk.toml").exists(), "{stderr}");
    assert!(!src.join("crawk.toml").exists(), "{stderr}");
}

// The package's config blocks `--init` from a subdirectory too: no second
// `crawk.toml` appears there, and the real one stays as it was.
#[test]
fn init_from_a_subdirectory_refuses_when_package_config_exists() {
    let dir = temp_bare_crate();
    let src = dir.path().join("src");
    let config = dir.path().join("crawk.toml");
    std::fs::write(&config, "[check]\n").expect("write crawk.toml");

    let output = crawk()
        .current_dir(&src)
        .args(["check", "--init"])
        .output()
        .expect("run crawk check --init");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("config already exists"), "{stderr}");
    assert!(!src.join("crawk.toml").exists(), "{stderr}");
    let untouched = std::fs::read_to_string(&config).expect("read crawk.toml");
    assert_eq!(untouched, "[check]\n");
}
