mod overview;
mod validation;

use anyhow::Context;
use clap::{ArgAction, CommandFactory as _, Parser, Subcommand, ValueEnum, error::ErrorKind};
use crawk::version;
use overview::generate_after_help;
use std::ffi::OsString;
use std::path::PathBuf;
use tracing_subscriber::filter::LevelFilter;
use validation::{validate_depth, validate_module_path};

#[derive(Parser, Debug, Clone)]
#[command(
    version = version::VERSION,
    long_version = version::LONG_VERSION_MESSAGE,
    after_help = generate_after_help(false),
    after_long_help = generate_after_help(true)
)]
#[clap(verbatim_doc_comment)]
/// Analyze Rust module dependencies and structure
///
/// crawk analyzes your Rust codebase and reveals every module dependency — not
/// just `use` statements, but every type annotation, trait bound, struct literal,
/// and macro invocation that ties your code together.
pub(crate) struct CrawkArgs {
    #[clap(flatten)]
    options: CrawkOptions,

    #[command(subcommand)]
    pub command: CrawkCommands,
}

#[derive(Parser, Debug, Clone)]
/// Global options shared across all subcommands (path, verbosity, log file),
/// accepted before or after the subcommand.
pub(crate) struct CrawkOptions {
    /// Specify path to the crate root directory (defaults to current directory)
    #[arg(
        short = 'p',
        long = "path",
        global = true,
        help_heading = "Global options"
    )]
    path: Option<PathBuf>,

    /// Increase output verbosity (-v for info, -vv for debug)
    #[arg(
        short = 'v',
        long = "verbose",
        action = ArgAction::Count,
        global = true,
        help_heading = "Global options"
    )]
    verbose: u8,

    /// Write logs to specified file (INFO level, or DEBUG with -vv); warnings also go to stderr
    #[arg(
        short = 'l',
        long = "log-file",
        value_name = "FILE",
        global = true,
        help_heading = "Global options"
    )]
    log_file: Option<PathBuf>,
}

impl CrawkArgs {
    /// Parses the process arguments; a usage error is printed and ends the
    /// process with clap's exit code (2).
    pub(crate) fn parse_or_exit() -> Self {
        Self::try_parse_validated(std::env::args_os()).unwrap_or_else(|e| e.exit())
    }

    /// [`Parser::try_parse_from`] plus the conflicts clap cannot declare: those
    /// that depend on an option's value.
    fn try_parse_validated<I, T>(args: I) -> Result<Self, clap::Error>
    where
        I: IntoIterator<Item = T>,
        T: Into<OsString> + Clone,
    {
        let parsed = Self::try_parse_from(args)?;
        if let CrawkCommands::Deps(ref deps) = parsed.command {
            deps.reject_orphans_format()?;
        }
        Ok(parsed)
    }

    /// Get the crate root directory
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - No path is provided and the current directory cannot be determined
    /// - The provided path does not exist
    pub(crate) fn crate_root(&self) -> anyhow::Result<PathBuf> {
        match self.options.path.as_ref() {
            Some(path) => {
                if !path.exists() {
                    anyhow::bail!("Provided path '{}' does not exist", path.display());
                }
                Ok(path.clone())
            }
            None => std::env::current_dir().context("Failed to get current directory"),
        }
    }

    /// Get the log level filter based on verbosity
    /// # Returns
    /// LevelFilter: WARN (default), INFO (-v), or DEBUG (-vv)
    #[must_use]
    pub(crate) const fn verbosity(&self) -> LevelFilter {
        match self.options.verbose {
            0 => LevelFilter::WARN,
            1 => LevelFilter::INFO,
            _ => LevelFilter::DEBUG,
        }
    }

    /// Get the log file path if specified
    #[must_use]
    pub(crate) const fn log_file(&self) -> Option<&PathBuf> {
        self.options.log_file.as_ref()
    }

    /// Get the log level filter for file logging
    /// # Returns
    /// LevelFilter: INFO (default), or DEBUG (-vv)
    #[must_use]
    pub(crate) const fn file_verbosity(&self) -> LevelFilter {
        match self.options.verbose {
            0 | 1 => LevelFilter::INFO,
            _ => LevelFilter::DEBUG,
        }
    }
}

