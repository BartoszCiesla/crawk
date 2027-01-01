use crate::cache::ParseCache;
use crate::constants::{BIN_ROOT_PREFIX, LIB_ROOT, TEST_ROOT_PREFIX};
use crate::discover::{CrateInfo, CrateInfoError, ModuleInfo, TargetInfo, TargetKind};
use crate::error::{AnalysisError, Result};
use crate::graph::{self, DependencyGraph, DependencyGraphOptions};
use crate::model::{AnalysisOptions, AnalysisResult};
use crate::module_path::{
    is_in_subtree, library_module_name, path_below, split_parent, target_root,
};
use crate::parser::{CrateAnalyzer, ModuleScope, TargetScope};
use crate::reference::{GroupItem, PathSuffix, TypeReference};
use crate::resolve::resolve_glob;
use crate::rules::{self, CheckOptions, CheckReport, InitOutcome, RuleSet};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::{Debug, Formatter, Result as FmtResult};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use tracing::{debug, info, trace, warn};

/// Expand grouped and aliased imports into individual references.
///
/// - `None` / `Alias` → single reference (alias stripped, segments preserved)
/// - `Glob` → single reference (glob preserved)
/// - `Group` → one reference per group item, recursively expanded for nested groups
pub(crate) fn expand_groups(reference: &TypeReference) -> Vec<TypeReference> {
    match reference.suffix() {
        PathSuffix::None | PathSuffix::Alias(_) => vec![reference.clone_with(true, false)],
        PathSuffix::Glob => vec![reference.clone_with(true, true)],
        PathSuffix::Group(items) => {
            let mut result = Vec::new();
            for item in items {
                match item {
                    GroupItem::Simple(name) | GroupItem::Aliased { name, alias: _ } => {
                        result.push(reference.clone_with(true, false).append_segment(name));
                    }
                    GroupItem::SelfItem { alias: _ } => {
                        result.push(reference.clone_with(true, false));
                    }
                    GroupItem::Glob => {
                        result.push(reference.clone_with(true, true));
                    }
                    GroupItem::Nested {
                        prefix,
                        items: nested_items,
                    } => {
                        let mut nested = reference.clone_with(true, false);
                        for seg in prefix {
                            nested = nested.append_segment(seg);
                        }
                        let nested = nested.with_group(nested_items.clone());
                        result.extend(expand_groups(&nested));
                    }
                }
            }
            result
        }
    }
}

/// Fails with [`AnalysisError::InvalidCrateRoot`] unless `path` is a directory.
///
/// `cargo metadata` runs in the crate root, so on any other path it fails to start
/// with the error a missing `cargo` gives, and the path is not named.
fn ensure_directory(path: &Path) -> Result<()> {
    let reason = match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => return Ok(()),
        Ok(_) => String::from("not a directory"),
        Err(error) => error.to_string(),
    };
    Err(AnalysisError::InvalidCrateRoot {
        path: path.to_path_buf(),
        reason,
    })
}

/// Analyzer for Rust module dependencies.
///
/// The main entry point for analyzing module dependencies in a Rust crate.
/// Create an analyzer with a crate root path, then call [`analyze_module`](Self::analyze_module)
/// to analyze specific modules.
///
/// # Thread Safety
///
/// `Analyzer` is neither `Send` nor `Sync`: its internal caches use `Rc` and
/// `RefCell`. To analyze modules in parallel, create a separate `Analyzer` with
/// [`new`](Self::new) inside each thread.
///
/// # Examples
///
/// ```no_run
/// use crawk::{Analyzer, AnalysisOptions};
/// use std::path::Path;
///
/// let mut analyzer = Analyzer::new(Path::new("/path/to/my-crate"))?;
///
/// // Analyze the "utils" module
/// let result = analyzer.analyze_module("utils", &AnalysisOptions::default())?;
/// if result.is_empty() {
///     println!("No internal references");
/// } else {
///     println!("Found {} references", result.len());
/// }
///
/// // Analyze a nested module with custom options
/// let options = AnalysisOptions {
///     include_tests: true,
///     expand_groups: true,
///     ..Default::default()
/// };
/// let result = analyzer.analyze_module("foo::bar", &options)?;
/// # Ok::<(), crawk::AnalysisError>(())
/// ```
pub struct Analyzer {
    /// Crate analyzer
    crate_info: CrateInfo,
    /// Module analyzer
    parser: CrateAnalyzer,
    /// Parse cache: avoids re-reading and reparsing the same `.rs` file more than once.
    parse_cache: ParseCache,
}

impl Debug for Analyzer {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.debug_struct("Analyzer")
            .field("crate_info", &self.crate_info)
            .field("parser", &self.parser)
            .field(
                "parse_cache",
                &format!("<{} entries>", self.parse_cache.len()),
            )
            .finish()
    }
}

impl Analyzer {
    /// Create a new analyzer for the given crate root directory.
    ///
    /// The crate root should be the directory containing `Cargo.toml`.
    /// The analyzer will look for source files in the `src/` subdirectory.
    ///
    /// # Arguments
    ///
    /// * `crate_root` - Path to the crate root directory
    ///
    /// # Errors
    ///
    /// Returns [`AnalysisError::InvalidCrateRoot`] if the path does not exist or is not a directory.
    /// Returns [`AnalysisError::CrateInfoError`] if there is no usable package in it: no
    /// `Cargo.toml`, a broken manifest, or a workspace without a root package.
    /// Returns `Ok(Analyzer)` if the crate root is valid and the analyzer is successfully initialized.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use crawk::Analyzer;
    /// use std::path::Path;
    ///
    /// let analyzer = Analyzer::new(Path::new("/home/user/my-project"));
    /// ```
    pub fn new(crate_root: impl AsRef<Path>) -> Result<Self> {
        let crate_root = crate_root.as_ref();
        ensure_directory(crate_root)?;
        let crate_info = CrateInfo::new(crate_root)?;
        // Without a library the fallback crate name reaches nothing in the
        // package, so paths led by it stay external.
        let parser = CrateAnalyzer::new(
            crate_info
                .has_library()
                .then_some(crate_info.lib_crate_name()),
        );

        Ok(Self {
            crate_info,
            parser,
            parse_cache: ParseCache::new(),
        })
    }

    /// List all modules discovered under the given module path.
    ///
    /// Returns a sorted list of all modules found recursively under
    /// `module_path`. If `module_path` is `"lib"`, lists the entire crate. The
    /// path is read by [`resolve_module_name`](Self::resolve_module_name); a
    /// binary's modules come back under its root (`bin@<name>::cli`).
    ///
    /// # Arguments
    ///
    /// * `module_path` - Root module to list from (e.g., `"lib"`, `"parser"`)
    /// * `include_tests` - Whether to include `#[cfg(test)]` modules
    ///
    /// # Errors
    ///
    /// Returns [`AnalysisError::ModuleNotFound`] if the module doesn't exist.
    pub fn list_modules(
        &mut self,
        module_path: &str,
        include_tests: bool,
    ) -> Result<Vec<ModuleInfo>> {
        let lookup = self.lookup_path(module_path, include_tests)?;
        let module_path = self.lookup_name(&lookup);
        let module_path = module_path.as_str();
        let default_target = self.default_lib_target();
        let modules = match self.discover_module(&lookup, true, include_tests, &default_target) {
            Ok(mods) => mods,
            Err(ref e) if include_tests && e.is_module_not_found() => {
                self.list_from_test_target(module_path, true)?
            }
            Err(e) => return Err(e),
        };
        // Rename root entry (empty path) to the requested module path; the
        // modules of a binary or test are named under its root
        let mut modules: Vec<ModuleInfo> = modules
            .into_iter()
            .map(|m| {
                if *m.target().kind() == TargetKind::Lib && m.path().is_empty() {
                    m.with_path(module_path.to_owned())
                } else {
                    let name = Self::module_name(m.target(), m.path());
                    m.with_path(name)
                }
            })
            .collect();
        modules.sort_by(|a, b| a.path().cmp(b.path()));
        modules.dedup_by(|a, b| a.path() == b.path());
        info!("Listed {} modules (after dedup)", modules.len());
        Ok(modules)
    }

