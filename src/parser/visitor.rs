use std::collections::{HashMap, HashSet};

use proc_macro2::{Spacing, TokenStream, TokenTree};
use syn::visit::Visit;
use syn::{ItemMod, ItemUse, UseTree};

use tracing::debug;

use crate::constants::{PATH_QUALIFIER_CRATE, PATH_QUALIFIER_SELF, PATH_QUALIFIER_SUPER};
use crate::reference::{GroupItem, PathPrefix, TypeReference};

/// Resolves relative paths (`self::`, `super::`) to absolute paths (`crate::`).
///
/// Given the current module path, converts relative references to absolute ones:
/// - `self::foo` in module `a::b` becomes `crate::a::b::foo`
/// - `super::foo` in module `a::b` becomes `crate::a::foo`
/// - `super::super::foo` in module `a::b::c` becomes `crate::a::foo`
/// - `crate::foo` stays as `crate::foo`
pub(crate) fn resolve_reference(reference: TypeReference, module_path: &[String]) -> TypeReference {
    match reference.prefix() {
        PathPrefix::SelfModule => {
            let mut new_segments = module_path.to_vec();
            new_segments.extend(reference.segments().iter().cloned());
            reference.with_segments_and_prefix(new_segments, PathPrefix::Crate)
        }
        PathPrefix::Super(levels) => {
            if module_path.len() >= levels {
                let parent_depth = module_path.len() - levels;
                let mut new_segments = module_path[..parent_depth].to_vec();
                new_segments.extend(reference.segments().iter().cloned());
                reference.with_segments_and_prefix(new_segments, PathPrefix::Crate)
            } else {
                // Can't go up that many levels, leave as-is
                debug!(
                    "Cannot resolve super::{} — {levels} levels from module {module_path:?}",
                    reference.segments().join("::")
                );
                reference
            }
        }
        PathPrefix::Crate | PathPrefix::None => reference,
    }
}

/// Increments the `super::` nesting level from the current [`PathPrefix`].
const fn super_level(path_prefix: PathPrefix) -> usize {
    match path_prefix {
        PathPrefix::Super(n) => n + 1,
        _ => 1,
    }
}

/// Splits the leading `crate::` / `self::` / `super::…` qualifier run off a path.
///
/// Returns the resulting [`PathPrefix`] and the index of the first ordinary
/// segment. Only a *leading* run is consumed: Rust allows these keywords in start
/// position only, so a `super` sitting deeper in the path is not a qualifier and
/// stays an ordinary segment.
///
/// Sole implementation of the qualifier rule — every path entry point
/// ([`ModuleVisitor::build_reference`] for `syn::Path`s,
/// [`ModuleVisitor::build_reference_from_segments`] for token-stream paths, and
/// [`resolve_path_segment`] for use-trees) classifies a given path identically.
fn split_path_prefix(segments: &[String]) -> (PathPrefix, usize) {
    match segments.first().map(String::as_str) {
        Some(PATH_QUALIFIER_CRATE) => (PathPrefix::Crate, 1),
        Some(PATH_QUALIFIER_SELF) => (PathPrefix::SelfModule, 1),
        Some(PATH_QUALIFIER_SUPER) => {
            let levels = segments
                .iter()
                .take_while(|s| s.as_str() == PATH_QUALIFIER_SUPER)
                .count();
            (PathPrefix::Super(levels), levels)
        }
        _ => (PathPrefix::None, 0),
    }
}

/// Resolves a single path segment's contribution to the accumulated prefix and
/// [`PathPrefix`] during use-tree traversal.
///
/// Incremental counterpart of [`split_path_prefix`]: a qualifier is consumed only
/// while still inside the leading run — no ordinary segment seen yet (`prefix`
/// empty) and, for `crate`/`self`, no qualifier taken yet. So chained
/// `super::super::` accumulates, while a `super` behind `crate::`, `self::` or a
/// real segment is an ordinary segment.
fn resolve_path_segment(
    ident: &str,
    prefix: Vec<String>,
    path_prefix: PathPrefix,
) -> (Vec<String>, PathPrefix) {
    let at_start = prefix.is_empty();

    match ident {
        PATH_QUALIFIER_CRATE if at_start && path_prefix == PathPrefix::None => {
            (prefix, PathPrefix::Crate)
        }
        PATH_QUALIFIER_SELF if at_start && path_prefix == PathPrefix::None => {
            (prefix, PathPrefix::SelfModule)
        }
        PATH_QUALIFIER_SUPER
            if at_start && matches!(path_prefix, PathPrefix::None | PathPrefix::Super(_)) =>
        {
            (prefix, PathPrefix::Super(super_level(path_prefix)))
        }
        _ => {
            let mut new_prefix = prefix;
            new_prefix.push(ident.to_owned());
            (new_prefix, path_prefix)
        }
    }
}

/// Type references collected from a single module, grouped by syntactic role.
///
/// Each category represents a distinct kind of dependency signal:
/// - `use_statements` — explicit imports (`use crate::foo::Bar`)
/// - `type_refs` — type-level dependencies (annotations, trait bounds, impl traits)
/// - `value_refs` — value-level dependencies (calls, struct construction, patterns)
/// - `macro_calls` — macro invocations (semantically opaque to static analysis)
pub(super) struct CollectedReferences {
    pub use_statements: Vec<TypeReference>,
    pub type_refs: Vec<TypeReference>,
    pub value_refs: Vec<TypeReference>,
    pub macro_calls: Vec<TypeReference>,
}

impl CollectedReferences {
    /// Creates a new empty [`CollectedReferences`] with all categories initialized.
    const fn new() -> Self {
        Self {
            use_statements: Vec::new(),
            type_refs: Vec::new(),
            value_refs: Vec::new(),
            macro_calls: Vec::new(),
        }
    }

    /// Consumes the collection, yielding all references in a consistent order.
    ///
    /// Takes `self` by value so the collected references are moved out rather
    /// than cloned — the visitor is always discarded once its references have
    /// been drained.
    pub(super) fn into_all(self) -> impl Iterator<Item = TypeReference> {
        self.use_statements
            .into_iter()
            .chain(self.type_refs)
            .chain(self.value_refs)
            .chain(self.macro_calls)
    }
}

/// Visitor for extracting type references from module AST.
pub(super) struct ModuleVisitor {
    /// Module name relative to its target (e.g., "foo::bar"), for logging.
    /// Empty for a target root.
    module_name: String,

    /// Module path as segments for resolving relative paths (e.g., `["foo", "bar"]`).
    /// Used to convert `self::` and `super::` references to absolute `crate::` paths.
    module_path: Vec<String>,

    /// Known direct child module names for this module.
    /// Used to recognise bare internal paths (e.g. `format::deps_cmd::build_edges()`)
    /// in expressions, types, patterns, and macro invocations.
    children: HashSet<String>,

    /// Crate-root top-level module names, for edition-2015-style bare sibling
    /// resolution (e.g. `inline_modules::inner::greet()` reached via `use super::*;`
    /// inside `#[cfg(test)] mod tests`). Checked in addition to `children` everywhere
    /// except macro invocation paths, where a bare single-segment name is a macro
    /// name (e.g. `format!`), not a module reference — matching it against
    /// `root_children` would misclassify `format!()` as a reference to a crate-root
    /// module literally named `format`.
    root_children: HashSet<String>,

    /// Collected type references found in this module, grouped by syntactic role.
    /// All relative paths are resolved to absolute paths before being added.
    pub(super) references: CollectedReferences,

    /// Crate name of the package's library, for recognising paths that reach
    /// it from another target: `use crawk::version`, `crawk::version::NAME`.
    /// `None` for a package without a library.
    crate_name: Option<String>,

    /// Maps imported short names to `(prefix, path_segments)`.
    /// Built on-the-fly from `use` statements during traversal.
    /// - `use crate::version;` → `"version" → (Crate, ["version"])`
    /// - `use crawk::version;` → `"version" → (None, ["crawk", "version"])`
    imported_modules: HashMap<String, (PathPrefix, Vec<String>)>,
}