#[derive(Subcommand, Debug, Clone)]
pub(crate) enum CrawkCommands {
    /// Analyze a module and report all internal crate references
    ///
    /// Inspects the given module's source and reports all internal crate
    /// references — not only `use` statements, but also qualified paths in
    /// type annotations, trait bounds, struct literals, and macro invocations.
    ///
    /// MODULE_PATH: use `::` separated segments without `crate::` prefix.
    ///   e.g. "utils", "parser::visitor"
    ///
    /// Valid root targets: "lib" (library) or a binary target's cargo name
    /// after "bin@" (e.g. "bin@crawk"), whatever its file is called. With -t,
    /// also an integration test's cargo name after "test@" (e.g.
    /// "test@integration").
    /// Any submodule path within those targets is also accepted; a binary's
    /// modules go by "bin@<name>::<path>" (e.g. "bin@crawk::cli"), a test's by
    /// "test@<name>::<path>".
    /// A bare path reaches a module of any target when it names only one, and
    /// otherwise lists the full paths to pick from; test modules count with -t.
    /// Note: references from binary targets use the library's crate name as
    /// prefix (e.g. "crawk::") rather than "crate::".
    ///
    /// When no internal crate dependencies are found, a notice goes to stderr
    /// (exit 0); stdout is empty, or the module header with --format grouped.
    #[clap(verbatim_doc_comment, visible_alias = "u")]
    Use(UseArgs),

    /// List all modules in the crate
    ///
    /// Discovers and displays the module structure of a Rust crate.
    /// Always lists recursively; use --depth to limit visible levels.
    ///
    /// Without MODULE_PATH: lists modules from all targets. When modules from
    /// multiple distinct targets are found, each line is prefixed with a target
    /// tag: [lib], [bin@name], [test@name]. Use --targets to always show the tag.
    ///
    /// With MODULE_PATH: scopes to that module's subtree (root included).
    /// Target tags are suppressed unless --targets is given.
    ///
    /// When no module matches the filters, a notice goes to stderr (exit 0).
    #[clap(verbatim_doc_comment, visible_aliases = ["ls", "l"])]
    List(ListArgs),

    /// Show inter-module dependency graph for the entire crate
    ///
    /// Analyzes every module in every compilation target (lib, binaries, and
    /// optionally integration tests) and reports which modules import from
    /// which other modules. Each line is one directed dependency edge:
    ///
    ///   source -> target
    ///
    /// Both `source` and `target` are `::` separated module paths. The graph
    /// covers intra-target dependencies: references that cross target boundaries
    /// (e.g. a binary importing from the lib via its crate name) are tracked
    /// as `crate::` qualified paths and therefore included automatically.
    ///
    /// The graph is built from every internal `crate::` reference found — not
    /// just `use` statements, but also qualified paths in type annotations,
    /// trait bounds, struct literals, and macro invocations.
    ///
    /// Output is sorted alphabetically by source then target. Duplicate edges
    /// (produced by depth truncation or multiple references to the same module)
    /// and self-loops are removed automatically.
    ///
    /// When no inter-module dependencies are found, a notice goes to stderr
    /// (exit 0); stdout is empty, or an empty graph with --format dot.
    ///
    /// Use --depth 1 for a bird's-eye view of top-level module relationships.
    /// Use --format dot to pipe directly into Graphviz:
    ///   crawk deps -f dot | dot -Tsvg -o deps.svg
    ///   crawk deps -d 1 -f dot | xdot -
    #[clap(verbatim_doc_comment, visible_alias = "d")]
    Deps(DepsArgs),

    /// Explain why a module depends on another module
    ///
    /// Shows the concrete references that create the dependency edge from
    /// SOURCE to TARGET. This is a drill-down from `deps` — it answers
    /// "what specific items does SOURCE use from TARGET?"
    ///
    /// Both SOURCE and TARGET are `::` separated module paths without
    /// `crate::` prefix. e.g. "analyzer", "parser::visitor"
    ///
    /// When SOURCE has no references to TARGET, a notice goes to stderr (exit 0).
    ///
    /// Use -r to include SOURCE's submodules in the search.
    #[clap(verbatim_doc_comment, visible_alias = "w")]
    Why(WhyArgs),

