//! Module for locating and resolving Rust module paths within a crate.
//!
//! This module provides the [`CrateInfo`] struct which wraps cargo metadata
//! and provides functionality to resolve module paths (like `analysis::collect`)
//! to their corresponding file paths on disk.

mod module_tree;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::cache::{ParseCache, ParseSourceError};
use crate::constants::LIB_ROOT;
use tracing::info;

use cargo_metadata::{Metadata, MetadataCommand};
use thiserror::Error;

/// Visibility of a Rust module as declared in source code.
///
/// Mirrors the Rust visibility syntax: `pub`, `pub(crate)`, `pub(super)`,
/// `pub(in path)`, or no keyword (private to the declaring module).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ModuleVisibility {
    /// `pub` — visible to everyone.
    Public,
    /// `pub(crate)` — visible anywhere within the crate.
    Crate,
    /// `pub(super)` — visible to the parent module and its descendants.
    Super,
    /// `pub(in path)` — visible within the subtree rooted at `path`.
    InPath(String),
    /// No visibility modifier — private to the declaring module.
    ///
    /// Note: `pub(self)` is semantically equivalent to no modifier and is also
    /// represented as this variant.
    Inherited,
}

impl fmt::Display for ModuleVisibility {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Public => f.write_str("pub"),
            Self::Crate => f.write_str("pub(crate)"),
            Self::Super => f.write_str("pub(super)"),
            Self::InPath(path) => write!(f, "pub(in {path})"),
            Self::Inherited => Ok(()),
        }
    }
}

/// The kind of compilation target a module belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TargetKind {
    /// Library target (`lib.rs`).
    Lib,
    /// Binary target (`main.rs` or other `[[bin]]` targets).
    Bin,
    /// Integration test target (`tests/*.rs`).
    Test,
}

impl fmt::Display for TargetKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Lib => f.write_str("lib"),
            Self::Bin => f.write_str("bin"),
            Self::Test => f.write_str("test"),
        }
    }
}

/// Metadata identifying which compilation target a module belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TargetInfo {
    /// The kind of target (lib, bin, test).
    kind: TargetKind,
    /// The target name from `Cargo.toml` (e.g., `"crawk"`, `"integration"`).
    name: String,
}

impl TargetInfo {
    /// Creates a new `TargetInfo`.
    #[must_use]
    pub fn new(kind: TargetKind, name: impl Into<String>) -> Self {
        Self {
            kind,
            name: name.into(),
        }
    }

    /// Returns the target kind.
    #[must_use]
    pub const fn kind(&self) -> &TargetKind {
        &self.kind
    }

    /// Returns the target name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// The name of the target's root module: `lib`, `bin@<name>` or `test@<name>`.
/// Everything below a binary's or a test's root is written under it.
impl fmt::Display for TargetInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            TargetKind::Lib => fmt::Display::fmt(&self.kind, f),
            TargetKind::Bin | TargetKind::Test => write!(f, "{}@{}", self.kind, self.name),
        }
    }
}

/// Errors that can occur during crate info operations.
///
/// Reaches library callers wrapped in
/// [`AnalysisError::CrateInfoError`](crate::AnalysisError::CrateInfoError).
///
/// # Examples
///
/// ```no_run
/// use crawk::{AnalysisError, AnalysisOptions, Analyzer, CrateInfoError};
/// # use std::path::Path;
/// # fn main() -> Result<(), AnalysisError> {
/// let mut analyzer = Analyzer::new(Path::new("/path/to/crate"))?;
/// match analyzer.analyze_module("utils::parser", &AnalysisOptions::default()) {
///     Ok(result) => println!("analysed {}", result.module_path()),
///     Err(AnalysisError::CrateInfoError(CrateInfoError::ModuleNotFound { module_path })) => {
///         eprintln!("no module named '{module_path}'");
///     }
///     Err(other) => return Err(other),
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum CrateInfoError {
    /// Failed to execute cargo metadata command; see [`MetadataError`] for why.
    #[error("Failed to execute cargo metadata: {0}")]
    MetadataExecution(#[from] MetadataError),

    /// Path points to a workspace root rather than a single crate.
    #[error("workspace support is not yet implemented")]
    WorkspaceRoot,

    /// Package not found in cargo metadata (internal inconsistency).
    #[error("root package not found in cargo metadata")]
    PackageNotFound,

    /// No crate root file (lib.rs or main.rs) found for the package.
    #[error("No crate root file found for package '{0}'")]
    NoCrateRoot(String),

    /// The module path is empty.
    #[error("Module path cannot be empty")]
    EmptyModulePath,

    /// Module not found at the expected path.
    #[error("Module '{module_path}' not found")]
    ModuleNotFound {
        /// The module path that was not found.
        module_path: String,
    },

    /// Failed to read source file.
    #[error("Failed to read file '{path}': {source}")]
    FileRead {
        /// The path of the file that could not be read.
        path: PathBuf,
        /// The underlying IO error.
        source: std::io::Error,
    },

    /// Failed to resolve a file or directory to its canonical path.
    #[error("Failed to canonicalize path '{path}': {source}")]
    Canonicalize {
        /// The file or directory that could not be canonicalized.
        path: PathBuf,
        /// The underlying IO error.
        source: std::io::Error,
    },

    /// The source file exceeds the maximum allowed size and was not parsed.
    ///
    /// Mirrors the analyzer's own `FileTooLarge` so the discovery path enforces the
    /// same limit; guards against excessive memory use on unexpectedly large files.
    #[error("File too large '{path}': {size} bytes (limit {limit} bytes)")]
    FileTooLarge {
        /// Path to the oversized file.
        path: PathBuf,
        /// Actual file size in bytes.
        size: u64,
        /// Maximum allowed size in bytes.
        limit: u64,
    },

    /// Failed to parse source file.
    #[error("Failed to parse file '{path}': {message}")]
    ParseError {
        /// The path of the file that could not be parsed.
        path: PathBuf,
        /// The parse error message.
        message: String,
    },

    /// Module path segment is invalid (path traversal or illegal characters).
    #[error("Invalid module path segment '{segment}'")]
    InvalidModuleSegment {
        /// The offending segment.
        segment: String,
    },

    /// Resolved path escapes the crate root directory.
    #[error("Resolved path escapes crate root")]
    PathTraversal,
}

impl CrateInfoError {
    /// Returns `true` if this error is a `ModuleNotFound` variant.
    #[must_use]
    pub const fn is_module_not_found(&self) -> bool {
        matches!(self, Self::ModuleNotFound { .. })
    }
}

impl From<ParseSourceError> for CrateInfoError {
    fn from(error: ParseSourceError) -> Self {
        match error {
            ParseSourceError::Io { path, source } => Self::FileRead { path, source },
            ParseSourceError::TooLarge { path, size, limit } => {
                Self::FileTooLarge { path, size, limit }
            }
            ParseSourceError::Parse { path, message } => Self::ParseError { path, message },
        }
    }
}

/// Why `cargo metadata` could not describe the crate.
///
/// crawk's own summary of `cargo_metadata::Error`, so that crate's error type
/// (and its version) stays out of crawk's public API. Arrives wrapped in
/// [`CrateInfoError::MetadataExecution`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum MetadataError {
    /// `cargo metadata` ran, but its exit status reported failure (no
    /// `Cargo.toml`, a broken manifest, ...).
    #[error("`cargo metadata` exited with an error: {stderr}")]
    ExitFailure {
        /// What `cargo metadata` printed on stderr.
        stderr: String,
    },

    /// `cargo metadata` could not be started (no `cargo` on `PATH`, a crate
    /// path that is not a directory, ...).
    #[error("failed to start `cargo metadata`: {source}")]
    Spawn {
        /// The underlying IO error.
        source: std::io::Error,
    },

    /// `cargo metadata` ran, but its output was not valid UTF-8 or JSON.
    #[error("{message}")]
    InvalidOutput {
        /// The original description of what was wrong with the output.
        message: String,
    },
}