impl ModuleVisitor {
    /// Creates a new [`ModuleVisitor`] for the module `module_name`, relative to
    /// its target: empty for a target root.
    ///
    /// The module path for relative-reference resolution is derived from `module_name`
    /// by splitting on `::`.
    ///
    /// `children` contains the names of direct child modules declared via `mod` in
    /// this module. Bare paths whose first segment matches a child are recognised
    /// as internal references (e.g. `format::deps_cmd::build_edges()`).
    ///
    /// `crate_name` is the library's crate name: paths led by it
    /// (`crawk::version::NAME`) are internal references, and imports through it
    /// (`use crawk::version`) resolve the paths they lead. Pass `None` for a
    /// package without a library.
    pub(super) fn new(
        module_name: impl Into<String>,
        children: HashSet<String>,
        root_children: HashSet<String>,
        crate_name: Option<String>,
    ) -> Self {
        let module_name = module_name.into();
        let module_path: Vec<String> = if module_name.is_empty() {
            vec![]
        } else {
            module_name.split("::").map(String::from).collect()
        };

        Self {
            module_name,
            module_path,
            children,
            root_children,
            references: CollectedReferences::new(),
            crate_name,
            imported_modules: HashMap::new(),
        }
    }

    /// Checks if a syn::Path is an internal crate reference.
    /// Returns true if the path starts with `crate::`, `self::` or `super::`, or
    /// if a *multi-segment* path is led by a known child module name, (when
    /// `include_root` is set) a crate-root top-level module name, or the
    /// library's crate name (`crawk::ModuleInfo::target`).
    ///
    /// The name checks require more than one segment because modules and
    /// crates aren't values, types or macros: a bare single-segment path is a
    /// local variable, parameter, function or macro (`child` in `child.len()`,
    /// `child()`, `format!`), never a reference to a same-named child module,
    /// crate-root module or crate. A single-segment *import* (`use child as c;`)
    /// does name the module, but use-trees do not come through here — they are
    /// filtered when the references are collected. The crate-name check ignores
    /// `include_root`: a multi-segment macro path (`crawk::my_macro!`) does name
    /// the library.
    fn is_internal_path(&self, path: &syn::Path, include_root: bool) -> bool {
        path.segments.first().is_some_and(|first_segment| {
            self.is_internal_head(
                &first_segment.ident.to_string(),
                path.segments.len(),
                include_root,
            )
        })
    }

    /// Internal-path test on a path's first segment and length.
    ///
    /// Kept separate from [`Self::is_internal_path`] so both the `syn::Path` and
    /// the raw-segment entry points share one rule, and so the check stays cheap:
    /// external paths (`std::fmt`, `tracing::info`) are rejected on the first
    /// identifier alone, before any per-segment allocation.
    fn is_internal_head(&self, first: &str, len: usize, include_root: bool) -> bool {
        matches!(
            first,
            PATH_QUALIFIER_CRATE | PATH_QUALIFIER_SELF | PATH_QUALIFIER_SUPER
        ) || (len > 1
            && (self.children.contains(first)
                || (include_root && self.root_children.contains(first))
                || self.crate_name.as_deref() == Some(first)))
    }

    /// Checks if a path is led by a name imported from the current crate.
    ///
    /// Requires more than one segment: a lone imported name (`make()` after
    /// `use crate::a::make;`) would only repeat the `use` item's own reference,
    /// and a local binding can shadow it. A leading `::` names an extern crate,
    /// never an import.
    fn is_imported_path(&self, path: &syn::Path) -> bool {
        path.leading_colon.is_none()
            && path.segments.len() > 1
            && path.segments.first().is_some_and(|first_segment| {
                self.imported_modules
                    .contains_key(&first_segment.ident.to_string())
            })
    }

    /// Builds a TypeReference from a syn::Path if it's an internal crate reference
    /// or is led by a name imported from the crate.
    ///
    /// Internal heads come first, so a name that is both an import and a child or
    /// top-level module is read as the module.
    ///
    /// `include_root` widens matching to crate-root top-level modules; pass `false`
    /// for macro invocation paths, where a bare name is in the macro namespace, not
    /// the module namespace (see [`Self::root_children`]).
    fn build_reference(&self, path: &syn::Path, include_root: bool) -> Option<TypeReference> {
        let is_internal = self.is_internal_path(path, include_root);
        if !is_internal && !self.is_imported_path(path) {
            return None;
        }

        let segments: Vec<String> = path
            .segments
            .iter()
            .map(|segment| segment.ident.to_string())
            .collect();

        if is_internal {
            self.reference_from_segments(segments)
        } else {
            self.resolve_via_import(&segments)
        }
    }

    /// Builds a resolved [`TypeReference`] from already-filtered path segments.
    ///
    /// Strips the leading qualifier run via [`split_path_prefix`] and resolves
    /// the relative prefix against the current module path. Returns `None` for a
    /// path made of qualifiers only (`super::super`), which names no item.
    fn reference_from_segments(&self, mut segments: Vec<String>) -> Option<TypeReference> {
        let (prefix, start) = split_path_prefix(&segments);
        segments.drain(..start);

        if segments.is_empty() {
            return None;
        }

        Some(resolve_reference(
            TypeReference::new(segments).with_prefix(prefix),
            &self.module_path,
        ))
    }

    /// Builds a [`TypeReference`] from raw path segments (e.g. `["version", "VERSION"]`).
    ///
    /// Used for paths extracted from opaque token streams (macro arguments, attribute
    /// values) where no `syn::Path` is available. Applies the same internal-path
    /// filtering, prefix resolution and import fallback as [`Self::build_reference`].
    ///
    /// Requires at least two segments — mirrors [`Self::is_internal_path`]'s guard
    /// against a bare single-segment name (e.g. a local variable `cache`) colliding
    /// with a same-named crate-root module. The single current caller
    /// (`extract_paths_from_tokens`) already enforces this before calling in, but
    /// the guard is duplicated here so the function is self-defending for any
    /// future caller.
    fn build_reference_from_segments(&self, segments: &[String]) -> Option<TypeReference> {
        if segments.len() < 2 {
            return None;
        }

        if segments
            .first()
            .is_some_and(|first| self.is_internal_head(first, segments.len(), true))
        {
            self.reference_from_segments(segments.to_vec())
        } else {
            self.resolve_via_import(segments)
        }
    }

    /// Records an import in `imported_modules` if it originates from the current crate.
    ///
    /// Recognises imports via `crate::`, `self::`, `super::`, and the bare crate
    /// name of the library (e.g., `use crawk::version` where `crawk` is
    /// `self.crate_name`).
    /// Stores `(prefix, segments)` so that `resolve_via_import` can reconstruct
    /// the reference with the correct prefix:
    /// - `use crate::version` → `(Crate, ["version"])` → `crate::version::NAME`
    /// - `use crawk::version` → `(None, ["crawk", "version"])` → `crawk::version::NAME`
    fn try_record_import(
        &mut self,
        imported_name: String,
        segments: &[String],
        prefix: PathPrefix,
    ) {
        let entry = match prefix {
            PathPrefix::Crate => Some((PathPrefix::Crate, segments.to_vec())),
            PathPrefix::SelfModule => {
                let mut abs = self.module_path.clone();
                abs.extend(segments.iter().cloned());
                Some((PathPrefix::Crate, abs))
            }
            PathPrefix::Super(levels) => {
                if self.module_path.len() >= levels {
                    let mut abs = self.module_path[..self.module_path.len() - levels].to_vec();
                    abs.extend(segments.iter().cloned());
                    Some((PathPrefix::Crate, abs))
                } else {
                    None
                }
            }
            PathPrefix::None => self.crate_name.as_ref().and_then(|name| {
                if segments.first().is_some_and(|s| s == name) {
                    // Keep full path including crate name for cross-target display
                    Some((PathPrefix::None, segments.to_vec()))
                } else {
                    None
                }
            }),
        };

        if let Some((pfx, path)) = entry
            && !path.is_empty()
        {
            self.imported_modules.insert(imported_name, (pfx, path));
        }
    }