    /// Searches integration test targets for the given module path.
    ///
    /// A path led by a test target's root addresses that target: `test@smoke` is
    /// its root, `test@smoke::support` one of its modules. Failing that, the path
    /// is looked up bare in every test target: it reaches here bare when
    /// [`resolve_module_name`](Self::resolve_module_name) could not list the
    /// targets, and a target that cannot be read then reports why. Returns the
    /// module found — with its whole subtree when `recursive` — with paths
    /// relative to the target root (the root itself is `""`).
    fn list_from_test_target(
        &mut self,
        module_path: &str,
        recursive: bool,
    ) -> Result<Vec<ModuleInfo>> {
        let test_targets: Vec<(TargetInfo, PathBuf)> = self
            .crate_info
            .all_targets(true)
            .into_iter()
            .filter(|(target, _)| *target.kind() == TargetKind::Test)
            .collect();

        let led_by_root = test_targets.iter().filter_map(|(target, src_path)| {
            path_below(module_path, &target.to_string())
                .map(|relative| (target, src_path, relative))
        });
        let bare = test_targets
            .iter()
            .map(|(target, src_path)| (target, src_path, module_path));

        for (target_info, src_path, relative) in led_by_root.chain(bare) {
            let modules = CrateInfo::get_module_tree_for_file(
                src_path,
                target_info,
                true,
                &mut self.parse_cache,
            )?;

            let matched: Vec<ModuleInfo> = modules
                .into_iter()
                .filter(|m| {
                    if recursive {
                        is_in_subtree(m.path(), relative)
                    } else {
                        m.path() == relative
                    }
                })
                .collect();

            if !matched.is_empty() {
                info!(
                    "Found {} modules for '{}' in test target '{}'",
                    matched.len(),
                    module_path,
                    target_info.name()
                );
                return Ok(matched);
            }
        }

        Err(AnalysisError::ModuleNotFound {
            module_path: module_path.to_owned(),
        })
    }

    /// List modules from all compilation targets in the crate.
    ///
    /// Returns modules from library and binary targets. When `include_tests`
    /// is `true`, also includes integration test targets and `#[cfg(test)]`
    /// modules.
    ///
    /// # Errors
    ///
    /// Returns an error if any target's source file cannot be read or parsed.
    pub fn list_all_modules(&mut self, include_tests: bool) -> Result<Vec<ModuleInfo>> {
        let targets = self.crate_info.all_targets(include_tests);
        let mut all_modules = Vec::new();

        for (target_info, src_path) in &targets {
            let modules = self.target_modules(target_info, src_path, include_tests)?;
            // Rename root entry from "" to the root's name (e.g. "lib", "bin@crawk");
            // the modules of a binary or test are named under its root
            let modules = modules.into_iter().map(|m| {
                if *target_info.kind() == TargetKind::Lib && m.path().is_empty() {
                    m.with_path(target_info.to_string())
                } else {
                    let name = Self::module_name(target_info, m.path());
                    m.with_path(name)
                }
            });
            all_modules.extend(modules);
        }

        // Sort: target kind (Lib < Bin < Test), then target name, then module path
        all_modules.sort_by(|a, b| {
            a.target()
                .kind()
                .cmp(b.target().kind())
                .then_with(|| a.target().name().cmp(b.target().name()))
                .then_with(|| a.path().cmp(b.path()))
        });
        all_modules.dedup_by(|a, b| a.target() == b.target() && a.path() == b.path());

        info!(
            "Listed {} modules across {} targets",
            all_modules.len(),
            targets.len()
        );
        Ok(all_modules)
    }

    /// Discovers the whole module tree of one compilation target.
    ///
    /// The target's root module comes back under the empty path. The library
    /// root is resolved through its root name; a binary or an integration test
    /// is read straight from `src_path`, its entry point, since a root name
    /// does not identify one: two binaries can share a file stem, and a binary
    /// can be named like the crate.
    fn target_modules(
        &mut self,
        target: &TargetInfo,
        src_path: &Path,
        include_tests: bool,
    ) -> Result<Vec<ModuleInfo>> {
        let modules = match target.kind() {
            TargetKind::Lib => self.crate_info.get_module_tree(
                &target.to_string(),
                true,
                include_tests,
                target,
                &mut self.parse_cache,
            )?,
            TargetKind::Bin | TargetKind::Test => CrateInfo::get_module_tree_for_file(
                src_path,
                target,
                include_tests,
                &mut self.parse_cache,
            )?,
        };
        Ok(modules)
    }

    /// Reads a module path typed by a user into the name it goes by: what
    /// [`DependencyGraph::modules`] holds for it, or for a library path led by a
    /// root alias, the same path without the alias.
    ///
    /// A bare path naming one module reaches it wherever it lives, so `cli` is
    /// `bin@crawk::cli` when only that binary declares it, and `my-tool` is
    /// `bin@my-tool`. The library's aliases (`lib`, the crate and package names)
    /// win over a binary or test named alike, which is reachable by its full
    /// name; in a package without a library they stand for its binary.
    ///
    /// The name a library module goes by outranks an alias spelling its first
    /// segment: in crate `my_crate` with a module `my_crate`, `my_crate` and
    /// `my_crate::inner` are that module and its child, `lib::my_crate` reaches it
    /// too, and `lib` alone is always the root.
    ///
    /// Integration-test modules count when `include_tests` is set, as `smoke` for
    /// `test@smoke`. A path matching nothing comes back unchanged, for discovery
    /// to report.
    ///
    /// # Errors
    ///
    /// Returns [`AnalysisError::AmbiguousModule`] if a bare path names several
    /// modules, and [`AnalysisError::TargetFileStem`] if it is led by the file
    /// stem of a binary or test, which is no name of it.
    pub fn resolve_module_name(
        &mut self,
        module_path: &str,
        include_tests: bool,
    ) -> Result<String> {
        let lookup = self.lookup_path(module_path, include_tests)?;
        Ok(self.lookup_name(&lookup))
    }

    /// Reads a module path typed by a user, as
    /// [`resolve_module_name`](Self::resolve_module_name) does, into the path
    /// discovery looks it up by: under its target's root, so that discovery
    /// reads a root alias once. A library module comes back led by an alias
    /// (`lib::my_crate`, or as typed when one leads it already), a module of a
    /// binary or test under its root (`bin@crawk::cli`).
    fn lookup_path(&mut self, module_path: &str, include_tests: bool) -> Result<String> {
        if target_root(module_path).is_some() {
            return Ok(module_path.to_owned());
        }
        let (head, rest) = module_path.split_once("::").unwrap_or((module_path, ""));
        let aliased = self.crate_info.is_lib_root_alias(head);
        let library = self.crate_info.has_library();
        if aliased && library && module_path == LIB_ROOT {
            return Ok(module_path.to_owned());
        }

        // A failure surfaces, as itself, when the module is discovered.
        let Ok(all_modules) = self.list_all_modules(include_tests) else {
            return Ok(module_path.to_owned());
        };
        let named = aliased && Self::is_library_module(&all_modules, module_path);
        if aliased && library && !named {
            return Ok(module_path.to_owned());
        }
        let mut candidates = if aliased && !named {
            Self::modules_of_every_binary(&all_modules, rest)
        } else {
            Self::modules_named(&all_modules, module_path)
        };
        match candidates.len() {
            0 => self.reject_target_file_stem(module_path, include_tests)?,
            1 => return Ok(candidates.remove(0)),
            _ => {
                return Err(AnalysisError::AmbiguousModule {
                    module_path: module_path.to_owned(),
                    candidates,
                });
            }
        }
        Ok(module_path.to_owned())
    }

    /// The name the module at `lookup`, a [`lookup_path`](Self::lookup_path),
    /// goes by: a library path drops the root alias leading it (save for a
    /// module named `lib`, see [`library_module_name`]), while an alias alone
    /// names the root as typed.
    fn lookup_name(&self, lookup: &str) -> String {
        match lookup.split_once("::") {
            Some((head, rest))
                if self.crate_info.has_library() && self.crate_info.is_lib_root_alias(head) =>
            {
                library_module_name(rest).into_owned()
            }
            _ => lookup.to_owned(),
        }
    }