impl MetadataError {
    /// Maps the `cargo_metadata` error onto crawk's own cases.
    ///
    /// A plain function rather than `From`: a trait impl naming
    /// `cargo_metadata::Error` would put that type back into the public API.
    /// The match has no catch-all, so a variant added by a `cargo_metadata`
    /// upgrade fails the build here instead of being mapped blindly.
    fn from_cargo(error: cargo_metadata::Error) -> Self {
        use cargo_metadata::Error as Cargo;
        match error {
            Cargo::CargoMetadata { stderr } => Self::ExitFailure { stderr },
            Cargo::Io(source) => Self::Spawn { source },
            unreadable @ (Cargo::Utf8(_) | Cargo::ErrUtf8(_) | Cargo::Json(_) | Cargo::NoJson) => {
                Self::InvalidOutput {
                    message: unreadable.to_string(),
                }
            }
        }
    }
}

/// Result type alias for crate info operations.
pub(crate) type Result<T> = std::result::Result<T, CrateInfoError>;

/// A struct representing information about a Rust module, including its path and source file.
///
/// This struct holds metadata about a specific module within a crate, including
/// the module's fully qualified path and the file system path where it is defined.
/// Modules can be defined either as separate files or as inline modules within
/// another file.
#[derive(Debug, Clone)]
pub struct ModuleInfo {
    /// The full module path (e.g., "analysis::collect")
    module_path: String,

    /// The file path where this module is defined
    source_file: PathBuf,

    /// The visibility of this module as declared in its parent
    visibility: ModuleVisibility,

    /// The compilation target this module belongs to
    target: TargetInfo,
}

impl ModuleInfo {
    /// Creates a new `ModuleInfo` instance.
    ///
    /// # Arguments
    ///
    /// * `module_path` - The fully qualified module path (e.g., "analysis::collect")
    /// * `source_file` - The file system path where this module is defined
    /// * `visibility` - The declared visibility of the module
    /// * `target` - The compilation target this module belongs to
    #[must_use]
    pub fn new(
        module_path: impl Into<String>,
        source_file: PathBuf,
        visibility: ModuleVisibility,
        target: TargetInfo,
    ) -> Self {
        Self {
            module_path: module_path.into(),
            source_file,
            visibility,
            target,
        }
    }

    /// Returns the fully qualified module path.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.module_path
    }

    /// Returns the source file path for this module.
    ///
    /// For inline modules (such as test modules defined with `#[cfg(test)]`),
    /// this returns the path of the file containing the inline module definition.
    #[must_use]
    pub fn source(&self) -> &Path {
        &self.source_file
    }

    /// Returns the declared visibility of this module.
    #[must_use]
    pub const fn visibility(&self) -> &ModuleVisibility {
        &self.visibility
    }

    /// Returns the compilation target this module belongs to.
    #[must_use]
    pub const fn target(&self) -> &TargetInfo {
        &self.target
    }

    /// Returns a new `ModuleInfo` with the given module path, preserving all other fields.
    #[must_use]
    pub fn with_path(self, new_path: impl Into<String>) -> Self {
        Self {
            module_path: new_path.into(),
            ..self
        }
    }
}

/// One place a module's body stands in, and how the module is declared there.
///
/// A module has several when `#[cfg]`s pick between a file and an inline body; see
/// [`CrateInfo::module_variants`].
#[derive(Debug, Clone)]
pub(crate) struct ModuleVariant {
    /// The file holding the body.
    pub(crate) file: PathBuf,

    /// The names of the inline modules leading to the body within `file`, the
    /// module's own last; empty when the whole file is the body.
    pub(crate) inline_scope: Vec<String>,

    /// The directory where file-based submodules of `file` itself live.
    base_dir: PathBuf,

    /// The visibility the module is declared with.
    visibility: ModuleVisibility,
}

impl ModuleVariant {
    /// The root module of the target with entry point `file`.
    fn root(file: PathBuf) -> Self {
        Self {
            base_dir: CrateInfo::root_base_dir(&file),
            file,
            inline_scope: Vec::new(),
            visibility: ModuleVisibility::Public,
        }
    }

    /// A module that is the whole of `file`, below a target root.
    fn file(file: PathBuf, visibility: ModuleVisibility) -> Self {
        Self {
            base_dir: CrateInfo::get_module_base_dir(&file),
            file,
            inline_scope: Vec::new(),
            visibility,
        }
    }

    /// The module `name`, inline in this one.
    fn inline_child(&self, name: &str, visibility: ModuleVisibility) -> Self {
        let mut inline_scope = self.inline_scope.clone();
        inline_scope.push(name.to_owned());
        Self {
            file: self.file.clone(),
            inline_scope,
            base_dir: self.base_dir.clone(),
            visibility,
        }
    }

    /// The directory where the module's own file-based submodules live.
    fn children_dir(&self) -> PathBuf {
        self.inline_scope
            .iter()
            .fold(self.base_dir.clone(), |dir, segment| dir.join(segment))
    }
}