    /// Records every import a `use` group item brings in, however deep it nests.
    ///
    /// `prefix` and `path_prefix` are the path leading to the group. `self` names
    /// the module the group belongs to: `a::b::{self}` imports `b`, and
    /// `a::b::{self as c}` imports the same module as `c`.
    fn record_group_import(
        &mut self,
        item: &UseTree,
        mut prefix: Vec<String>,
        path_prefix: PathPrefix,
    ) {
        match item {
            UseTree::Name(n) if n.ident == PATH_QUALIFIER_SELF => {
                if let Some(module) = prefix.last().cloned() {
                    self.try_record_import(module, &prefix, path_prefix);
                }
            }
            UseTree::Name(n) => {
                let name = n.ident.to_string();
                prefix.push(name.clone());
                self.try_record_import(name, &prefix, path_prefix);
            }
            UseTree::Rename(r) => {
                if r.ident != PATH_QUALIFIER_SELF {
                    prefix.push(r.ident.to_string());
                }
                self.try_record_import(r.rename.to_string(), &prefix, path_prefix);
            }
            UseTree::Path(p) => {
                let (prefix, path_prefix) =
                    resolve_path_segment(&p.ident.to_string(), prefix, path_prefix);
                self.record_group_import(&p.tree, prefix, path_prefix);
            }
            UseTree::Group(g) => {
                for nested in &g.items {
                    self.record_group_import(nested, prefix.clone(), path_prefix);
                }
            }
            UseTree::Glob(_) => {}
        }
    }

    /// Resolves a path via the import alias map.
    ///
    /// If the first segment matches an imported name, replaces it with the stored
    /// path and prefix. Cross-target imports (via crate name) keep `PathPrefix::None`
    /// so they display as `crawk::version::NAME`; same-target imports use `PathPrefix::Crate`
    /// so they display as `crate::version::NAME`.
    fn resolve_via_import(&self, segments: &[String]) -> Option<TypeReference> {
        let (prefix, imported_path) = self.imported_modules.get(&segments[0])?;
        let mut full_segments = imported_path.clone();
        full_segments.extend(segments[1..].iter().cloned());

        Some(TypeReference::new(full_segments).with_prefix(*prefix))
    }

    /// Extracts internal crate path references from an opaque [`TokenStream`].
    ///
    /// Scans for `Ident :: Ident [:: Ident]*` patterns — sequences of identifiers
    /// separated by `::` punctuation. Each collected path is checked against the
    /// internal-path filter; external paths (e.g. `std::fmt`) are discarded.
    ///
    /// Recursively descends into grouped tokens (`()`, `[]`, `{}`) to find nested
    /// paths (e.g. inside `vec![crate::foo::bar()]`).
    ///
    /// This enables dependency detection inside macro arguments and attribute values
    /// where `syn::Visit` does not traverse (token streams are opaque to the visitor).
    fn extract_paths_from_tokens(&mut self, tokens: &TokenStream) {
        let mut iter = tokens.clone().into_iter().peekable();

        while let Some(token) = iter.next() {
            match token {
                TokenTree::Ident(ref ident) => {
                    let mut segments = vec![ident.to_string()];

                    // Collect :: Ident sequences
                    loop {
                        // Check for first ':' with Joint spacing (start of ::)
                        let is_path_sep = matches!(
                            iter.peek(),
                            Some(TokenTree::Punct(p)) if p.as_char() == ':' && p.spacing() == Spacing::Joint
                        );
                        if !is_path_sep {
                            break;
                        }
                        iter.next(); // consume first ':'
                        // Verify the joined token completes '::'; anything else
                        // (e.g. ':=') is not a path separator.
                        if !matches!(
                            iter.peek(),
                            Some(TokenTree::Punct(p)) if p.as_char() == ':'
                        ) {
                            break;
                        }
                        iter.next(); // consume second ':'

                        // Expect Ident after ::
                        if let Some(TokenTree::Ident(next_ident)) = iter.peek() {
                            segments.push(next_ident.to_string());
                            iter.next(); // consume ident
                        } else {
                            break;
                        }
                    }

                    if segments.len() >= 2
                        && let Some(r) = self.build_reference_from_segments(&segments)
                    {
                        self.references.value_refs.push(r);
                    }
                }
                TokenTree::Group(group) => {
                    self.extract_paths_from_tokens(&group.stream());
                }
                _ => {}
            }
        }
    }

    /// Recursively walks a `use` tree and pushes resolved [`TypeReference`]s into
    /// `self.references.use_statements`.
    ///
    /// `prefix` accumulates path segments seen so far; `path_prefix` tracks any
    /// leading keyword (`crate`, `self`, `super`) encountered during traversal.
    fn process_use_tree(&mut self, tree: &UseTree, prefix: Vec<String>, path_prefix: PathPrefix) {
        match tree {
            UseTree::Path(p) => {
                let (new_prefix, new_path_prefix) =
                    resolve_path_segment(&p.ident.to_string(), prefix, path_prefix);
                self.process_use_tree(&p.tree, new_prefix, new_path_prefix);
            }

            UseTree::Name(n) => {
                let imported_name = n.ident.to_string();
                let mut segments = prefix;
                segments.push(imported_name.clone());

                self.try_record_import(imported_name, &segments, path_prefix);

                let reference = resolve_reference(
                    TypeReference::new(segments).with_prefix(path_prefix),
                    &self.module_path,
                );
                self.references.use_statements.push(reference);
            }

            UseTree::Rename(r) => {
                let alias = r.rename.to_string();
                let mut segments = prefix;
                segments.push(r.ident.to_string());

                self.try_record_import(alias.clone(), &segments, path_prefix);

                let reference = resolve_reference(
                    TypeReference::new(segments)
                        .with_prefix(path_prefix)
                        .with_alias(alias),
                    &self.module_path,
                );
                self.references.use_statements.push(reference);
            }

            UseTree::Glob(_) => {
                let reference = resolve_reference(
                    TypeReference::new(prefix)
                        .with_prefix(path_prefix)
                        .with_glob(),
                    &self.module_path,
                );
                self.references.use_statements.push(reference);
            }

            // Braces open the tree (`use {crate::a::X, std::fmt};`): the items share
            // no path, so each is a `use` tree of its own, with its own qualifier.
            UseTree::Group(g) if prefix.is_empty() && path_prefix == PathPrefix::None => {
                for item in &g.items {
                    self.process_use_tree(item, Vec::new(), PathPrefix::None);
                }
            }

            UseTree::Group(g) => {
                // Record individual imports from group items
                for item in &g.items {
                    self.record_group_import(item, prefix.clone(), path_prefix);
                }

                let group_items = self.convert_group(&g.items);

                let reference = resolve_reference(
                    TypeReference::new(prefix)
                        .with_prefix(path_prefix)
                        .with_group(group_items),
                    &self.module_path,
                );
                self.references.use_statements.push(reference);
            }
        }
    }

    fn convert_group(
        &self,
        items: &syn::punctuated::Punctuated<UseTree, syn::token::Comma>,
    ) -> Vec<GroupItem> {
        items
            .iter()
            .map(|item| self.convert_use_tree(item))
            .collect()
    }