    /// The lookup path of the library module that goes by `name`: led by the
    /// root alias, which leads the name of a module named `lib` already.
    fn library_lookup(name: &str) -> String {
        if is_in_subtree(name, LIB_ROOT) {
            name.to_owned()
        } else {
            format!("{LIB_ROOT}::{name}")
        }
    }

    /// Returns `true` if a module of the library goes by `path` among `modules`.
    fn is_library_module(modules: &[ModuleInfo], path: &str) -> bool {
        modules
            .iter()
            .any(|m| *m.target().kind() == TargetKind::Lib && m.path() == path)
    }

    /// Full paths of the modules among `modules` a bare `path` could mean.
    ///
    /// A module of a binary or test matches by its path inside the target, the
    /// target by its cargo name; that name may lead the path too (`my-tool::cli`).
    fn modules_named(modules: &[ModuleInfo], path: &str) -> Vec<String> {
        let (head, rest) = path.split_once("::").unwrap_or((path, ""));
        modules
            .iter()
            .filter_map(|m| match m.target().kind() {
                TargetKind::Lib => (m.path() == path).then(|| Self::library_lookup(path)),
                TargetKind::Bin | TargetKind::Test => {
                    let below = path_below(m.path(), &m.target().to_string())?;
                    let by_name = m.target().name() == head && below == rest;
                    (below == path || by_name).then(|| m.path().to_owned())
                }
            })
            .collect()
    }

    /// The module at `path` in each binary that has one; `""` is its root.
    fn modules_of_every_binary(modules: &[ModuleInfo], path: &str) -> Vec<String> {
        modules
            .iter()
            .filter(|m| {
                *m.target().kind() == TargetKind::Bin
                    && path_below(m.path(), &m.target().to_string()) == Some(path)
            })
            .map(|m| m.path().to_owned())
            .collect()
    }

    /// `module_path` under each binary, and each test when `include_tests` is set,
    /// whose file stem leads it (`main` → `bin@crawk`, `main::cli` →
    /// `bin@crawk::cli`, `mod` → `test@integration`).
    fn stem_led_names(&self, module_path: &str, include_tests: bool) -> Vec<String> {
        let (head, rest) = module_path.split_once("::").unwrap_or((module_path, ""));
        self.crate_info
            .all_targets(include_tests)
            .into_iter()
            .filter(|(target, src_path)| {
                *target.kind() != TargetKind::Lib
                    && src_path.file_stem().and_then(|s| s.to_str()) == Some(head)
            })
            .map(|(target, _)| Self::target_module_name(&target, rest))
            .collect()
    }

    /// Fails if `module_path` is led by the file stem of a binary or test.
    fn reject_target_file_stem(&self, module_path: &str, include_tests: bool) -> Result<()> {
        let candidates = self.stem_led_names(module_path, include_tests);
        if candidates.is_empty() {
            Ok(())
        } else {
            Err(AnalysisError::TargetFileStem {
                module_path: module_path.to_owned(),
                candidates,
            })
        }
    }

    /// Adds to an unknown-module error what the rule may have meant: rules take
    /// only the full name of a module of a binary or test.
    fn hint_rule_module(&mut self, error: AnalysisError, include_tests: bool) -> AnalysisError {
        let AnalysisError::UnknownRuleModule { module, rule, .. } = error else {
            return error;
        };
        let base = module.strip_suffix("::*").unwrap_or(&module);
        let named = self.list_all_modules(include_tests).map_or_else(
            |_| Vec::new(),
            |modules| Self::modules_named(&modules, base),
        );
        let candidates = if named.is_empty() {
            self.stem_led_names(base, include_tests)
        } else {
            named
        };
        AnalysisError::UnknownRuleModule {
            module,
            rule,
            candidates,
        }
    }

    /// The binary target a `bin@<name>[::path]` module path addresses, with its
    /// entry point and the path inside it (`""` for its root).
    fn binary_of_path(&self, module_path: &str) -> Option<(TargetInfo, PathBuf, String)> {
        if !module_path.starts_with(BIN_ROOT_PREFIX) {
            return None;
        }
        self.crate_info
            .all_targets(false)
            .into_iter()
            .find_map(|(target, src_path)| {
                let relative = path_below(module_path, &target.to_string())?.to_owned();
                Some((target, src_path, relative))
            })
    }

    /// Discovers the module at `module_path`, with its subtree when `recursive`,
    /// with paths relative to its target's root.
    ///
    /// A binary's subtree is cut from the tree of the whole target, read from
    /// its cargo entry point: only that knows where the root's `mod` declarations
    /// point, whatever the entry file is called. A test's module is not found
    /// here: the callers cut it from its target's tree, with `-t` only
    /// ([`list_from_test_target`](Self::list_from_test_target)).
    fn discover_module(
        &mut self,
        module_path: &str,
        recursive: bool,
        include_tests: bool,
        default_target: &TargetInfo,
    ) -> Result<Vec<ModuleInfo>> {
        // Looked up by its root, a test's module would be found without `-t`.
        if module_path.starts_with(TEST_ROOT_PREFIX) {
            return Err(CrateInfoError::ModuleNotFound {
                module_path: module_path.to_owned(),
            }
            .into());
        }
        let binary = self.binary_of_path(module_path);
        let target = binary.as_ref().map_or(default_target, |(t, ..)| t);
        if recursive && let Some((target, src_path, relative)) = &binary {
            let matched: Vec<ModuleInfo> = self
                .target_modules(target, src_path, include_tests)?
                .into_iter()
                .filter(|m| is_in_subtree(m.path(), relative))
                .collect();
            return if matched.is_empty() {
                Err(AnalysisError::ModuleNotFound {
                    module_path: module_path.to_owned(),
                })
            } else {
                Ok(matched)
            };
        }
        Ok(self.crate_info.get_module_tree(
            module_path,
            recursive,
            include_tests,
            target,
            &mut self.parse_cache,
        )?)
    }

    /// Analyze dependencies for a specific module.
    ///
    /// Recursively analyzes the module and all its submodules, collecting
    /// all internal crate dependencies. Returns an [`AnalysisResult`]
    /// populated according to the given [`AnalysisOptions`].
    ///
    /// # Arguments
    ///
    /// * `module_path` - Module path components (e.g., `["utils", "parser"]`)
    /// * `options` - Analysis options controlling output format
    ///
    /// # Errors
    ///
    /// Returns [`AnalysisError::ModuleNotFound`] if the module doesn't exist.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use crawk::{Analyzer, AnalysisOptions};
    /// use std::path::Path;
    ///
    /// let mut analyzer = Analyzer::new(Path::new("/path/to/crate"))?;
    /// let result = analyzer.analyze_module("utils::parser", &AnalysisOptions::default())?;
    ///
    /// for (module, refs) in result.dependencies() {
    ///     println!("{module}");
    ///     for reference in refs {
    ///         println!("  {reference}");
    ///     }
    /// }
    /// # Ok::<(), crawk::AnalysisError>(())
    /// ```
    pub fn analyze_module(
        &mut self,
        module_path: impl Into<String>,
        options: &AnalysisOptions,
    ) -> Result<AnalysisResult> {
        let lookup = self.lookup_path(&module_path.into(), options.include_tests)?;
        self.analyze_lookup(&lookup, options)
    }