/// Returns `true` if `target` is the package's library, whatever its crate type.
///
/// `lib` is only the default kind: `proc-macro = true` or an explicit
/// `crate-type` makes `cargo metadata` report `proc-macro`, `cdylib`, `rlib`,
/// `dylib` or `staticlib` instead (several at once for `["cdylib", "rlib"]`).
/// A package has at most one library target, so this is the one notion of
/// "the library" — never ask `Target::is_lib()`, which knows `lib` alone.
fn is_library_target(target: &cargo_metadata::Target) -> bool {
    use cargo_metadata::TargetKind as Kind;

    target.kind.iter().any(|kind| {
        matches!(
            kind,
            Kind::Lib | Kind::RLib | Kind::DyLib | Kind::CDyLib | Kind::StaticLib | Kind::ProcMacro
        )
    })
}

/// Memoized filesystem lookups, valid for the lifetime of one [`CrateInfo`].
///
/// One command resolves the same module path several times (discovery, the inline
/// scope of each discovered module, every glob naming it), and every containment
/// check re-canonicalizes the same crate root directory.
#[derive(Debug, Clone, Default)]
struct ResolveCache {
    /// Module path and whether test code counts → the module's variants.
    /// Successful resolutions only: `CrateInfoError` is not `Clone`, and replaying
    /// a generic error would lose the original diagnostic.
    modules: HashMap<(String, bool), Rc<[ModuleVariant]>>,

    /// Directory → its canonicalized form.
    canonical_dirs: HashMap<PathBuf, PathBuf>,
}

/// A struct that wraps cargo metadata and provides module path resolution.
///
/// This struct holds the metadata for a Rust crate and provides methods to
/// resolve module paths (like `analysis::collect`) to their corresponding
/// file paths on disk.
#[derive(Debug, Clone)]
pub(crate) struct CrateInfo {
    /// The cargo metadata for the crate.
    metadata: Metadata,

    /// The name of the root package, as `Cargo.toml` spells it.
    root_package_name: String,

    /// The directory holding the root package's `Cargo.toml`.
    root_package_dir: PathBuf,

    /// The name Rust paths use for the root package's library; see
    /// [`lib_crate_name`](Self::lib_crate_name).
    lib_crate_name: String,

    /// Index of the root package within `metadata.packages`, resolved once at
    /// construction. `metadata.packages` is never mutated after `new`, so this
    /// stays valid for the lifetime of the `CrateInfo`.
    root_package_index: usize,

    /// Memoized resolution results. Interior mutability keeps the resolution
    /// API on `&self`; crawk is single-threaded, so `RefCell` suffices.
    resolve_cache: RefCell<ResolveCache>,
}

impl CrateInfo {
    /// Creates a new `CrateInfo` instance from a crate path.
    ///
    /// # Arguments
    ///
    /// * `crate_path` - Path to the root directory of the crate (containing Cargo.toml)
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - The cargo metadata command fails to execute
    /// - No root package is found in the workspace
    pub(crate) fn new(crate_path: &Path) -> Result<Self> {
        let metadata = MetadataCommand::new()
            .current_dir(crate_path)
            .exec()
            .map_err(MetadataError::from_cargo)?;
        Self::from_metadata(metadata)
    }

    /// Builds a `CrateInfo` from metadata that `cargo metadata` already produced.
    ///
    /// # Errors
    ///
    /// Returns [`CrateInfoError::WorkspaceRoot`] if the metadata has no root package,
    /// [`CrateInfoError::PackageNotFound`] if its package list does not hold that package.
    fn from_metadata(metadata: Metadata) -> Result<Self> {
        let root_package = metadata
            .root_package()
            .ok_or(CrateInfoError::WorkspaceRoot)?;
        let root_package_name = root_package.name.to_string();
        let manifest = &root_package.manifest_path;
        let root_package_dir = manifest
            .parent()
            .unwrap_or(manifest)
            .as_std_path()
            .to_path_buf();
        let lib_crate_name = Self::lib_crate_name_of(root_package);

        // By id, not by name: `metadata.packages` lists the whole dependency
        // graph, which may hold another package of the same name.
        let root_package_index = metadata
            .packages
            .iter()
            .position(|p| p.id == root_package.id)
            .ok_or(CrateInfoError::PackageNotFound)?;

        Ok(Self {
            metadata,
            root_package_name,
            root_package_dir,
            lib_crate_name,
            root_package_index,
            resolve_cache: RefCell::default(),
        })
    }

    /// Returns the memoized variants of `module_path`, if it was resolved before.
    pub(super) fn cached_variants(
        &self,
        module_path: &str,
        include_tests: bool,
    ) -> Option<Rc<[ModuleVariant]>> {
        let key = (module_path.to_owned(), include_tests);
        self.resolve_cache.borrow().modules.get(&key).cloned()
    }

    /// Records a successful module resolution in the memo.
    pub(super) fn cache_variants(
        &self,
        module_path: &str,
        include_tests: bool,
        variants: &Rc<[ModuleVariant]>,
    ) {
        self.resolve_cache
            .borrow_mut()
            .modules
            .insert((module_path.to_owned(), include_tests), Rc::clone(variants));
    }

    /// Canonicalizes `dir`, reusing the result on later calls.
    ///
    /// Containment checks run once per resolved module and always against one
    /// of a handful of target root directories, so the canonical form is worth
    /// keeping instead of re-walking the directory's symlinks every time.
    ///
    /// # Errors
    ///
    /// Returns [`CrateInfoError::Canonicalize`] if canonicalization fails.
    pub(super) fn canonical_dir(&self, dir: &Path) -> Result<PathBuf> {
        if let Some(cached) = self.resolve_cache.borrow().canonical_dirs.get(dir) {
            return Ok(cached.clone());
        }

        let canonical = dir
            .canonicalize()
            .map_err(|source| CrateInfoError::Canonicalize {
                path: dir.to_path_buf(),
                source,
            })?;
        self.resolve_cache
            .borrow_mut()
            .canonical_dirs
            .insert(dir.to_path_buf(), canonical.clone());
        Ok(canonical)
    }

    /// Number of memoized module resolutions (test observability).
    #[cfg(test)]
    pub(super) fn cached_module_count(&self) -> usize {
        self.resolve_cache.borrow().modules.len()
    }

    /// Number of directories whose canonical form is memoized (test observability).
    #[cfg(test)]
    pub(super) fn canonical_dir_count(&self) -> usize {
        self.resolve_cache.borrow().canonical_dirs.len()
    }

