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
use crate::module_path::target_root;
use crate::utils::{has_cfg_test, inline_module_bodies};
use tracing::{debug, info};

use super::{
    CrateInfo, CrateInfoError, ModuleInfo, ModuleVariant, ModuleVisibility, Result, TargetInfo,
    is_library_target,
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
    /// Finds every variant of the module at `module_path`: one per place its body
    /// stands in, a file or an inline module of a file.
    ///
    /// There is more than one when the module is declared under several `#[cfg]`s,
    /// as `#[cfg(unix)] mod imp;` beside `#[cfg(windows)] mod imp { … }`. Bodies
    /// inline under the same path in the same file share a variant
    /// ([`inline_module_bodies`] tells them apart). A variant behind `#[cfg(test)]`
    /// is left out without `include_tests`, unless the path names nothing else.
    ///
    /// The path is read from the root leading it: a library alias, `bin@<name>` or
    /// `test@<name>`, which address that target and nothing else. A path led by none
    /// is read from the library.
    ///
    /// # Errors
    ///
    /// Returns an error if the path is empty or names no module, if a file on the way
    /// to it cannot be read or parsed, or if one of its files lies outside the
    /// target's directory.
    pub(crate) fn module_variants(
        &self,
        module_path: &str,
        include_tests: bool,
        cache: &mut ParseCache,
    ) -> Result<Rc<[ModuleVariant]>> {
        if let Some(memoized) = self.cached_variants(module_path, include_tests) {
            debug!("Resolved module '{module_path}' from memo");
            return Ok(memoized);
        }

        info!("Resolving module: '{module_path}'");
        let (root_file, below) = self.split_target_root(module_path)?;
        let root_dir = Self::root_base_dir(&root_file);
        let variants: Rc<[ModuleVariant]> = match below {
            None => Rc::new([ModuleVariant::root(root_file)]),
            Some("") => return Err(CrateInfoError::EmptyModulePath),
            Some(below) => {
                let segments: Vec<&str> = below.split("::").collect();
                let found = Self::find_variants(&root_file, &segments, include_tests, cache)?;
                if found.is_empty() {
                    return Err(CrateInfoError::ModuleNotFound {
                        module_path: below.to_owned(),
                    });
                }
                let canonical_root = self.canonical_dir(&root_dir)?;
                for variant in &found {
                    Self::check_within_canonical_root(&variant.file, &canonical_root)?;
                }
                found.into()
            }
        };
        self.cache_variants(module_path, include_tests, &variants);
        Ok(variants)
    }

    /// Splits `module_path` into the entry point of the target it is read from and
    /// the path below that root, `None` for the root itself.
    fn split_target_root<'p>(&self, module_path: &'p str) -> Result<(PathBuf, Option<&'p str>)> {
        if module_path.is_empty() {
            return Err(CrateInfoError::EmptyModulePath);
        }
        let package = self.root_package().ok_or(CrateInfoError::PackageNotFound)?;
        let (head, rest) = match module_path.split_once("::") {
            Some((head, rest)) => (head, Some(rest)),
            None => (module_path, None),
        };

        // A binary's or test's root addresses that target and nothing else: an
        // unknown one must not fall through to a lookup from the library.
        if let Some(root) = target_root(module_path) {
            let root_file = Self::find_target_by_root(package, root).ok_or_else(|| {
                CrateInfoError::ModuleNotFound {
                    module_path: module_path.to_owned(),
                }
            })?;
            return Ok((root_file, rest));
        }

        let crate_root = Self::find_crate_root(package)
            .ok_or_else(|| CrateInfoError::NoCrateRoot(package.name.to_string()))?;
        let below = if self.is_lib_root_alias(head) {
            rest
        } else {
            Some(module_path)
        };
        Ok((crate_root, below))
    }

    /// Finds the variants of the module at `segments` below the target root
    /// `root_file`, by the `mod` declarations leading to it.
    ///
    /// Test code counts only when nothing else declares the path, or with
    /// `include_tests`. Failing that too, a segment nobody declares is looked for on
    /// disk: discovery cannot see a `mod` inside a macro (`cfg_if!`), but its file
    /// can still be asked for by name.
    fn find_variants(
        root_file: &Path,
        segments: &[&str],
        include_tests: bool,
        cache: &mut ParseCache,
    ) -> Result<Vec<ModuleVariant>> {
        for segment in segments {
            Self::validate_segment(segment)?;
        }
        for (with_tests, undeclared) in [(include_tests, false), (true, false), (true, true)] {
            let mut variants = vec![ModuleVariant::root(root_file.to_path_buf())];
            for segment in segments {
                let mut below = Vec::new();
                for variant in &variants {
                    Self::declared_variants(variant, segment, with_tests, &mut below, cache)?;
                }
                if below.is_empty() && undeclared {
                    for variant in &variants {
                        Self::undeclared_variant(variant, segment, &mut below)?;
                    }
                }
                variants = below;
            }
            if !variants.is_empty() {
                return Ok(variants);
            }
        }
        Ok(Vec::new())
    }

    /// Adds to `found` the variants of the child `name` that the bodies of `parent`
    /// declare, each place once.
    fn declared_variants(
        parent: &ModuleVariant,
        name: &str,
        include_tests: bool,
        found: &mut Vec<ModuleVariant>,
        cache: &mut ParseCache,
    ) -> Result<()> {
        let syntax = Self::parse_cached(&parent.file, cache)?;
        for body in inline_module_bodies(&syntax.items, &parent.inline_scope, include_tests) {
            for item in body {
                let Item::Mod(item_mod) = item else { continue };
                if item_mod.ident != name || (!include_tests && has_cfg_test(&item_mod.attrs)) {
                    continue;
                }
                let visibility = ModuleVisibility::from(&item_mod.vis);
                let variant = if item_mod.content.is_some() {
                    Some(parent.inline_child(name, visibility))
                } else {
                    Self::resolve_child_file(&parent.children_dir(), name, &parent.file)?
                        .map(|file| ModuleVariant::file(file, visibility))
                };
                Self::push_variant(found, variant);
            }
        }
        Ok(())
    }

    /// Adds to `found` the child `name` of `parent` if its file is where a
    /// declaration would look for it.
    fn undeclared_variant(
        parent: &ModuleVariant,
        name: &str,
        found: &mut Vec<ModuleVariant>,
    ) -> Result<()> {
        let file = Self::resolve_child_file(&parent.children_dir(), name, &parent.file)?;
        let variant = file.map(|file| ModuleVariant::file(file, ModuleVisibility::Inherited));
        Self::push_variant(found, variant);
        Ok(())
    }

    /// Adds `variant` to `found` unless its place is there already: two declarations
    /// can name one file, or one inline path of one file.
    fn push_variant(found: &mut Vec<ModuleVariant>, variant: Option<ModuleVariant>) {
        if let Some(variant) = variant
            && !found.iter().any(|known| {
                known.file == variant.file && known.inline_scope == variant.inline_scope
            })
        {
            found.push(variant);
        }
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
            let items_to_process = inline_module_bodies(&syntax.items, inline_scope, include_tests)
                .into_iter()
                .flatten();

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
    /// `declaring_file`, looked for in `dir`: `name.rs` (Rust 2018+ style), then
    /// `name/mod.rs` (older style).
    ///
    /// A declaration naming its own file resolves to nothing: `mod lib;` in a
    /// root `lib.rs`, which rustc rejects as a circular module, would otherwise
    /// be walked into forever.
    fn resolve_child_file(
        dir: &Path,
        name: &str,
        declaring_file: &Path,
    ) -> Result<Option<PathBuf>> {
        Self::validate_segment(name)?;
        let found = [
            dir.join(format!("{name}.rs")),
            dir.join(name).join(MODULE_FILE_NAME),
        ]
        .into_iter()
        .find(|file| file.exists());
        if let Some(file) = &found {
            debug!("'{name}' found as {}", file.display());
        }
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

        // The module's own items: the whole file's, or those of its inline bodies
        let items_to_process = inline_module_bodies(&syntax.items, inline_scope, include_tests)
            .into_iter()
            .flatten();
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
                        Self::resolve_child_file(&children_dir, &mod_name, file_path)?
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
                    nested_inline_path.push(mod_name);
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
                    if let Some(sub_mod_file) =
                        Self::resolve_child_file(&inline_base_dir, &mod_name, containing_file)?
                    {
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

    #[allow(clippy::doc_link_with_quotes)]
    /// Splits the path of a module standing in `file_path` into its file-backed root
    /// and the inline scope below it.
    ///
    /// Returns `(file_root, inline_scope)`, where `file_root` is the prefix of
    /// `module_path` that `file_path` backs on disk and `inline_scope` are the
    /// remaining segments — the `mod` names to descend through inside the file.
    /// A file-based module yields an empty scope; `"lib::foo::bar::tests"` where both
    /// `bar` and `tests` are inline in `foo.rs` yields `("lib::foo", ["bar", "tests"])`.
    ///
    /// The file tells the variants of a module apart: beside an inline `foo::bar`, a
    /// `foo::bar` in `foo/bar.rs` has an empty scope.
    ///
    /// The root leading `module_path` is the target it is read from, never part of the
    /// scope: a library module named like a root alias keeps its name
    /// (`lib::my_crate::inner`).
    pub(crate) fn split_inline_scope(
        &self,
        module_path: &str,
        file_path: &Path,
        cache: &mut ParseCache,
    ) -> (String, Vec<String>) {
        let scope = self
            .module_variants(module_path, true, cache)
            .ok()
            .and_then(|variants| {
                let variant = variants.iter().find(|v| v.file == file_path)?;
                Some(variant.inline_scope.clone())
            })
            .unwrap_or_default();
        let segments: Vec<&str> = module_path.split("::").collect();
        let below_root = segments.len().saturating_sub(scope.len());
        let file_root = segments
            .into_iter()
            .take(below_root)
            .collect::<Vec<_>>()
            .join("::");
        (file_root, scope)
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use test_case::test_case;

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

    // ── Path lookup: where the variants of a module stand ────────────────────

    /// `<file relative to dir>[::<inline scope>] <visibility>` for each variant of
    /// the module `path` below the target root `root`.
    fn variants_of(dir: &Path, root: &str, path: &str, include_tests: bool) -> Result<Vec<String>> {
        let segments: Vec<&str> = path.split("::").collect();
        let mut cache = ParseCache::new();
        let variants =
            CrateInfo::find_variants(&dir.join(root), &segments, include_tests, &mut cache)?;
        Ok(variants
            .iter()
            .map(|variant| {
                let mut place = vec![
                    variant
                        .file
                        .strip_prefix(dir)
                        .unwrap()
                        .display()
                        .to_string(),
                ];
                place.extend(variant.inline_scope.iter().cloned());
                let visibility = variant.visibility.to_string();
                format!("{} {visibility}", place.join("::"))
                    .trim_end()
                    .to_owned()
            })
            .collect())
    }

    #[test_case(&[("lib.rs", "pub mod foo;"), ("foo.rs", "")], "foo", &["foo.rs pub"]; "foo.rs")]
    #[test_case(&[("lib.rs", "mod foo;"), ("foo/mod.rs", "")], "foo", &["foo/mod.rs"]; "foo/mod.rs")]
    #[test_case(
        &[("lib.rs", "mod foo;"), ("foo.rs", "pub(crate) mod sub;"), ("foo/sub.rs", "")],
        "foo::sub", &["foo/sub.rs pub(crate)"]; "below foo.rs")]
    #[test_case(
        &[("lib.rs", "mod foo;"), ("foo/mod.rs", "mod sub;"), ("foo/sub.rs", "")],
        "foo::sub", &["foo/sub.rs"]; "below foo/mod.rs")]
    #[test_case(
        &[("lib.rs", "mod foo;"), ("foo.rs", "pub mod inner {}")],
        "foo::inner", &["foo.rs::inner pub"]; "inline in a file")]
    #[test_case(&[("lib.rs", "pub mod foo {}")], "foo", &["lib.rs::foo pub"]; "inline in the root")]
    #[test_case(
        &[("lib.rs", "mod foo { mod bar { mod baz; } }"), ("foo/bar/baz.rs", "")],
        "foo::bar::baz", &["foo/bar/baz.rs"]; "a file below inline modules")]
    #[test_case(&[("lib.rs", "")], "foo", &[]; "missing")]
    #[test_case(&[("lib.rs", "mod foo;"), ("foo.rs", "")], "foo::bar", &[]; "missing below a file")]
    #[test_case(&[("lib.rs", "mod foo {}")], "foo::bar", &[]; "missing below an inline module")]
    #[test_case(&[("lib.rs", "mod foo;")], "foo", &[]; "declared without a file")]
    // `tool.rs` beside itself is where `mod tool;` would look, but a module never
    // lives in its parent's file.
    #[test_case(&[("lib.rs", "")], "lib", &[]; "the root is not its own child")]
    #[test_case(
        &[("lib.rs", "mod lib { mod inner {} }")], "lib::inner", &["lib.rs::lib::inner"];
        "inline namesake of the root file")]
    #[test_case(
        &[("lib.rs", "mod foo {}"), ("foo.rs", "")], "foo", &["lib.rs::foo"];
        "an undeclared file beside an inline module")]
    #[test_case(
        &[("lib.rs", "#[cfg(unix)] pub mod foo; #[cfg(windows)] mod foo {}"), ("foo.rs", "")],
        "foo", &["foo.rs pub", "lib.rs::foo"]; "a file and an inline variant")]
    #[test_case(
        &[("lib.rs", "#[cfg(unix)] mod foo {} #[cfg(windows)] mod foo {}")],
        "foo", &["lib.rs::foo"]; "inline variants in one file share a place")]
    #[test_case(
        &[("lib.rs", "#[cfg(unix)] mod foo; #[cfg(windows)] mod foo { mod q {} }"), ("foo.rs", "mod p {}")],
        "foo::q", &["lib.rs::foo::q"]; "a child of the inline variant only")]
    #[test_case(
        &[("lib.rs", "#[cfg(unix)] mod foo; #[cfg(windows)] mod foo { mod p; }"), ("foo.rs", "mod p {}"), ("foo/p.rs", "")],
        "foo::p", &["foo.rs::p", "foo/p.rs"]; "a child of both variants")]
    #[test_case(
        &[("lib.rs", "m! { mod foo; }"), ("foo.rs", "pub mod bar;"), ("foo/bar.rs", "")],
        "foo::bar", &["foo/bar.rs pub"]; "below a file declared by a macro")]
    fn finds_every_variant(files: &[(&str, &str)], path: &str, expected: &[&str]) {
        let dir = tempfile::tempdir().unwrap();
        write_files(dir.path(), files);
        assert_eq!(
            variants_of(dir.path(), "lib.rs", path, false).unwrap(),
            expected
        );
    }

    /// Without tests, a variant behind `#[cfg(test)]` counts only if the path names
    /// nothing else.
    #[test_case(
        "#[cfg(test)] mod foo; #[cfg(not(test))] mod foo {}", "foo",
        &["lib.rs::foo"], &["foo.rs", "lib.rs::foo"]; "a file of tests")]
    #[test_case(
        "#[cfg(test)] mod foo {} #[cfg(not(test))] mod foo;", "foo",
        &["foo.rs"], &["lib.rs::foo", "foo.rs"]; "an inline mock")]
    #[test_case("#[cfg(test)] pub mod foo;", "foo", &["foo.rs pub"], &["foo.rs pub"]; "tests only")]
    fn finds_test_variants(code: &str, path: &str, without: &[&str], with: &[&str]) {
        let dir = tempfile::tempdir().unwrap();
        write_files(dir.path(), &[("lib.rs", code), ("foo.rs", "")]);
        let found = |tests| variants_of(dir.path(), "lib.rs", path, tests).unwrap();
        assert_eq!(found(false), without);
        assert_eq!(found(true), with);
    }

    #[test]
    fn find_variants_rejects_an_invalid_segment() {
        let dir = tempfile::tempdir().unwrap();
        write_files(dir.path(), &[("lib.rs", "")]);
        let err = variants_of(dir.path(), "lib.rs", "..", false).unwrap_err();
        assert!(matches!(err, CrateInfoError::InvalidModuleSegment { .. }));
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
            info.split_inline_scope(
                "bin@modules-cli::app_only",
                &fixture_src("app.rs"),
                &mut cache
            ),
            ("bin@modules-cli".to_owned(), vec!["app_only".to_owned()])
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
    #[test]
    fn module_variants_parses_each_file_on_the_way_once() {
        let info = fixture_crate_info();
        let mut cache = ParseCache::new();

        info.module_variants("inline_modules::outer", false, &mut cache)
            .unwrap();

        // `lib.rs` declares `inline_modules`, `inline_modules.rs` holds `outer`.
        assert_eq!(cache.len(), 2);
    }

    /// No path at all, and nothing after the root of each kind of target.
    #[test_case("" ; "entry point")]
    #[test_case("lib::" ; "library root remainder")]
    #[test_case("bin@modules::" ; "binary root remainder")]
    #[test_case("test@integration::" ; "test root remainder")]
    fn module_variants_rejects_empty_path(module_path: &str) {
        let info = fixture_crate_info();
        let mut cache = ParseCache::new();

        let err = info.module_file(module_path, &mut cache).unwrap_err();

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
    fn module_variants_reaches_a_target_by_its_root(module_path: &str, expected: &str) {
        let info = fixture_crate_info();
        let mut cache = ParseCache::new();

        let file = info.module_file(module_path, &mut cache).unwrap();

        assert!(file.ends_with(expected), "{module_path}: {file:?}");
    }

    /// A root matches a target of its own kind only: `fixtures/modules` has a
    /// binary `modules` and a test `integration`, but no test `modules` and no
    /// binary `integration`.
    #[test_case("test@modules" ; "test root named like a binary")]
    #[test_case("bin@integration" ; "binary root named like a test")]
    fn module_variants_does_not_take_a_root_for_another_kind(module_path: &str) {
        let info = fixture_crate_info();
        let mut cache = ParseCache::new();

        let err = info.module_file(module_path, &mut cache).unwrap_err();

        assert!(err.is_module_not_found(), "{module_path}: {err:?}");
    }

    /// Regression: a module path resolved twice must hit the memo instead of
    /// probing the filesystem again.
    #[test]
    fn module_variants_memoizes_repeated_lookups() {
        let info = fixture_crate_info();
        let mut cache = ParseCache::new();

        let first = info.module_file("inline_modules", &mut cache).unwrap();
        let second = info.module_file("inline_modules", &mut cache).unwrap();

        assert_eq!(first, second);
        assert_eq!(
            info.cached_module_count(),
            1,
            "the second lookup must be served from the memo, not re-inserted"
        );
    }

    /// The memo is keyed per module path — distinct paths keep distinct files.
    #[test]
    fn module_variants_cache_keeps_distinct_paths_separate() {
        let info = fixture_crate_info();
        let mut cache = ParseCache::new();

        let parent = info.module_file("inline_modules", &mut cache).unwrap();
        let inline_child = info
            .module_file("inline_modules::outer", &mut cache)
            .unwrap();
        let file_child = info
            .module_file("inline_modules::outer::file_child", &mut cache)
            .unwrap();

        // `outer` is inline in inline_modules.rs, `file_child` is a real file.
        assert_eq!(parent, inline_child);
        assert_ne!(parent, file_child);
        assert_eq!(info.cached_module_count(), 3);
    }

    /// The root directory is canonicalized once per directory, not once per
    /// containment check.
    #[test]
    fn canonical_dir_caches_root_canonicalization() {
        let info = fixture_crate_info();
        let mut cache = ParseCache::new();

        info.module_file("inline_modules", &mut cache).unwrap();
        info.module_file("visibility", &mut cache).unwrap();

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
    fn module_variants_reports_canonicalize_error_for_deleted_file() {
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
        let lib_file = info.module_file("a", &mut cache).unwrap();
        fs::remove_file(&lib_file).unwrap();

        let err = info.module_file("b", &mut cache).unwrap_err();

        assert!(
            matches!(&err, CrateInfoError::Canonicalize { path, .. } if *path == lib_file),
            "{err:?}"
        );
    }
}