    fn convert_use_tree(&self, tree: &UseTree) -> GroupItem {
        match tree {
            UseTree::Name(n) => {
                let ident = n.ident.to_string();
                if ident == PATH_QUALIFIER_SELF {
                    GroupItem::SelfItem { alias: None }
                } else {
                    GroupItem::Simple(ident)
                }
            }

            UseTree::Rename(r) => {
                let ident = r.ident.to_string();
                let alias = r.rename.to_string();
                if ident == PATH_QUALIFIER_SELF {
                    GroupItem::SelfItem { alias: Some(alias) }
                } else {
                    GroupItem::Aliased { name: ident, alias }
                }
            }

            UseTree::Glob(_) => GroupItem::Glob,

            UseTree::Path(p) => {
                let mut prefix = vec![p.ident.to_string()];
                let mut current = &*p.tree;

                // Flatten nested paths
                while let UseTree::Path(inner) = current {
                    prefix.push(inner.ident.to_string());
                    current = &*inner.tree;
                }

                match current {
                    UseTree::Group(g) => GroupItem::Nested {
                        prefix,
                        items: self.convert_group(&g.items),
                    },
                    UseTree::Name(n) => GroupItem::Nested {
                        prefix,
                        items: vec![GroupItem::Simple(n.ident.to_string())],
                    },
                    UseTree::Rename(r) => {
                        prefix.push(r.ident.to_string());
                        GroupItem::Nested {
                            prefix: prefix[..prefix.len() - 1].to_vec(),
                            items: vec![GroupItem::Aliased {
                                name: r.ident.to_string(),
                                alias: r.rename.to_string(),
                            }],
                        }
                    }
                    UseTree::Glob(_) => GroupItem::Nested {
                        prefix,
                        items: vec![GroupItem::Glob],
                    },
                    UseTree::Path(_) => GroupItem::Nested {
                        prefix,
                        items: Vec::new(),
                    },
                }
            }

            UseTree::Group(g) => GroupItem::Nested {
                prefix: Vec::new(),
                items: self.convert_group(&g.items),
            },
        }
    }
}

impl<'ast> Visit<'ast> for ModuleVisitor {
    /// Visit attributes - extracts internal paths from attribute arguments.
    ///
    /// Handles `#[command(version = version::VERSION)]` and similar patterns
    /// where paths appear inside attribute token streams that `syn::Visit`
    /// normally treats as opaque.
    fn visit_attribute(&mut self, attr: &'ast syn::Attribute) {
        if let syn::Meta::List(meta_list) = &attr.meta {
            self.extract_paths_from_tokens(&meta_list.tokens);
        }
        syn::visit::visit_attribute(self, attr);
    }