    /// [`analyze_module`](Self::analyze_module) for a path already read by
    /// [`lookup_path`](Self::lookup_path): read again, the name it goes by could
    /// mean another module, or several (`shared` for `lib::shared`, when a binary
    /// has a `shared` too).
    fn analyze_lookup(
        &mut self,
        lookup: &str,
        options: &AnalysisOptions,
    ) -> Result<AnalysisResult> {
        let module_path = self.lookup_name(lookup);

        let default_target = self.default_lib_target();
        let modules = match self.discover_module(
            lookup,
            options.recursive,
            options.include_tests,
            &default_target,
        ) {
            Ok(mods) => mods,
            Err(ref e) if options.include_tests && e.is_module_not_found() => {
                self.list_from_test_target(&module_path, options.recursive)?
            }
            Err(e) => return Err(e),
        };

        // Use the target from the already-discovered modules so further
        // discovery below hits the same target (lib, bin, or test).
        let target = modules
            .first()
            .map_or_else(|| default_target.clone(), |m| m.target().clone());

        // Build children_map from a recursive view of the module tree so that
        // bare child paths (e.g. `use child::Item`) can be recognised even when
        // the analysis itself is non-recursive.  The parse cache avoids redundant
        // I/O — files discovered here will be cache hits during parse_all_modules.
        let mut children_map = if options.recursive {
            Self::build_children_map(&modules)
        } else {
            let all_modules =
                match self.discover_module(lookup, true, options.include_tests, &target) {
                    Ok(mods) => mods,
                    // Fallback: for test targets the module tree is built from
                    // the source file directly, not via path resolution. Gated
                    // exactly like the discovery call above — a parse or I/O
                    // failure must surface as itself, not as "module not found".
                    Err(ref e) if options.include_tests && e.is_module_not_found() => {
                        self.list_from_test_target(&module_path, true)?
                    }
                    // The queried module already resolved above, so a not-found
                    // here is about the recursive walk losing it. Report the
                    // fully-qualified query rather than the single segment the
                    // discovery error names.
                    Err(ref e) if e.is_module_not_found() => {
                        return Err(AnalysisError::ModuleNotFound { module_path });
                    }
                    Err(e) => return Err(e),
                };
            Self::build_children_map(&all_modules)
        };

        // The discovery above is rooted at `module_path`, so `children_map[""]`
        // is only populated when the query itself targets the crate root — a
        // query scoped to a leaf module (e.g. a `#[cfg(test)] mod tests` with
        // no submodules of its own) sees no crate-root siblings at all. Since
        // bare paths to top-level sibling modules are overwhelmingly reached
        // via `use super::*;` inside test modules, top up `children_map[""]`
        // with a real crate-root listing whenever tests are in scope.
        //
        // `resolved_path` is the normalized form of the query (crate root
        // collapses to ""); `modules.first().path()` already carries this
        // because `get_module_tree` always pushes the queried module itself
        // as the first entry, using the same normalization it applies
        // everywhere else.
        //
        // Restricted to modules that genuinely belong to the lib target's own
        // `mod` tree, verified by membership in a fresh recursive walk of
        // "lib" (the same walk that supplies the root children below — no
        // extra discovery cost). A bin/test target is a *separate* compilation
        // unit from the lib, so its own bare paths can only reach lib modules
        // via an explicit `use <lib crate>::module;` (already handled via
        // `imported_modules`/`resolve_via_import`) — merging in the lib's root
        // children for one of ITS modules would misclassify those as
        // same-target `crate::` refs instead of the correct cross-target
        // `<lib crate>::` form. A file-path/target-tag heuristic can't safely
        // tell these apart (crawk's own module resolution is filesystem-shape
        // based, not `mod`-declaration verified, so e.g. `cli::overview` —
        // owned only by crawk's own bin target's `mod cli;`, absent from
        // lib.rs entirely — still resolves via the generic fallback path);
        // AST membership in the lib's real tree is the only thing that can't
        // lie about this.
        let resolved_path = modules
            .first()
            .map_or(module_path.as_str(), ModuleInfo::path);
        if options.include_tests && !resolved_path.is_empty() {
            let root_modules = self
                .crate_info
                .get_module_tree(
                    "lib",
                    true,
                    options.include_tests,
                    &default_target,
                    &mut self.parse_cache,
                )
                .unwrap_or_else(|e| {
                    warn!(
                        "crate-root module discovery failed during bare-path top-up for '{resolved_path}': {e}"
                    );
                    Vec::new()
                });
            let belongs_to_lib = *target.kind() == TargetKind::Lib
                && root_modules.iter().any(|m| m.path() == resolved_path);
            if belongs_to_lib
                && let Some(root_children) = Self::build_children_map(&root_modules).remove("")
            {
                children_map
                    .entry(String::new())
                    .or_default()
                    .extend(root_children);
            }
        }

        self.analyze_discovered(module_path, modules, &children_map, options)
    }

    /// Analyze one whole compilation target, from the entry point cargo
    /// reports for it.
    ///
    /// The target's tree comes from the same per-target discovery as
    /// [`list_all_modules`](Self::list_all_modules), not from looking the root
    /// up again by name: through [`analyze_module`](Self::analyze_module), an
    /// integration test named like a library module (`tests/foo.rs` beside
    /// `src/foo.rs`) would resolve to that module and the test target would be
    /// lost. The analysis is always recursive.
    fn analyze_target(
        &mut self,
        target: &TargetInfo,
        src_path: &Path,
        options: &AnalysisOptions,
    ) -> Result<AnalysisResult> {
        let modules = self.target_modules(target, src_path, options.include_tests)?;
        let children_map = Self::build_children_map(&modules);
        self.analyze_discovered(target.to_string(), modules, &children_map, options)
    }

    /// Parse already-discovered `modules` and collect their references into an
    /// [`AnalysisResult`] for `module_path`.
    ///
    /// The first module is the analysed root; its file becomes the result's
    /// source file.
    fn analyze_discovered(
        &mut self,
        module_path: String,
        modules: Vec<ModuleInfo>,
        children_map: &HashMap<String, HashSet<String>>,
        options: &AnalysisOptions,
    ) -> Result<AnalysisResult> {
        let source_file = modules
            .first()
            .map(|m| m.source().to_path_buf())
            .unwrap_or_default();
        let target = modules
            .first()
            .map(ModuleInfo::target)
            .filter(|target| *target.kind() != TargetKind::Lib)
            .cloned();
        let target_scope = Rc::new(self.target_scope(target.as_ref()));

        let file_root = self.build_file_root_map(&modules);
        let parsed = self.parse_all_modules(
            modules,
            &file_root,
            children_map,
            &target_scope,
            options.include_tests,
        )?;
        // In a binary or test, a glob's `crate::` is that target's root.
        let target_root = target.as_ref().map(ToString::to_string);
        let dependencies = self.collect_references(options, parsed, target_root.as_deref());
        // The root keeps its empty key: `module_path` names it.
        let dependencies = dependencies
            .into_iter()
            .map(|(module, refs)| {
                let name = match &target {
                    _ if module.is_empty() => module,
                    Some(target) => Self::target_module_name(target, &module),
                    None => library_module_name(&module).into_owned(),
                };
                (name, refs)
            })
            .collect();

        Ok(AnalysisResult::new(module_path, dependencies, source_file))
    }

    /// How paths are read in `target`, a binary or a test; in the library for `None`.
    fn target_scope(&self, target: Option<&TargetInfo>) -> TargetScope {
        let library = self.default_lib_target();
        let target = target.unwrap_or(&library);
        TargetScope {
            edition_2015: self.crate_info.is_edition_2015(target),
            is_library: *target.kind() == TargetKind::Lib,
            extern_crates: self.crate_info.extern_crates(target),
        }
    }

    /// Returns a default `TargetInfo` for the library target.
    fn default_lib_target(&self) -> TargetInfo {
        TargetInfo::new(TargetKind::Lib, self.crate_info.lib_crate_name())
    }

    /// The name the module at `path`, relative to the root of `target`, goes by
    /// below that root: bare for the library ([`library_module_name`]), under
    /// its root for a binary or test ([`target_module_name`](Self::target_module_name)).
    fn module_name(target: &TargetInfo, path: &str) -> String {
        match target.kind() {
            TargetKind::Lib => library_module_name(path).into_owned(),
            TargetKind::Bin | TargetKind::Test => Self::target_module_name(target, path),
        }
    }