    /// Check module dependencies against architectural rules
    ///
    /// Loads rules from a `crawk.toml` (or `.crawk.toml`) file in the crate root
    /// — or from the path given with --config — and verifies that the crate's
    /// inter-module dependencies obey them. Designed for CI:
    ///
    ///   exit 0   all rules satisfied
    ///   exit 1   one or more violations (printed to stdout)
    ///   exit 2   operational error (missing/invalid config, unknown module)
    ///
    /// Category `layers`: named groups, each an ordered stack where a lower
    /// layer must not depend on a higher one. Each entry covers its whole
    /// module subtree; groups are independent and may overlap (a shared module
    /// is checked in each group it belongs to).
    ///
    ///   [[check.layers]]
    ///   name = "arch"
    ///   order = ["api", "service", "infra"]
    ///
    /// `api` may depend on `service`/`infra`, but `infra` must not depend on
    /// `service` or `api`.
    ///
    /// Category `deny`: one banned edge. Subtree matching is opt-in — a bare
    /// name is exact, an explicit `::*` covers the subtree.
    ///
    ///   [[check.deny]]
    ///   from = "api"
    ///   to = "infra::*"
    ///
    /// Category `restrict`: the complement of `deny` — a module matching `from`
    /// may depend only on the `to` targets (same patterns as `deny`). Edges
    /// inside the `from` scope, siblings included, are exempt; `to = []` is
    /// legal, a missing `to` is an error; overlapping rules intersect.
    ///
    ///   [[check.restrict]]
    ///   from = "cli"
    ///   to = ["analyzer"]
    ///
    /// Category `deny-cycles`: bans dependency loops, reporting one violation
    /// per edge of each loop. A loop between a module and its own submodules is
    /// containment, not a tangle, and stays exempt unless you also set
    /// `deny-parent-child-cycles = true`. Loops a crate already has can be
    /// grandfathered; a loop passes when its modules are a subset of an entry,
    /// so a module joining the loop is reported again.
    ///
    ///   [check]
    ///   deny-cycles = true
    ///
    ///   [[check.allow-cycle]]
    ///   modules = ["alpha", "beta"]
    ///
    /// `--init` writes that baseline for you, so the rule starts green.
    // The `order = ["api", ...]` and `to = ["analyzer"]` TOML examples read as
    // intra-doc links to clippy; they are config snippets, and clap renders the
    // doc verbatim so a fenced code block would leak backticks into `--help`.
    #[allow(clippy::doc_link_with_quotes)]
    #[clap(verbatim_doc_comment, visible_alias = "c")]
    Check(CheckArgs),
}

#[derive(ValueEnum, Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum UseOutputFormat {
    /// Flat sorted list (default)
    #[default]
    Plain,
    /// Grouped by source module
    Grouped,
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Parser, Debug, Clone)]
/// Arguments for the `use` subcommand — selects the module and controls analysis options.
pub(crate) struct UseArgs {
    /// Module path relative to the crate root (e.g., "utils" or "foo::bar::baz")
    #[clap(verbatim_doc_comment)]
    #[arg(value_parser = validate_module_path)]
    pub module_path: String,

    /// Recursively analyze all submodules (disabled by default)
    #[clap(verbatim_doc_comment)]
    #[arg(short = 'r', long = "recursive", default_value_t = false)]
    pub recursive: bool,

    /// Include modules defined in `#[cfg(test)]` blocks (excluded by default)
    #[clap(verbatim_doc_comment)]
    #[arg(short = 't', long = "include-tests", default_value_t = false)]
    pub include_tests: bool,

    /// Expand grouped imports into individual paths
    ///
    /// e.g., a::{x, y} becomes a::x, a::y
    #[clap(verbatim_doc_comment)]
    #[arg(short = 'e', long = "expand", default_value_t = false)]
    pub expand: bool,

    /// Truncate displayed dependency paths to at most N segments
    ///
    /// Paths with ≤N segments are shown unchanged. After truncation,
    /// duplicates are removed and the result is sorted.
    ///
    /// Caveat: grouped imports (e.g. crate::foo::{A, B}) count as 1
    /// segment (just "foo"); they are not truncated even at --depth 1.
    /// Use --expand first if you want individual items truncated.
    ///
    /// e.g., --depth 1: crate::foo::Bar → crate::foo
    ///       --depth 2: crate::foo::Bar → crate::foo::Bar (unchanged)
    #[clap(verbatim_doc_comment)]
    #[arg(short = 'd', long = "depth", value_name = "N", value_parser = validate_depth)]
    pub depth: Option<usize>,

    /// Output format
    ///
    /// plain   — flat sorted list (default)
    /// grouped — grouped by source module
    #[clap(verbatim_doc_comment)]
    #[arg(short = 'f', long = "format", value_name = "FMT", value_enum, default_value_t = UseOutputFormat::Plain)]
    pub format: UseOutputFormat,

