//! Resolution and tree collection logic for [`CrateInfo`].
//!
//! This module contains the heavy lifting of module discovery: resolving module
//! paths to files on disk, traversing the module tree recursively, and detecting
//! inline modules. All items are additional `impl CrateInfo` blocks — the type
//! itself is defined in the parent module.
//!
//! # Responsibilities
//!
//! - **Path resolution**: mapping `crate::foo::bar` paths to `.rs` files, handling
//!   both `foo.rs` (2018+ style) and `foo/mod.rs` (legacy style) layouts
//! - **Binary and test target support**: resolving paths rooted at binary and
//!   integration-test targets by their cargo target name (e.g., `bin@my-tool` →
//!   `src/bin/my-tool/main.rs`, `test@it` → `tests/it.rs`)
//! - **Inline module detection**: identifying when a module path resolves to an
//!   inline `mod { ... }` block rather than a separate file
//! - **Tree collection**: recursively or shallowly enumerating submodules, with
//!   optional inclusion of `#[cfg(test)]` modules

#[cfg(test)]
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::cache::ParseCache;

use cargo_metadata::Package;
use syn::Item;

use crate::constants::{BIN_ROOT_PREFIX, MODULE_FILE_NAME, TEST_ROOT_PREFIX};
use crate::module_path::{split_parent, target_root};
use crate::utils::has_cfg_test;
use tracing::{debug, info};

use super::{
    CrateInfo, CrateInfoError, ModuleInfo, ModuleVisibility, Result, TargetInfo, is_library_target,
};

impl From<&syn::Visibility> for ModuleVisibility {
    fn from(vis: &syn::Visibility) -> Self {
        match vis {
            syn::Visibility::Public(_) => Self::Public,
            syn::Visibility::Inherited => Self::Inherited,
            syn::Visibility::Restricted(r) => {
                if r.in_token.is_some() {
                    let path = r
                        .path
                        .segments
                        .iter()
                        .map(|s| s.ident.to_string())
                        .collect::<Vec<_>>()
                        .join("::");
                    Self::InPath(path)
                } else if r.path.is_ident("crate") {
                    Self::Crate
                } else if r.path.is_ident("super") {
                    Self::Super
                } else {
                    // `pub(self)` is semantically private; any other unrecognised
                    // restriction (e.g. a future syn variant) is also treated as
                    // private and logged so it does not go unnoticed.
                    let path = r
                        .path
                        .segments
                        .iter()
                        .map(|s| s.ident.to_string())
                        .collect::<Vec<_>>()
                        .join("::");
                    if path != "self" {
                        debug!(
                            restriction = %path,
                            "unrecognised pub(…) restriction; treating as private"
                        );
                    }
                    Self::Inherited
                }
            }
        }
    }
}

impl CrateInfo {
    /// Resolves a module path to a file path.
    ///
    /// This method handles both fully qualified paths (with crate name prefix)
    /// and relative module paths.
    ///
    /// # Arguments
    ///
    /// * `module_path` - A module path like `analysis::collect` or `crawk::analysis::collect`
    ///
    /// # Returns
    ///
    /// Returns `Ok(PathBuf)` if the module file is found.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - The module path is empty
    /// - The module cannot be found
    /// - The crate root cannot be determined
    pub(super) fn resolve_module(
        &self,
        module_path: &str,
        cache: &mut ParseCache,
    ) -> Result<PathBuf> {
        if let Some(memoized) = self.cached_module(module_path) {
            debug!("Resolved module '{module_path}' from memo");
            return Ok(memoized);
        }

        info!("Resolving module: '{module_path}'");
        let package = self.root_package().ok_or(CrateInfoError::PackageNotFound)?;

        let resolved = self.resolve_module_path_with_crate(package, module_path, cache)?;
        self.cache_module(module_path, &resolved);
        Ok(resolved)
    }

    /// Resolves a module path within a specific package.
    ///
    /// # Arguments
    ///
    /// * `package` - The package to search within
    /// * `module_path` - A module path like `analysis::collect`
    ///
    /// # Errors
    ///
    /// Returns an error if the module path is empty or the module cannot be found.
    fn resolve_module_path(
        &self,
        package: &Package,
        module_path: &str,
        cache: &mut ParseCache,
    ) -> Result<PathBuf> {
        if module_path.is_empty() {
            return Err(CrateInfoError::EmptyModulePath);
        }

        let parts: Vec<&str> = module_path.split("::").collect();

        let crate_root = Self::find_crate_root(package)
            .ok_or_else(|| CrateInfoError::NoCrateRoot(package.name.to_string()))?;

        let crate_root_dir = crate_root
            .parent()
            .ok_or_else(|| CrateInfoError::NoCrateRoot(package.name.to_string()))?;

        let resolved =
            Self::resolve_module_parts(crate_root_dir, &parts, Some(&crate_root), cache)?
                .ok_or_else(|| CrateInfoError::ModuleNotFound {
                    module_path: module_path.to_owned(),
                })?;
        Self::check_within_canonical_root(&resolved, &self.canonical_dir(crate_root_dir)?)?;
        Ok(resolved)
    }

    /// Resolves a fully qualified module path that may include the crate name.
    ///
    /// E.g., `crawk::analysis::collect` or just `analysis::collect`
    /// Also treats "lib" as an alias for the library root (same as crate name).
    /// Also matches binary and test targets by their root, `bin@<cargo target
    /// name>` and `test@<cargo target name>`.
    fn resolve_module_path_with_crate(
        &self,
        package: &Package,
        module_path: &str,
        cache: &mut ParseCache,
    ) -> Result<PathBuf> {
        if module_path.is_empty() {
            return Err(CrateInfoError::EmptyModulePath);
        }

        let parts: Vec<&str> = module_path.split("::").collect();

        // Check if the first part is the crate name, the package name or "lib" alias
        let is_lib_root = self.is_lib_root_alias(parts[0]);

        if is_lib_root {
            // Skip the crate name/alias and resolve the rest
            let result = if parts.len() > 1 {
                let remaining_path = parts[1..].join("::");
                self.resolve_module_path(package, &remaining_path, cache)
            } else {
                // Just the crate name/alias, return the crate root (library)
                Self::find_crate_root(package)
                    .ok_or_else(|| CrateInfoError::NoCrateRoot(package.name.to_string()))
            };
            info!("Resolved '{module_path}' via library root");
            return result;
        }

        // A binary's or test's root addresses that target and nothing else: an
        // unknown one must not fall through to a lookup from the library.
        if let Some(root) = target_root(module_path) {
            let root_file = Self::find_target_by_root(package, root).ok_or_else(|| {
                CrateInfoError::ModuleNotFound {
                    module_path: module_path.to_owned(),
                }
            })?;
            let result = if parts.len() > 1 {
                let remaining = parts[1..].join("::");
                self.resolve_module_path_from_target(package, &root_file, &remaining, cache)
            } else {
                Ok(root_file)
            };
            info!("Resolved '{module_path}' via target root '{root}'");
            return result;
        }

        // Otherwise, resolve as-is
        self.resolve_module_path(package, module_path, cache)
    }

    /// Finds the crate root file: the `src_path` of the first target that
    /// matches, in this preference order:
    ///
    /// 1. The library target, whatever its crate type (see [`is_library_target`])
    /// 2. A binary target
    /// 3. The first target of any kind
    fn find_crate_root(package: &Package) -> Option<PathBuf> {
        // Prefer the library
        for target in &package.targets {
            if is_library_target(target) {
                return Some(target.src_path.as_std_path().to_path_buf());
            }
        }
        // Then a binary
        for target in &package.targets {
            if target.is_bin() {
                return Some(target.src_path.as_std_path().to_path_buf());
            }
        }
        // Fallback to first target
        package
            .targets
            .first()
            .map(|t| t.src_path.as_std_path().to_path_buf())
    }

    /// Finds the entry point of the binary or integration test whose root is
    /// `segment`: `bin@<name>` or `test@<name>`.
    ///
    /// Cargo keeps target names unique per kind within a package, so at most
    /// one matches.
    pub(super) fn find_target_by_root(package: &Package, segment: &str) -> Option<PathBuf> {
        package
            .targets
            .iter()
            .find(|t| {
                let prefix = if t.is_bin() {
                    BIN_ROOT_PREFIX
                } else if t.is_test() {
                    TEST_ROOT_PREFIX
                } else {
                    return false;
                };
                segment.strip_prefix(prefix) == Some(t.name.as_str())
            })
            .map(|t| t.src_path.as_std_path().to_path_buf())
    }