    /// Returns the name of the root package, as `Cargo.toml` spells it.
    ///
    /// A label for people: it may hold hyphens, so it is never what Rust
    /// source calls the crate. Paths are matched against
    /// [`lib_crate_name`](Self::lib_crate_name) instead.
    #[must_use]
    pub(crate) fn root_package_name(&self) -> &str {
        &self.root_package_name
    }

    /// Returns the directory holding the root package's `Cargo.toml`.
    ///
    /// Not always the path given to [`new`](Self::new): cargo finds the package
    /// from any directory inside it.
    #[must_use]
    pub(crate) fn root_package_dir(&self) -> &Path {
        &self.root_package_dir
    }

    /// Returns the name Rust paths use for the root package's library.
    ///
    /// This is what a binary or test target writes to reach the library
    /// (`use my_crate::foo`), and it differs from the package name whenever
    /// that holds a hyphen (`my-crate`) or `[lib] name` overrides it.
    #[must_use]
    pub(crate) fn lib_crate_name(&self) -> &str {
        &self.lib_crate_name
    }

    /// Returns `true` if the root package has a library, of any crate type
    /// (see [`is_library_target`]).
    ///
    /// Without one, [`lib_crate_name`](Self::lib_crate_name) is only the
    /// package's fallback name, and a path led by it reaches nothing in the
    /// package.
    #[must_use]
    pub(crate) fn has_library(&self) -> bool {
        self.root_package()
            .is_some_and(|package| package.targets.iter().any(is_library_target))
    }

    /// Derives [`lib_crate_name`](Self::lib_crate_name) from cargo metadata.
    ///
    /// The lib target's name already carries a `[lib] name` override; a
    /// package without a library falls back to its own name. Hyphens are
    /// swapped either way: a crate name cannot hold one, the package name is
    /// never normalised, and cargo reports the lib target normalised only
    /// since 1.79.
    fn lib_crate_name_of(package: &cargo_metadata::Package) -> String {
        package
            .targets
            .iter()
            .find(|target| is_library_target(target))
            .map_or(package.name.as_str(), |target| target.name.as_str())
            .replace('-', "_")
    }

    /// Returns `true` if `segment`, leading a module path, names the library
    /// root: the `lib` alias, the crate name Rust source uses, or the package
    /// name as `Cargo.toml` spells it.
    pub(crate) fn is_lib_root_alias(&self, segment: &str) -> bool {
        segment == LIB_ROOT || segment == self.lib_crate_name || segment == self.root_package_name
    }

    /// Returns all compilation targets in the crate.
    ///
    /// Always includes library and binary targets. When `include_tests` is
    /// `true`, also includes integration test targets.
    pub(crate) fn all_targets(&self, include_tests: bool) -> Vec<(TargetInfo, PathBuf)> {
        let Some(package) = self.root_package() else {
            return vec![];
        };

        let mut result = Vec::new();
        for target in &package.targets {
            let src_path = target.src_path.as_std_path().to_path_buf();
            if is_library_target(target) {
                // Under the crate name, which is what paths in source are
                // matched against; `target.name` may still hold hyphens.
                result.push((
                    TargetInfo::new(TargetKind::Lib, self.lib_crate_name()),
                    src_path,
                ));
            } else if target.is_bin() {
                result.push((
                    TargetInfo::new(TargetKind::Bin, target.name.as_str()),
                    src_path,
                ));
            } else if include_tests && target.kind.contains(&cargo_metadata::TargetKind::Test) {
                result.push((
                    TargetInfo::new(TargetKind::Test, target.name.as_str()),
                    src_path,
                ));
            }
        }
        // Sort: Lib first, then Bin, then Test
        result.sort_by(|a, b| {
            a.0.kind()
                .cmp(b.0.kind())
                .then_with(|| a.0.name().cmp(b.0.name()))
        });
        result
    }

    /// Returns `true` if `target` is compiled in edition 2015.
    ///
    /// Cargo reports the edition of each target: `[[bin]] edition = "…"` can differ
    /// from the package's.
    pub(crate) fn is_edition_2015(&self, target: &TargetInfo) -> bool {
        self.cargo_target(target)
            .is_some_and(|target| target.edition == cargo_metadata::Edition::E2015)
    }

    /// Returns the names of the crates that every module of `target` can write a
    /// path to without importing them: `std`, `core` and the dependencies, under the
    /// names source uses (`rename` and `[lib] name` included).
    ///
    /// Build dependencies are left out, no target of ours sees them. So are crates
    /// that need an `extern crate` item (`alloc`, `test`): that item stands in the
    /// crate root, where it excludes a top-level module of the same name, and only
    /// such modules are ever compared with these names.
    pub(crate) fn extern_crates(&self, target: &TargetInfo) -> HashSet<String> {
        use cargo_metadata::{DependencyKind, TargetKind as Kind};

        let mut names = HashSet::from(["std".to_owned(), "core".to_owned()]);
        if self
            .cargo_target(target)
            .is_some_and(|target| target.kind.contains(&Kind::ProcMacro))
        {
            names.insert("proc_macro".to_owned());
        }
        let Some(package) = self.root_package() else {
            return names;
        };

        // The manifest lists every dependency, but knows a package only by its own
        // name; the resolved graph knows the name of its library, but holds only
        // the dependencies that are switched on.
        let declared = package
            .dependencies
            .iter()
            .filter(|dependency| dependency.kind != DependencyKind::Build)
            .map(|dependency| dependency.rename.as_ref().unwrap_or(&dependency.name))
            .map(|name| name.replace('-', "_"));
        let resolved = self
            .metadata
            .resolve
            .iter()
            .flat_map(|resolve| &resolve.nodes)
            .filter(|node| node.id == package.id)
            .flat_map(|node| &node.deps)
            .filter(|dependency| {
                dependency.dep_kinds.is_empty()
                    || dependency
                        .dep_kinds
                        .iter()
                        .any(|info| info.kind != DependencyKind::Build)
            })
            .map(|dependency| dependency.name.clone());
        names.extend(declared.chain(resolved));
        names
    }

    /// Returns cargo's own record of `target`.
    fn cargo_target(&self, target: &TargetInfo) -> Option<&cargo_metadata::Target> {
        self.root_package()?
            .targets
            .iter()
            .find(|candidate| match target.kind() {
                TargetKind::Lib => is_library_target(candidate),
                TargetKind::Bin => candidate.is_bin() && candidate.name == target.name(),
                TargetKind::Test => {
                    candidate.kind.contains(&cargo_metadata::TargetKind::Test)
                        && candidate.name == target.name()
                }
            })
    }