    /// Resolve glob imports (`use crate::foo::*`) to explicit items
    ///
    /// When enabled, glob imports are expanded into the individual items
    /// they resolve to based on the target module's public API.
    ///
    /// e.g., foo::* becomes foo::Bar, foo::Baz
    ///
    /// Note: globs inside groups (e.g. crate::foo::{Bar, *}) are only
    /// resolved when --expand is also active. Use -e -G together to fully
    /// flatten all grouped and glob imports.
    /// Unresolvable globs (private or missing targets) are kept as `*`.
    #[clap(verbatim_doc_comment)]
    #[arg(short = 'G', long = "resolve-globs", default_value_t = false)]
    pub resolve_globs: bool,
}

#[derive(ValueEnum, Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum ListOutputFormat {
    /// One module per line (default)
    #[default]
    Plain,
    /// ASCII table with aligned columns
    Table,
}

#[derive(Parser, Debug, Clone)]
/// Arguments for the `list` subcommand — lists modules in the crate.
pub(crate) struct ListArgs {
    /// Module path to scope the listing (default: entire crate)
    ///
    /// e.g., "parser" lists only parser and its submodules
    #[clap(verbatim_doc_comment)]
    #[arg(value_parser = validate_module_path)]
    pub module_path: Option<String>,

    /// Include modules defined in `#[cfg(test)]` blocks (excluded by default)
    #[clap(verbatim_doc_comment)]
    #[arg(short = 't', long = "include-tests", default_value_t = false)]
    pub include_tests: bool,

    /// Limit the listing to modules of at most N path segments
    ///
    /// --depth 1: top-level only  (e.g. "parser")
    /// --depth 2: top-level + one nesting level (e.g. "parser", "parser::visitor")
    ///
    /// Deeper modules are left out; `use` and `deps` truncate paths instead.
    /// Segments count from the crate root, not from MODULE_PATH, so a
    /// MODULE_PATH of more than N segments lists nothing.
    #[clap(verbatim_doc_comment)]
    #[arg(short = 'd', long = "depth", value_name = "N", value_parser = validate_depth)]
    pub depth: Option<usize>,

    /// Filter modules by case-sensitive substring match on module path
    ///
    /// e.g., --filter parser matches "parser", "parser::visitor"
    ///       --filter Parser  → no results (module names are lowercase)
    #[clap(verbatim_doc_comment)]
    #[arg(short = 'F', long = "filter", value_name = "PAT")]
    pub filter: Option<String>,

    #[clap(flatten)]
    pub display: ListDisplayArgs,

    /// Output format
    ///
    /// plain — one module per line (default)
    /// table — ASCII table with aligned columns
    #[clap(verbatim_doc_comment)]
    #[arg(short = 'f', long = "format", value_name = "FMT", value_enum, default_value_t = ListOutputFormat::Plain)]
    pub format: ListOutputFormat,
}

#[derive(ValueEnum, Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum CyclesMode {
    /// Show only modules and edges involved in cycles (default)
    #[default]
    Detect,
    #[value(
        help = "Full dependency graph with cycle edges highlighted.\n           DOT only; plain/grouped fall back to detect with a warning"
    )]
    Highlight,
}

#[derive(ValueEnum, Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum DepsOutputFormat {
    /// Flat sorted list of edges (default)
    #[default]
    Plain,
    /// Grouped by source module with fan-out counts
    Grouped,
    /// Graphviz DOT format
    Dot,
}

#[derive(Parser, Debug, Clone)]
/// Arguments for the `deps` subcommand — controls depth, format, and test inclusion.
pub(crate) struct DepsArgs {
    /// Include modules defined in `#[cfg(test)]` blocks (excluded by default)
    #[clap(verbatim_doc_comment)]
    #[arg(short = 't', long = "include-tests", default_value_t = false)]
    pub include_tests: bool,

    /// Truncate module paths to at most N segments
    ///
    /// Applied to **both** source and target of every edge. Edges that become
    /// identical after truncation (including self-loops such as
    /// "parser -> parser") are silently removed.
    ///
    /// --depth 1  top-level modules only (e.g. "parser", "format")
    /// --depth 2  top-level + one nesting level (e.g. "format::flat")
    /// (omit)     full granularity — paths taken as-is from source
    #[clap(verbatim_doc_comment)]
    #[arg(short = 'd', long = "depth", value_name = "N", value_parser = validate_depth)]
    pub depth: Option<usize>,