    /// Resolves a module path relative to the binary or test with entry point
    /// `root_file`.
    ///
    /// Similar to `resolve_module_path`, but uses the specified target as the root.
    fn resolve_module_path_from_target(
        &self,
        package: &Package,
        root_file: &Path,
        module_path: &str,
        cache: &mut ParseCache,
    ) -> Result<PathBuf> {
        if module_path.is_empty() {
            return Err(CrateInfoError::EmptyModulePath);
        }

        let parts: Vec<&str> = module_path.split("::").collect();

        let root_dir = root_file
            .parent()
            .ok_or_else(|| CrateInfoError::NoCrateRoot(package.name.to_string()))?;

        let resolved = Self::resolve_module_parts(root_dir, &parts, Some(root_file), cache)?
            .ok_or_else(|| CrateInfoError::ModuleNotFound {
                module_path: module_path.to_owned(),
            })?;
        Self::check_within_canonical_root(&resolved, &self.canonical_dir(root_dir)?)?;
        Ok(resolved)
    }

    /// Validates a single module path segment against path traversal and illegal characters.
    ///
    /// A valid segment is a non-empty Rust identifier with no path separators or
    /// parent-directory references.
    ///
    /// # Errors
    ///
    /// Returns [`CrateInfoError::InvalidModuleSegment`] if the segment is empty, equals `..`,
    /// contains `/` or `\`, or is an absolute path.
    fn validate_segment(part: &str) -> Result<()> {
        if part.is_empty()
            || part == ".."
            || part.contains('/')
            || part.contains('\\')
            || Path::new(part).is_absolute()
        {
            return Err(CrateInfoError::InvalidModuleSegment {
                segment: part.to_owned(),
            });
        }
        Ok(())
    }

    /// Verifies that `path` is contained within the already-canonicalized `canonical_root`.
    ///
    /// Canonicalizes `path` to resolve symlinks before comparison, acting as a
    /// safety net against traversal that bypasses segment validation. The root
    /// is canonicalized by the caller through
    /// [`canonical_dir`](CrateInfo::canonical_dir), which memoizes it — the same
    /// target root is checked once per resolved module.
    ///
    /// # Errors
    ///
    /// Returns [`CrateInfoError::PathTraversal`] if the resolved path escapes the root,
    /// or [`CrateInfoError::Canonicalize`] if canonicalization fails.
    fn check_within_canonical_root(path: &Path, canonical_root: &Path) -> Result<()> {
        let canonical_path =
            path.canonicalize()
                .map_err(|source| CrateInfoError::Canonicalize {
                    path: path.to_path_buf(),
                    source,
                })?;
        if canonical_path.starts_with(canonical_root) {
            Ok(())
        } else {
            Err(CrateInfoError::PathTraversal)
        }
    }

    /// Resolves module parts to a file path.
    ///
    /// Checks both `module.rs` (Rust 2018+ style) and `module/mod.rs` (older style) conventions.
    /// If a file-based module is not found, also searches for inline module declarations in the parent file.
    /// When `root_file` is provided, inline modules in that file are checked when the first part
    /// has no corresponding file on disk.
    fn resolve_module_parts(
        base_dir: &Path,
        parts: &[&str],
        root_file: Option<&Path>,
        cache: &mut ParseCache,
    ) -> Result<Option<PathBuf>> {
        if parts.is_empty() {
            return Ok(None);
        }

        let mut current_dir = base_dir.to_path_buf();
        let mut current_file: Option<PathBuf> = root_file.map(Path::to_path_buf);

        // Navigate through all parts
        for (idx, &part) in parts.iter().enumerate() {
            Self::validate_segment(part)?;
            let is_last = idx == parts.len() - 1;

            let part_dir = current_dir.join(part);

            // Check for `part.rs` (Rust 2018+ style). The file we are in is never
            // the probe's answer: `src/bin/tool.rs` probing `tool` finds itself,
            // and a `mod tool` there can only be inline.
            let file_path = current_dir.join(format!("{part}.rs"));
            if file_path.exists() && current_file.as_ref() != Some(&file_path) {
                debug!("'{part}' found as {}", file_path.display());
                if is_last {
                    return Ok(Some(file_path));
                }
                // For non-last parts, remember this file and try to navigate into companion directory
                if part_dir.is_dir() {
                    debug!("'{part}' has companion dir, descending");
                    current_file = Some(file_path);
                    current_dir = part_dir;
                    continue;
                }
                // No companion directory, but we have a file - check for inline module
                debug!(
                    "'{part}' no companion dir, checking inline in {}",
                    file_path.display()
                );
                return Self::check_inline_module(&part_dir, &file_path, &parts[idx + 1..], cache);
            }

            // Check for `part/mod.rs` (older style)
            let mod_path = part_dir.join(MODULE_FILE_NAME);
            if mod_path.exists() {
                debug!("'{part}' found as {}", mod_path.display());
                if is_last {
                    return Ok(Some(mod_path));
                }
                // Navigate into this module's directory
                current_file = Some(mod_path);
                current_dir = part_dir;
                continue;
            }

            // Module not found as a file - check if it's an inline module in the parent file
            if let Some(parent_file) = &current_file {
                debug!(
                    "'{part}' not on disk, checking inline in {}",
                    parent_file.display()
                );
                return Self::check_inline_module(&current_dir, parent_file, &parts[idx..], cache);
            }

            debug!("'{part}' not found, no parent file to check inline");
            return Ok(None);
        }

        Ok(None)
    }

    /// Checks if a sequence of module names exists as inline modules in the given file.
    ///
    /// `current_dir` is the directory that would hold the *first* `module_parts`
    /// segment's file if it turns out to be file-based rather than inline (i.e. the
    /// companion directory for `file_path`) — needed so a file-based `mod` declared
    /// inside an inline module resolves against the right on-disk directory instead
    /// of being treated as unresolvable.
    fn check_inline_module(
        current_dir: &Path,
        file_path: &Path,
        module_parts: &[&str],
        cache: &mut ParseCache,
    ) -> Result<Option<PathBuf>> {
        if module_parts.is_empty() {
            return Ok(Some(file_path.to_path_buf()));
        }

        let syntax = Self::parse_cached(file_path, cache)?;
        Self::find_nested_inline_module(current_dir, &syntax.items, module_parts, file_path, cache)
    }

    /// Recursively checks for nested inline modules within a list of items.
    ///
    /// Falls back to on-disk resolution (via [`resolve_module_parts`](Self::resolve_module_parts))
    /// as soon as a `module_parts` segment matches a file-based `mod name;` (no body) rather
    /// than an inline one, using `current_dir` extended by the inline ancestors already crossed.
    fn find_nested_inline_module(
        current_dir: &Path,
        items: &[Item],
        module_parts: &[&str],
        file_path: &Path,
        cache: &mut ParseCache,
    ) -> Result<Option<PathBuf>> {
        if module_parts.is_empty() {
            return Ok(Some(file_path.to_path_buf()));
        }

        let target_name = module_parts[0];
        for item in items {
            let Item::Mod(item_mod) = item else { continue };
            if item_mod.ident != target_name {
                continue;
            }

            return match &item_mod.content {
                Some(_) if module_parts.len() == 1 => Ok(Some(file_path.to_path_buf())),
                Some((_, nested_items)) => Self::find_nested_inline_module(
                    &current_dir.join(target_name),
                    nested_items,
                    &module_parts[1..],
                    file_path,
                    cache,
                ),
                None => Self::resolve_module_parts(current_dir, module_parts, None, cache),
            };
        }

        Ok(None)
    }