    /// Returns the root package from cargo metadata.
    fn root_package(&self) -> Option<&cargo_metadata::Package> {
        self.metadata.packages.get(self.root_package_index)
    }

    /// Returns a list of the given module and all its submodules with their source files.
    ///
    /// This method parses the source files using the `syn` crate to extract
    /// module declarations. It can optionally include test modules (those with
    /// `#[cfg(test)]` attribute).
    ///
    /// # Arguments
    ///
    /// * `module_path` - A module path like `lib::analysis`, `mycrate::analysis` or
    ///   `bin@tool::cli`. A leading root alias is read once: `lib::my_crate::inner`
    ///   is the module `my_crate::inner` even in crate `my_crate`. A bare path is
    ///   read from the library, its first segment taken for an alias it spells.
    /// * `include_tests` - If `true`, includes modules marked with `#[cfg(test)]`
    /// * `recursive` - If `true`, recursively collects all submodules. If `false`, only the
    ///   current module and its direct submodules are returned (without traversing deeper).
    ///   When `include_tests` is `true` and `recursive` is `false`, only the test module
    ///   directly under the given module is included.
    ///
    /// # Returns
    ///
    /// Returns <code>Ok(Vec<[ModuleInfo]>)</code> containing information about each module and its source file.
    /// For inline modules (like `#[cfg(test)] mod tests`), the source file is the containing file.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - The module path cannot be resolved
    /// - The source file cannot be read
    /// - The source file cannot be parsed
    pub(crate) fn get_module_tree(
        &self,
        module_path: &str,
        recursive: bool,
        include_tests: bool,
        target: &TargetInfo,
        cache: &mut ParseCache,
    ) -> Result<Vec<ModuleInfo>> {
        let variants = self.module_variants(module_path, include_tests, cache)?;

        // Normalize the module path (remove crate name prefix if present)
        let normalized_path = self.normalize_module_path(module_path);

        let mut modules = Vec::new();
        for variant in variants.iter() {
            info!(
                "Module tree: '{normalized_path}' \u{2192} {}, recursive={recursive}",
                variant.file.display()
            );
            let collect = if recursive {
                Self::collect_submodules_with_base_dir
            } else {
                Self::collect_submodules_shallow
            };
            modules.extend(collect(
                &variant.file,
                &variant.base_dir,
                &normalized_path,
                variant.visibility.clone(),
                &variant.inline_scope,
                include_tests,
                target,
                cache,
            )?);
        }
        Ok(modules)
    }

    /// The file of the first variant of `module_path` (test observability).
    #[cfg(test)]
    pub(super) fn module_file(&self, module_path: &str, cache: &mut ParseCache) -> Result<PathBuf> {
        Ok(self.module_variants(module_path, false, cache)?[0]
            .file
            .clone())
    }

    /// Collects the module tree rooted at a source file, without module path resolution.
    ///
    /// Use this for targets (like integration tests) whose root file is not
    /// discoverable through [`module_variants`](Self::module_variants).
    ///
    /// # Errors
    ///
    /// Returns an error if the source file cannot be read or parsed.
    pub(crate) fn get_module_tree_for_file(
        src_path: &Path,
        target: &TargetInfo,
        include_cfg_tests: bool,
        cache: &mut ParseCache,
    ) -> Result<Vec<ModuleInfo>> {
        Self::collect_submodules_recursive_crate_root(src_path, include_cfg_tests, target, cache)
    }

    /// Normalizes a module path by removing the crate name prefix if present.
    /// Also normalizes "lib" alias to the crate name.
    /// Also strips a binary's or test's root (`bin@<name>`, `test@<name>`).
    /// If the module path is just the crate name/lib/target root, returns empty string.
    fn normalize_module_path(&self, module_path: &str) -> String {
        let parts: Vec<&str> = module_path.split("::").collect();
        // `split` yields at least one segment (`""` for an empty path).
        let first_part = parts[0];

        // Check if first part is the crate name, the package name or "lib" alias
        if self.is_lib_root_alias(first_part) {
            return if parts.len() == 1 {
                // Just the crate name/lib - return empty (analyzing crate root)
                String::new()
            } else {
                parts[1..].join("::")
            };
        }

        // Check if first part is a binary's or test's root (`bin@<name>`, `test@<name>`)
        if let Some(package) = self.root_package()
            && Self::find_target_by_root(package, first_part).is_some()
        {
            return if parts.len() == 1 {
                // Just the target root - return empty (analyzing that root)
                String::new()
            } else {
                // Strip the target root
                parts[1..].join("::")
            };
        }

        module_path.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;
    use test_case::test_case;

    /// Each way a source file can fail keeps its own variant and message on
    /// the discovery path.
    #[test]
    fn parse_source_error_maps_onto_crate_info_error() {
        let path = PathBuf::from("src/foo.rs");
        let io = CrateInfoError::from(ParseSourceError::Io {
            path: path.clone(),
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "gone"),
        });
        assert!(matches!(&io, CrateInfoError::FileRead { path: p, .. } if *p == path));
        assert_eq!(io.to_string(), "Failed to read file 'src/foo.rs': gone");

        let too_large = CrateInfoError::from(ParseSourceError::TooLarge {
            path: path.clone(),
            size: 11,
            limit: 10,
        });
        assert!(matches!(
            &too_large,
            CrateInfoError::FileTooLarge { path: p, size: 11, limit: 10 } if *p == path
        ));
        assert_eq!(
            too_large.to_string(),
            "File too large 'src/foo.rs': 11 bytes (limit 10 bytes)"
        );

        let parse = CrateInfoError::from(ParseSourceError::Parse {
            path: path.clone(),
            message: "expected `;`".to_owned(),
        });
        assert!(matches!(&parse, CrateInfoError::ParseError { path: p, .. } if *p == path));
        assert_eq!(
            parse.to_string(),
            "Failed to parse file 'src/foo.rs': expected `;`"
        );
    }

    /// Writes a library package named `name` into `dir`: an empty
    /// `src/lib.rs` and a manifest, with `manifest_tail` appended after the
    /// `[package]` table.
    fn write_scratch_package(dir: &Path, name: &str, version: &str, manifest_tail: &str) {
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/lib.rs"), "").unwrap();
        fs::write(
            dir.join("Cargo.toml"),
            format!(
                "[package]\nname = \"{name}\"\nversion = \"{version}\"\nedition = \"2024\"\n\n{manifest_tail}"
            ),
        )
        .unwrap();
    }