    /// The name of the module at `path` inside a binary or test: `bin@<name>` for
    /// its root (`""`), `bin@<name>::<path>` below it; `test@` likewise. Cargo keeps
    /// target names unique per kind.
    fn target_module_name(target: &TargetInfo, path: &str) -> String {
        if path.is_empty() {
            target.to_string()
        } else {
            format!("{target}::{path}")
        }
    }

    /// The path that locates `module` from outside its target: under its root,
    /// `lib::<path>` for the library, `bin@<name>::<path>` for a binary,
    /// `test@<name>::<path>` for a test. Bare, a binary's or test's module would
    /// be looked up from the library, and a library module named like a root
    /// alias would lose its first segment to the alias.
    fn resolvable_path(module: &ModuleInfo) -> String {
        match module.target().kind() {
            TargetKind::Lib if module.path().is_empty() => LIB_ROOT.to_owned(),
            TargetKind::Lib => format!("{LIB_ROOT}::{}", module.path()),
            TargetKind::Bin | TargetKind::Test => {
                Self::target_module_name(module.target(), module.path())
            }
        }
    }

    /// Parse each discovered module into its path and every reference found in it.
    ///
    /// A module declared under several `#[cfg]`s is listed once per declaration. It
    /// is parsed once per file: the parser reads all bodies the file has for it.
    fn parse_all_modules(
        &mut self,
        modules: Vec<ModuleInfo>,
        file_root: &HashMap<PathBuf, String>,
        children_map: &HashMap<String, HashSet<String>>,
        target_scope: &Rc<TargetScope>,
        include_tests: bool,
    ) -> Result<Vec<(String, Vec<TypeReference>)>> {
        let mut parsed = Vec::with_capacity(modules.len());
        let mut seen = HashSet::new();
        for module in modules {
            if !seen.insert((module.path().to_owned(), module.source().to_path_buf())) {
                continue;
            }
            let root_path = file_root.get(module.source()).ok_or_else(|| {
                Self::analysis_failed(
                    &module,
                    "no file root recorded for the source file".to_owned(),
                )
            })?;
            let inline_scope =
                Self::compute_inline_scope(&Self::resolvable_path(&module), root_path);

            trace!(
                "Module '{}' inline_scope={:?} (file root: '{}')",
                module.path(),
                inline_scope,
                root_path
            );

            info!(
                "Analyzing module: {} (file: {})",
                module.path(),
                module.source().display()
            );

            // Crate-root top-level modules, passed separately so bare paths to
            // top-level sibling modules (e.g. `inline_modules::inner::greet()`
            // reached via `use super::*;` inside `#[cfg(test)] mod tests`) are
            // recognised as internal refs. Kept separate from `children` because
            // such a name can also belong to a crate, an import or a macro.
            let scope = ModuleScope {
                children: children_map.get(module.path()).cloned().unwrap_or_default(),
                root_children: children_map.get("").cloned().unwrap_or_default(),
                target: Rc::clone(target_scope),
            };

            let references = self
                .parser
                .parse_file(
                    module.path(),
                    module.source(),
                    &inline_scope,
                    &scope,
                    include_tests,
                    &mut self.parse_cache,
                )
                .map_err(|e| Self::analysis_failed(&module, e.to_string()))?;
            for reference in &references {
                debug!("Found reference: {}", reference.to_path_string());
            }
            parsed.push((module.path().to_owned(), references));
        }
        Ok(parsed)
    }

    /// Builds the error for a `module` that could not be analysed.
    fn analysis_failed(module: &ModuleInfo, message: String) -> AnalysisError {
        AnalysisError::ModuleAnalysisFailed {
            module_path: module.path().to_owned(),
            file: module.source().to_path_buf(),
            message,
        }
    }

    /// Transform the crate-internal references among `parsed`: expand groups and
    /// resolve globs per the given options.
    ///
    /// A module listed twice, for a file and an inline `#[cfg]` variant of it, has
    /// the references of both.
    fn collect_references(
        &mut self,
        options: &AnalysisOptions,
        parsed: Vec<(String, Vec<TypeReference>)>,
        target_root: Option<&str>,
    ) -> HashMap<String, HashSet<TypeReference>> {
        let mut dependencies: HashMap<String, HashSet<TypeReference>> = HashMap::new();
        for (module, module_references) in parsed {
            debug!("Processing module: {}", module);

            let mut refs = HashSet::new();
            for reference in module_references {
                if !self.parser.is_crate_reference(&reference) {
                    continue;
                }
                debug!("Found crate reference: {}", reference.to_path_string());

                // Pass 1: expand groups if requested
                let after_expand = if options.expand_groups {
                    debug!(
                        "Expanding groups for reference: {}",
                        reference.to_path_string()
                    );
                    let expanded = expand_groups(&reference);
                    for exp in &expanded {
                        debug!("Expanded reference: {}", exp.to_path_string());
                    }
                    expanded
                } else {
                    vec![reference]
                };

                // Pass 2: resolve globs if requested
                for r in after_expand {
                    if options.resolve_globs && r.has_glob() {
                        debug!("Resolving glob: {}", r.to_path_string());
                        let resolved = resolve_glob(
                            &r,
                            &module,
                            target_root,
                            options.include_tests,
                            &self.crate_info,
                            &mut self.parse_cache,
                        );
                        for res in resolved {
                            debug!("Resolved glob item: {}", res.to_path_string());
                            refs.insert(res);
                        }
                    } else {
                        refs.insert(r);
                    }
                }
            }

            debug!(
                "Processing module: {module} complete, found {} references",
                refs.len()
            );
            dependencies.entry(module).or_default().extend(refs);
        }
        dependencies
    }

    /// Build a mapping from module path to its direct child module names.
    ///
    /// For each module in the tree, extracts the parent path and the child name.
    /// For example, `"cli::overview"` produces parent `"cli"`, child `"overview"`;
    /// top-level module `"cli"` produces parent `""`, child `"cli"`.
    fn build_children_map(modules: &[ModuleInfo]) -> HashMap<String, HashSet<String>> {
        let mut map: HashMap<String, HashSet<String>> = HashMap::new();
        for m in modules {
            let path = m.path();
            if path.is_empty() {
                continue;
            }
            let (parent, child) = split_parent(path);
            map.entry(parent.to_owned())
                .or_default()
                .insert(child.to_owned());
        }
        map
    }