    /// Collects only the current module (non-recursive, no submodules).
    ///
    /// When `include_tests` is `true`, also includes the direct test module
    /// (marked with `#[cfg(test)]`) if one exists directly under the given module.
    ///
    /// `inline_scope` must locate the current module's own body within
    /// `file_path` (empty for file-based modules, whose top-level items
    /// already are the module's body). Without it, an inline module scans its
    /// *file's* top-level items rather than its own — so a query for an inline
    /// `#[cfg(test)] mod tests` would rediscover itself as `tests::tests`.
    /// `base_dir` is the directory the submodules of `file_path` live in, as for
    /// [`collect_submodules_with_base_dir`](Self::collect_submodules_with_base_dir).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn collect_submodules_shallow(
        file_path: &Path,
        base_dir: &Path,
        current_module_path: &str,
        current_visibility: ModuleVisibility,
        inline_scope: &[String],
        include_tests: bool,
        target: &TargetInfo,
        cache: &mut ParseCache,
    ) -> Result<Vec<ModuleInfo>> {
        let mut result = Vec::new();

        // Add only the current module itself
        result.push(ModuleInfo::new(
            current_module_path.to_owned(),
            file_path.to_path_buf(),
            current_visibility,
            target.clone(),
        ));

        if include_tests {
            // Read and parse the file to find a direct test module
            let syntax = Self::parse_cached(file_path, cache)?;
            let items_to_process = Self::get_inline_module_items(&syntax.items, inline_scope)?;

            for item in items_to_process {
                if let Item::Mod(item_mod) = item
                    && has_cfg_test(&item_mod.attrs)
                {
                    let mod_name = item_mod.ident.to_string();
                    let submodule_path = if current_module_path.is_empty() {
                        mod_name.clone()
                    } else {
                        format!("{current_module_path}::{mod_name}")
                    };
                    let submodule_visibility = ModuleVisibility::from(&item_mod.vis);

                    if item_mod.content.is_some() {
                        // Inline test module — its body lives in this file.
                        result.push(ModuleInfo::new(
                            submodule_path,
                            file_path.to_path_buf(),
                            submodule_visibility,
                            target.clone(),
                        ));
                    } else if let Some(sub_mod_file) = Self::resolve_child_file(
                        // External `#[cfg(test)] mod tests;` — resolve to its own
                        // file, extending the base dir by the inline ancestors so
                        // a test module declared inside an inline module resolves
                        // where rustc actually looks for it.
                        &inline_scope
                            .iter()
                            .fold(base_dir.to_path_buf(), |dir, segment| dir.join(segment)),
                        &mod_name,
                        file_path,
                        cache,
                    )? {
                        result.push(ModuleInfo::new(
                            submodule_path,
                            sub_mod_file,
                            submodule_visibility,
                            target.clone(),
                        ));
                    } else {
                        debug!("Skipping unresolved external test module: '{submodule_path}'");
                    }
                }
            }
        }

        Ok(result)
    }

    #[allow(clippy::doc_link_with_quotes)]
    /// Recursively collects all submodules from a file.
    ///
    /// The `inline_scope` parameter specifies which inline modules to descend into
    /// within the file. For file-based modules, this should be empty. For inline
    /// modules, it contains the path segments to navigate (e.g., ["tests"] for
    /// an inline module `mod tests` in the file).
    pub(super) fn collect_submodules_recursive(
        file_path: &Path,
        current_module_path: &str,
        current_visibility: ModuleVisibility,
        inline_scope: &[String],
        include_tests: bool,
        target: &TargetInfo,
        cache: &mut ParseCache,
    ) -> Result<Vec<ModuleInfo>> {
        let base_dir = Self::get_module_base_dir(file_path);
        Self::collect_submodules_with_base_dir(
            file_path,
            &base_dir,
            current_module_path,
            current_visibility,
            inline_scope,
            include_tests,
            target,
            cache,
        )
    }

    /// Gets the base directory for resolving the submodules of a module file.
    ///
    /// For `module.rs` files, submodules are in a `module/` directory.
    /// For `mod.rs` files, submodules are in the same directory. So are those of
    /// a target root, whatever it is called ([`root_base_dir`](Self::root_base_dir)),
    /// but only the caller knows a file is one: by its name, a `lib.rs` or
    /// `main.rs` below a root is a module file like any other.
    pub(super) fn get_module_base_dir(file_path: &Path) -> PathBuf {
        let parent = file_path.parent().unwrap_or_else(|| Path::new(""));

        if file_path.file_name().and_then(|n| n.to_str()) == Some(MODULE_FILE_NAME) {
            // Submodules are in the same directory
            parent.to_path_buf()
        } else {
            // For `module.rs`, submodules are in `module/` directory
            let stem = file_path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            parent.join(stem)
        }
    }

    /// Gets the base directory for resolving the submodules of a target root:
    /// the root file's own, whatever the file is called (`src/lib.rs`,
    /// `src/bin/tool.rs`, a `[lib] path` such as `src/root.rs`).
    pub(super) fn root_base_dir(file_path: &Path) -> PathBuf {
        file_path
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_path_buf()
    }

    /// Resolves the file of the file-based `mod name;` written in
    /// `declaring_file`, looked for in `dir`.
    ///
    /// A declaration naming its own file resolves to nothing: `mod lib;` in a
    /// root `lib.rs`, which rustc rejects as a circular module, would otherwise
    /// be walked into forever.
    fn resolve_child_file(
        dir: &Path,
        name: &str,
        declaring_file: &Path,
        cache: &mut ParseCache,
    ) -> Result<Option<PathBuf>> {
        let found = Self::resolve_module_parts(dir, &[name], None, cache)?;
        Ok(found.filter(|file| {
            let own = file == declaring_file;
            if own {
                debug!(
                    "Skipping mod '{name}': resolves to the file it is declared in, {}",
                    file.display()
                );
            }
            !own
        }))
    }

    /// Collects the module tree for a crate root file (e.g., `tests/integration.rs`).
    ///
    /// Unlike [`collect_submodules_recursive`](Self::collect_submodules_recursive),
    /// this uses the file's parent directory as base for resolving `mod` declarations.
    /// This is correct for crate roots where `mod helpers;` in `tests/integration.rs`
    /// resolves to `tests/helpers.rs`, not `tests/integration/helpers.rs`.
    pub(super) fn collect_submodules_recursive_crate_root(
        file_path: &Path,
        include_tests: bool,
        target: &TargetInfo,
        cache: &mut ParseCache,
    ) -> Result<Vec<ModuleInfo>> {
        Self::collect_submodules_with_base_dir(
            file_path,
            &Self::root_base_dir(file_path),
            "",
            ModuleVisibility::Public,
            &[],
            include_tests,
            target,
            cache,
        )
    }

    /// Shared implementation for recursive submodule collection.
    ///
    /// Both [`collect_submodules_recursive`](Self::collect_submodules_recursive) and
    /// [`collect_submodules_recursive_crate_root`](Self::collect_submodules_recursive_crate_root)
    /// delegate here, as does [`CrateInfo::get_module_tree`], which knows whether
    /// `file_path` is a target root. The only difference is how `base_dir`, the
    /// directory the submodules of `file_path` live in, is computed:
    /// - Regular modules use [`get_module_base_dir`](Self::get_module_base_dir)
    /// - Crate roots use [`root_base_dir`](Self::root_base_dir)
    ///
    /// Below an inline module (`inline_scope`), a file-based submodule is looked
    /// for under the inline modules' names: `mod deep;` in an inline `outer` is
    /// `<base_dir>/outer/deep.rs`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn collect_submodules_with_base_dir(
        file_path: &Path,
        base_dir: &Path,
        current_module_path: &str,
        current_visibility: ModuleVisibility,
        inline_scope: &[String],
        include_tests: bool,
        target: &TargetInfo,
        cache: &mut ParseCache,
    ) -> Result<Vec<ModuleInfo>> {
        let mut result = Vec::new();

        // Add the current module to results
        result.push(ModuleInfo::new(
            current_module_path.to_owned(),
            file_path.to_path_buf(),
            current_visibility,
            target.clone(),
        ));

        // Read and parse the file
        let syntax = Self::parse_cached(file_path, cache)?;

        // Determine which items to iterate over based on inline scope
        let items_to_process = if inline_scope.is_empty() {
            // File-based module - process all top-level items
            &syntax.items
        } else {
            // Inline module - navigate to the inline module and process its items
            Self::get_inline_module_items(&syntax.items, inline_scope)?
        };
        // Where the submodules of the current module live.
        let children_dir = inline_scope
            .iter()
            .fold(base_dir.to_path_buf(), |dir, segment| dir.join(segment));

        // Extract module declarations
        for item in items_to_process {
            if let Item::Mod(item_mod) = item {
                let mod_name = item_mod.ident.to_string();

                // Check if this is a test module
                let is_test_module = has_cfg_test(&item_mod.attrs);

                // Skip test modules if not including them
                if is_test_module && !include_tests {
                    debug!("Skipping test module: '{mod_name}'");
                    continue;
                }

                // Build the full module path for this submodule
                let submodule_path = if current_module_path.is_empty() {
                    mod_name.clone()
                } else {
                    format!("{current_module_path}::{mod_name}")
                };

                // Check if this is an inline module (has content) or external (file-based)
                let submodule_visibility = ModuleVisibility::from(&item_mod.vis);
                if let Some((_, items)) = &item_mod.content {
                    // Inline module - add it with current file path and recursively process its items
                    info!("Found submodule: '{submodule_path}' (inline)");
                    result.push(ModuleInfo::new(
                        submodule_path.clone(),
                        file_path.to_path_buf(),
                        submodule_visibility,
                        target.clone(),
                    ));
                    result.extend(Self::collect_inline_submodules(
                        items,
                        &submodule_path,
                        file_path,
                        &children_dir,
                        std::slice::from_ref(&mod_name),
                        include_tests,
                        target,
                        cache,
                    )?);
                } else {
                    // External module - find and parse its file
                    if let Some(sub_mod_file) =
                        Self::resolve_child_file(&children_dir, &mod_name, file_path, cache)?
                    {
                        info!(
                            "Found submodule: '{submodule_path}' \u{2192} {}",
                            sub_mod_file.display()
                        );
                        // External modules are file-based, so inline_scope is empty
                        result.extend(Self::collect_submodules_recursive(
                            &sub_mod_file,
                            &submodule_path,
                            submodule_visibility,
                            &[], // Empty inline scope for file-based modules
                            include_tests,
                            target,
                            cache,
                        )?);
                    } else {
                        debug!("Skipping unresolved external module: '{submodule_path}'");
                    }
                }
            }
        }

        Ok(result)
    }

    /// Collects submodules from inline module items.
    ///
    /// `inline_path` accumulates the inline-module name segments crossed since
    /// the containing file, so a file-based `mod` declared inside an inline
    /// module resolves against `base_dir/<inline_path...>/`, matching where
    /// rustc actually looks for it — not `base_dir` itself.
    #[allow(clippy::too_many_arguments)]
    fn collect_inline_submodules(
        items: &[Item],
        current_module_path: &str,
        containing_file: &Path,
        base_dir: &Path,
        inline_path: &[String],
        include_tests: bool,
        target: &TargetInfo,
        cache: &mut ParseCache,
    ) -> Result<Vec<ModuleInfo>> {
        let mut result = Vec::new();

        for item in items {
            if let Item::Mod(item_mod) = item {
                let mod_name = item_mod.ident.to_string();

                // Check if this is a test module
                let is_test_module = has_cfg_test(&item_mod.attrs);

                // Skip test modules if not including them
                if is_test_module && !include_tests {
                    continue;
                }

                let submodule_path = format!("{current_module_path}::{mod_name}");
                let submodule_visibility = ModuleVisibility::from(&item_mod.vis);

                if let Some((_, nested_items)) = &item_mod.content {
                    // Inline module - record with containing file and recurse into items
                    result.push(ModuleInfo::new(
                        submodule_path.clone(),
                        containing_file.to_path_buf(),
                        submodule_visibility,
                        target.clone(),
                    ));
                    let mut nested_inline_path = inline_path.to_vec();
                    nested_inline_path.push(mod_name.clone());
                    result.extend(Self::collect_inline_submodules(
                        nested_items,
                        &submodule_path,
                        containing_file,
                        base_dir,
                        &nested_inline_path,
                        include_tests,
                        target,
                        cache,
                    )?);
                } else {
                    // File-based module declared inside an inline module: resolve
                    // against base_dir extended by the inline ancestors' names.
                    let inline_base_dir = inline_path
                        .iter()
                        .fold(base_dir.to_path_buf(), |dir, segment| dir.join(segment));
                    if let Some(sub_mod_file) = Self::resolve_child_file(
                        &inline_base_dir,
                        &mod_name,
                        containing_file,
                        cache,
                    )? {
                        // File-based modules have empty inline scope
                        result.extend(Self::collect_submodules_recursive(
                            &sub_mod_file,
                            &submodule_path,
                            submodule_visibility,
                            &[], // Empty inline scope for file-based modules
                            include_tests,
                            target,
                            cache,
                        )?);
                    } else {
                        debug!(
                            "Skipping unresolved module '{mod_name}' inside inline '{current_module_path}'"
                        );
                    }
                }
            }
        }

        Ok(result)
    }

    /// Computes the visibility of the root module passed to [`CrateInfo::get_module_tree`].
    ///
    /// For the crate root (empty path) this is always [`ModuleVisibility::Public`].
    /// For inline modules the visibility comes from the `mod` declaration inside the file.
    /// For file-based modules the visibility comes from the `mod` declaration in the parent file.
    pub(super) fn compute_root_visibility(
        &self,
        normalized_path: &str,
        file_path: &Path,
        inline_scope: &[String],
        cache: &mut ParseCache,
    ) -> Result<ModuleVisibility> {
        if normalized_path.is_empty() {
            return Ok(ModuleVisibility::Public);
        }

        if !inline_scope.is_empty() {
            // Inline module: navigate the scope within the file to find the `mod` declaration.
            let syntax = Self::parse_cached(file_path, cache)?;
            return Ok(Self::find_visibility_in_scope(&syntax.items, inline_scope));
        }

        // File-based module: locate the `mod name;` in the parent file.
        let (parent_path, module_name) = split_parent(normalized_path);

        let parent_file = if parent_path.is_empty() {
            // Top-level module — parent is the crate root.
            let package = self.root_package().ok_or(CrateInfoError::PackageNotFound)?;
            Self::find_crate_root(package)
                .ok_or_else(|| CrateInfoError::NoCrateRoot(self.root_package_name().to_owned()))?
        } else {
            self.resolve_module(parent_path, cache)?
        };

        let parent_syntax = Self::parse_cached(&parent_file, cache)?;
        Ok(Self::find_mod_visibility_in_items(
            &parent_syntax.items,
            module_name,
        ))
    }

    /// Walks nested inline modules following `scope` and returns the visibility of the last one.
    fn find_visibility_in_scope(items: &[Item], scope: &[String]) -> ModuleVisibility {
        let Some(target) = scope.first() else {
            return ModuleVisibility::Inherited;
        };
        for item in items {
            if let Item::Mod(item_mod) = item
                && item_mod.ident == target.as_str()
            {
                if scope.len() == 1 {
                    return ModuleVisibility::from(&item_mod.vis);
                }
                if let Some((_, nested)) = &item_mod.content {
                    return Self::find_visibility_in_scope(nested, &scope[1..]);
                }
            }
        }
        ModuleVisibility::Inherited
    }

    /// Searches `items` for a `mod name;` or `mod name { }` declaration and returns its visibility.
    fn find_mod_visibility_in_items(items: &[Item], module_name: &str) -> ModuleVisibility {
        for item in items {
            if let Item::Mod(item_mod) = item
                && item_mod.ident == module_name
            {
                return ModuleVisibility::from(&item_mod.vis);
            }
        }
        ModuleVisibility::Inherited
    }

    #[allow(clippy::doc_link_with_quotes)]
    /// Splits a module path into its file-backed root and the inline scope below it.
    ///
    /// Returns `(file_root, inline_scope)`, where `file_root` is the prefix of
    /// `module_path` that `file_path` backs on disk and `inline_scope` are the
    /// remaining segments — the `mod` names to descend through inside the file.
    /// A file-based module yields an empty scope; `"foo::bar::tests"` where both
    /// `bar` and `tests` are inline in `foo.rs` yields `("foo", ["bar", "tests"])`.
    ///
    /// Prefixes are peeled **shortest-first**, which matters for doubly-nested
    /// inline modules: an inline module resolves to its *containing* file, so for
    /// `foo::bar::baz` with `bar` and `baz` both inline in `foo.rs` the prefix
    /// `foo::bar` also resolves to `foo.rs`. Longest-first would stop there and
    /// report only `["baz"]`, and the descent would look for a non-existent
    /// top-level `mod baz`. Shortest-first stops at `foo` and correctly reports
    /// `["bar", "baz"]`.
    ///
    /// A root alias or a binary's or test's root leading `module_path`
    /// (`lib::foo::bar`, `bin@tool::cli`, `test@it::support`) is the target,
    /// never part of the scope: led by one, a library module named like an
    /// alias keeps its name (`lib::my_crate::inner`).
    pub(crate) fn split_inline_scope(
        &self,
        module_path: &str,
        file_path: &Path,
        cache: &mut ParseCache,
    ) -> (String, Vec<String>) {
        if module_path.is_empty() {
            return (String::new(), vec![]);
        }

        let segments: Vec<&str> = module_path.split("::").collect();
        let owned = |parts: &[&str]| parts.iter().map(ToString::to_string).collect();
        // A root leading the path is the target, never a module of the file.
        let first = usize::from(self.is_root_segment(segments[0]));

        // A target's own entry-point file (library root, binary root, or
        // integration-test root) cannot be peeled through module resolution: a
        // prefix that is itself inline in the file would match and truncate the
        // scope. The file's own declarations decide instead. The longest tail of
        // the path that is inline in the file is the scope: the whole path when
        // the file is the root, less when another target declares the file as a
        // module (`src/bin/helper.rs` as `mod helper;` of `src/bin/tool.rs`, whose
        // `helper::deep` is inline below `helper`). A root leading the path is
        // never inline: `lib::foo` is the top-level `foo`, even beside an inline
        // `mod lib { mod foo {} }`.
        if self.is_target_entry_point(file_path) {
            let Ok(syntax) = Self::parse_cached(file_path, cache) else {
                // The parse error surfaces when the file is analysed.
                return (segments[..first].join("::"), owned(&segments[first..]));
            };
            for len in first..segments.len() {
                let scope: Vec<String> = owned(&segments[len..]);
                if Self::get_inline_module_items(&syntax.items, &scope).is_ok() {
                    return (segments[..len].join("::"), scope);
                }
            }
            // Nothing inline: the path names the file itself.
            return (module_path.to_owned(), vec![]);
        }

        // The root alone backs an entry point, never this file.
        for len in (first + 1)..segments.len() {
            let prefix = segments[..len].join("::");

            if let Ok(resolved) = self.resolve_module_path_to_file(&prefix, cache)
                && resolved == *file_path
            {
                return (prefix, owned(&segments[len..]));
            }
        }

        // No shorter prefix maps to this file — the module is file-based.
        (module_path.to_owned(), vec![])
    }

    /// Reads and parses a Rust source file, returning a cached `Rc<syn::File>`.
    ///
    /// The read is size-guarded by [`MAX_FILE_BYTES`](crate::cache::MAX_FILE_BYTES),
    /// so oversized files are rejected here, on the discovery path — which runs
    /// first and populates the shared [`ParseCache`] before the analyzer ever
    /// sees a cache miss.
    fn parse_cached(path: &Path, cache: &mut ParseCache) -> Result<Rc<syn::File>> {
        Ok(cache.get_or_read(path)?)
    }

    #[allow(clippy::doc_link_with_quotes)]
    /// Navigates through nested inline modules and returns the items at the target scope.
    ///
    /// Given a list of items and an inline scope (e.g., ["tests", "submod"]), this function
    /// navigates through the nested inline module declarations and returns the items
    /// inside the target module.
    ///
    /// Returns the top-level items if inline_scope is empty.
    fn get_inline_module_items<'a>(
        items: &'a [Item],
        inline_scope: &[String],
    ) -> Result<&'a [Item]> {
        if inline_scope.is_empty() {
            return Ok(items);
        }

        let module_name = &inline_scope[0];

        for item in items {
            if let Item::Mod(item_mod) = item
                && item_mod.ident == module_name
                && let Some((_, nested_items)) = &item_mod.content
            {
                // Found the inline module, recurse if there are more segments
                if inline_scope.len() > 1 {
                    return Self::get_inline_module_items(nested_items, &inline_scope[1..]);
                }

                return Ok(nested_items);
            }
        }

        // Module not found in inline scope
        Err(CrateInfoError::ModuleNotFound {
            module_path: inline_scope.join("::"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use test_case::test_case;

    fn items_from(code: &str) -> Vec<Item> {
        syn::parse_file(code).unwrap().items
    }

    #[test]
    fn base_dir_mod_rs_returns_parent() {
        assert_eq!(
            CrateInfo::get_module_base_dir(Path::new("/src/foo/mod.rs")),
            Path::new("/src/foo")
        );
    }

    /// Only a target root owns its directory whatever it is called, and the
    /// root is the caller's to know: by name, a `lib.rs` or `main.rs` is a
    /// module file like any other, its children under `<stem>/`.
    #[test_case("/src/a/lib.rs", "/src/a/lib"; "lib.rs")]
    #[test_case("/src/a/main.rs", "/src/a/main"; "main.rs")]
    fn base_dir_lib_or_main_rs_returns_stem_subdir(file: &str, expected: &str) {
        assert_eq!(
            CrateInfo::get_module_base_dir(Path::new(file)),
            Path::new(expected)
        );
    }

    #[test]
    fn base_dir_named_file_returns_stem_subdir() {
        assert_eq!(
            CrateInfo::get_module_base_dir(Path::new("/src/parser.rs")),
            Path::new("/src/parser")
        );
    }

    // ── Tree walk: where a `mod x;` file is looked for ───────────────────────

    /// Writes `files`, each a path relative to `dir` and its contents.
    fn write_files(dir: &Path, files: &[(&str, &str)]) {
        for (path, contents) in files {
            let path = dir.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
    }

    /// `<module> -> <file relative to dir>` for each of `modules`, the root
    /// shown as `<root>`.
    fn module_files(dir: &Path, modules: &[ModuleInfo]) -> Vec<String> {
        modules
            .iter()
            .map(|m| {
                let module = if m.path().is_empty() {
                    "<root>"
                } else {
                    m.path()
                };
                let file = m.source().strip_prefix(dir).unwrap().display();
                format!("{module} -> {file}")
            })
            .collect()
    }

    fn scratch_lib_target() -> TargetInfo {
        TargetInfo::new(crate::discover::TargetKind::Lib, "pkg")
    }

    /// The modules found walking down from `module_path`, the file-based
    /// module `file` (relative to `dir`).
    fn walk_from(dir: &Path, file: &str, module_path: &str) -> Vec<String> {
        let mut cache = ParseCache::new();
        let modules = CrateInfo::collect_submodules_recursive(
            &dir.join(file),
            module_path,
            ModuleVisibility::Public,
            &[],
            false,
            &scratch_lib_target(),
            &mut cache,
        )
        .unwrap();
        module_files(dir, &modules)
    }

    /// A `lib.rs` below a root is a module file: its children live in `lib/`.
    /// The `x.rs` beside it is a decoy the walk used to take.
    #[test]
    fn walk_reads_the_children_of_a_nested_lib_rs_from_its_own_dir() {
        let dir = tempfile::tempdir().unwrap();
        write_files(
            dir.path(),
            &[
                ("a.rs", "pub mod lib;\n"),
                ("a/lib.rs", "pub mod x;\n"),
                ("a/lib/x.rs", ""),
                ("a/x.rs", ""),
            ],
        );
        assert_eq!(
            walk_from(dir.path(), "a.rs", "a"),
            ["a -> a.rs", "a::lib -> a/lib.rs", "a::lib::x -> a/lib/x.rs"]
        );
    }

    /// A `main.rs` below a root is a module file too. Read as a root, its
    /// `mod main;` named the file itself and the walk recursed until the stack
    /// overflowed, on a crate rustc compiles.
    #[test]
    fn walk_reads_the_children_of_a_nested_main_rs_from_its_own_dir() {
        let dir = tempfile::tempdir().unwrap();
        write_files(
            dir.path(),
            &[
                ("a.rs", "pub mod main;\n"),
                ("a/main.rs", "pub mod main;\n"),
                ("a/main/main.rs", ""),
            ],
        );
        assert_eq!(
            walk_from(dir.path(), "a.rs", "a"),
            [
                "a -> a.rs",
                "a::main -> a/main.rs",
                "a::main::main -> a/main/main.rs"
            ]
        );
    }

    /// `mod lib;` in a root `lib.rs` names the root itself, which rustc rejects
    /// as a circular module. The walk skips the declaration instead of
    /// descending into the root forever.
    #[test_case("lib.rs", "lib"; "library root")]
    #[test_case("main.rs", "main"; "binary root")]
    fn walk_skips_a_root_declaring_its_own_file(root: &str, name: &str) {
        let dir = tempfile::tempdir().unwrap();
        let source = format!("pub mod foo;\npub mod {name};\n");
        write_files(dir.path(), &[(root, &source), ("foo.rs", "")]);

        let mut cache = ParseCache::new();
        let modules = CrateInfo::collect_submodules_recursive_crate_root(
            &dir.path().join(root),
            false,
            &scratch_lib_target(),
            &mut cache,
        )
        .unwrap();

        assert_eq!(
            module_files(dir.path(), &modules),
            [format!("<root> -> {root}"), "foo -> foo.rs".to_owned()]
        );
    }

    #[test]
    fn find_nested_inline_module_empty_parts_returns_file() {
        let items = items_from("pub fn foo() {}");
        let path = Path::new("/fake/file.rs");
        let mut cache = ParseCache::new();
        assert_eq!(
            CrateInfo::find_nested_inline_module(Path::new("/fake"), &items, &[], path, &mut cache)
                .unwrap(),
            Some(path.to_path_buf())
        );
    }

    #[test]
    fn find_nested_inline_module_finds_existing_module() {
        let items = items_from("pub mod foo { pub fn inner() {} }");
        let path = Path::new("/fake/file.rs");
        let mut cache = ParseCache::new();
        assert_eq!(
            CrateInfo::find_nested_inline_module(
                Path::new("/fake"),
                &items,
                &["foo"],
                path,
                &mut cache
            )
            .unwrap(),
            Some(path.to_path_buf())
        );
    }

    #[test]
    fn find_nested_inline_module_returns_none_for_missing() {
        let items = items_from("pub fn foo() {}");
        let mut cache = ParseCache::new();
        assert!(
            CrateInfo::find_nested_inline_module(
                Path::new("/f"),
                &items,
                &["missing"],
                Path::new("/f.rs"),
                &mut cache
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn find_nested_inline_module_finds_nested() {
        let items = items_from("pub mod outer { pub mod inner { pub fn f() {} } }");
        let path = Path::new("/fake/file.rs");
        let mut cache = ParseCache::new();
        assert_eq!(
            CrateInfo::find_nested_inline_module(
                Path::new("/fake"),
                &items,
                &["outer", "inner"],
                path,
                &mut cache
            )
            .unwrap(),
            Some(path.to_path_buf())
        );
    }

    #[test]
    fn find_nested_inline_module_returns_none_for_missing_nested() {
        let items = items_from("pub mod outer {}");
        let mut cache = ParseCache::new();
        assert!(
            CrateInfo::find_nested_inline_module(
                Path::new("/f"),
                &items,
                &["outer", "nonexistent"],
                Path::new("/f.rs"),
                &mut cache
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn get_inline_module_items_empty_scope_returns_all_items() {
        let items = items_from("pub fn foo() {} pub struct Bar;");
        let result = CrateInfo::get_inline_module_items(&items, &[]).unwrap();
        assert_eq!(result.len(), 2);
    }

    #[test]
    fn get_inline_module_items_finds_named_module() {
        let items = items_from("pub mod foo { pub fn inner() {} pub struct S; }");
        let result = CrateInfo::get_inline_module_items(&items, &["foo".to_owned()]).unwrap();
        assert_eq!(result.len(), 2);
    }

    #[test]
    fn get_inline_module_items_finds_nested_scope() {
        let items = items_from("pub mod a { pub mod b { pub fn deep() {} } }");
        let result =
            CrateInfo::get_inline_module_items(&items, &["a".to_owned(), "b".to_owned()]).unwrap();
        assert_eq!(result.len(), 1);
    }

    #[test]
    fn get_inline_module_items_returns_error_for_missing_module() {
        let items = items_from("pub fn foo() {}");
        let err = CrateInfo::get_inline_module_items(&items, &["nonexistent".to_owned()])
            .err()
            .unwrap();
        assert!(matches!(err, CrateInfoError::ModuleNotFound { .. }));
    }

    #[test]
    fn get_inline_module_items_returns_error_for_missing_nested() {
        let items = items_from("pub mod a { pub fn foo() {} }");
        let err =
            CrateInfo::get_inline_module_items(&items, &["a".to_owned(), "missing".to_owned()])
                .err()
                .unwrap();
        assert!(matches!(err, CrateInfoError::ModuleNotFound { .. }));
    }

    #[test]
    fn test_validate_segment_valid() {
        assert!(CrateInfo::validate_segment("foo").is_ok());
        assert!(CrateInfo::validate_segment("my_module").is_ok());
        assert!(CrateInfo::validate_segment("module123").is_ok());
    }

    #[test]
    fn test_validate_segment_rejects_dotdot() {
        let err = CrateInfo::validate_segment("..").unwrap_err();
        assert!(matches!(err, CrateInfoError::InvalidModuleSegment { .. }));
    }

    #[test]
    fn test_validate_segment_rejects_forward_slash() {
        let err = CrateInfo::validate_segment("foo/bar").unwrap_err();
        assert!(matches!(err, CrateInfoError::InvalidModuleSegment { .. }));
    }

    #[test]
    fn test_validate_segment_rejects_backslash() {
        let err = CrateInfo::validate_segment("foo\\bar").unwrap_err();
        assert!(matches!(err, CrateInfoError::InvalidModuleSegment { .. }));
    }

    #[test]
    fn test_validate_segment_rejects_absolute_path() {
        let err = CrateInfo::validate_segment("/etc/passwd").unwrap_err();
        assert!(matches!(err, CrateInfoError::InvalidModuleSegment { .. }));
    }

    #[test]
    fn test_validate_segment_rejects_empty() {
        let err = CrateInfo::validate_segment("").unwrap_err();
        assert!(matches!(err, CrateInfoError::InvalidModuleSegment { .. }));
    }

    #[test]
    fn test_check_within_root_accepts_child() {
        let dir = tempfile::tempdir().unwrap();
        let child = dir.path().join("foo.rs");
        fs::write(&child, "").unwrap();
        let root = dir.path().canonicalize().unwrap();
        assert!(CrateInfo::check_within_canonical_root(&child, &root).is_ok());
    }

    #[test]
    fn test_check_within_root_rejects_escape() {
        let parent = tempfile::tempdir().unwrap();
        let child = tempfile::tempdir().unwrap();
        // child is outside parent
        let root = parent.path().canonicalize().unwrap();
        let err = CrateInfo::check_within_canonical_root(child.path(), &root).unwrap_err();
        assert!(matches!(err, CrateInfoError::PathTraversal));
    }

    #[test]
    fn check_within_root_reports_canonicalize_error() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let missing = root.join("gone.rs");

        let err = CrateInfo::check_within_canonical_root(&missing, &root).unwrap_err();

        assert!(
            matches!(&err, CrateInfoError::Canonicalize { path, .. } if *path == missing),
            "{err:?}"
        );
        let message = err.to_string();
        let expected = format!("Failed to canonicalize path '{}': ", missing.display());
        assert!(message.starts_with(&expected), "{message}");
    }

    #[test]
    fn resolve_module_parts_empty_parts_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        let mut cache = ParseCache::new();
        let result = CrateInfo::resolve_module_parts(dir.path(), &[], None, &mut cache).unwrap();
        assert!(result.is_none());
    }

    /// Regression: `tool.rs` beside itself is the probe for a module `tool` of the
    /// target it roots, but a module never lives in its parent's file: `tool` is
    /// whatever `tool.rs` declares inline under that name, or nothing.
    #[test_case("mod tool { pub mod inner {} }", &["tool", "inner"], true; "inline child of the namesake")]
    #[test_case("mod tool { pub mod inner {} }", &["tool"], true; "the inline namesake")]
    #[test_case("fn main() {}", &["tool"], false; "no namesake declared")]
    fn resolve_module_parts_does_not_take_the_root_file_for_its_namesake(
        root_source: &str,
        parts: &[&str],
        found: bool,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("tool.rs");
        fs::write(&root, root_source).unwrap();

        let mut cache = ParseCache::new();
        let result =
            CrateInfo::resolve_module_parts(dir.path(), parts, Some(&root), &mut cache).unwrap();

        assert_eq!(result, found.then_some(root), "{parts:?}");
    }

    #[test]
    fn resolve_module_parts_2018_style_foo_rs() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("foo.rs");
        fs::write(&file, "").unwrap();

        let mut cache = ParseCache::new();
        let result =
            CrateInfo::resolve_module_parts(dir.path(), &["foo"], None, &mut cache).unwrap();
        assert_eq!(result, Some(file));
    }

    #[test]
    fn resolve_module_parts_legacy_mod_rs() {
        let dir = tempfile::tempdir().unwrap();
        let mod_dir = dir.path().join("bar");
        fs::create_dir(&mod_dir).unwrap();
        let file = mod_dir.join("mod.rs");
        fs::write(&file, "").unwrap();

        let mut cache = ParseCache::new();
        let result =
            CrateInfo::resolve_module_parts(dir.path(), &["bar"], None, &mut cache).unwrap();
        assert_eq!(result, Some(file));
    }

    #[test]
    fn resolve_module_parts_nested_via_companion_dir() {
        // foo.rs + foo/ companion directory — submodule is in foo/sub.rs
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("foo.rs"), "").unwrap();
        let sub_dir = dir.path().join("foo");
        fs::create_dir(&sub_dir).unwrap();
        let sub_file = sub_dir.join("sub.rs");
        fs::write(&sub_file, "").unwrap();

        let mut cache = ParseCache::new();
        let result =
            CrateInfo::resolve_module_parts(dir.path(), &["foo", "sub"], None, &mut cache).unwrap();
        assert_eq!(result, Some(sub_file));
    }

    #[test]
    fn resolve_module_parts_nested_via_legacy_subdir() {
        // bar/mod.rs + bar/sub.rs
        let dir = tempfile::tempdir().unwrap();
        let bar_dir = dir.path().join("bar");
        fs::create_dir(&bar_dir).unwrap();
        fs::write(bar_dir.join("mod.rs"), "").unwrap();
        let sub_file = bar_dir.join("sub.rs");
        fs::write(&sub_file, "").unwrap();

        let mut cache = ParseCache::new();
        let result =
            CrateInfo::resolve_module_parts(dir.path(), &["bar", "sub"], None, &mut cache).unwrap();
        assert_eq!(result, Some(sub_file));
    }

    #[test]
    fn resolve_module_parts_inline_fallback_when_no_companion_dir() {
        // foo.rs exists (with inline mod inner {}), no foo/ directory
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("foo.rs");
        fs::write(&file, "pub mod inner {}").unwrap();

        let mut cache = ParseCache::new();
        let result =
            CrateInfo::resolve_module_parts(dir.path(), &["foo", "inner"], None, &mut cache)
                .unwrap();
        assert_eq!(result, Some(file));
    }

    #[test]
    fn resolve_module_parts_inline_module_via_root_file() {
        // root_file contains `mod tests {}`, no tests.rs on disk
        let dir = tempfile::tempdir().unwrap();
        let lib_rs = dir.path().join("lib.rs");
        fs::write(&lib_rs, "pub mod tests {}").unwrap();

        let mut cache = ParseCache::new();
        let result =
            CrateInfo::resolve_module_parts(dir.path(), &["tests"], Some(&lib_rs), &mut cache)
                .unwrap();
        assert_eq!(result, Some(lib_rs));
    }

    #[test]
    fn resolve_module_parts_returns_none_for_nonexistent() {
        let dir = tempfile::tempdir().unwrap();
        let mut cache = ParseCache::new();
        let result =
            CrateInfo::resolve_module_parts(dir.path(), &["missing"], None, &mut cache).unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn resolve_module_parts_rejects_invalid_segment() {
        let dir = tempfile::tempdir().unwrap();
        let mut cache = ParseCache::new();
        let err =
            CrateInfo::resolve_module_parts(dir.path(), &[".."], None, &mut cache).unwrap_err();
        assert!(matches!(err, CrateInfoError::InvalidModuleSegment { .. }));
    }

    #[test]
    fn resolve_module_parts_inline_module_not_found_returns_none() {
        // foo.rs exists but has no inline mod missing {}
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("foo.rs");
        fs::write(&file, "pub fn bar() {}").unwrap();

        let mut cache = ParseCache::new();
        let result =
            CrateInfo::resolve_module_parts(dir.path(), &["foo", "missing"], None, &mut cache)
                .unwrap();
        assert!(result.is_none());
    }

    // ── ModuleVisibility conversion ──────────────────────────────────────────

    fn parse_vis(s: &str) -> syn::Visibility {
        syn::parse_str(s).unwrap()
    }

    #[test]
    fn vis_pub_maps_to_public() {
        assert_eq!(
            ModuleVisibility::from(&parse_vis("pub")),
            ModuleVisibility::Public
        );
    }

    #[test]
    fn vis_pub_crate_maps_to_crate() {
        assert_eq!(
            ModuleVisibility::from(&parse_vis("pub(crate)")),
            ModuleVisibility::Crate
        );
    }

    #[test]
    fn vis_pub_super_maps_to_super() {
        assert_eq!(
            ModuleVisibility::from(&parse_vis("pub(super)")),
            ModuleVisibility::Super
        );
    }

    #[test]
    fn vis_pub_self_maps_to_inherited() {
        assert_eq!(
            ModuleVisibility::from(&parse_vis("pub(self)")),
            ModuleVisibility::Inherited
        );
    }

    #[test]
    fn vis_inherited_maps_to_inherited() {
        assert_eq!(
            ModuleVisibility::from(&syn::Visibility::Inherited),
            ModuleVisibility::Inherited,
        );
    }

    #[test]
    fn vis_pub_in_path_maps_to_in_path() {
        assert_eq!(
            ModuleVisibility::from(&parse_vis("pub(in crate::foo::bar)")),
            ModuleVisibility::InPath("crate::foo::bar".to_owned()),
        );
    }

    /// `CrateInfo` for the `fixtures/modules` crate, which carries every inline
    /// module shape the splitter has to distinguish.
    fn fixture_crate_info() -> CrateInfo {
        CrateInfo::new(Path::new("fixtures/modules")).unwrap()
    }

    fn fixture_src(relative: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures/modules/src")
            .join(relative)
    }

    #[test]
    fn split_inline_scope_file_module_has_no_inline_scope() {
        let info = fixture_crate_info();
        let mut cache = ParseCache::new();
        assert_eq!(
            info.split_inline_scope(
                "inline_modules",
                &fixture_src("inline_modules.rs"),
                &mut cache
            ),
            ("inline_modules".to_owned(), vec![])
        );
    }

    #[test]
    fn split_inline_scope_single_inline_level() {
        let info = fixture_crate_info();
        let mut cache = ParseCache::new();
        assert_eq!(
            info.split_inline_scope(
                "inline_modules::inner",
                &fixture_src("inline_modules.rs"),
                &mut cache
            ),
            ("inline_modules".to_owned(), vec!["inner".to_owned()])
        );
    }

    /// Regression: peeling longest-first stops at `inline_modules::nested`,
    /// which resolves to the same file because `nested` is itself inline, and
    /// yields the truncated scope `["deep"]` — no top-level `mod deep` exists,
    /// so the module is reported not found.
    #[test]
    fn split_inline_scope_doubly_nested_inline_keeps_all_segments() {
        let info = fixture_crate_info();
        let mut cache = ParseCache::new();
        assert_eq!(
            info.split_inline_scope(
                "inline_modules::nested::deep",
                &fixture_src("inline_modules.rs"),
                &mut cache
            ),
            (
                "inline_modules".to_owned(),
                vec!["nested".to_owned(), "deep".to_owned()]
            )
        );
    }

    /// A file-based `mod` declared inside an inline module lives in its own
    /// file, so nothing is inline for it.
    #[test]
    fn split_inline_scope_file_module_under_inline_parent() {
        let info = fixture_crate_info();
        let mut cache = ParseCache::new();
        assert_eq!(
            info.split_inline_scope(
                "inline_modules::outer::file_child",
                &fixture_src("inline_modules/outer/file_child.rs"),
                &mut cache
            ),
            ("inline_modules::outer::file_child".to_owned(), vec![])
        );
    }

    /// The library entry point itself: an inline module there is addressed by a
    /// path with no file-backed prefix at all, so the whole path is the scope.
    #[test]
    fn split_inline_scope_inline_module_in_entry_point() {
        let info = fixture_crate_info();
        let mut cache = ParseCache::new();
        assert_eq!(
            info.split_inline_scope("tests", &fixture_src("lib.rs"), &mut cache),
            (String::new(), vec!["tests".to_owned()])
        );
    }

    /// `src/app.rs` is a binary's entry point. With no inline `mod app` in it, the
    /// path `app` can only be the file itself, seen as a module of another target.
    #[test]
    fn split_inline_scope_entry_point_as_a_module() {
        let info = fixture_crate_info();
        let mut cache = ParseCache::new();
        assert_eq!(
            info.split_inline_scope("app", &fixture_src("app.rs"), &mut cache),
            ("app".to_owned(), vec![])
        );
    }

    /// Regression: an inline child of such a module was reported with the whole
    /// path as its scope, and the descent looked for a `mod app` inside `app.rs`.
    #[test]
    fn split_inline_scope_inline_child_of_entry_point_as_a_module() {
        let info = fixture_crate_info();
        let mut cache = ParseCache::new();
        assert_eq!(
            info.split_inline_scope("app::app_only", &fixture_src("app.rs"), &mut cache),
            ("app".to_owned(), vec!["app_only".to_owned()])
        );
    }

    #[test]
    fn split_inline_scope_inline_module_in_binary_entry_point() {
        let info = fixture_crate_info();
        let mut cache = ParseCache::new();
        assert_eq!(
            info.split_inline_scope("app_only", &fixture_src("app.rs"), &mut cache),
            (String::new(), vec!["app_only".to_owned()])
        );
    }

    #[test]
    fn split_inline_scope_empty_path_is_crate_root() {
        let info = fixture_crate_info();
        let mut cache = ParseCache::new();
        assert_eq!(
            info.split_inline_scope("", &fixture_src("lib.rs"), &mut cache),
            (String::new(), vec![])
        );
    }

    /// Regression: resolving an inline module must reuse the shared
    /// `ParseCache` instead of re-reading and re-parsing the containing file.
    /// `inline_modules::outer` is itself inline (only `file_child` under it is
    /// file-based), so resolving it always falls through to the
    /// `check_inline_module` path that has to open `inline_modules.rs` to find
    /// the `mod outer { ... }` declaration.
    #[test]
    fn resolve_module_path_to_file_reuses_parse_cache_for_inline_lookup() {
        let info = fixture_crate_info();
        let mut cache = ParseCache::new();

        info.resolve_module_path_to_file("inline_modules::outer", &mut cache)
            .unwrap();

        assert_eq!(
            cache.len(),
            1,
            "inline lookup through check_inline_module must populate the shared ParseCache"
        );
    }

    /// Each input reaches the empty-path guard of a different resolver: the
    /// entry point itself, the library-root branch with nothing after `lib::`,
    /// and the target-root branch with nothing after `bin@modules::` or
    /// `test@integration::`.
    #[test_case("" ; "entry point")]
    #[test_case("lib::" ; "library root remainder")]
    #[test_case("bin@modules::" ; "binary root remainder")]
    #[test_case("test@integration::" ; "test root remainder")]
    fn resolve_module_rejects_empty_path(module_path: &str) {
        let info = fixture_crate_info();
        let mut cache = ParseCache::new();

        let err = info.resolve_module(module_path, &mut cache).unwrap_err();

        assert!(
            matches!(err, CrateInfoError::EmptyModulePath),
            "{module_path:?}: {err:?}"
        );
    }

    /// A binary's or test's root addresses that target: the root itself is its
    /// entry point, a module below it is looked for beside that file.
    #[test_case("bin@modules-cli", "src/app.rs" ; "binary root")]
    #[test_case("test@integration", "tests/integration.rs" ; "test root")]
    #[test_case("test@integration::helpers", "tests/helpers.rs" ; "module of a test")]
    fn resolve_module_reaches_a_target_by_its_root(module_path: &str, expected: &str) {
        let info = fixture_crate_info();
        let mut cache = ParseCache::new();

        let file = info.resolve_module(module_path, &mut cache).unwrap();

        assert!(file.ends_with(expected), "{module_path}: {file:?}");
    }

    /// A root matches a target of its own kind only: `fixtures/modules` has a
    /// binary `modules` and a test `integration`, but no test `modules` and no
    /// binary `integration`.
    #[test_case("test@modules" ; "test root named like a binary")]
    #[test_case("bin@integration" ; "binary root named like a test")]
    fn resolve_module_does_not_take_a_root_for_another_kind(module_path: &str) {
        let info = fixture_crate_info();
        let mut cache = ParseCache::new();

        let err = info.resolve_module(module_path, &mut cache).unwrap_err();

        assert!(err.is_module_not_found(), "{module_path}: {err:?}");
    }

    /// Regression: a module path resolved twice must hit the memo instead of
    /// probing the filesystem again.
    #[test]
    fn resolve_module_memoizes_repeated_lookups() {
        let info = fixture_crate_info();
        let mut cache = ParseCache::new();

        let first = info.resolve_module("inline_modules", &mut cache).unwrap();
        let second = info.resolve_module("inline_modules", &mut cache).unwrap();

        assert_eq!(first, second);
        assert_eq!(
            info.cached_module_count(),
            1,
            "the second lookup must be served from the memo, not re-inserted"
        );
    }

    /// The memo is keyed per module path — distinct paths keep distinct files.
    #[test]
    fn resolve_module_cache_keeps_distinct_paths_separate() {
        let info = fixture_crate_info();
        let mut cache = ParseCache::new();

        let parent = info.resolve_module("inline_modules", &mut cache).unwrap();
        let inline_child = info
            .resolve_module("inline_modules::outer", &mut cache)
            .unwrap();
        let file_child = info
            .resolve_module("inline_modules::outer::file_child", &mut cache)
            .unwrap();

        // `outer` is inline in inline_modules.rs, `file_child` is a real file.
        assert_eq!(parent, inline_child);
        assert_ne!(parent, file_child);
        assert_eq!(info.cached_module_count(), 3);
    }

    /// `split_inline_scope` peels prefixes shortest-first, resolving each one.
    /// Every distinct prefix must be resolved at most once across repeated
    /// splits of paths sharing that prefix.
    #[test]
    fn split_inline_scope_resolves_each_prefix_once() {
        let info = fixture_crate_info();
        let mut cache = ParseCache::new();
        let src = fixture_src("inline_modules.rs");

        info.split_inline_scope("inline_modules::outer", &src, &mut cache);
        let after_first = info.cached_module_count();
        info.split_inline_scope("inline_modules::outer", &src, &mut cache);

        assert_eq!(
            info.cached_module_count(),
            after_first,
            "re-splitting the same path must not resolve any prefix again"
        );
    }

    /// The root directory is canonicalized once per directory, not once per
    /// containment check.
    #[test]
    fn canonical_dir_caches_root_canonicalization() {
        let info = fixture_crate_info();
        let mut cache = ParseCache::new();

        info.resolve_module("inline_modules", &mut cache).unwrap();
        info.resolve_module("visibility", &mut cache).unwrap();

        assert_eq!(
            info.canonical_dir_count(),
            1,
            "both modules live under the same crate root dir"
        );

        let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/modules/src");
        assert_eq!(
            info.canonical_dir(&src_dir).unwrap(),
            src_dir.canonicalize().unwrap()
        );
    }

    /// A failure is not memoized, so a directory that shows up later resolves.
    #[test]
    fn canonical_dir_reports_canonicalize_error() {
        let info = fixture_crate_info();
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("src");

        let err = info.canonical_dir(&missing).unwrap_err();

        assert!(
            matches!(&err, CrateInfoError::Canonicalize { path, .. } if *path == missing),
            "{err:?}"
        );
        assert_eq!(info.canonical_dir_count(), 0);

        fs::create_dir(&missing).unwrap();
        assert!(info.canonical_dir(&missing).is_ok());
    }

    /// An inline module resolves from the parse cache, so when its file is gone
    /// from disk the containment check is the first to notice: nothing was read.
    #[test]
    fn resolve_module_reports_canonicalize_error_for_deleted_file() {
        let dir = tempfile::tempdir().unwrap();
        write_files(
            dir.path(),
            &[
                (
                    "Cargo.toml",
                    "[package]\nname = \"scratch\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
                ),
                ("src/lib.rs", "pub mod a {}\npub mod b {}\n"),
            ],
        );
        let info = CrateInfo::new(dir.path()).unwrap();
        let mut cache = ParseCache::new();
        let lib_file = info.resolve_module("a", &mut cache).unwrap();
        fs::remove_file(&lib_file).unwrap();

        let err = info.resolve_module("b", &mut cache).unwrap_err();

        assert!(
            matches!(&err, CrateInfoError::Canonicalize { path, .. } if *path == lib_file),
            "{err:?}"
        );
    }
}