    /// `cargo metadata` failing on its own terms keeps its stderr, the one part
    /// a caller can act on.
    #[test]
    fn metadata_error_maps_a_failed_run_to_exit_failure() {
        let error = MetadataError::from_cargo(cargo_metadata::Error::CargoMetadata {
            stderr: String::from("error: could not find `Cargo.toml`"),
        });

        assert!(
            matches!(&error, MetadataError::ExitFailure { stderr } if stderr == "error: could not find `Cargo.toml`"),
            "{error:?}"
        );
    }

    /// A failed spawn keeps the IO error as its source, so the `Caused by:`
    /// chain and `kind()` survive the mapping.
    #[test]
    fn metadata_error_maps_a_failed_spawn_to_spawn_keeping_the_source() {
        let error = MetadataError::from_cargo(cargo_metadata::Error::Io(std::io::Error::from(
            std::io::ErrorKind::NotFound,
        )));

        assert!(
            matches!(&error, MetadataError::Spawn { source } if source.kind() == std::io::ErrorKind::NotFound),
            "{error:?}"
        );
        assert!(std::error::Error::source(&error).is_some());
    }

    /// Every unreadable-output variant collapses into one case that keeps the
    /// original message word for word.
    #[test_case(cargo_metadata::Error::NoJson ; "no json")]
    #[test_case(
        cargo_metadata::Error::Utf8(String::from_utf8(vec![0xff]).unwrap_err().utf8_error())
        ; "stdout not utf8"
    )]
    #[test_case(
        cargo_metadata::Error::ErrUtf8(String::from_utf8(vec![0xff]).unwrap_err())
        ; "stderr not utf8"
    )]
    fn metadata_error_maps_unreadable_output_to_invalid_output(cargo_error: cargo_metadata::Error) {
        let expected = cargo_error.to_string();

        let error = MetadataError::from_cargo(cargo_error);

        assert!(
            matches!(&error, MetadataError::InvalidOutput { .. }),
            "{error:?}"
        );
        assert_eq!(error.to_string(), expected);
    }

    /// The package's own directory, whichever directory inside it the analysis
    /// starts from — and for a workspace member not the workspace root.
    #[test_case("member"; "from the package root")]
    #[test_case("member/src"; "from a subdirectory")]
    fn root_package_dir_is_where_the_manifest_lies(start: &str) {
        let dir = tempfile::tempdir().unwrap();
        // Cargo reports the manifest under the resolved path (macOS: /private/var).
        let workspace = dir.path().canonicalize().unwrap();
        fs::write(
            workspace.join("Cargo.toml"),
            "[workspace]\nmembers = [\"member\"]\nresolver = \"3\"\n",
        )
        .unwrap();
        write_scratch_package(&workspace.join("member"), "member", "0.1.0", "");

        let info = CrateInfo::new(&workspace.join(start)).unwrap();

        assert_eq!(info.root_package_dir(), workspace.join("member"));
    }

    /// A scratch package named `name` whose library declares one module, `foo`.
    fn scratch_package_with_foo(name: &str, manifest_tail: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        write_scratch_package(dir.path(), name, "0.1.0", manifest_tail);
        fs::write(dir.path().join("src/lib.rs"), "pub mod foo;\n").unwrap();
        fs::write(dir.path().join("src/foo.rs"), "").unwrap();
        dir
    }

    /// A library root named otherwise than `lib.rs` (`[lib] path`) keeps its
    /// children beside it, as every target root does, and so does an inline
    /// module in it: `outer::deep` is `src/outer/deep.rs`. Read as a module file
    /// by its name, the root was looked into under `src/root/` and none of its
    /// file modules were found.
    #[test_case(
        "lib",
        &["<root> -> src/root.rs", "foo -> src/foo.rs", "outer -> src/root.rs", "outer::deep -> src/outer/deep.rs"];
        "from the root"
    )]
    #[test_case(
        "lib::outer",
        &["outer -> src/root.rs", "outer::deep -> src/outer/deep.rs"];
        "from an inline module of the root"
    )]
    fn a_library_root_of_any_name_keeps_its_children_beside_it(
        module_path: &str,
        expected: &[&str],
    ) {
        let dir = tempfile::tempdir().unwrap();
        write_scratch_package(
            dir.path(),
            "pkg",
            "0.1.0",
            "[lib]\npath = \"src/root.rs\"\n",
        );
        fs::write(
            dir.path().join("src/root.rs"),
            "pub mod foo;\npub mod outer {\n    pub mod deep;\n}\n",
        )
        .unwrap();
        fs::write(dir.path().join("src/foo.rs"), "").unwrap();
        fs::create_dir_all(dir.path().join("src/outer")).unwrap();
        fs::write(dir.path().join("src/outer/deep.rs"), "").unwrap();

        let info = CrateInfo::new(dir.path()).unwrap();
        let mut cache = ParseCache::new();
        let modules = info
            .get_module_tree(
                module_path,
                true,
                false,
                &TargetInfo::new(TargetKind::Lib, "pkg"),
                &mut cache,
            )
            .unwrap();

        let root = dir.path().canonicalize().unwrap();
        let found: Vec<String> = modules
            .iter()
            .map(|m| {
                let module = if m.path().is_empty() {
                    "<root>"
                } else {
                    m.path()
                };
                let source = m.source().canonicalize().unwrap();
                let file = source.strip_prefix(&root).unwrap().display().to_string();
                format!("{module} -> {file}")
            })
            .collect();
        assert_eq!(found, expected);
    }

    /// The cached index must select the real root package that
    /// `Metadata::root_package` identifies, not a namesake — a wrong or stale
    /// index would silently return a different package.
    #[test]
    fn root_package_uses_cached_index_pointing_at_the_root_package() {
        let info = CrateInfo::new(Path::new("fixtures/modules")).unwrap();
        let cached = info.root_package().expect("cached root package");
        let expected = info.metadata.root_package().expect("metadata root package");
        assert_eq!(cached.id, expected.id);
        assert_eq!(cached.name.to_string(), info.root_package_name());
    }

    /// A dependency graph can hold another package with the root's name — a
    /// crate whose dev-dependencies pull in a released version of itself, as
    /// `syn`, `quote` and `proc-macro2` do — and `metadata.packages` lists the
    /// whole graph, so the root is told apart by its id, never by its name.
    #[test]
    fn root_package_is_not_a_namesake_from_the_dependency_graph() {
        let dir = tempfile::tempdir().unwrap();
        write_scratch_package(
            dir.path(),
            "scratch",
            "0.2.0",
            "[dependencies]\nolder = { package = \"scratch\", path = \"older\" }\n",
        );
        write_scratch_package(&dir.path().join("older"), "scratch", "0.1.0", "");

        let info = CrateInfo::new(dir.path()).unwrap();

        // `cargo metadata` sorts packages by name, then version: the fixture
        // only bites while the namesake is listed ahead of the root.
        assert_eq!(info.metadata.packages[0].version.to_string(), "0.1.0");
        let root = info.root_package().expect("cached root package");
        assert_eq!(root.version.to_string(), "0.2.0");
    }

    /// Rust source never sees the package name: it calls the library by the
    /// name of its lib target, where the hyphens of `my-crate` are underscores.
    #[test]
    fn lib_crate_name_swaps_the_hyphens_of_the_package_name() {
        let dir = scratch_package_with_foo("my-crate", "");

        let info = CrateInfo::new(dir.path()).unwrap();

        assert_eq!(info.lib_crate_name(), "my_crate");
        assert_eq!(info.root_package_name(), "my-crate");
    }

    /// `[lib] name` renames the library and leaves the package name alone.
    #[test]
    fn lib_crate_name_follows_a_lib_name_override() {
        let dir = scratch_package_with_foo("my-crate", "[lib]\nname = \"renamed_lib\"\n");

        let info = CrateInfo::new(dir.path()).unwrap();

        assert_eq!(info.lib_crate_name(), "renamed_lib");
        assert_eq!(info.root_package_name(), "my-crate");
    }

    /// A package without a library has no lib target to ask, so its own name
    /// stands in — spelled the way rustc names the crate of its binary.
    #[test]
    fn lib_crate_name_of_a_bin_only_package_is_its_normalised_name() {
        let dir = tempfile::tempdir().unwrap();
        write_scratch_package(dir.path(), "my-tool", "0.1.0", "");
        fs::rename(
            dir.path().join("src/lib.rs"),
            dir.path().join("src/main.rs"),
        )
        .unwrap();

        let info = CrateInfo::new(dir.path()).unwrap();

        assert_eq!(info.lib_crate_name(), "my_tool");
    }

    /// The fallback name above stands in for a library that is not there, so
    /// whether paths may lead with it is asked separately.
    #[test]
    fn has_library_tells_a_library_package_from_a_bin_only_one() {
        let lib = scratch_package_with_foo("my-crate", "");
        let bin_only = tempfile::tempdir().unwrap();
        write_scratch_package(bin_only.path(), "my-tool", "0.1.0", "");
        fs::rename(
            bin_only.path().join("src/lib.rs"),
            bin_only.path().join("src/main.rs"),
        )
        .unwrap();

        assert!(CrateInfo::new(lib.path()).unwrap().has_library());
        assert!(!CrateInfo::new(bin_only.path()).unwrap().has_library());
    }

    /// Cargo before 1.79 reported the lib target under the package's own,
    /// hyphenated name, and `cargo metadata` runs on whatever toolchain the
    /// analysed project pins — so the hyphens are swapped here, not trusted
    /// to be gone.
    #[test]
    fn lib_crate_name_normalises_a_lib_target_reported_with_hyphens() {
        let dir = scratch_package_with_foo("my-crate", "");
        let mut metadata = MetadataCommand::new()
            .current_dir(dir.path())
            .exec()
            .unwrap();
        let lib = metadata
            .packages
            .iter_mut()
            .flat_map(|package| &mut package.targets)
            .find(|target| is_library_target(target))
            .expect("lib target");
        lib.name = String::from("my-crate");

        let info = CrateInfo::from_metadata(metadata).unwrap();

        assert_eq!(info.lib_crate_name(), "my_crate");
        let targets = info.all_targets(false);
        assert_eq!(targets[0].0, TargetInfo::new(TargetKind::Lib, "my_crate"));
    }

    /// A module path may lead with either spelling of a hyphenated package:
    /// the crate name Rust source uses, or the package name of `Cargo.toml`.
    #[test]
    fn module_path_reaches_the_library_by_crate_name_and_by_package_name() {
        let dir = scratch_package_with_foo("my-crate", "");
        let info = CrateInfo::new(dir.path()).unwrap();
        let mut cache = ParseCache::new();

        for root in ["my_crate", "my-crate", "lib"] {
            let nested = format!("{root}::foo");

            assert_eq!(info.normalize_module_path(root), "", "{root}");
            assert_eq!(info.normalize_module_path(&nested), "foo", "{nested}");
            let lib_file = info.module_file(root, &mut cache).unwrap();
            assert!(lib_file.ends_with("src/lib.rs"), "{root}: {lib_file:?}");
            let foo_file = info.module_file(&nested, &mut cache).unwrap();
            assert!(foo_file.ends_with("src/foo.rs"), "{nested}: {foo_file:?}");
        }
    }

    /// Under `[lib] name` the default crate name `my_crate` names nothing:
    /// only the override and the package name lead to the library.
    #[test]
    fn module_path_does_not_reach_a_renamed_library_by_its_default_crate_name() {
        let dir = scratch_package_with_foo("my-crate", "[lib]\nname = \"renamed_lib\"\n");
        let info = CrateInfo::new(dir.path()).unwrap();
        let mut cache = ParseCache::new();

        assert_eq!(info.normalize_module_path("renamed_lib::foo"), "foo");
        assert_eq!(info.normalize_module_path("my-crate::foo"), "foo");
        assert_eq!(info.normalize_module_path("my_crate::foo"), "my_crate::foo");
        assert!(info.module_file("my_crate::foo", &mut cache).is_err());
    }

    /// A binary's or test's root is stripped like a library alias; a root no
    /// target of its kind goes by is not one.
    #[test_case("bin@modules", ""; "binary root")]
    #[test_case("bin@modules::cli", "cli"; "module of a binary")]
    #[test_case("test@integration", ""; "test root")]
    #[test_case("test@integration::helpers", "helpers"; "module of a test")]
    #[test_case("test@modules::helpers", "test@modules::helpers"; "unknown test root")]
    fn normalize_module_path_strips_a_target_root(module_path: &str, expected: &str) {
        let info = CrateInfo::new(Path::new("fixtures/modules")).unwrap();

        assert_eq!(info.normalize_module_path(module_path), expected);
    }

    /// `[lib]` sections that leave cargo's plain `lib` kind out of the
    /// target's `kind`: `cargo metadata` reports `proc-macro`, `cdylib`, ...
    /// for them, yet each is still the package's one library.
    const NON_LIB_KIND_MANIFESTS: [&str; 6] = [
        "[lib]\nproc-macro = true\n",
        "[lib]\ncrate-type = [\"cdylib\"]\n",
        "[lib]\ncrate-type = [\"cdylib\", \"rlib\"]\n",
        "[lib]\ncrate-type = [\"rlib\"]\n",
        "[lib]\ncrate-type = [\"dylib\"]\n",
        "[lib]\ncrate-type = [\"staticlib\"]\n",
    ];

    /// A library whose kind is not `lib` is still the library target:
    /// without it `list`, `deps` and `check` see no module at all.
    #[test]
    fn all_targets_lists_a_library_of_any_crate_type() {
        for manifest_tail in NON_LIB_KIND_MANIFESTS {
            let dir = scratch_package_with_foo("my-macros", manifest_tail);
            let info = CrateInfo::new(dir.path()).unwrap();

            let targets = info.all_targets(false);

            assert_eq!(targets.len(), 1, "{manifest_tail:?}");
            assert_eq!(
                targets[0].0,
                TargetInfo::new(TargetKind::Lib, "my_macros"),
                "{manifest_tail:?}"
            );
            assert!(
                targets[0].1.ends_with("src/lib.rs"),
                "{manifest_tail:?}: {:?}",
                targets[0].1
            );
        }
    }

    /// The crate name comes from the library target, so a `[lib] name`
    /// override must be found on a library of any crate type, too — not
    /// replaced by the package name.
    #[test]
    fn lib_crate_name_follows_a_lib_name_override_on_a_library_of_any_crate_type() {
        for manifest_tail in NON_LIB_KIND_MANIFESTS {
            let tail = manifest_tail.replacen("[lib]\n", "[lib]\nname = \"renamed_lib\"\n", 1);
            let dir = scratch_package_with_foo("my-macros", &tail);

            let info = CrateInfo::new(dir.path()).unwrap();

            assert_eq!(info.lib_crate_name(), "renamed_lib", "{tail:?}");
            assert_eq!(info.root_package_name(), "my-macros", "{tail:?}");
            assert_eq!(
                info.all_targets(false)[0].0,
                TargetInfo::new(TargetKind::Lib, "renamed_lib"),
                "{tail:?}"
            );
        }
    }

    /// The bare crate name names the library root even when a binary sits
    /// beside a library that is not of kind `lib`: the binary is only the
    /// fallback when no library exists.
    #[test]
    fn crate_root_is_the_library_of_any_crate_type_not_the_binary() {
        for manifest_tail in NON_LIB_KIND_MANIFESTS {
            let dir = scratch_package_with_foo("my-macros", manifest_tail);
            fs::write(dir.path().join("src/main.rs"), "fn main() {}\n").unwrap();
            let info = CrateInfo::new(dir.path()).unwrap();
            let mut cache = ParseCache::new();

            let root = info.module_file("my_macros", &mut cache).unwrap();

            assert!(root.ends_with("src/lib.rs"), "{manifest_tail:?}: {root:?}");
        }
    }

    /// Integration tests reach a non-`lib` library through its crate name, so
    /// the module list has to carry the library under that name.
    #[test]
    fn all_targets_with_tests_keeps_the_library_of_any_crate_type_first() {
        for manifest_tail in NON_LIB_KIND_MANIFESTS {
            let dir = scratch_package_with_foo("my-macros", manifest_tail);
            fs::create_dir_all(dir.path().join("tests")).unwrap();
            fs::write(dir.path().join("tests/it.rs"), "").unwrap();
            let info = CrateInfo::new(dir.path()).unwrap();

            let kinds: Vec<_> = info
                .all_targets(true)
                .into_iter()
                .map(|(target, _)| target)
                .collect();

            assert_eq!(
                kinds,
                [
                    TargetInfo::new(TargetKind::Lib, "my_macros"),
                    TargetInfo::new(TargetKind::Test, "it"),
                ],
                "{manifest_tail:?}"
            );
        }
    }

    /// Every module can write a path to these crates without an import. Source knows
    /// a dependency by its `rename` or its library's name, not by its package name.
    #[test]
    fn extern_crates_are_named_as_in_source() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("src")).unwrap();
        fs::write(dir.path().join("src/lib.rs"), "").unwrap();
        fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"pkg\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
             [lib]\nproc-macro = true\n\n\
             [dependencies]\n\
             two-words = { path = \"two\" }\n\
             alias = { path = \"renamed\", package = \"renamed\" }\n\
             other-lib = { path = \"other\" }\n\
             switched-off = { path = \"off\", optional = true }\n\n\
             [dev-dependencies]\nfor-tests = { path = \"dev\" }\n\n\
             [build-dependencies]\nfor-build = { path = \"build\" }\n",
        )
        .unwrap();
        for (folder, name, tail) in [
            ("two", "two-words", ""),
            ("renamed", "renamed", ""),
            ("other", "other-lib", "[lib]\nname = \"other_name\"\n"),
            ("off", "switched-off", ""),
            ("dev", "for-tests", ""),
            ("build", "for-build", ""),
        ] {
            let package = dir.path().join(folder);
            fs::create_dir_all(package.join("src")).unwrap();
            fs::write(package.join("src/lib.rs"), "").unwrap();
            fs::write(
                package.join("Cargo.toml"),
                format!(
                    "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n{tail}"
                ),
            )
            .unwrap();
        }

        let info = CrateInfo::new(dir.path()).unwrap();
        let names = info.extern_crates(&TargetInfo::new(TargetKind::Lib, "pkg"));

        for expected in [
            "std",
            "core",
            "proc_macro",
            "two_words",
            "alias",
            "other_name",
            "switched_off",
            "for_tests",
        ] {
            assert!(names.contains(expected), "{expected} missing in {names:?}");
        }
        for absent in ["renamed", "for_build", "alloc", "test", "two-words"] {
            assert!(!names.contains(absent), "{absent} present in {names:?}");
        }
    }

    #[test]
    fn edition_is_read_from_the_target() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("src")).unwrap();
        fs::write(dir.path().join("src/lib.rs"), "").unwrap();
        fs::write(dir.path().join("src/tool.rs"), "fn main() {}\n").unwrap();
        fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"pkg\"\nversion = \"0.1.0\"\nedition = \"2015\"\n\n\
             [[bin]]\nname = \"tool\"\npath = \"src/tool.rs\"\nedition = \"2021\"\n",
        )
        .unwrap();

        let info = CrateInfo::new(dir.path()).unwrap();
        assert!(info.is_edition_2015(&TargetInfo::new(TargetKind::Lib, "pkg")));
        assert!(!info.is_edition_2015(&TargetInfo::new(TargetKind::Bin, "tool")));
    }
}