    /// Output format
    ///
    /// plain   — flat sorted list of edges (default)
    /// grouped — grouped by source module with fan-out counts
    /// dot     — Graphviz DOT (pipe to `dot -Tsvg -o deps.svg` or `xdot -`)
    #[clap(verbatim_doc_comment)]
    #[arg(short = 'f', long = "format", value_name = "FMT", value_enum, default_value_t = DepsOutputFormat::Plain)]
    pub format: DepsOutputFormat,

    /// Detect and display dependency cycles (strongly connected components)
    ///
    /// Reports groups of modules involved in circular dependencies using
    /// Tarjan's SCC algorithm. Each reported cycle is a maximal set of
    /// modules where every module can transitively reach every other —
    /// overlapping loops are merged into one SCC, so a single cycle in
    /// the output may represent multiple intertwined circular paths.
    ///
    /// Without a value or with `detect`: shows only the modules and
    /// edges that participate in cycles.
    ///
    /// With `highlight`: renders the full dependency graph with cycle
    /// edges visually marked. Only effective with --format dot (uses
    /// orange bold edges and dashed cluster borders). Plain and grouped
    /// formats ignore highlight and fall back to detect mode with a
    /// warning.
    ///
    /// Useful combinations:
    ///   --depth 1     cycle detection at top-level module granularity;
    ///                 simplifies large SCCs into a coarser view
    ///   --show-apis   annotates cycle edges with the symbols that
    ///                 create the dependency, helping locate the cause
    ///
    /// When there are no cycles, a notice goes to stderr (exit 0).
    #[clap(verbatim_doc_comment)]
    #[arg(
        long = "cycles",
        value_name = "MODE",
        num_args = 0..=1,
        default_missing_value = "detect",
        value_enum,
        conflicts_with = "route",
    )]
    pub cycles: Option<CyclesMode>,

    /// Show API names (symbols) that create each dependency edge
    ///
    /// Annotates every edge with the concrete items (types, functions,
    /// traits, macros, …) that the source module references from the
    /// target module.
    ///
    /// e.g.  analyzer -> reference [GroupItem, PathPrefix, TypeReference]
    #[clap(verbatim_doc_comment)]
    #[arg(
        short = 'a',
        long = "show-apis",
        default_value_t = false,
        conflicts_with = "route"
    )]
    pub show_apis: bool,

    /// List modules with no incoming dependencies (orphans)
    ///
    /// Shows modules that no other module depends on — potential dead code
    /// or disconnected modules. Entry points (lib, main) are included
    /// since they naturally have no dependents.
    ///
    /// Respects --depth (orphans computed on truncated module paths).
    /// The output is always a plain list: --show-apis and any --format other
    /// than plain are errors.
    ///
    /// When every module has a dependent, a notice goes to stderr (exit 0).
    #[clap(verbatim_doc_comment)]
    #[arg(long = "orphans", default_value_t = false, conflicts_with_all = ["cycles", "route", "show_apis"])]
    pub orphans: bool,

    /// Show all shortest dependency paths from SOURCE to TARGET
    ///
    /// Finds every path of minimum hop-count that leads from SOURCE to
    /// TARGET in the dependency graph. Multiple paths are reported when
    /// the graph contains several equally short routes (e.g. a diamond
    /// dependency where two parallel chains have the same length).
    ///
    /// Each path is printed as a chain of arrows:
    ///   source -> intermediate -> target
    ///
    /// "Shortest" is measured in edges (hops). All reported paths have
    /// the same length; longer routes are not shown.
    ///
    /// SOURCE and TARGET are `::` separated module paths, the same
    /// format used by other commands (e.g. `parser`, `format::deps_cmd`).
    ///
    /// Useful combinations:
    ///   --depth N     truncate each node to N segments; paths that
    ///                 become identical after truncation are deduplicated
    ///   --format dot  full dependency graph with path edges highlighted
    ///                 in red (bold) on top of all other edges
    ///
    /// Prints "No path from 'SOURCE' to 'TARGET'." to stderr and exits 0
    /// when no dependency path exists between the two modules.
    #[clap(verbatim_doc_comment)]
    #[arg(
        long = "route",
        num_args = 2,
        value_names = ["SOURCE", "TARGET"],
        value_parser = validate_module_path,
        conflicts_with_all = ["cycles", "orphans", "show_apis"],
    )]
    pub route: Option<Vec<String>>,
}

