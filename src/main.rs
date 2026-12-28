//! crawk command-line entry point: parses arguments, dispatches to a
//! subcommand, renders its output and maps the outcome to an exit code.

mod cli;
mod format;
mod logger;

use anyhow::Context as _;
use clap::ValueEnum as _;
use cli::{
    CheckArgs, CheckOutputFormat, CrawkArgs, CrawkCommands, CyclesMode, DepsArgs, DepsOutputFormat,
    ListArgs, ListOutputFormat, UseArgs, UseOutputFormat, WhyArgs, WhyOutputFormat,
};
use crawk::{
    AnalysisOptions, Analyzer, AnnotatedEdges, CheckOptions, DependencyGraph,
    DependencyGraphOptions, version,
};
use logger::configure_tracing;
use std::io::{self, Write as _};
use std::path::Path;
use tracing::{info, warn};

/// `eprintln!` that ignores a failed write. With stderr closed (`2>&1 | head`)
/// there is nowhere left to report the failure, and `eprintln!` would panic
/// instead — in `check`, turning exit code 2 into a crash.
macro_rules! stderr_line {
    ($($arg:tt)*) => {{
        let _ = writeln!(::std::io::stderr(), $($arg)*);
    }};
}

fn main() -> anyhow::Result<()> {
    // Parse command-line arguments
    let command = CrawkArgs::parse_or_exit();

    // The check command owns a distinct exit-code contract: 0 clean, 1
    // violations, 2 operational error. Every failure on its path — including
    // the setup steps before dispatch — maps to 2 rather than letting anyhow
    // return the default exit code 1 from `main`.
    let is_check = matches!(command.command, CrawkCommands::Check(_));

    match run(&command) {
        Ok(0) => Ok(()),
        Ok(code) => exit_with(code),
        Err(e) if is_check => {
            stderr_line!("Error: {e:#}");
            exit_with(2)
        }
        Err(e) => Err(e),
    }
}

/// Sole audited `process::exit`: the check command's distinct exit-code
/// contract (0 clean / 1 violations / 2 operational).
fn exit_with(code: i32) -> ! {
    #[allow(clippy::exit)]
    std::process::exit(code)
}

/// Writes a command's rendered output to stdout. A reader that went away
/// (`crawk deps | head`, quitting `less`) is not an error: the rest of the
/// output is no longer wanted, so the run ends with its usual exit code. Any
/// other write failure (e.g. a full disk) propagates as an error.
fn write_stdout(output: &str) -> anyhow::Result<()> {
    let mut stdout = io::stdout().lock();
    match stdout
        .write_all(output.as_bytes())
        .and_then(|()| stdout.flush())
    {
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        result => result.context("failed to write output"),
    }
}

/// Run the requested command. Returns the intended process exit code.
fn run(command: &CrawkArgs) -> anyhow::Result<i32> {
    // Configure logging based on command-line options
    configure_tracing(command)?;

    // Get crate root directory
    let crate_root = command.crate_root()?;

    info!("Running {} v{}", version::NAME, version::VERSION);
    info!("Crate root: {}", crate_root.display());
    // Create the canonical, absolute form of a path with all intermediate
    // components normalized and symbolic links resolved.
    let crate_root = crate_root.canonicalize()?;

    // Dispatch to the appropriate subcommand
    match command.command {
        CrawkCommands::Use(ref args) => handle_use_command(&crate_root, args)?,
        CrawkCommands::List(ref args) => handle_list_command(&crate_root, args)?,
        CrawkCommands::Deps(ref args) => handle_deps_command(&crate_root, args)?,
        CrawkCommands::Why(ref args) => handle_why_command(&crate_root, args)?,
        CrawkCommands::Check(ref args) => return handle_check_command(&crate_root, args),
    }

    Ok(0)
}

/// Handle the 'check' subcommand. Returns the intended process exit code:
/// `0` (clean) or `1` (violations). Operational errors propagate as `Err`.
fn handle_check_command(crate_root: &Path, args: &CheckArgs) -> anyhow::Result<i32> {
    let mut analyzer = Analyzer::new(crate_root)?;

    let opts = CheckOptions {
        config: args.config.clone(),
        include_tests: args.include_tests,
        show_apis: args.show_apis,
    };

    if args.init {
        let outcome = analyzer.init_check_config(crate_root, &opts)?;
        // A custom `-c` path is not auto-discovered, so the re-run hint must
        // carry it; the default crawk.toml is found by a plain `crawk check`.
        let rerun = args.config.as_ref().map_or_else(
            || "crawk check".to_owned(),
            |cfg| format!("crawk check -c {}", cfg.display()),
        );
        stderr_line!("Scaffolded {}.", outcome.path.display());
        stderr_line!();
        stderr_line!("  Reorder the modules: highest-level layer first, lowest last.");
        stderr_line!("  A lower layer must never depend on a higher one.");
        if outcome.frozen_cycles > 0 {
            let (noun, tail) = if outcome.frozen_cycles == 1 {
                ("loop", "untangle it and delete the entry")
            } else {
                ("loops", "untangle them and delete the entries")
            };
            stderr_line!(
                "  Froze {} existing dependency {noun} as `allow-cycle`; {tail}.",
                outcome.frozen_cycles
            );
        }
        stderr_line!("  Then run `{rerun}`.");
        return Ok(0);
    }

    let report = analyzer.check(crate_root, &opts)?;

    if report.is_clean() {
        stderr_line!("All architectural rules satisfied.");
        return Ok(0);
    }

    let output = match args.format {
        CheckOutputFormat::Plain => format::check_cmd::render_plain(&report),
    };
    write_stdout(&output)?;
    Ok(report.exit_code())
}

