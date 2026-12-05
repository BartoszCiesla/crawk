use crawk::version;

/// Generate the after-help text displayed at the end of the CLI help message
///
/// When `long_help` is `true`, appends build metadata including the build
/// timestamp, target platform, rustc version, build user, and homepage URL.
pub(super) fn generate_after_help(long_help: bool) -> String {
    let name = version::NAME;
    let after_help = format!(
        "Run '{name} --help' for full help message.\n\
         Run '{name} COMMAND --help' for more information on a command.\n\n"
    );

    if long_help {
        let timestamp = whole_seconds(version::BUILD_TIMESTAMP);
        let target = version::BUILD_TARGET;
        let rustc = version::RUSTC_VERSION;
        let user = version::BUILD_USER;
        let homepage = version::REPOSITORY;
        let build_info = format!("Built on {timestamp}Z for {target} ({rustc}) by {user}");

        format!(
            "{after_help}For more about the tool head to {homepage}\n\n\
             {build_info}\n"
        )
    } else {
        after_help
    }
}

/// Cut a build timestamp down to whole seconds, without the zone designator
///
/// vergen writes `2026-10-18T18:38:41.123456789Z`; the nix flake's
/// `CRAWK_BUILD_TIMESTAMP` override writes `2026-10-18T18:38:41Z`. Both
/// become `2026-10-18T18:38:41`, so the caller can append one `Z`.
fn whole_seconds(timestamp: &str) -> &str {
    let timestamp = timestamp.strip_suffix('Z').unwrap_or(timestamp);
    timestamp
        .rsplit_once('.')
        .map_or(timestamp, |(before, _)| before)
}

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::*;

    #[test_case("2026-10-18T18:38:41.123456789Z" ; "vergen fractional seconds")]
    #[test_case("2026-10-18T18:38:41Z" ; "nix override without fraction")]
    #[test_case("2026-10-18T18:38:41" ; "no zone and no fraction")]
    fn whole_seconds_drops_fraction_and_zone(raw: &str) {
        assert_eq!(whole_seconds(raw), "2026-10-18T18:38:41");
    }
}