    /// Build a mapping from source file to the shortest (file-level) module path.
    ///
    /// When multiple modules share the same source file (inline modules),
    /// the one with the shortest path is the file-level owner.
    fn build_file_root_map(&mut self, modules: &[ModuleInfo]) -> HashMap<PathBuf, String> {
        let mut file_root: HashMap<PathBuf, String> = HashMap::new();
        for module in modules {
            let source_path = module.source().to_path_buf();
            let (actual_root, _) = self.crate_info.split_inline_scope(
                &Self::resolvable_path(module),
                &source_path,
                &mut self.parse_cache,
            );
            debug!(
                "File root: '{}' \u{2192} '{}' (file: {})",
                module.path(),
                actual_root,
                source_path.display()
            );

            match file_root.entry(source_path) {
                std::collections::hash_map::Entry::Occupied(mut e) => {
                    if actual_root.len() < e.get().len() {
                        *e.get_mut() = actual_root;
                    }
                }
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(actual_root);
                }
            }
        }
        info!(
            "File root map: {} files for {} modules",
            file_root.len(),
            modules.len()
        );
        file_root
    }

    /// Compute the inline scope for a module relative to its file root.
    ///
    /// Returns the path segments that identify the inline module within the file.
    /// For example, if `module_path` is `"foo::bar::baz"` and `root_path` is `"foo"`,
    /// returns `["bar", "baz"]`. Returns an empty vec if the module is the file root.
    fn compute_inline_scope(module_path: &str, root_path: &str) -> Vec<String> {
        if module_path == root_path {
            vec![]
        } else if root_path.is_empty() {
            // When root_path is empty (crate root), the entire module_path is the inline scope
            module_path.split("::").map(String::from).collect()
        } else {
            module_path
                .strip_prefix(root_path)
                .and_then(|s| s.strip_prefix("::"))
                .map(|s| s.split("::").map(String::from).collect())
                .unwrap_or_default()
        }
    }

    /// Build a complete module-level dependency graph for the crate.
    ///
    /// Discovers all compilation targets, analyses each one, and constructs
    /// a unified set of directed edges between modules. The graph can then
    /// be queried for cycles, orphans, or iterated directly.
    ///
    /// # Arguments
    ///
    /// * `options` — controls which modules are included (`include_tests`),
    ///   path truncation (`depth`), and API annotation (`show_apis`).
    ///
    /// # Errors
    ///
    /// Returns an error if module discovery fails, or the analysis of any target:
    /// a graph without that target's edges would look like a clean crate.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use crawk::{Analyzer, DependencyGraphOptions};
    /// use std::path::Path;
    ///
    /// let mut analyzer = Analyzer::new(Path::new("/path/to/crate"))?;
    /// let mut opts = DependencyGraphOptions::default();
    /// opts.depth = Some(1);
    /// let graph = analyzer.dependency_graph(&opts)?;
    ///
    /// for ((source, target), apis) in graph.edges() {
    ///     println!("{source} -> {target}");
    /// }
    /// # Ok::<(), crawk::AnalysisError>(())
    /// ```
    pub fn dependency_graph(
        &mut self,
        options: &DependencyGraphOptions,
    ) -> Result<DependencyGraph> {
        let analysis_options = AnalysisOptions {
            recursive: true,
            include_tests: options.include_tests,
            expand_groups: true,
            resolve_globs: false,
        };

        let all_modules = self.list_all_modules(options.include_tests)?;
        let targets = self.crate_info.all_targets(options.include_tests);
        info!(
            "Building dependency graph across {} target(s)",
            targets.len()
        );

        let known_modules: HashSet<String> =
            all_modules.iter().map(|m| m.path().to_owned()).collect();

        let lib_crate_name: Option<String> = all_modules
            .iter()
            .find(|m| m.target().kind() == &TargetKind::Lib)
            .map(|m| m.target().name().to_owned());

        // Each target is analysed from its cargo entry point, never from a root
        // guessed out of module paths.
        let mut all_edges: BTreeMap<graph::Edge, BTreeSet<String>> = BTreeMap::new();
        for (target, src_path) in &targets {
            let root = target.to_string();
            info!("Analysing target root '{root}'");
            let result = self.analyze_target(target, src_path, &analysis_options)?;
            let target_root = (*target.kind() != TargetKind::Lib).then_some(root.as_str());
            for (edge, apis) in graph::build_edges(
                &result,
                options.depth,
                &known_modules,
                lib_crate_name.as_deref(),
                target_root,
                options.show_apis,
            ) {
                all_edges.entry(edge).or_default().extend(apis);
            }
        }

        let truncated_modules: BTreeSet<String> = known_modules
            .iter()
            .map(|m| graph::truncate_module_path(m, options.depth).to_owned())
            .collect();

        Ok(DependencyGraph::new(all_edges, truncated_modules))
    }

    /// Check the crate's module dependencies against architectural rules.
    ///
    /// Builds the dependency graph, loads the rule set from `crawk.toml` /
    /// `.crawk.toml` next to the package's `Cargo.toml` (or from
    /// [`CheckOptions::config`]), and evaluates the rules.
    /// A [`CheckReport`] with violations is a normal result, **not** an error —
    /// callers map a non-empty report to a non-zero exit code.
    ///
    /// # Arguments
    ///
    /// * `opts` — config path and graph options.
    ///
    /// # Errors
    ///
    /// Returns an error if the graph cannot be built, the config file is missing
    /// or malformed, or a rule references an unknown module.
    pub fn check(&mut self, opts: &CheckOptions) -> Result<CheckReport> {
        let graph = self.dependency_graph(&opts.graph_opts())?;
        let path =
            rules::resolve_config_path(self.crate_info.root_package_dir(), opts.config.as_deref())?;
        let rule_set = RuleSet::load(&path, graph.modules())
            .map_err(|e| self.hint_rule_module(e, opts.include_tests))?;
        Ok(rules::evaluate(&rule_set, &graph))
    }

    /// Scaffold a starter config from the crate's modules and cycles.
    ///
    /// Builds the dependency graph to enumerate modules, then writes a single
    /// `layers` group skeleton for the user to order, plus a cycle baseline:
    /// `deny-cycles` on, with every existing loop frozen as an
    /// `[[check.allow-cycle]]` entry. Writes to [`CheckOptions::config`] when set
    /// (`--config`), otherwise `crawk.toml` next to the package's `Cargo.toml`.
    /// Refuses to overwrite an existing config.
    ///
    /// # Arguments
    ///
    /// * `opts` — graph options plus the optional explicit config path
    ///   (`--config`), which takes precedence over the default location.
    ///
    /// # Errors
    ///
    /// Returns an error if the graph cannot be built, a config already exists,
    /// or the file cannot be written.
    pub fn init_check_config(&mut self, opts: &CheckOptions) -> Result<InitOutcome> {
        let graph = self.dependency_graph(&opts.graph_opts())?;
        // The package name, hyphens and all: it only labels the layer group.
        let package_name = self.crate_info.root_package_name();
        rules::scaffold_config(
            self.crate_info.root_package_dir(),
            opts.config.as_deref(),
            package_name,
            graph.modules(),
            &graph.cycles(),
        )
    }

    /// Explain why `source` depends on `target` by listing the concrete references.
    ///
    /// Analyses the `source` module (and its submodules when
    /// [`AnalysisOptions::recursive`] is `true`) and returns only those
    /// [`TypeReference`]s that resolve to the `target` module.
    ///
    /// The result is a map from source submodule path to the set of matching
    /// references. An empty map means `source` has no references to `target`.
    ///
    /// # Arguments
    ///
    /// * `source` - Module path of the dependent (e.g., `"analyzer"`)
    /// * `target` - Module path being depended on (e.g., `"reference"`)
    ///   — both read by [`resolve_module_name`](Self::resolve_module_name)
    /// * `options` - Analysis options (recursive, include_tests are respected;
    ///   `expand_groups` is forced to `true` internally for precise matching)
    ///
    /// # Errors
    ///
    /// Returns [`AnalysisError::ModuleNotFound`] if `source` does not exist.
    /// A non-existent `target` returns an empty map (no error).
    /// Returns [`AnalysisError::AmbiguousModule`] if a bare path names several modules.
    pub fn explain_dependency(
        &mut self,
        source: &str,
        target: &str,
        options: &AnalysisOptions,
    ) -> Result<BTreeMap<String, HashSet<TypeReference>>> {
        let source_lookup = self.lookup_path(source, options.include_tests)?;
        let source = self.lookup_name(&source_lookup);
        let target = self.resolve_module_name(target, options.include_tests)?;
        let (source, target) = (source.as_str(), target.as_str());
        let all_modules = self.list_all_modules(options.include_tests)?;
        let known_modules: HashSet<String> =
            all_modules.iter().map(|m| m.path().to_owned()).collect();

        let lib_crate_name: Option<String> = all_modules
            .iter()
            .find(|m| m.target().kind() == &TargetKind::Lib)
            .map(|m| m.target().name().to_owned());

        // Accept the synthetic `"lib"` root as a valid target even though it is
        // not a discovered module path: crate-root re-exports resolve to it.
        if target != "lib" && !known_modules.contains(target) {
            info!("Target module '{target}' not found in crate, returning empty result");
            return Ok(BTreeMap::new());
        }

        let analysis_options = AnalysisOptions {
            recursive: options.recursive,
            include_tests: options.include_tests,
            expand_groups: true,
            resolve_globs: false,
        };
        let result = self.analyze_lookup(&source_lookup, &analysis_options)?;
        let source_root = target_root(source);

        let mut filtered: BTreeMap<String, HashSet<TypeReference>> = BTreeMap::new();
        for (module_key, refs) in result.dependencies() {
            let source_name = if module_key.is_empty() {
                source.to_owned()
            } else {
                module_key.clone()
            };

            for reference in refs {
                if let Some((module_path, _)) = graph::resolve_reference_target(
                    reference,
                    &known_modules,
                    lib_crate_name.as_deref(),
                    source_root,
                ) && module_path == target
                {
                    filtered
                        .entry(source_name.clone())
                        .or_default()
                        .insert(reference.clone());
                }
            }
        }

        Ok(filtered)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::MAX_FILE_BYTES;
    use crate::discover::{CrateInfoError, MetadataError};
    use crate::reference::PathSuffix;
    use test_case::test_case;

    fn make_ref(segments: &[&str], suffix: PathSuffix) -> TypeReference {
        let base = TypeReference::new(segments.iter().copied());
        match suffix {
            PathSuffix::None => base,
            PathSuffix::Alias(a) => base.with_alias(a),
            PathSuffix::Glob => base.with_glob(),
            PathSuffix::Group(g) => base.with_group(g),
        }
    }

    fn expand_to_segments(r: &TypeReference) -> Vec<Vec<String>> {
        expand_groups(r)
            .into_iter()
            .map(|t| t.segments().to_vec())
            .collect()
    }

    #[test]
    fn test_expand_groups_none_passthrough() {
        let r = make_ref(&["std", "collections"], PathSuffix::None);
        assert_eq!(expand_to_segments(&r), vec![vec!["std", "collections"]]);
    }

    #[test]
    fn test_expand_groups_alias_passthrough() {
        let r = make_ref(
            &["std", "collections", "HashMap"],
            PathSuffix::Alias("Map".into()),
        );
        assert_eq!(
            expand_to_segments(&r),
            vec![vec!["std", "collections", "HashMap"]]
        );
    }

    #[test]
    fn test_expand_groups_glob_passthrough() {
        let r = make_ref(&["std", "collections"], PathSuffix::Glob);
        assert_eq!(expand_to_segments(&r), vec![vec!["std", "collections"]]);
    }

    #[test]
    fn test_expand_groups_simple() {
        let r = make_ref(
            &["std", "collections"],
            PathSuffix::Group(vec![
                GroupItem::Simple("HashMap".into()),
                GroupItem::Simple("HashSet".into()),
            ]),
        );
        assert_eq!(
            expand_to_segments(&r),
            vec![
                vec!["std", "collections", "HashMap"],
                vec!["std", "collections", "HashSet"],
            ]
        );
    }

    #[test]
    fn test_expand_groups_aliased_uses_original_name() {
        let r = make_ref(
            &["std", "collections"],
            PathSuffix::Group(vec![GroupItem::Aliased {
                name: "HashMap".into(),
                alias: "Map".into(),
            }]),
        );
        assert_eq!(
            expand_to_segments(&r),
            vec![vec!["std", "collections", "HashMap"]]
        );
    }

    #[test]
    fn test_expand_groups_self_item_no_alias() {
        let r = make_ref(
            &["std", "collections", "module"],
            PathSuffix::Group(vec![GroupItem::SelfItem { alias: None }]),
        );
        assert_eq!(
            expand_to_segments(&r),
            vec![vec!["std", "collections", "module"]]
        );
    }

    #[test]
    fn test_expand_groups_self_item_with_alias() {
        let r = make_ref(
            &["std", "collections", "module"],
            PathSuffix::Group(vec![GroupItem::SelfItem {
                alias: Some("Alias".into()),
            }]),
        );
        assert_eq!(
            expand_to_segments(&r),
            vec![vec!["std", "collections", "module"]]
        );
    }

    #[test]
    fn test_expand_groups_self_item_empty_base_no_alias() {
        let r = make_ref(
            &[],
            PathSuffix::Group(vec![GroupItem::SelfItem { alias: None }]),
        );
        assert_eq!(expand_to_segments(&r), vec![Vec::<String>::new()]);
    }

    #[test]
    fn test_expand_groups_glob_returns_base() {
        let r = make_ref(
            &["std", "collections"],
            PathSuffix::Group(vec![GroupItem::Glob]),
        );
        assert_eq!(expand_to_segments(&r), vec![vec!["std", "collections"]]);
    }

    #[test]
    fn test_expand_groups_nested() {
        let r = make_ref(
            &["std"],
            PathSuffix::Group(vec![GroupItem::Nested {
                prefix: vec!["collections".into()],
                items: vec![
                    GroupItem::Simple("HashMap".into()),
                    GroupItem::Simple("HashSet".into()),
                ],
            }]),
        );
        assert_eq!(
            expand_to_segments(&r),
            vec![
                vec!["std", "collections", "HashMap"],
                vec!["std", "collections", "HashSet"],
            ]
        );
    }

    #[test]
    fn test_expand_groups_mixed() {
        let r = make_ref(
            &["m", "n"],
            PathSuffix::Group(vec![
                GroupItem::Simple("a".into()),
                GroupItem::Aliased {
                    name: "b".into(),
                    alias: "B".into(),
                },
                GroupItem::Nested {
                    prefix: vec!["c".into()],
                    items: vec![GroupItem::Simple("x".into()), GroupItem::Simple("y".into())],
                },
                GroupItem::Glob,
            ]),
        );
        assert_eq!(
            expand_to_segments(&r),
            vec![
                vec!["m", "n", "a"],
                vec!["m", "n", "b"],
                vec!["m", "n", "c", "x"],
                vec!["m", "n", "c", "y"],
                vec!["m", "n"],
            ]
        );
    }

    #[test]
    fn analyzer_debug_format() {
        let manifest_dir = env!("CARGO_MANIFEST_DIR");
        let analyzer = Analyzer::new(std::path::Path::new(manifest_dir))
            .expect("crawk's own crate root should be valid");
        let s = format!("{analyzer:?}");
        assert!(s.contains("Analyzer"));
        assert!(s.contains("entries"));
    }

    #[test]
    fn test_expand_groups_deeply_nested() {
        let r = make_ref(
            &["a"],
            PathSuffix::Group(vec![GroupItem::Nested {
                prefix: vec!["b".into()],
                items: vec![GroupItem::Nested {
                    prefix: vec!["c".into()],
                    items: vec![
                        GroupItem::Simple("d".into()),
                        GroupItem::Simple("e".into()),
                        GroupItem::Simple("f".into()),
                    ],
                }],
            }]),
        );
        assert_eq!(
            expand_to_segments(&r),
            vec![
                vec!["a", "b", "c", "d"],
                vec!["a", "b", "c", "e"],
                vec!["a", "b", "c", "f"],
            ]
        );
    }

    // --- build_children_map ---

    fn module(path: &str) -> ModuleInfo {
        ModuleInfo::new(
            path,
            PathBuf::from("src/lib.rs"),
            crate::discover::ModuleVisibility::Public,
            TargetInfo::new(TargetKind::Lib, "crawk"),
        )
    }

    #[test]
    fn build_children_map_roots_top_level_modules_at_the_empty_parent() {
        let map = Analyzer::build_children_map(&[module("cli"), module("format")]);
        assert_eq!(
            map.get(""),
            Some(&HashSet::from(["cli".to_owned(), "format".to_owned()]))
        );
    }

    #[test]
    fn build_children_map_groups_children_under_their_parent() {
        let map = Analyzer::build_children_map(&[
            module("cli"),
            module("cli::overview"),
            module("cli::validation"),
            module("format::use_cmd::inner"),
        ]);
        assert_eq!(
            map.get("cli"),
            Some(&HashSet::from([
                "overview".to_owned(),
                "validation".to_owned()
            ]))
        );
        assert_eq!(
            map.get("format::use_cmd"),
            Some(&HashSet::from(["inner".to_owned()]))
        );
    }

    #[test]
    fn build_children_map_skips_the_root_module() {
        let map = Analyzer::build_children_map(&[module(""), module("cli")]);
        assert_eq!(map.get(""), Some(&HashSet::from(["cli".to_owned()])));
    }

    // --- parse_all_modules ---

    #[test]
    fn a_module_without_a_file_root_is_an_error() {
        let mut analyzer = Analyzer::new(env!("CARGO_MANIFEST_DIR"))
            .expect("crawk's own crate root should be valid");
        let target_scope = Rc::new(analyzer.target_scope(None));

        let error = analyzer
            .parse_all_modules(
                vec![module("cli")],
                &HashMap::new(),
                &HashMap::new(),
                &target_scope,
                false,
            )
            .unwrap_err();

        assert_eq!(
            error.to_string(),
            "Error analyzing module 'cli' (file 'src/lib.rs'): \
             no file root recorded for the source file"
        );
    }

    // --- unusable crate roots ---

    /// A path that is no directory is named as such; left to `cargo metadata` it
    /// reads like a missing `cargo`. What cargo itself reports stays a `CrateInfoError`.
    #[test_case(
        "missing",
        |e, root| matches!(e, AnalysisError::InvalidCrateRoot { path, .. } if path == root);
        "nonexistent path"
    )]
    #[test_case(
        "file",
        |e, root| matches!(
            e,
            AnalysisError::InvalidCrateRoot { path, reason } if path == root && reason == "not a directory"
        );
        "path to a file"
    )]
    #[test_case(
        "broken",
        |e, _| matches!(
            e,
            AnalysisError::CrateInfoError(CrateInfoError::MetadataExecution(
                MetadataError::ExitFailure { .. }
            ))
        );
        "broken manifest"
    )]
    #[test_case(
        "workspace",
        |e, _| matches!(e, AnalysisError::CrateInfoError(CrateInfoError::WorkspaceRoot));
        "workspace without a root package"
    )]
    fn unusable_crate_root_is_reported_by_its_cause(
        path: &str,
        is_expected: fn(&AnalysisError, &Path) -> bool,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("broken")).unwrap();
        std::fs::create_dir_all(root.join("workspace/member/src")).unwrap();
        for (file, content) in [
            ("file", ""),
            ("broken/Cargo.toml", "not a manifest"),
            (
                "workspace/Cargo.toml",
                "[workspace]\nresolver = \"3\"\nmembers = [\"member\"]\n",
            ),
            (
                "workspace/member/Cargo.toml",
                "[package]\nname = \"member\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
            ),
            ("workspace/member/src/lib.rs", ""),
        ] {
            std::fs::write(root.join(file), content).unwrap();
        }

        let crate_root = root.join(path);
        let error = Analyzer::new(&crate_root).unwrap_err();

        assert!(is_expected(&error, &crate_root), "{error:?}");
    }

    // --- unusable source files ---

    /// Discovery reads every file before the parser does, so a file nobody can
    /// use never comes back as `ModuleAnalysisFailed`.
    #[test_case(
        b"this is not valid rust !!!", None,
        |e| matches!(e, CrateInfoError::ParseError { .. });
        "syntax error"
    )]
    #[test_case(
        b"\xff", None,
        |e| matches!(e, CrateInfoError::FileRead { .. });
        "not utf-8"
    )]
    #[test_case(
        b"", Some(MAX_FILE_BYTES + 1),
        |e| matches!(e, CrateInfoError::FileTooLarge { .. });
        "oversized file"
    )]
    fn unusable_source_file_is_a_crate_info_error(
        content: &[u8],
        size: Option<u64>,
        is_expected: fn(&CrateInfoError) -> bool,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("src")).unwrap();
        std::fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"unusable\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n",
        )
        .unwrap();
        std::fs::write(root.join("src/lib.rs"), "pub mod bad;\n").unwrap();
        let bad = root.join("src/bad.rs");
        std::fs::write(&bad, content).unwrap();
        if let Some(size) = size {
            let file = std::fs::OpenOptions::new().write(true).open(&bad).unwrap();
            file.set_len(size).unwrap();
        }

        let mut errors = Vec::new();
        for module in ["bad", "lib"] {
            for recursive in [false, true] {
                let options = AnalysisOptions {
                    recursive,
                    ..AnalysisOptions::default()
                };
                let result = Analyzer::new(root)
                    .unwrap()
                    .analyze_module(module, &options);
                errors.push(result.unwrap_err());
            }
        }
        let graph = Analyzer::new(root)
            .unwrap()
            .dependency_graph(&DependencyGraphOptions::default());
        errors.push(graph.unwrap_err());

        for error in errors {
            assert!(
                matches!(&error, AnalysisError::CrateInfoError(e) if is_expected(e)),
                "{error:?}"
            );
        }
    }

    // --- same-named modules of different targets ---

    /// A crate whose library and binary `tool` both have a module `shared`: the
    /// library's uses `crate::a::A`, the binary's `crate::b::B`.
    fn crate_with_namesakes() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (path, content) in [
            (
                "Cargo.toml",
                "[package]\nname = \"namesakes\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\
                 [[bin]]\nname = \"tool\"\npath = \"src/tool/main.rs\"\n[workspace]\n",
            ),
            ("src/lib.rs", "pub mod a;\npub mod shared;\n"),
            ("src/a.rs", "pub struct A;\n"),
            ("src/shared.rs", "use crate::a::A;\n"),
            ("src/tool/main.rs", "mod b;\nmod shared;\nfn main() {}\n"),
            ("src/tool/b.rs", "pub struct B;\n"),
            ("src/tool/shared.rs", "use crate::b::B;\n"),
        ] {
            let file = dir.path().join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, content).unwrap();
        }
        dir
    }

    fn paths_of(
        dependencies: &HashMap<String, HashSet<TypeReference>>,
        module: &str,
    ) -> Vec<String> {
        let mut paths: Vec<String> = dependencies[module]
            .iter()
            .map(TypeReference::to_path_string)
            .collect();
        paths.sort();
        paths
    }

    #[test]
    fn targets_parsed_before_either_is_collected_keep_their_own_references() {
        let dir = crate_with_namesakes();
        let mut analyzer = Analyzer::new(dir.path()).unwrap();
        let mut parsed = Vec::new();
        for (target, src_path) in analyzer.crate_info.all_targets(false) {
            let modules = analyzer.target_modules(&target, &src_path, false).unwrap();
            let file_root = analyzer.build_file_root_map(&modules);
            let children_map = Analyzer::build_children_map(&modules);
            let scope = Rc::new(analyzer.target_scope(Some(&target)));
            let references = analyzer
                .parse_all_modules(modules, &file_root, &children_map, &scope, false)
                .unwrap();
            parsed.push((target.to_string(), references));
        }

        let options = AnalysisOptions::default();
        let shared: Vec<(String, Vec<String>)> = parsed
            .into_iter()
            .map(|(target, references)| {
                let dependencies = analyzer.collect_references(&options, references, None);
                (target, paths_of(&dependencies, "shared"))
            })
            .collect();

        assert_eq!(
            shared,
            [
                ("lib".to_owned(), vec!["crate::a::A".to_owned()]),
                ("bin@tool".to_owned(), vec!["crate::b::B".to_owned()]),
            ]
        );
    }

    #[test]
    fn one_analyzer_keeps_namesakes_of_two_targets_apart() {
        let dir = crate_with_namesakes();
        let mut analyzer = Analyzer::new(dir.path()).unwrap();
        let options = AnalysisOptions::default();

        for (module, expected) in [
            ("lib::shared", "crate::a::A"),
            ("bin@tool::shared", "crate::b::B"),
            ("lib::shared", "crate::a::A"),
        ] {
            let result = analyzer.analyze_module(module, &options).unwrap();
            let found: Vec<String> = result
                .dependencies()
                .values()
                .flatten()
                .map(TypeReference::to_path_string)
                .collect();
            assert_eq!(found, [expected], "{module}");
        }
    }

    /// Cloning an analyzer would copy the whole cargo metadata. With `Clone` back on
    /// the type both impls below apply and this test stops compiling (E0283).
    #[test]
    fn analyzer_is_not_clone() {
        trait AmbiguousIfClone<Marker> {
            fn check() {}
        }
        impl<T> AmbiguousIfClone<()> for T {}
        impl<T: Clone> AmbiguousIfClone<u8> for T {}

        <Analyzer as AmbiguousIfClone<_>>::check();
    }
}