/// Handle the 'deps' subcommand
fn handle_deps_command(crate_root: &Path, args: &DepsArgs) -> anyhow::Result<()> {
    let mut analyzer = Analyzer::new(crate_root)?;

    let mut graph_opts = DependencyGraphOptions::default();
    graph_opts.include_tests = args.include_tests;
    // `--route` resolves SOURCE/TARGET against the full-granularity module set;
    // for that combination `--depth` is a render-time concern only, applied by
    // `format::paths`. Truncating the graph first would reject valid module
    // paths that survive only in their full form.
    graph_opts.depth = if args.route.is_some() {
        None
    } else {
        args.depth
    };
    graph_opts.show_apis = args.show_apis;
    let graph = analyzer.dependency_graph(&graph_opts)?;

    let output = if let Some(ref pair) = args.route {
        let src = analyzer.resolve_module_name(&pair[0], args.include_tests)?;
        let tgt = analyzer.resolve_module_name(&pair[1], args.include_tests)?;
        render_path_output(&graph, &src, &tgt, args)?
    } else if args.orphans {
        render_orphans_output(&graph)
    } else if let Some(ref cycles_mode) = args.cycles {
        render_cycles_output(&graph, cycles_mode, args)
    } else {
        render_deps_output(graph.edges(), &args.format)
    };

    write_stdout(&output)?;
    let empty_notice = if args.route.is_some() {
        None // render_path_output reports a missing path itself
    } else if args.orphans {
        output.is_empty().then_some("No orphan modules found.")
    } else if args.cycles.is_some() {
        output.is_empty().then_some("No dependency cycles found.")
    } else {
        // Judged by the graph, not the bytes: `-f dot` prints an empty digraph.
        graph
            .edges()
            .is_empty()
            .then_some("No inter-module dependencies found.")
    };
    if let Some(notice) = empty_notice {
        stderr_line!("{notice}");
    }

    Ok(())
}

fn render_path_output(
    graph: &DependencyGraph,
    src: &str,
    tgt: &str,
    args: &DepsArgs,
) -> anyhow::Result<String> {
    let sp = graph.shortest_paths(src, tgt)?;
    if sp.is_empty() {
        stderr_line!("No path from '{src}' to '{tgt}'.");
        return Ok(String::new());
    }
    info!(
        "Found {} shortest path(s) of length {}.",
        sp.paths.len(),
        sp.length().unwrap_or(0)
    );
    // `--depth` is applied here, by the library: `format::paths` renders what
    // it is given and has no truncation logic of its own.
    let resolved = sp.truncated(args.depth);
    Ok(match args.format {
        DepsOutputFormat::Plain => format::paths::render_paths_plain(&resolved),
        DepsOutputFormat::Grouped => format::paths::render_paths_grouped(&resolved),
        DepsOutputFormat::Dot => {
            format::paths::render_paths_dot(&graph.truncated_edges(args.depth), &resolved)
        }
    })
}

fn render_orphans_output(graph: &DependencyGraph) -> String {
    let orphans = graph.orphans();
    if orphans.is_empty() {
        return String::new();
    }
    info!("Found {} orphan module(s).", orphans.len());
    format::orphans::render_orphans(&orphans)
}

fn render_cycles_output(
    graph: &DependencyGraph,
    cycles_mode: &CyclesMode,
    args: &DepsArgs,
) -> String {
    let cycles = graph.cycles();
    if cycles.is_empty() {
        return String::new();
    }
    info!("Found {} dependency cycle(s).", cycles.len());
    if *cycles_mode == CyclesMode::Highlight && args.format != DepsOutputFormat::Dot {
        let format = args.format.to_possible_value();
        warn!(
            "--cycles highlight has no effect with {} format, showing cycles only",
            format.as_ref().map_or("", |value| value.get_name())
        );
    }
    match (&args.format, cycles_mode) {
        (DepsOutputFormat::Plain, _) => format::cycles::render_cycles_plain(&cycles),
        (DepsOutputFormat::Grouped, _) => format::cycles::render_cycles_grouped(&cycles),
        (DepsOutputFormat::Dot, CyclesMode::Detect) => format::cycles::render_cycles_dot(&cycles),
        (DepsOutputFormat::Dot, CyclesMode::Highlight) => {
            format::cycles::render_cycles_dot_highlight(&cycles, graph.edges())
        }
    }
}