impl DepsArgs {
    /// `--orphans` always prints a plain list, so any other `--format` is a
    /// usage error, worded like the conflicts clap reports itself.
    fn reject_orphans_format(&self) -> Result<(), clap::Error> {
        if !self.orphans || self.format == DepsOutputFormat::Plain {
            return Ok(());
        }
        let value = self.format.to_possible_value();
        let name = value.as_ref().map_or("", |value| value.get_name());
        let message = format!("the argument '--orphans' cannot be used with '--format {name}'");

        // Built, so that the usage line reads `crawk deps`, not `deps`.
        let mut root = CrawkArgs::command();
        root.build();
        let error = match root.find_subcommand_mut("deps") {
            Some(deps) => deps.error(ErrorKind::ArgumentConflict, message),
            None => root.error(ErrorKind::ArgumentConflict, message),
        };
        Err(error)
    }
}

#[derive(Parser, Debug, Clone, Default)]
pub(crate) struct ListDisplayArgs {
    /// Show source file paths alongside module names
    #[clap(verbatim_doc_comment)]
    #[arg(short = 's', long = "source", default_value_t = false)]
    pub show_source: bool,

    /// Show module visibility (pub, pub(crate), …; private if none)
    #[clap(verbatim_doc_comment)]
    #[arg(short = 'i', long = "visibility", default_value_t = false)]
    pub show_visibility: bool,

    /// Always show the target tag column ([lib], [bin@name], [test@name])
    ///
    /// By default, the tag is shown only when modules from multiple distinct
    /// targets are present. Use this flag to force the tag in any context —
    /// including when a MODULE_PATH is given or when only one target has modules.
    ///
    /// Useful for scripting when a consistent output format is required.
    #[clap(verbatim_doc_comment)]
    #[arg(short = 'T', long = "targets", default_value_t = false)]
    pub show_targets: bool,
}

#[derive(ValueEnum, Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum WhyOutputFormat {
    /// Flat sorted list of references (default)
    #[default]
    Plain,
    /// Grouped by source submodule
    Grouped,
}

#[derive(Parser, Debug, Clone)]
/// Arguments for the `why` subcommand — explains a dependency between two modules.
pub(crate) struct WhyArgs {
    /// Source module that depends on TARGET (e.g., "analyzer" or "parser::visitor")
    #[clap(verbatim_doc_comment)]
    #[arg(value_parser = validate_module_path)]
    pub source: String,

    /// Target module being depended on (e.g., "reference" or "discover::module_tree")
    #[clap(verbatim_doc_comment)]
    #[arg(value_parser = validate_module_path)]
    pub target: String,

    /// Recursively include SOURCE's submodules (disabled by default)
    #[clap(verbatim_doc_comment)]
    #[arg(short = 'r', long = "recursive", default_value_t = false)]
    pub recursive: bool,

    /// Include modules defined in `#[cfg(test)]` blocks (excluded by default)
    #[clap(verbatim_doc_comment)]
    #[arg(short = 't', long = "include-tests", default_value_t = false)]
    pub include_tests: bool,

    /// Output format
    ///
    /// plain   — flat sorted list of references (default)
    /// grouped — grouped by source submodule (useful with -r)
    #[clap(verbatim_doc_comment)]
    #[arg(short = 'f', long = "format", value_name = "FMT", value_enum, default_value_t = WhyOutputFormat::Plain)]
    pub format: WhyOutputFormat,
}

#[derive(ValueEnum, Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum CheckOutputFormat {
    /// One violation per line (default)
    #[default]
    Plain,
}

#[derive(Parser, Debug, Clone)]
/// Arguments for the `check` subcommand — validates dependencies against rules.
pub(crate) struct CheckArgs {
    /// Generate a starter `crawk.toml` in the crate root and exit
    ///
    /// Lists the crate's top-level modules as a single `layers` group for you
    /// to order (highest layer first), turns `deny-cycles` on, and freezes the
    /// loops the crate already has as `allow-cycle` entries — so the cycle rule
    /// starts green and catches the next one. Refuses to overwrite an existing
    /// `crawk.toml` or `.crawk.toml`. With --config, the file is written to
    /// that path instead, and only a file already there is refused. Reports no
    /// violations, so --show-apis is an error here.
    #[clap(verbatim_doc_comment)]
    #[arg(long = "init", default_value_t = false, conflicts_with = "show_apis")]
    pub init: bool,