    /// Visit expression paths - captures paths in expressions like `crate::foo::bar()`
    fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
        if let Some(r) = self.build_reference(&node.path, true) {
            self.references.value_refs.push(r);
        }
        syn::visit::visit_expr_path(self, node);
    }

    /// Visit struct expressions - captures struct literal construction
    fn visit_expr_struct(&mut self, node: &'ast syn::ExprStruct) {
        if let Some(r) = self.build_reference(&node.path, true) {
            self.references.value_refs.push(r);
        }
        syn::visit::visit_expr_struct(self, node);
    }

    /// Visit impl items - captures impl blocks
    fn visit_item_impl(&mut self, node: &'ast syn::ItemImpl) {
        // Check the trait being implemented (if any)
        if let Some((trait_path, _)) = &node.trait_
            && let Some(r) = self.build_reference(trait_path, true)
        {
            self.references.type_refs.push(r);
        }
        syn::visit::visit_item_impl(self, node);
    }

    /// Nested `mod x { ... }` items are not visited.
    ///
    /// The items visited are the analysed module's own body: a whole file for
    /// a file module or a target root, or the body `descend_inline_module`
    /// found for an inline module (see `parser/mod.rs`). Every nested inline
    /// module in it is a child, discovered and parsed on its own — a
    /// `#[cfg(test)]` one only with `-t` — so descending into it would credit
    /// its references to this module as well.
    fn visit_item_mod(&mut self, i: &'ast ItemMod) {
        debug!(
            "Skipping nested module '{}' of '{}'",
            i.ident, self.module_name
        );
    }

    fn visit_item_use(&mut self, node: &'ast ItemUse) {
        self.process_use_tree(&node.tree, Vec::new(), PathPrefix::None);
    }

    /// Visit macro invocations - captures macro paths and argument paths.
    ///
    /// In addition to the macro's own path, scans the macro's token stream
    /// for internal crate paths (e.g. `info!("...", version::NAME)`).
    fn visit_macro(&mut self, node: &'ast syn::Macro) {
        if let Some(r) = self.build_reference(&node.path, false) {
            self.references.macro_calls.push(r);
        }
        self.extract_paths_from_tokens(&node.tokens);
        syn::visit::visit_macro(self, node);
    }

    /// Visit pattern structs - captures struct patterns in match arms
    fn visit_pat_struct(&mut self, node: &'ast syn::PatStruct) {
        if let Some(r) = self.build_reference(&node.path, true) {
            self.references.value_refs.push(r);
        }
        syn::visit::visit_pat_struct(self, node);
    }

    /// Visit pattern tuple structs - captures tuple struct patterns
    fn visit_pat_tuple_struct(&mut self, node: &'ast syn::PatTupleStruct) {
        if let Some(r) = self.build_reference(&node.path, true) {
            self.references.value_refs.push(r);
        }
        syn::visit::visit_pat_tuple_struct(self, node);
    }

    /// Visit trait bounds - captures trait bounds in generics
    fn visit_trait_bound(&mut self, node: &'ast syn::TraitBound) {
        if let Some(r) = self.build_reference(&node.path, true) {
            self.references.type_refs.push(r);
        }
        syn::visit::visit_trait_bound(self, node);
    }

    /// Visit type paths - captures type annotations like `let x: crate::Foo`
    fn visit_type_path(&mut self, node: &'ast syn::TypePath) {
        if let Some(r) = self.build_reference(&node.path, true) {
            self.references.type_refs.push(r);
        }
        // The default visit descends into `node.qself` (e.g. the `crate::Foo`
        // in `<crate::Foo as Trait>::Item`), so no manual qself visit is needed.
        syn::visit::visit_type_path(self, node);
    }
}

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::*;

    #[test]
    fn test_resolve_self_prefix() {
        let r = TypeReference::new(["foo", "Bar"]).with_self_prefix();
        let module_path = vec!["utils".to_owned(), "parser".to_owned()];
        let resolved = resolve_reference(r, &module_path);

        assert_eq!(resolved.prefix(), PathPrefix::Crate);
        assert_eq!(resolved.segments(), &["utils", "parser", "foo", "Bar"]);
        assert_eq!(resolved.to_path_string(), "crate::utils::parser::foo::Bar");
    }

    #[test]
    fn test_resolve_self_prefix_at_crate_root() {
        let r = TypeReference::new(["foo", "Bar"]).with_self_prefix();
        let module_path: Vec<String> = vec![];
        let resolved = resolve_reference(r, &module_path);

        assert_eq!(resolved.prefix(), PathPrefix::Crate);
        assert_eq!(resolved.segments(), &["foo", "Bar"]);
        assert_eq!(resolved.to_path_string(), "crate::foo::Bar");
    }

    #[test]
    fn test_resolve_super_single_level() {
        let r = TypeReference::new(["sibling", "Type"]).with_super(1);
        let module_path = vec!["parent".to_owned(), "child".to_owned()];
        let resolved = resolve_reference(r, &module_path);

        assert_eq!(resolved.prefix(), PathPrefix::Crate);
        assert_eq!(resolved.segments(), &["parent", "sibling", "Type"]);
        assert_eq!(resolved.to_path_string(), "crate::parent::sibling::Type");
    }

    #[test]
    fn test_resolve_super_multiple_levels() {
        let r = TypeReference::new(["ancestor", "Type"]).with_super(2);
        let module_path = vec!["a".to_owned(), "b".to_owned(), "c".to_owned()];
        let resolved = resolve_reference(r, &module_path);

        assert_eq!(resolved.prefix(), PathPrefix::Crate);
        assert_eq!(resolved.segments(), &["a", "ancestor", "Type"]);
        assert_eq!(resolved.to_path_string(), "crate::a::ancestor::Type");
    }

    #[test]
    fn test_resolve_super_at_crate_root() {
        let r = TypeReference::new(["foo", "Bar"]).with_super(1);
        let module_path: Vec<String> = vec![];
        let resolved = resolve_reference(r, &module_path);

        assert_eq!(resolved.prefix(), PathPrefix::Super(1));
        assert_eq!(resolved.segments(), &["foo", "Bar"]);
    }

    #[test]
    fn test_resolve_super_too_many_levels() {
        let r = TypeReference::new(["foo", "Bar"]).with_super(5);
        let module_path = vec!["a".to_owned(), "b".to_owned()];
        let resolved = resolve_reference(r, &module_path);

        assert_eq!(resolved.prefix(), PathPrefix::Super(5));
        assert_eq!(resolved.segments(), &["foo", "Bar"]);
    }

    #[test]
    fn test_resolve_crate_prefix_unchanged() {
        let r = TypeReference::new(["module", "Type"]).with_crate_prefix();
        let module_path = vec!["utils".to_owned()];
        let resolved = resolve_reference(r, &module_path);

        assert_eq!(resolved.prefix(), PathPrefix::Crate);
        assert_eq!(resolved.segments(), &["module", "Type"]);
        assert_eq!(resolved.to_path_string(), "crate::module::Type");
    }

    #[test]
    fn test_resolve_no_prefix_unchanged() {
        let r = TypeReference::new(["std", "collections", "HashMap"]);
        let module_path = vec!["utils".to_owned()];
        let resolved = resolve_reference(r, &module_path);

        assert_eq!(resolved.prefix(), PathPrefix::None);
        assert_eq!(resolved.segments(), &["std", "collections", "HashMap"]);
        assert_eq!(resolved.to_path_string(), "std::collections::HashMap");
    }

    #[test]
    fn test_resolve_preserves_suffix() {
        let r = TypeReference::new(["foo", "Bar"])
            .with_self_prefix()
            .with_alias("MyBar");
        let module_path = vec!["utils".to_owned()];
        let resolved = resolve_reference(r, &module_path);

        assert_eq!(resolved.to_path_string(), "crate::utils::foo::Bar as MyBar");
    }

    #[test]
    fn test_resolve_with_glob() {
        let r = TypeReference::new(["foo"]).with_self_prefix().with_glob();
        let module_path = vec!["utils".to_owned()];
        let resolved = resolve_reference(r, &module_path);

        assert_eq!(resolved.to_path_string(), "crate::utils::foo::*");
    }

    // --- Module-filter descent tests ---

    #[test]
    fn nested_mod_matching_ancestor_segment_is_not_visited() {
        // Regression: when analyzing `foo::bar`, a nested `mod foo` whose name
        // coincides with an ancestor segment of the target must NOT be descended
        // into. Its references belong to the child submodule `foo::bar::foo`
        // (parsed separately), not to `foo::bar`.
        let code = r"
            mod foo { use crate::qux::Z; }
            mod other { use crate::qux::Q; }
        ";
        let syntax: syn::File = syn::parse_file(code).expect("parse");
        let mut v = ModuleVisitor::new("foo::bar", HashSet::new(), HashSet::new(), None);
        v.visit_file(&syntax);

        let paths: Vec<String> = v
            .references
            .into_all()
            .map(|r| r.to_path_string())
            .collect();
        assert!(
            paths.is_empty(),
            "child submodule references leaked into parent 'foo::bar': {paths:?}"
        );
    }

    #[test]
    fn qself_type_is_recorded_exactly_once() {
        // Regression: `<crate::foo::Bar as Trait>::Item` must push its qself
        // type `crate::foo::Bar` into `type_refs` only once. The manual qself
        // visit plus the default `visit_type_path` (which also descends the
        // qself) previously recorded it twice in the raw Vec.
        let code = r"
            type Alias = <crate::foo::Bar as Trait>::Item;
        ";
        let syntax: syn::File = syn::parse_file(code).expect("parse");
        let mut v = ModuleVisitor::new("", HashSet::new(), HashSet::new(), None);
        v.visit_file(&syntax);

        let count = v
            .references
            .type_refs
            .iter()
            .filter(|r| r.to_path_string() == "crate::foo::Bar")
            .count();
        assert_eq!(
            count, 1,
            "qself type recorded {count} times, expected exactly 1"
        );
    }

    // --- Token stream path extraction tests ---

    fn visitor_with_children(children: &[&str]) -> ModuleVisitor {
        let children = children.iter().map(|s| (*s).to_owned()).collect();
        ModuleVisitor::new("test_mod", children, HashSet::new(), None)
    }

    fn visitor_with_root_children(root_children: &[&str]) -> ModuleVisitor {
        let root_children = root_children.iter().map(|s| (*s).to_owned()).collect();
        ModuleVisitor::new("test_mod", HashSet::new(), root_children, None)
    }

    fn tokens(code: &str) -> TokenStream {
        code.parse().expect("failed to parse token stream")
    }

    #[test]
    fn test_extract_crate_path_from_tokens() {
        let mut v = visitor_with_children(&[]);
        v.extract_paths_from_tokens(&tokens("foo, crate::version::VERSION, bar"));

        assert_eq!(v.references.value_refs.len(), 1);
        assert_eq!(
            v.references.value_refs[0].to_path_string(),
            "crate::version::VERSION"
        );
    }

    #[test]
    fn test_extract_child_module_path_from_tokens() {
        let mut v = visitor_with_children(&["version"]);
        v.extract_paths_from_tokens(&tokens("version::NAME"));

        assert_eq!(v.references.value_refs.len(), 1);
        assert_eq!(v.references.value_refs[0].to_path_string(), "version::NAME");
    }

    #[test]
    fn test_extract_skips_external_paths() {
        let mut v = visitor_with_children(&["version"]);
        v.extract_paths_from_tokens(&tokens("std::fmt::Display, tracing::info"));

        assert_eq!(v.references.value_refs, Vec::<TypeReference>::new());
    }

    #[test]
    fn test_extract_skips_lone_ident() {
        let mut v = visitor_with_children(&["version"]);
        v.extract_paths_from_tokens(&tokens("version"));

        assert_eq!(v.references.value_refs, Vec::<TypeReference>::new());
    }

    #[test]
    fn test_extract_skips_joint_colon_not_completing_path_sep() {
        // `:=` inside macro tokens must not be misread as `::`.
        // The first `:` is Joint-spaced but the following `=` does not complete
        // a `::` separator, so `qux:=Z2` must not yield a phantom `qux::Z2`.
        let mut v = visitor_with_children(&["qux"]);
        v.extract_paths_from_tokens(&tokens("qux:=Z2"));

        assert_eq!(v.references.value_refs, Vec::<TypeReference>::new());
    }

    // --- root_children collision guard tests ---

    #[test]
    fn test_build_reference_from_segments_rejects_single_segment_root_child() {
        // Self-defense: even called directly (bypassing extract_paths_from_tokens's
        // own segments.len() >= 2 guard), a lone name must not match root_children —
        // guards against e.g. a bare local variable `cache` colliding with a
        // crate-root module literally named `cache`.
        let v = visitor_with_root_children(&["cache"]);
        assert!(
            v.build_reference_from_segments(&["cache".to_owned()])
                .is_none()
        );
    }

    #[test]
    fn test_build_reference_from_segments_accepts_multi_segment_root_child() {
        // Regression guard: the fix must not break legitimate multi-segment matches.
        let v = visitor_with_root_children(&["version"]);
        let r = v.build_reference_from_segments(&["version".to_owned(), "NAME".to_owned()]);
        assert_eq!(r.unwrap().to_path_string(), "version::NAME");
    }

    #[test]
    fn test_is_internal_path_root_children_requires_multi_segment() {
        let v = visitor_with_root_children(&["cache"]);
        let path: syn::Path = syn::parse_str("cache").expect("valid path");
        assert!(!v.is_internal_path(&path, true));
    }

    // --- children collision guard tests ---

    #[test]
    fn test_is_internal_path_child_requires_multi_segment() {
        // A lone `child` is a value or a macro, never the module: modules
        // aren't values. `child::f` does go through the module.
        let v = visitor_with_children(&["child"]);
        let lone: syn::Path = syn::parse_str("child").expect("valid path");
        let qualified: syn::Path = syn::parse_str("child::f").expect("valid path");

        assert!(!v.is_internal_path(&lone, true));
        assert!(!v.is_internal_path(&lone, false));
        assert!(v.is_internal_path(&qualified, true));
        assert!(v.is_internal_path(&qualified, false));
    }

    #[test_case("fn f() -> usize { let child = vec![1]; child.len() }"; "local variable")]
    #[test_case("fn f(child: u8) -> u8 { child }"; "parameter")]
    #[test_case("struct S { child: u8 } fn f(child: u8) -> S { S { child } }"; "field init shorthand")]
    #[test_case("fn child() {} fn f() { child() }"; "function call")]
    #[test_case("fn f() -> String { child!() }"; "macro")]
    fn lone_name_of_a_child_module_is_not_a_reference(code: &str) {
        let syntax: syn::File = syn::parse_file(code).expect("parse");
        let mut v = visitor_with_children(&["child"]);
        v.visit_file(&syntax);

        let paths: Vec<String> = v
            .references
            .into_all()
            .map(|r| r.to_path_string())
            .collect();
        assert!(
            paths.is_empty(),
            "a lone name spelled like child module `child` became a reference: {paths:?}"
        );
    }

    #[test]
    fn single_segment_import_of_a_child_module_is_kept() {
        // `use child as c;` imports the module itself — a real reference, and it
        // comes through the use-tree, not through `is_internal_head`.
        let syntax: syn::File = syn::parse_file("use child as c;").expect("parse");
        let mut v = visitor_with_children(&["child"]);
        v.visit_file(&syntax);

        let uses: Vec<String> = v
            .references
            .use_statements
            .iter()
            .map(TypeReference::to_path_string)
            .collect();
        assert_eq!(uses, ["child as c"]);
    }

    #[test]
    fn test_is_internal_path_root_children_ignored_for_macros() {
        // include_root=false is what build_reference(path, false) passes for
        // macro invocation paths (format!(), etc.) — must not match even multi-segment.
        let v = visitor_with_root_children(&["format"]);
        let path: syn::Path = syn::parse_str("format::helper").expect("valid path");
        assert!(!v.is_internal_path(&path, false));
    }

    #[test]
    fn test_extract_paths_from_nested_groups() {
        let mut v = visitor_with_children(&[]);
        v.extract_paths_from_tokens(&tokens("(crate::foo::bar, (crate::baz::qux))"));

        assert_eq!(v.references.value_refs.len(), 2);
        assert_eq!(
            v.references.value_refs[0].to_path_string(),
            "crate::foo::bar"
        );
        assert_eq!(
            v.references.value_refs[1].to_path_string(),
            "crate::baz::qux"
        );
    }

    #[test]
    fn test_extract_self_path_from_tokens() {
        let mut v = visitor_with_children(&[]);
        v.extract_paths_from_tokens(&tokens("self::utils::helper"));

        assert_eq!(v.references.value_refs.len(), 1);
        assert_eq!(
            v.references.value_refs[0].to_path_string(),
            "crate::test_mod::utils::helper"
        );
    }

    #[test]
    fn test_extract_super_path_from_tokens() {
        let mut v = visitor_with_children(&[]);
        v.extract_paths_from_tokens(&tokens("super::sibling::Type"));

        assert_eq!(v.references.value_refs.len(), 1);
        // test_mod has 1 segment, super goes up 1 level
        assert_eq!(
            v.references.value_refs[0].to_path_string(),
            "crate::sibling::Type"
        );
    }

    #[test]
    fn test_extract_multiple_paths_from_tokens() {
        let mut v = visitor_with_children(&["version"]);
        v.extract_paths_from_tokens(&tokens("\"fmt\", version::NAME, version::VERSION"));

        assert_eq!(v.references.value_refs.len(), 2);
    }

    #[test]
    fn test_extract_preserves_duplicates() {
        let mut v = visitor_with_children(&["version"]);
        v.extract_paths_from_tokens(&tokens("version::NAME, version::NAME"));

        assert_eq!(v.references.value_refs.len(), 2);
    }

    // --- Import-aware token resolution tests ---

    fn visitor_with_crate_name(crate_name: &str) -> ModuleVisitor {
        ModuleVisitor::new(
            "test_mod",
            HashSet::new(),
            HashSet::new(),
            Some(crate_name.to_owned()),
        )
    }

    #[test]
    fn test_import_resolution_via_crate_name() {
        let code = r#"
            use myapp::version;
            fn foo() {
                info!("{}", version::NAME);
            }
        "#;
        let syntax: syn::File = syn::parse_file(code).expect("parse");
        let mut v = visitor_with_crate_name("myapp");
        v.visit_file(&syntax);

        let value_paths: Vec<String> = v
            .references
            .value_refs
            .iter()
            .map(TypeReference::to_path_string)
            .collect();
        assert!(
            value_paths.contains(&"myapp::version::NAME".to_owned()),
            "Expected myapp::version::NAME in {value_paths:?}"
        );
    }

    #[test]
    fn test_import_resolution_via_crate_prefix() {
        let code = r#"
            use crate::utils;
            fn foo() {
                debug!("{}", utils::helper());
            }
        "#;
        let syntax: syn::File = syn::parse_file(code).expect("parse");
        let mut v = visitor_with_crate_name("myapp");
        v.visit_file(&syntax);

        let value_paths: Vec<String> = v
            .references
            .value_refs
            .iter()
            .map(TypeReference::to_path_string)
            .collect();
        assert!(
            value_paths.contains(&"crate::utils::helper".to_owned()),
            "Expected crate::utils::helper in {value_paths:?}"
        );
    }

    #[test]
    fn test_import_resolution_with_alias() {
        let code = r#"
            use myapp::version as ver;
            fn foo() {
                println!("{}", ver::NAME);
            }
        "#;
        let syntax: syn::File = syn::parse_file(code).expect("parse");
        let mut v = visitor_with_crate_name("myapp");
        v.visit_file(&syntax);

        let value_paths: Vec<String> = v
            .references
            .value_refs
            .iter()
            .map(TypeReference::to_path_string)
            .collect();
        assert!(
            value_paths.contains(&"myapp::version::NAME".to_owned()),
            "Expected myapp::version::NAME in {value_paths:?}"
        );
    }

    #[test]
    fn test_import_resolution_from_group() {
        let code = r#"
            use myapp::{version, model};
            fn foo() {
                info!("{}", version::NAME);
                debug!("{}", model::Type);
            }
        "#;
        let syntax: syn::File = syn::parse_file(code).expect("parse");
        let mut v = visitor_with_crate_name("myapp");
        v.visit_file(&syntax);

        let value_paths: Vec<String> = v
            .references
            .value_refs
            .iter()
            .map(TypeReference::to_path_string)
            .collect();
        assert!(
            value_paths.contains(&"myapp::version::NAME".to_owned()),
            "Expected myapp::version::NAME in {value_paths:?}"
        );
        assert!(
            value_paths.contains(&"myapp::model::Type".to_owned()),
            "Expected myapp::model::Type in {value_paths:?}"
        );
    }

    #[test]
    fn test_import_resolution_skips_external() {
        let code = r#"
            use serde::Serialize;
            fn foo() {
                info!("{}", Serialize::something);
            }
        "#;
        let syntax: syn::File = syn::parse_file(code).expect("parse");
        let mut v = visitor_with_crate_name("myapp");
        v.visit_file(&syntax);

        assert!(
            v.references.value_refs.is_empty(),
            "External imports should not resolve: {:?}",
            v.references
                .value_refs
                .iter()
                .map(TypeReference::to_path_string)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_import_resolution_no_crate_name() {
        let code = r#"
            use myapp::version;
            fn foo() {
                info!("{}", version::NAME);
            }
        "#;
        let syntax: syn::File = syn::parse_file(code).expect("parse");
        let mut v = ModuleVisitor::new("test_mod", HashSet::new(), HashSet::new(), None);
        v.visit_file(&syntax);

        // Without crate_name, version::NAME should not resolve
        assert!(
            v.references.value_refs.is_empty(),
            "Without crate_name, should not resolve imported names"
        );
    }

    // --- Crate-name paths outside `use` items ---

    /// Every reference the visitor records for `code`, as path strings.
    fn recorded_paths(mut v: ModuleVisitor, code: &str) -> Vec<String> {
        let syntax: syn::File = syn::parse_file(code).expect("parse");
        v.visit_file(&syntax);
        v.references
            .into_all()
            .map(|r| r.to_path_string())
            .collect()
    }

    #[test_case("fn f() { myapp::render::draw(); }", "myapp::render::draw"; "function call")]
    #[test_case("fn f() { let _ = myapp::shapes::Circle; }", "myapp::shapes::Circle"; "unit struct value")]
    #[test_case("fn f() { let _ = myapp::shapes::Point { x: 0 }; }", "myapp::shapes::Point"; "struct literal")]
    #[test_case("fn f(_: myapp::shapes::Square) {}", "myapp::shapes::Square"; "type annotation")]
    #[test_case("fn f<T: myapp::render::Draw>() {}", "myapp::render::Draw"; "trait bound")]
    #[test_case("impl myapp::render::Draw for Foo {}", "myapp::render::Draw"; "implemented trait")]
    #[test_case("fn f(s: S) { let myapp::shapes::Point { .. } = s; }", "myapp::shapes::Point"; "struct pattern")]
    #[test_case("fn f() { println!(\"{}\", myapp::render::LABEL); }", "myapp::render::LABEL"; "macro argument")]
    #[test_case("#[command(version = myapp::version::VERSION)] struct Cli;", "myapp::version::VERSION"; "attribute argument")]
    #[test_case("fn f() { myapp::macros::trace!(); }", "myapp::macros::trace"; "macro invocation path")]
    fn crate_name_path_is_recorded_outside_use(code: &str, expected: &str) {
        let paths = recorded_paths(visitor_with_crate_name("myapp"), code);

        assert!(
            paths.contains(&expected.to_owned()),
            "Expected {expected} in {paths:?}"
        );
    }

    #[test]
    fn lone_crate_name_is_not_a_crate_path() {
        // A single segment is a local binding that shares the crate's name —
        // the same rule crate-root module names follow.
        let paths = recorded_paths(
            visitor_with_crate_name("myapp"),
            "fn f(myapp: u8) -> u8 { myapp }",
        );

        assert_eq!(paths, Vec::<String>::new());
    }

    #[test]
    fn crate_name_path_is_external_without_a_crate_name() {
        // A package without a library hands the visitor no crate name, so its
        // own name leads nowhere internal.
        let v = ModuleVisitor::new("test_mod", HashSet::new(), HashSet::new(), None);
        let paths = recorded_paths(v, "fn f() { myapp::render::draw(); }");

        assert_eq!(paths, Vec::<String>::new());
    }

    // --- Imported names in every path position ---

    /// A module `test_mod` with a child `kid` beside a top-level module `top`,
    /// in a package whose library is `myapp`.
    fn importing_visitor() -> ModuleVisitor {
        ModuleVisitor::new(
            "test_mod",
            HashSet::from(["kid".to_owned()]),
            HashSet::from(["top".to_owned()]),
            Some("myapp".to_owned()),
        )
    }

    /// References recorded for `code` besides its `use` items.
    fn paths_outside_use(code: &str) -> Vec<String> {
        let syntax: syn::File = syn::parse_file(code).expect("parse");
        let mut v = importing_visitor();
        v.visit_file(&syntax);
        v.references.use_statements.clear();
        v.references
            .into_all()
            .map(|r| r.to_path_string())
            .collect()
    }

    #[test_case("use crate::a::b; fn f() { b::make(); }", "crate::a::b::make"; "function call")]
    #[test_case("use crate::a::b; fn f() { let _ = b::LIMIT; }", "crate::a::b::LIMIT"; "constant")]
    #[test_case("use crate::a::b; fn f(_: b::X) {}", "crate::a::b::X"; "type annotation")]
    #[test_case("use crate::a::b; fn f<T: b::Draw>() {}", "crate::a::b::Draw"; "trait bound")]
    #[test_case("use crate::a::b; impl b::Draw for Foo {}", "crate::a::b::Draw"; "implemented trait")]
    #[test_case("use crate::a::b; fn f() { let _ = b::P { x: 0 }; }", "crate::a::b::P"; "struct literal")]
    #[test_case("use crate::a::b; fn f(s: S) { let b::P { .. } = s; }", "crate::a::b::P"; "struct pattern")]
    #[test_case("use crate::a::b; fn f(s: S) { let b::T(_) = s; }", "crate::a::b::T"; "tuple struct pattern")]
    #[test_case("use crate::a::b; fn f() { b::trace!(); }", "crate::a::b::trace"; "macro invocation path")]
    #[test_case("use crate::a::b as c; fn f() { c::make(); }", "crate::a::b::make"; "aliased import")]
    #[test_case("use super::b; fn f() { b::make(); }", "crate::b::make"; "super import")]
    #[test_case("use myapp::render; fn f() { render::draw(); }", "myapp::render::draw"; "import through the crate name")]
    #[test_case("use crate::shapes::Circle; fn f() { Circle::new(); }", "crate::shapes::Circle::new"; "imported type")]
    #[test_case("use crate::x::io; fn f() { io::util::read(); }", "crate::x::io::util::read"; "path into a child of the import")]
    fn imported_name_resolves_in_every_path_position(code: &str, expected: &str) {
        assert_eq!(paths_outside_use(code), [expected]);
    }

    #[test_case("use crate::a::b::{self, X};", "b::make", "crate::a::b::make"; "self names the module")]
    #[test_case("use crate::a::b::{self as c};", "c::make", "crate::a::b::make"; "aliased self")]
    #[test_case("use crate::{a::b, top};", "b::make", "crate::a::b::make"; "nested path")]
    #[test_case("use crate::{a::b as c, top};", "c::make", "crate::a::b::make"; "aliased nested path")]
    #[test_case("use crate::{a::{b, c}, top};", "c::make", "crate::a::c::make"; "nested group")]
    #[test_case("use crate::{a::b::{self, X}, top};", "b::make", "crate::a::b::make"; "self in a nested group")]
    #[test_case("use super::{a::b};", "b::make", "crate::a::b::make"; "nested path under super")]
    #[test_case("use {crate::a::b, serde::Serialize};", "b::make", "crate::a::b::make"; "qualifier inside the braces")]
    #[test_case("use {{crate::a::b as c}, serde::Serialize};", "c::make", "crate::a::b::make"; "alias in braces inside braces")]
    #[test_case("use {crate::a::b::{self, X}, serde::Serialize};", "b::make", "crate::a::b::make"; "self in a group inside the braces")]
    fn group_import_resolves_in_code_and_tokens(import: &str, path: &str, expected: &str) {
        let code = format!("{import} fn f() {{ {path}(); }}");
        assert_eq!(paths_outside_use(&code), [expected], "expression");

        let code = format!("{import} fn f() {{ info!({path}()); }}");
        assert_eq!(paths_outside_use(&code), [expected], "macro argument");
    }

    /// References recorded for the `use` items in `code`, in source order.
    fn use_paths(code: &str) -> Vec<String> {
        let syntax: syn::File = syn::parse_file(code).expect("parse");
        let mut v = importing_visitor();
        v.visit_file(&syntax);
        v.references
            .use_statements
            .iter()
            .map(TypeReference::to_path_string)
            .collect()
    }

    #[test_case("use {crate::a::X, std::fmt};", &["crate::a::X", "std::fmt"]; "internal beside external")]
    #[test_case("use {{crate::a::X, std::fmt}, {{crate::b::Y}}};", &["crate::a::X", "std::fmt", "crate::b::Y"]; "nested braces")]
    #[test_case("use {crate::a::X as W, crate::b::Y as _};", &["crate::a::X as W", "crate::b::Y as _"]; "alias")]
    #[test_case("use {crate::a::*, crate::b::Y};", &["crate::a::*", "crate::b::Y"]; "glob")]
    #[test_case("use {self::kid::K, super::a::X};", &["crate::test_mod::kid::K", "crate::a::X"]; "self and super")]
    #[test_case("use {myapp::a::X, kid::K, kid as k};", &["myapp::a::X", "kid::K", "kid as k"]; "crate name and child module")]
    #[test_case("use {crate::{a::X, b::Y}, std::fmt};", &["crate::{a::X, b::Y}", "std::fmt"]; "group behind a qualifier inside")]
    fn use_that_starts_with_braces_records_each_item(code: &str, expected: &[&str]) {
        assert_eq!(use_paths(code), expected);
    }

    #[test_case("use crate::{a::X, b::Y};", "crate::{a::X, b::Y}"; "crate")]
    #[test_case("use self::{kid::K, X};", "crate::test_mod::{kid::K, X}"; "self keyword")]
    #[test_case("use super::{a::X, b::Y};", "crate::{a::X, b::Y}"; "super keyword")]
    fn group_behind_a_lone_qualifier_stays_one_reference(code: &str, expected: &str) {
        assert_eq!(use_paths(code), [expected]);
    }

    #[test_case("use serde::de; fn f(_: de::Error) { de::value(); }"; "external module")]
    #[test_case("use serde::{de::{self, Error}, ser}; fn f(_: Error::A) { de::value(); ser::go(); }"; "external group")]
    #[test_case("use crate::a::make; fn f() { make(); }"; "lone imported function")]
    #[test_case("use crate::a::X; fn f(_: X) {}"; "lone imported type")]
    #[test_case("use crate::a::trace; fn f() { trace!(); }"; "lone imported macro")]
    #[test_case("use crate::a::b; fn f() { ::b::make(); }"; "path to an extern crate")]
    #[test_case("use crate::a::*; fn f() { b::make(); }"; "glob import")]
    fn import_adds_no_reference(code: &str) {
        assert_eq!(paths_outside_use(code), Vec::<String>::new());
    }

    #[test_case("use crate::a::kid; fn f() { kid::make(); }", "kid::make"; "child module")]
    #[test_case("use crate::a::top; fn f() { top::make(); }", "top::make"; "top-level module")]
    fn module_name_wins_over_an_import(code: &str, expected: &str) {
        assert_eq!(paths_outside_use(code), [expected]);
    }

    #[test_case("b::X", Some("crate::a::b::X"); "imported name")]
    #[test_case("b", None; "lone imported name")]
    #[test_case("de::X", None; "external import")]
    fn imported_name_resolves_alike_in_syntax_tree_and_tokens(path: &str, expected: Option<&str>) {
        let imports: syn::File =
            syn::parse_str("use crate::a::b; use serde::de;").expect("valid use items");
        let mut v = importing_visitor();
        v.visit_file(&imports);
        let parsed: syn::Path = syn::parse_str(path).expect("valid path");

        let via_syn = v.build_reference(&parsed, true);
        let via_tokens = v.build_reference_from_segments(&segments(path));

        assert_eq!(
            via_syn.map(|r| r.to_path_string()).as_deref(),
            expected,
            "syn::Path entry point"
        );
        assert_eq!(
            via_tokens.map(|r| r.to_path_string()).as_deref(),
            expected,
            "token-stream entry point"
        );
    }

    // --- Path-prefix splitting ---

    fn segments(path: &str) -> Vec<String> {
        path.split("::").map(str::to_owned).collect()
    }

    #[test]
    fn split_prefix_of_empty_path_consumes_nothing() {
        assert_eq!(split_path_prefix(&[]), (PathPrefix::None, 0));
    }

    #[test]
    fn split_prefix_of_unqualified_path_consumes_nothing() {
        assert_eq!(
            split_path_prefix(&segments("version::NAME")),
            (PathPrefix::None, 0)
        );
    }

    #[test]
    fn split_prefix_consumes_crate_qualifier() {
        assert_eq!(
            split_path_prefix(&segments("crate::version::NAME")),
            (PathPrefix::Crate, 1)
        );
    }

    #[test]
    fn split_prefix_consumes_self_qualifier() {
        assert_eq!(
            split_path_prefix(&segments("self::utils::helper")),
            (PathPrefix::SelfModule, 1)
        );
    }

    #[test]
    fn split_prefix_consumes_single_super() {
        assert_eq!(
            split_path_prefix(&segments("super::sibling::Type")),
            (PathPrefix::Super(1), 1)
        );
    }

    #[test]
    fn split_prefix_consumes_chained_super() {
        assert_eq!(
            split_path_prefix(&segments("super::super::super::ancestor::Type")),
            (PathPrefix::Super(3), 3)
        );
    }

    #[test]
    fn split_prefix_stops_at_first_ordinary_segment() {
        // `super` is a qualifier in start position only — the second one here
        // sits behind `sibling`, so it is an ordinary segment.
        assert_eq!(
            split_path_prefix(&segments("super::sibling::super::Type")),
            (PathPrefix::Super(1), 1)
        );
    }

    #[test]
    fn split_prefix_can_consume_the_whole_path() {
        assert_eq!(
            split_path_prefix(&segments("super::super")),
            (PathPrefix::Super(2), 2)
        );
    }

    // --- Entry-point agreement: syn::Path vs token stream vs use-tree ---

    fn agreement_visitor() -> ModuleVisitor {
        let children = ["utils", "child", "sibling", "version"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        ModuleVisitor::new(
            "test_mod",
            children,
            HashSet::new(),
            Some("myapp".to_owned()),
        )
    }

    /// `syn::Path` entry point (type annotations, expressions, trait bounds).
    fn via_syn_path(path: &str) -> Option<String> {
        let parsed: syn::Path = syn::parse_str(path).expect("valid path");
        agreement_visitor()
            .build_reference(&parsed, true)
            .map(|r| r.to_path_string())
    }

    /// Token-stream entry point (macro arguments, attribute values).
    fn via_tokens(path: &str) -> Option<String> {
        agreement_visitor()
            .build_reference_from_segments(&segments(path))
            .map(|r| r.to_path_string())
    }

    /// Use-tree entry point (`use` items).
    fn via_use_tree(path: &str) -> Option<String> {
        let file: syn::File = syn::parse_str(&format!("use {path};")).expect("valid use item");
        let mut v = agreement_visitor();
        v.visit_file(&file);
        v.references
            .use_statements
            .first()
            .map(TypeReference::to_path_string)
    }

    #[test_case("crate::version::NAME", "crate::version::NAME"; "crate qualifier")]
    #[test_case("self::utils::helper", "crate::test_mod::utils::helper"; "self qualifier")]
    #[test_case("super::sibling::Type", "crate::sibling::Type"; "single super")]
    #[test_case("super::super::ancestor::Type", "super::super::ancestor::Type"; "chained super above crate root")]
    #[test_case("self::super::x", "crate::test_mod::super::x"; "super after self is an ordinary segment")]
    #[test_case("crate::super::x", "crate::super::x"; "super after crate is an ordinary segment")]
    #[test_case("child::super::Bar", "child::super::Bar"; "super after a child module is an ordinary segment")]
    #[test_case("myapp::render::draw", "myapp::render::draw"; "library crate name")]
    fn all_entry_points_classify_path_identically(path: &str, expected: &str) {
        let expected = Some(expected.to_owned());

        assert_eq!(via_syn_path(path), expected, "syn::Path entry point");
        assert_eq!(via_tokens(path), expected, "token-stream entry point");
        assert_eq!(via_use_tree(path), expected, "use-tree entry point");
    }

    #[test]
    fn qualifier_only_path_yields_no_reference() {
        // `super::super` names no item — nothing is left after the prefix run.
        let v = agreement_visitor();
        let parsed: syn::Path = syn::parse_str("super::super").expect("valid path");

        assert!(v.build_reference(&parsed, true).is_none());
        assert!(
            v.build_reference_from_segments(&segments("super::super"))
                .is_none()
        );
    }
}