fn render_deps_output(edges: &AnnotatedEdges, format: &DepsOutputFormat) -> String {
    match format {
        DepsOutputFormat::Plain => format::deps_cmd::render_plain(edges),
        DepsOutputFormat::Grouped => format::deps_cmd::render_grouped(edges),
        DepsOutputFormat::Dot => format::deps_cmd::render_dot(edges),
    }
}

/// Handle the 'list' subcommand
fn handle_list_command(crate_root: &Path, args: &ListArgs) -> anyhow::Result<()> {
    let mut analyzer = Analyzer::new(crate_root)?;

    let (mut modules, is_all_targets) = if let Some(ref module_path) = args.module_path {
        // Single-target context: list subtree from the given module
        info!("Listing modules from: {module_path}");
        let mods = analyzer.list_modules(module_path, args.include_tests)?;
        (mods, false)
    } else {
        // Multi-target context: list all targets
        info!("Listing all targets");
        let mods = analyzer.list_all_modules(args.include_tests)?;
        (mods, true)
    };

    // Show target prefix when forced, or when multiple distinct targets have modules
    let multi_target = args.display.show_targets || {
        is_all_targets && {
            let distinct_targets = modules
                .iter()
                .map(crawk::ModuleInfo::target)
                .collect::<std::collections::HashSet<_>>()
                .len();
            distinct_targets > 1
        }
    };

    // Apply depth filter. The root's name leading a library module named `lib`
    // (`lib::lib`) is no segment of it, unlike a binary's or test's root.
    if let Some(depth) = args.depth {
        // Modules are sorted, so the listed module comes before its submodules.
        let first = modules.first().map(|m| m.path().to_owned());
        modules.retain(|m| {
            let path = m.path();
            let path = path.strip_prefix("lib::").unwrap_or(path);
            path.matches("::").count() < depth
        });
        // Target roots always survive, so this takes a MODULE_PATH below `depth`.
        if let (true, Some(module)) = (modules.is_empty(), first) {
            stderr_line!("Module '{module}' is deeper than --depth {depth}.");
            return Ok(());
        }
    }

    // Apply substring filter
    if let Some(ref filter) = args.filter {
        modules.retain(|m| m.path().contains(filter.as_str()));
    }

    if modules.is_empty() {
        // An empty `--depth` result returned above, so only `--filter` can empty
        // the list here.
        match args.filter {
            Some(ref filter) => stderr_line!("No modules match '{filter}'."),
            None => stderr_line!("No modules found."),
        }
    } else {
        let display_opts = format::list_cmd::ListDisplayOptions {
            show_source: args.display.show_source,
            show_visibility: args.display.show_visibility,
            multi_target,
        };
        let output = match args.format {
            ListOutputFormat::Plain => {
                format::list_cmd::render_list_plain(&modules, &display_opts, crate_root)
            }
            ListOutputFormat::Table => {
                format::list_cmd::render_list_table(&modules, &display_opts, crate_root)
            }
        };
        write_stdout(&output)?;
    }

    Ok(())
}

/// Handle the 'why' subcommand
fn handle_why_command(crate_root: &Path, args: &WhyArgs) -> anyhow::Result<()> {
    let mut analyzer = Analyzer::new(crate_root)?;
    let options = AnalysisOptions {
        recursive: args.recursive,
        include_tests: args.include_tests,
        expand_groups: true,
        resolve_globs: false,
    };
    let refs = analyzer.explain_dependency(&args.source, &args.target, &options)?;

    if refs.is_empty() {
        stderr_line!("No references from '{}' to '{}'.", args.source, args.target);
    } else {
        let output = match args.format {
            WhyOutputFormat::Plain => format::why_cmd::render_plain(&refs),
            WhyOutputFormat::Grouped => format::why_cmd::render_grouped(&refs),
        };
        write_stdout(&output)?;
    }

    Ok(())
}

/// Handle the 'use' subcommand
fn handle_use_command(crate_root: &Path, args: &UseArgs) -> anyhow::Result<()> {
    // Create analyzer and validate crate root
    let mut analyzer = Analyzer::new(crate_root)?;

    // Configure analysis options
    let options = AnalysisOptions {
        recursive: args.recursive,
        include_tests: args.include_tests,
        expand_groups: args.expand,
        resolve_globs: args.resolve_globs,
    };

    // Analyze the module
    let result = analyzer.analyze_module(&args.module_path, &options)?;

    // Log the source file of the analyzed module
    info!("Module file: {}", result.source_file().display());

    // Rendered even when empty: grouped still lists the analysed modules, and
    // the notice follows them.
    let output = match args.format {
        UseOutputFormat::Plain => format::use_cmd::render_flat(&result, args.depth),
        UseOutputFormat::Grouped => format::use_cmd::render_grouped(&result, args.depth),
    };
    write_stdout(&output)?;
    if result.is_empty() {
        stderr_line!("No internal references in '{}'.", args.module_path);
    }

    Ok(())
}