    /// Path to the rule config file
    ///
    /// When omitted, the crate root is searched for `crawk.toml`, then
    /// `.crawk.toml` (the plain name wins if both exist). A missing config is an
    /// error (exit 2), not a silent pass.
    #[clap(verbatim_doc_comment)]
    #[arg(short = 'c', long = "config", value_name = "FILE")]
    pub config: Option<PathBuf>,

    /// Include modules defined in `#[cfg(test)]` blocks (excluded by default)
    #[clap(verbatim_doc_comment)]
    #[arg(short = 't', long = "include-tests", default_value_t = false)]
    pub include_tests: bool,

    /// Annotate each violation with the API symbols that create the edge
    #[clap(verbatim_doc_comment)]
    #[arg(short = 'a', long = "show-apis", default_value_t = false)]
    pub show_apis: bool,

    /// Output format
    ///
    /// plain — one violation per line (default)
    #[clap(verbatim_doc_comment)]
    #[arg(short = 'f', long = "format", value_name = "FMT", value_enum, default_value_t = CheckOutputFormat::Plain)]
    pub format: CheckOutputFormat,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use test_case::test_case;

    /// clap copies global options into every subcommand, so a subcommand option
    /// reusing one of their names breaks parsing; release builds skip the check.
    #[test]
    fn test_command_definition_is_consistent() {
        CrawkArgs::command().debug_assert();
    }

    /// `-V` prints the version at the root. clap does not copy it into the
    /// subcommands, so `debug_assert()` accepts one that gives it another meaning.
    #[test]
    fn should_reserve_version_short_for_root() {
        let root = CrawkArgs::command();
        let reusing: Vec<_> = root
            .get_subcommands()
            .filter(|subcommand| {
                subcommand
                    .get_arguments()
                    .any(|arg| arg.get_short() == Some('V'))
            })
            .map(clap::Command::get_name)
            .collect();

        assert!(reusing.is_empty(), "-V is redefined by: {reusing:?}");
    }

    /// One letter per command; `ls` for `list` is the only extra, a shell habit.
    /// Hidden aliases count too.
    #[test]
    fn should_alias_each_command_by_its_first_letter() {
        let root = CrawkArgs::command();
        let offending: Vec<_> = root
            .get_subcommands()
            .map(|command| {
                let aliases: Vec<_> = command
                    .get_all_aliases()
                    .filter(|alias| (command.get_name(), *alias) != ("list", "ls"))
                    .collect();
                (command.get_name(), aliases)
            })
            .filter(|(name, aliases)| {
                !matches!(aliases.as_slice(), [alias] if alias.len() == 1 && name.starts_with(alias))
            })
            .collect();

        assert!(offending.is_empty(), "bad aliases: {offending:?}");
    }

    /// `-h` prints an argument's whole first paragraph, and `verbatim_doc_comment`
    /// turns off clap's own removal of the trailing period.
    #[test]
    fn should_keep_option_summaries_to_one_line_without_period() {
        let root = CrawkArgs::command();
        let offending: Vec<_> = std::iter::once(&root)
            .chain(root.get_subcommands())
            .flat_map(|command| {
                command
                    .get_arguments()
                    .map(move |arg| (command.get_name(), arg))
            })
            .filter(|(_, arg)| {
                let summary = arg.get_help().map(ToString::to_string).unwrap_or_default();
                summary.is_empty() || summary.contains('\n') || summary.ends_with('.')
            })
            .map(|(command, arg)| format!("{command} {}", arg.get_id()))
            .collect();

        assert!(offending.is_empty(), "bad summaries: {offending:?}");
    }

    /// Without `value_name`, clap prints the field name (`<LOG_FILE>`).
    #[test_case("log-file", "FILE", 1; "log file")]
    #[test_case("config", "FILE", 1; "config")]
    #[test_case("depth", "N", 3; "depth")]
    #[test_case("filter", "PAT", 1; "filter")]
    #[test_case("format", "FMT", 5; "format")]
    #[test_case("cycles", "MODE", 1; "cycles")]
    fn should_name_option_values_consistently(long: &str, expected: &str, count: usize) {
        let root = CrawkArgs::command();
        let names: Vec<_> = std::iter::once(&root)
            .chain(root.get_subcommands())
            .flat_map(clap::Command::get_arguments)
            .filter(|arg| arg.get_long() == Some(long))
            .map(|arg| {
                arg.get_value_names()
                    .unwrap_or_default()
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
            })
            .collect();

        assert_eq!(names, vec![vec![expected.to_owned()]; count]);
    }

    #[test_case("-i"; "short")]
    #[test_case("--visibility"; "long")]
    fn should_accept_both_visibility_spellings(flag: &str) {
        assert!(matches!(
            command(&["crawk", "list", flag]),
            CrawkCommands::List(ListArgs {
                display: ListDisplayArgs {
                    show_visibility: true,
                    ..
                },
                ..
            })
        ));
    }

    #[test_case(&["use", "foo"]; "use_")]
    #[test_case(&["list"]; "list")]
    #[test_case(&["deps"]; "deps")]
    #[test_case(&["why", "foo", "bar"]; "why")]
    #[test_case(&["check"]; "check")]
    fn should_accept_global_options_after_subcommand(subcommand: &[&str]) {
        let args = std::iter::once(&"crawk")
            .chain(subcommand)
            .chain(&["-p", "root", "-vv", "-l", "run.log"]);
        let parsed = CrawkArgs::try_parse_from(args).unwrap();

        assert_eq!(parsed.options.path.as_deref(), Some(Path::new("root")));
        assert_eq!(parsed.options.verbose, 2);
        assert_eq!(
            parsed.log_file().map(PathBuf::as_path),
            Some(Path::new("run.log"))
        );
    }

    /// Given on both sides, the value after the subcommand wins; `-v` counts
    /// are not added up.
    #[test]
    fn should_prefer_global_options_after_subcommand() {
        let parsed = CrawkArgs::try_parse_from([
            "crawk", "-p", "before", "-vv", "deps", "-p", "after", "-v",
        ])
        .unwrap();

        assert_eq!(parsed.options.path.as_deref(), Some(Path::new("after")));
        assert_eq!(parsed.options.verbose, 1);
    }

    #[test_case(&["--orphans", "-f", "dot"]; "dot")]
    #[test_case(&["--orphans", "-f", "grouped"]; "grouped")]
    #[test_case(&["-f", "dot", "--orphans"]; "format first")]
    #[test_case(&["--orphans", "-a"]; "show apis")]
    fn should_reject_flags_without_effect_on_orphans(flags: &[&str]) {
        let error = parse_deps(flags).unwrap_err();

        assert_eq!(error.kind(), ErrorKind::ArgumentConflict);
        assert_eq!(error.exit_code(), 2);
    }

    #[test_case(&["--orphans"]; "orphans")]
    #[test_case(&["--orphans", "-f", "plain"]; "orphans plain")]
    #[test_case(&["-f", "dot", "-a"]; "graph")]
    #[test_case(&["--cycles", "-f", "dot", "-a"]; "cycles")]
    #[test_case(&["--route", "foo", "bar", "-f", "dot"]; "route")]
    fn should_accept_deps_formats_with_effect(flags: &[&str]) {
        assert!(parse_deps(flags).is_ok());
    }

    /// Parses `crawk deps` with the given flags, value-dependent conflicts included.
    fn parse_deps(flags: &[&str]) -> Result<CrawkArgs, clap::Error> {
        CrawkArgs::try_parse_validated(["crawk", "deps"].iter().chain(flags))
    }

    /// Parses a command line and returns its subcommand.
    fn command(args: &[&str]) -> CrawkCommands {
        CrawkArgs::try_parse_from(args).unwrap().command
    }

    /// Without `-f`, every command parses the `[default: …]` string clap shows
    /// in `--help` back into the format enum's default variant.
    #[test]
    fn test_format_defaults_to_plain() {
        assert!(matches!(
            command(&["crawk", "use", "foo"]),
            CrawkCommands::Use(UseArgs {
                format: UseOutputFormat::Plain,
                ..
            })
        ));
        assert!(matches!(
            command(&["crawk", "list"]),
            CrawkCommands::List(ListArgs {
                format: ListOutputFormat::Plain,
                ..
            })
        ));
        assert!(matches!(
            command(&["crawk", "deps"]),
            CrawkCommands::Deps(DepsArgs {
                format: DepsOutputFormat::Plain,
                ..
            })
        ));
        assert!(matches!(
            command(&["crawk", "why", "foo", "bar"]),
            CrawkCommands::Why(WhyArgs {
                format: WhyOutputFormat::Plain,
                ..
            })
        ));
        assert!(matches!(
            command(&["crawk", "check"]),
            CrawkCommands::Check(CheckArgs {
                format: CheckOutputFormat::Plain,
                ..
            })
        ));
    }
}
