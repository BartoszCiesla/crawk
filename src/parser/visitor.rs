use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use proc_macro2::{Delimiter, Spacing, TokenStream, TokenTree};
use syn::visit::Visit;
use syn::{Item, ItemMacro, ItemMod, ItemUse, UseGlob, UseTree};

use tracing::debug;

use crate::constants::{PATH_QUALIFIER_CRATE, PATH_QUALIFIER_SELF, PATH_QUALIFIER_SUPER};
use crate::reference::{GroupItem, PathPrefix, TypeReference};
use crate::utils::has_cfg_test;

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

/// Returns `true` for `crate`, `self` and `super`.
fn is_qualifier(segment: &str) -> bool {
    matches!(
        segment,
        PATH_QUALIFIER_CRATE | PATH_QUALIFIER_SELF | PATH_QUALIFIER_SUPER
    )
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

/// How a target reads a path led by a bare name.
///
/// The default is a binary or test of edition 2018 or later without dependencies.
#[derive(Debug, Clone, Default)]
pub(crate) struct TargetScope {
    /// Edition 2015: `use` items and paths behind a leading `::` start at the
    /// crate root. From 2018 on, `::` leads to extern crates only.
    pub(crate) edition_2015: bool,
    /// The target is the package's library, which its own crate name reaches only
    /// under `extern crate self`.
    pub(crate) is_library: bool,
    /// Names of the crates that every module can reach without an import.
    pub(crate) extern_crates: HashSet<String>,
}

/// The module names a path in the analysed module may start with, and the rules
/// of its target for reading them.
#[derive(Debug, Clone, Default)]
pub(crate) struct ModuleScope {
    /// Direct child modules of the analysed module.
    pub(crate) children: HashSet<String>,
    /// Top-level modules of the target.
    pub(crate) root_children: HashSet<String>,
    /// Shared by all modules of the target.
    pub(crate) target: Rc<TargetScope>,
}

impl ModuleScope {
    /// The scope of `body`, one of the module's bodies: only the child modules it
    /// declares itself. Under another `#[cfg]`, the same bare name can be a top-level
    /// module or a crate.
    pub(super) fn within(&self, body: &[Item], include_tests: bool) -> Self {
        let children = body
            .iter()
            .filter_map(|item| match item {
                Item::Mod(item) if include_tests || !has_cfg_test(&item.attrs) => {
                    Some(item.ident.to_string())
                }
                _ => None,
            })
            .filter(|name| self.children.contains(name))
            .collect();
        Self {
            children,
            root_children: self.root_children.clone(),
            target: Rc::clone(&self.target),
        }
    }
}

/// What the items of a module say about the names in its scope.
///
/// Gathered before the module's paths are read, since a name can be used above
/// the item that brings it in. Nested modules are scopes of their own.
#[derive(Debug, Default)]
struct OwnItems {
    /// A glob import stands anywhere in the module.
    has_glob: bool,
    /// A glob import among the module's items names the root of the target.
    globs_root: bool,
    /// Names of the `macro_rules!` macros defined here.
    macros: HashSet<String>,
}

impl OwnItems {
    /// Gathers the facts from `items`, the body of a module `depth` levels below
    /// the target root.
    fn gather<'a>(items: impl Iterator<Item = &'a Item>, depth: usize) -> Self {
        let mut own = Self::default();
        for item in items {
            if let Item::Use(node) = item {
                own.globs_root |= globs_root(&node.tree, PathPrefix::None, depth);
            }
            own.visit_item(item);
        }
        own
    }
}

impl<'ast> Visit<'ast> for OwnItems {
    fn visit_item_mod(&mut self, _: &'ast ItemMod) {}

    fn visit_item_macro(&mut self, node: &'ast ItemMacro) {
        if let Some(name) = &node.ident {
            self.macros.insert(name.to_string());
        }
    }

    fn visit_use_glob(&mut self, _: &'ast UseGlob) {
        self.has_glob = true;
    }
}

/// Returns `true` if a glob in `tree` names the target root itself: `crate::*`, or
/// `super::*` climbing all `depth` levels. `prefix` is the qualifier read so far.
fn globs_root(tree: &UseTree, prefix: PathPrefix, depth: usize) -> bool {
    match tree {
        UseTree::Glob(_) => match prefix {
            PathPrefix::Crate => true,
            PathPrefix::Super(levels) => levels == depth,
            PathPrefix::SelfModule | PathPrefix::None => false,
        },
        UseTree::Group(group) => group
            .items
            .iter()
            .any(|item| globs_root(item, prefix, depth)),
        UseTree::Path(path) => {
            let (segments, prefix) =
                resolve_path_segment(&path.ident.to_string(), Vec::new(), prefix);
            segments.is_empty() && globs_root(&path.tree, prefix, depth)
        }
        UseTree::Name(_) | UseTree::Rename(_) => false,
    }
}

/// Returns `true` if a `::` right after the tokens `before` and `last` continues a
/// path (`<T as Trait>::X`, `$($path)*::X`) instead of starting one.
fn continues_path(before: Option<&TokenTree>, last: Option<&TokenTree>) -> bool {
    match last {
        Some(TokenTree::Ident(_)) => true,
        Some(TokenTree::Group(group)) => group.delimiter() != Delimiter::Brace,
        Some(TokenTree::Punct(punct)) => match punct.as_char() {
            // The end of `=>` or `->` closes no path.
            '>' => !matches!(
                before,
                Some(TokenTree::Punct(arrow))
                    if arrow.spacing() == Spacing::Joint && matches!(arrow.as_char(), '=' | '-')
            ),
            // A macro repetition: `$(...)*`.
            '*' | '+' | '?' => matches!(before, Some(TokenTree::Group(_))),
            _ => false,
        },
        Some(TokenTree::Literal(_)) | None => false,
    }
}

/// Where a path is written, which decides what its first segment can name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Position {
    /// A `use` item. A lone name counts too: `use child as c;` names the module.
    Use,
    /// Code, a macro argument or an attribute argument.
    InPlace,
    /// The path of a macro invocation. Its name is in the macro namespace, so a
    /// top-level module never leads it: `format!` is not the module `format`.
    MacroName,
}

/// What the first segment of a path names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Head {
    /// `crate`, `self` or `super`.
    Qualifier,
    /// A direct child of the analysed module.
    Child,
    /// A top-level module of the target.
    TopLevel,
    /// The package's library, by its crate name.
    Library,
    /// A name imported from the crate, by a path crawk can follow.
    Import,
    /// Anything outside the package, or a name crawk cannot follow.
    External,
}

/// Visitor for extracting type references from module AST.
pub(super) struct ModuleVisitor {
    /// Module name relative to its target (e.g., "foo::bar"), for logging.
    /// Empty for a target root.
    module_name: String,

    /// Module path as segments for resolving relative paths (e.g., `["foo", "bar"]`).
    /// Used to convert `self::` and `super::` references to absolute `crate::` paths.
    module_path: Vec<String>,

    /// Module names that can lead a path here, and the target's rules for them.
    scope: ModuleScope,

    /// Globs and macros of the module, known before its paths are read.
    own_items: OwnItems,

    /// Collected type references found in this module, grouped by syntactic role.
    /// All relative paths are resolved to absolute paths before being added.
    pub(super) references: CollectedReferences,

    /// Crate name of the package's library, for recognising paths that reach
    /// it from another target: `use crawk::version`, `crawk::version::NAME`.
    /// `None` for a package without a library.
    crate_name: Option<String>,

    /// Maps imported short names to `(prefix, path_segments)`, or to `None` for an
    /// import that crawk does not follow (`use std::error;`): such a name still hides
    /// a top-level module. Built on-the-fly from `use` statements during traversal.
    /// - `use crate::version;` → `"version" → (Crate, ["version"])`
    /// - `use crawk::version;` → `"version" → (None, ["crawk", "version"])`
    imported_modules: HashMap<String, Option<(PathPrefix, Vec<String>)>>,
}

impl ModuleVisitor {
    /// Creates a new [`ModuleVisitor`] for the module `module_name`, relative to
    /// its target: empty for a target root.
    ///
    /// The module path for relative-reference resolution is derived from `module_name`
    /// by splitting on `::`.
    ///
    /// `scope` holds the module names that can lead a path in this module, and how
    /// its target reads them.
    ///
    /// `crate_name` is the library's crate name: paths led by it
    /// (`crawk::version::NAME`) are internal references, and imports through it
    /// (`use crawk::version`) resolve the paths they lead. Pass `None` for a
    /// package without a library.
    pub(super) fn new(
        module_name: impl Into<String>,
        scope: ModuleScope,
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
            scope,
            own_items: OwnItems::default(),
            references: CollectedReferences::new(),
            crate_name,
            imported_modules: HashMap::new(),
        }
    }

    /// Visits the items of the analysed module: a whole file's, or an inline
    /// module's body.
    pub(super) fn visit_items(&mut self, items: &[Item]) {
        self.own_items = OwnItems::gather(items.iter(), self.module_path.len());
        for item in items {
            self.visit_item(item);
        }
    }

    /// Tells what `first`, leading a path of `len` segments, names. `global` says
    /// that the path starts with `::`.
    ///
    /// The sole rule for every place a path can stand in: code and macro names
    /// ([`Self::build_reference`]), token streams
    /// ([`Self::build_reference_from_segments`]) and `use` items
    /// ([`Self::record_use`]).
    ///
    /// Outside `use`, a name needs a second segment to count: modules and crates
    /// aren't values, types or macros, so a lone `child` is a local variable, a
    /// parameter, a function or a macro (`child.len()`, `child()`, `format!`), and
    /// a lone imported name would only repeat its `use` item's reference.
    ///
    /// A top-level module needs more than its name, since the same name can belong to
    /// a crate or a macro:
    ///
    /// - behind a leading `::`, and in a `use` item, only edition 2015 starts at the
    ///   crate root; a glob or an import can still bring the module into scope;
    /// - an import of the name wins, wherever it leads;
    /// - so does an extern crate of that name, except in place after a glob of the
    ///   crate root, where rustc takes the module;
    /// - a lone name in a `use` item (`use error;`) is a macro unless a glob can have
    ///   brought the module in.
    ///
    /// Takes the first identifier alone, so external paths (`std::fmt`,
    /// `tracing::info`) are rejected before any per-segment allocation.
    fn head(&self, first: &str, len: usize, position: Position, global: bool) -> Head {
        let is_lone = len < 2;
        let in_place_lone = is_lone && position != Position::Use;

        if global {
            return if in_place_lone {
                Head::External
            } else {
                self.head_behind_colons(first, position)
            };
        }
        if is_qualifier(first) {
            return Head::Qualifier;
        }
        if in_place_lone {
            return Head::External;
        }
        if self.scope.children.contains(first) {
            return Head::Child;
        }
        self.head_beyond_module(first, is_lone, position)
    }

    /// [`Self::head`] of a path that starts with `::`.
    fn head_behind_colons(&self, first: &str, position: Position) -> Head {
        if self.scope.target.edition_2015 && self.is_top_level(first, position) {
            Head::TopLevel
        } else if self.is_library_name(first) {
            Head::Library
        } else {
            Head::External
        }
    }

    /// [`Self::head`] of a path led by a name that is no child module.
    fn head_beyond_module(&self, first: &str, is_lone: bool, position: Position) -> Head {
        let target = &self.scope.target;
        let is_top_level = self.is_top_level(first, position);

        if target.edition_2015 && position == Position::Use && is_top_level {
            return Head::TopLevel;
        }
        if let Some(import) = self.imported_modules.get(first) {
            // A lone name in `use` re-exports the import; its own item counts already.
            return if import.is_some() && !is_lone {
                Head::Import
            } else {
                Head::External
            };
        }
        if self.is_library_name(first) && !(target.is_library && is_top_level) {
            return Head::Library;
        }
        if is_top_level && self.names_top_level_module(first, is_lone, position) {
            return Head::TopLevel;
        }
        Head::External
    }

    /// Returns `true` if `name` is the crate name of the package's library.
    fn is_library_name(&self, name: &str) -> bool {
        self.crate_name.as_deref() == Some(name)
    }

    /// Returns `true` if a top-level module is called `name`. The name of a macro is
    /// never read as one.
    fn is_top_level(&self, name: &str, position: Position) -> bool {
        position != Position::MacroName && self.scope.root_children.contains(name)
    }

    /// Tells whether `first`, the name of a top-level module that no import hides,
    /// means that module rather than a crate or a macro of the same name.
    fn names_top_level_module(&self, first: &str, is_lone: bool, position: Position) -> bool {
        if self.scope.target.extern_crates.contains(first)
            && !(position == Position::InPlace && self.own_items.globs_root)
        {
            return false;
        }
        !is_lone || (self.own_items.has_glob && !self.own_items.macros.contains(first))
    }

    /// Rewrites a reference led by a module's bare name to a `crate::` path.
    ///
    /// `child::X` in `a::b` becomes `crate::a::b::child::X`, a top-level
    /// `sibling::X` becomes `crate::sibling::X`. Any other head stays as written.
    fn anchor(&self, reference: TypeReference, head: Head) -> TypeReference {
        let mut segments = match head {
            Head::Child => self.module_path.clone(),
            Head::TopLevel => Vec::new(),
            Head::Qualifier | Head::Library | Head::Import | Head::External => return reference,
        };
        segments.extend(reference.segments().iter().cloned());
        reference.with_segments_and_prefix(segments, PathPrefix::Crate)
    }

    /// Builds a TypeReference from a syn::Path if it's an internal crate reference
    /// or is led by a name imported from the crate.
    fn build_reference(&self, path: &syn::Path, position: Position) -> Option<TypeReference> {
        let first = path.segments.first()?.ident.to_string();
        let global = path.leading_colon.is_some();
        let head = self.head(&first, path.segments.len(), position, global);
        if head == Head::External {
            return None;
        }

        let segments = path
            .segments
            .iter()
            .map(|segment| segment.ident.to_string())
            .collect();
        self.resolve_segments(segments, head)
    }

    /// Builds a [`TypeReference`] from raw path segments (e.g. `["version", "VERSION"]`).
    ///
    /// Used for paths extracted from opaque token streams (macro arguments, attribute
    /// values) where no `syn::Path` is available. Reads the path as
    /// [`Self::build_reference`] does; `global` says that it starts with `::`.
    fn build_reference_from_segments(
        &self,
        segments: &[String],
        global: bool,
    ) -> Option<TypeReference> {
        let head = self.head(segments.first()?, segments.len(), Position::InPlace, global);
        if head == Head::External {
            return None;
        }
        self.resolve_segments(segments.to_vec(), head)
    }

    /// Builds the resolved [`TypeReference`] of a path written outside `use`.
    ///
    /// A leading qualifier run is stripped via [`split_path_prefix`] and resolved
    /// against the current module path. Returns `None` for a path made of
    /// qualifiers only (`super::super`), which names no item.
    fn resolve_segments(&self, mut segments: Vec<String>, head: Head) -> Option<TypeReference> {
        match head {
            Head::Qualifier => {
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
            Head::Import => self.resolve_via_import(&TypeReference::new(segments)),
            Head::Child | Head::TopLevel | Head::Library | Head::External => {
                Some(self.anchor(TypeReference::new(segments), head))
            }
        }
    }

    /// Resolves the reference of a `use` item, records it and tells what leads it.
    ///
    /// `global` says that the item starts with `::`. An external reference is
    /// recorded as written; it is dropped when the references are collected.
    fn record_use(&mut self, reference: TypeReference, global: bool) -> Head {
        let (head, reference) = match reference.segments().first() {
            Some(first) if reference.prefix() == PathPrefix::None => {
                // `use error::*;` and `use error::{…};` go through the module.
                let into = usize::from(reference.has_glob() || reference.has_group());
                let len = reference.segments().len() + into;
                let head = self.head(first, len, Position::Use, global);
                let reference = if head == Head::Import {
                    self.resolve_via_import(&reference).unwrap_or(reference)
                } else {
                    self.anchor(reference, head)
                };
                (head, reference)
            }
            _ => (
                Head::Qualifier,
                resolve_reference(reference, &self.module_path),
            ),
        };
        self.references.use_statements.push(reference);
        head
    }

    /// Records what an imported name leads to in `imported_modules`.
    ///
    /// Follows imports via `crate::`, `self::`, `super::`, and the bare crate
    /// name of the library (e.g., `use crawk::version` where `crawk` is
    /// `self.crate_name`), which `head` tells apart from a module of that name.
    /// Any other import only hides a top-level module of its name, and never
    /// replaces one that crawk follows: the two can stand in different functions.
    /// Stores `(prefix, segments)` so that `resolve_via_import` can reconstruct
    /// the reference with the correct prefix:
    /// - `use crate::version` → `(Crate, ["version"])` → `crate::version::NAME`
    /// - `use crawk::version` → `(None, ["crawk", "version"])` → `crawk::version::NAME`
    fn try_record_import(
        &mut self,
        imported_name: String,
        segments: &[String],
        prefix: PathPrefix,
        head: Head,
    ) {
        // `use anyhow;` and `use anyhow::anyhow;` (a macro) leave `anyhow::Error` what
        // it was, and `use crate as my_crate;` brings nothing from outside.
        if prefix == PathPrefix::None
            && (head == Head::Qualifier || segments.first() == Some(&imported_name))
        {
            return;
        }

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
            // Keep full path including crate name for cross-target display
            PathPrefix::None if head == Head::Library => {
                Some((PathPrefix::None, segments.to_vec()))
            }
            PathPrefix::None => None,
        };

        match entry {
            Some((_, path)) if path.is_empty() => {}
            Some(entry) => {
                self.imported_modules.insert(imported_name, Some(entry));
            }
            None => {
                self.imported_modules.entry(imported_name).or_insert(None);
            }
        }
    }

    /// Records every import a `use` group item brings in, however deep it nests.
    ///
    /// `prefix` and `path_prefix` are the path leading to the group, `head` is what
    /// leads that path. `self` names
    /// the module the group belongs to: `a::b::{self}` imports `b`, and
    /// `a::b::{self as c}` imports the same module as `c`.
    fn record_group_import(
        &mut self,
        item: &UseTree,
        mut prefix: Vec<String>,
        path_prefix: PathPrefix,
        head: Head,
    ) {
        match item {
            UseTree::Name(n) if n.ident == PATH_QUALIFIER_SELF => {
                if let Some(module) = prefix.last().cloned() {
                    self.try_record_import(module, &prefix, path_prefix, head);
                }
            }
            UseTree::Name(n) => {
                let name = n.ident.to_string();
                prefix.push(name.clone());
                self.try_record_import(name, &prefix, path_prefix, head);
            }
            UseTree::Rename(r) => {
                if r.ident != PATH_QUALIFIER_SELF {
                    prefix.push(r.ident.to_string());
                }
                self.try_record_import(r.rename.to_string(), &prefix, path_prefix, head);
            }
            UseTree::Path(p) => {
                let (prefix, path_prefix) =
                    resolve_path_segment(&p.ident.to_string(), prefix, path_prefix);
                self.record_group_import(&p.tree, prefix, path_prefix, head);
            }
            UseTree::Group(g) => {
                for nested in &g.items {
                    self.record_group_import(nested, prefix.clone(), path_prefix, head);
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
    fn resolve_via_import(&self, reference: &TypeReference) -> Option<TypeReference> {
        let (first, rest) = reference.segments().split_first()?;
        let (prefix, imported_path) = self.imported_modules.get(first)?.as_ref()?;
        let mut segments = imported_path.clone();
        segments.extend(rest.iter().cloned());

        Some(
            reference
                .clone()
                .with_segments_and_prefix(segments, *prefix),
        )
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
        // The two tokens before the current one, to tell what a `::` follows.
        let (mut before, mut last): (Option<TokenTree>, Option<TokenTree>) = (None, None);
        // The current token comes right after a `::` that starts a path.
        let mut global = false;

        while let Some(token) = iter.next() {
            let after_global = std::mem::take(&mut global);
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
                        && let Some(r) = self.build_reference_from_segments(&segments, after_global)
                    {
                        self.references.value_refs.push(r);
                    }
                }
                TokenTree::Group(ref group) => {
                    self.extract_paths_from_tokens(&group.stream());
                }
                // An identifier takes the `::` after it, so this one follows
                // something else, or nothing.
                TokenTree::Punct(ref punct)
                    if punct.as_char() == ':'
                        && punct.spacing() == Spacing::Joint
                        && matches!(iter.peek(), Some(TokenTree::Punct(p)) if p.as_char() == ':') =>
                {
                    iter.next();
                    global = !continues_path(before.as_ref(), last.as_ref());
                }
                TokenTree::Punct(_) | TokenTree::Literal(_) => {}
            }
            before = last.replace(token);
        }
    }

    /// Recursively walks a `use` tree and pushes resolved [`TypeReference`]s into
    /// `self.references.use_statements`.
    ///
    /// `prefix` accumulates path segments seen so far; `path_prefix` tracks any
    /// leading keyword (`crate`, `self`, `super`) encountered during traversal.
    /// `global` says that the item starts with `::`.
    fn process_use_tree(
        &mut self,
        tree: &UseTree,
        prefix: Vec<String>,
        path_prefix: PathPrefix,
        global: bool,
    ) {
        match tree {
            UseTree::Path(p) => {
                let (new_prefix, new_path_prefix) =
                    resolve_path_segment(&p.ident.to_string(), prefix, path_prefix);
                self.process_use_tree(&p.tree, new_prefix, new_path_prefix, global);
            }

            UseTree::Name(n) => {
                let imported_name = n.ident.to_string();
                let mut segments = prefix;
                segments.push(imported_name.clone());

                let reference = TypeReference::new(segments.clone()).with_prefix(path_prefix);
                let head = self.record_use(reference, global);
                self.try_record_import(imported_name, &segments, path_prefix, head);
            }

            UseTree::Rename(r) => {
                let alias = r.rename.to_string();
                let mut segments = prefix;
                segments.push(r.ident.to_string());

                let reference = TypeReference::new(segments.clone())
                    .with_prefix(path_prefix)
                    .with_alias(alias.clone());
                let head = self.record_use(reference, global);
                self.try_record_import(alias, &segments, path_prefix, head);
            }

            UseTree::Glob(_) => {
                self.record_use(
                    TypeReference::new(prefix)
                        .with_prefix(path_prefix)
                        .with_glob(),
                    global,
                );
            }

            // Braces open the tree (`use {crate::a::X, std::fmt};`): the items share
            // no path, so each is a `use` tree of its own, with its own qualifier.
            UseTree::Group(g) if prefix.is_empty() && path_prefix == PathPrefix::None => {
                for item in &g.items {
                    self.process_use_tree(item, Vec::new(), PathPrefix::None, global);
                }
            }

            UseTree::Group(g) => {
                let reference = TypeReference::new(prefix.clone())
                    .with_prefix(path_prefix)
                    .with_group(self.convert_group(&g.items));
                let head = self.record_use(reference, global);

                // Record individual imports from group items
                for item in &g.items {
                    self.record_group_import(item, prefix.clone(), path_prefix, head);
                }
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
                    UseTree::Rename(r) => GroupItem::Nested {
                        prefix,
                        items: vec![GroupItem::Aliased {
                            name: r.ident.to_string(),
                            alias: r.rename.to_string(),
                        }],
                    },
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
    /// Visit a whole file - its items are the analysed module's own.
    fn visit_file(&mut self, node: &'ast syn::File) {
        for attribute in &node.attrs {
            self.visit_attribute(attribute);
        }
        self.visit_items(&node.items);
    }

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
        if let Some(r) = self.build_reference(&node.path, Position::InPlace) {
            self.references.value_refs.push(r);
        }
        syn::visit::visit_expr_path(self, node);
    }

    /// Visit struct expressions - captures struct literal construction
    fn visit_expr_struct(&mut self, node: &'ast syn::ExprStruct) {
        if let Some(r) = self.build_reference(&node.path, Position::InPlace) {
            self.references.value_refs.push(r);
        }
        syn::visit::visit_expr_struct(self, node);
    }

    /// Visit impl items - captures impl blocks
    fn visit_item_impl(&mut self, node: &'ast syn::ItemImpl) {
        // Check the trait being implemented (if any)
        if let Some((trait_path, _)) = &node.trait_
            && let Some(r) = self.build_reference(trait_path, Position::InPlace)
        {
            self.references.type_refs.push(r);
        }
        syn::visit::visit_item_impl(self, node);
    }

    /// Nested `mod x { ... }` items are not visited.
    ///
    /// The items visited are the analysed module's own body: a whole file for
    /// a file module or a target root, or a body `inline_module_bodies`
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
        let global = node.leading_colon.is_some();
        self.process_use_tree(&node.tree, Vec::new(), PathPrefix::None, global);
    }

    /// Visit macro invocations - captures macro paths and argument paths.
    ///
    /// In addition to the macro's own path, scans the macro's token stream
    /// for internal crate paths (e.g. `info!("...", version::NAME)`).
    fn visit_macro(&mut self, node: &'ast syn::Macro) {
        if let Some(r) = self.build_reference(&node.path, Position::MacroName) {
            self.references.macro_calls.push(r);
        }
        self.extract_paths_from_tokens(&node.tokens);
        syn::visit::visit_macro(self, node);
    }

    /// Visit pattern structs - captures struct patterns in match arms
    fn visit_pat_struct(&mut self, node: &'ast syn::PatStruct) {
        if let Some(r) = self.build_reference(&node.path, Position::InPlace) {
            self.references.value_refs.push(r);
        }
        syn::visit::visit_pat_struct(self, node);
    }

    /// Visit pattern tuple structs - captures tuple struct patterns
    fn visit_pat_tuple_struct(&mut self, node: &'ast syn::PatTupleStruct) {
        if let Some(r) = self.build_reference(&node.path, Position::InPlace) {
            self.references.value_refs.push(r);
        }
        syn::visit::visit_pat_tuple_struct(self, node);
    }

    /// Visit trait bounds - captures trait bounds in generics
    fn visit_trait_bound(&mut self, node: &'ast syn::TraitBound) {
        if let Some(r) = self.build_reference(&node.path, Position::InPlace) {
            self.references.type_refs.push(r);
        }
        syn::visit::visit_trait_bound(self, node);
    }

    /// Visit type paths - captures type annotations like `let x: crate::Foo`
    fn visit_type_path(&mut self, node: &'ast syn::TypePath) {
        if let Some(r) = self.build_reference(&node.path, Position::InPlace) {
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
        let mut v = ModuleVisitor::new("foo::bar", ModuleScope::default(), None);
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
        let mut v = ModuleVisitor::new("", ModuleScope::default(), None);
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

    fn scope(children: HashSet<String>, root_children: HashSet<String>) -> ModuleScope {
        ModuleScope {
            children,
            root_children,
            ..ModuleScope::default()
        }
    }

    fn visitor_with_children(children: &[&str]) -> ModuleVisitor {
        let children = children.iter().map(|s| (*s).to_owned()).collect();
        ModuleVisitor::new("test_mod", scope(children, HashSet::new()), None)
    }

    fn visitor_with_root_children(root_children: &[&str]) -> ModuleVisitor {
        let root_children = root_children.iter().map(|s| (*s).to_owned()).collect();
        ModuleVisitor::new("test_mod", scope(HashSet::new(), root_children), None)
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
        assert_eq!(
            v.references.value_refs[0].to_path_string(),
            "crate::test_mod::version::NAME"
        );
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
            v.build_reference_from_segments(&["cache".to_owned()], false)
                .is_none()
        );
    }

    #[test]
    fn test_build_reference_from_segments_accepts_multi_segment_root_child() {
        // Regression guard: the fix must not break legitimate multi-segment matches.
        let v = visitor_with_root_children(&["version"]);
        let r = v.build_reference_from_segments(&["version".to_owned(), "NAME".to_owned()], false);
        assert_eq!(r.unwrap().to_path_string(), "crate::version::NAME");
    }

    #[test]
    fn root_child_head_requires_multi_segment() {
        let v = visitor_with_root_children(&["cache"]);
        assert_eq!(v.head("cache", 1, Position::InPlace, false), Head::External);
        assert_eq!(v.head("cache", 2, Position::InPlace, false), Head::TopLevel);
    }

    // --- children collision guard tests ---

    #[test]
    fn child_head_requires_multi_segment() {
        // A lone `child` is a value or a macro, never the module: modules
        // aren't values. `child::f` does go through the module.
        let v = visitor_with_children(&["child"]);
        for position in [Position::InPlace, Position::MacroName] {
            assert_eq!(v.head("child", 1, position, false), Head::External);
            assert_eq!(v.head("child", 2, position, false), Head::Child);
        }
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
        // comes through the use-tree, where one segment is enough.
        let syntax: syn::File = syn::parse_file("use child as c;").expect("parse");
        let mut v = visitor_with_children(&["child"]);
        v.visit_file(&syntax);

        let uses: Vec<String> = v
            .references
            .use_statements
            .iter()
            .map(TypeReference::to_path_string)
            .collect();
        assert_eq!(uses, ["crate::test_mod::child as c"]);
    }

    #[test]
    fn root_child_never_leads_a_macro_name() {
        // Macro invocation paths (format!(), etc.) must not match even multi-segment.
        let v = visitor_with_root_children(&["format"]);
        assert_eq!(
            v.head("format", 2, Position::MacroName, false),
            Head::External
        );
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
            ModuleScope::default(),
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
        let mut v = ModuleVisitor::new("test_mod", ModuleScope::default(), None);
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
        let v = ModuleVisitor::new("test_mod", ModuleScope::default(), None);
        let paths = recorded_paths(v, "fn f() { myapp::render::draw(); }");

        assert_eq!(paths, Vec::<String>::new());
    }

    // --- Imported names in every path position ---

    /// A module `test_mod` with a child `kid` beside a top-level module `top`,
    /// in a package whose library is `myapp`.
    fn importing_visitor() -> ModuleVisitor {
        ModuleVisitor::new(
            "test_mod",
            scope(
                HashSet::from(["kid".to_owned()]),
                HashSet::from(["top".to_owned()]),
            ),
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
    #[test_case("use {myapp::a::X, kid::K, kid as k};", &["myapp::a::X", "crate::test_mod::kid::K", "crate::test_mod::kid as k"]; "crate name and child module")]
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

    #[test_case("use crate::a::kid; fn f() { kid::make(); }", "crate::test_mod::kid::make"; "child module wins")]
    #[test_case("use crate::a::top; fn f() { top::make(); }", "crate::a::top::make"; "import wins over a top-level module")]
    fn name_that_is_an_import_and_a_module(code: &str, expected: &str) {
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

        let via_syn = v.build_reference(&parsed, Position::InPlace);
        let via_tokens = v.build_reference_from_segments(&segments(path), false);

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

    // --- Paths led by the name of a top-level module ---

    /// Internal references recorded for `code` in the module `user`, which has a
    /// child `child` and stands beside the top-level modules `core`, `error`, `log`
    /// and `my_crate`. The target knows the crates `std` and `core`, and the
    /// package's library is `my_crate`.
    fn paths_in_user(target: &TargetScope, code: &str) -> Vec<String> {
        let names = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
        let scope = ModuleScope {
            children: names(&["child"]),
            root_children: names(&["core", "error", "log", "my_crate", "user"]),
            target: Rc::new(TargetScope {
                extern_crates: names(&["std", "core"]),
                ..target.clone()
            }),
        };
        let syntax: syn::File = syn::parse_file(code).expect("parse");
        let mut v = ModuleVisitor::new("user", scope, Some("my_crate".to_owned()));
        v.visit_file(&syntax);
        v.references
            .into_all()
            .filter(|r| r.is_relative() || r.is_from_crate("my_crate"))
            .map(|r| r.to_path_string())
            .collect()
    }

    fn edition_2018() -> TargetScope {
        TargetScope::default()
    }

    fn edition_2015() -> TargetScope {
        TargetScope {
            edition_2015: true,
            ..TargetScope::default()
        }
    }

    #[test_case("use core::fmt::Debug;"; "use item")]
    #[test_case("use core::fmt::*;"; "glob")]
    #[test_case("use core::{fmt::Debug, mem};"; "group")]
    #[test_case("use {core::fmt::Debug};"; "use item that starts with braces")]
    #[test_case("use ::core::fmt::Debug;"; "use item behind a leading colon")]
    #[test_case("use ::{core::fmt::Debug};"; "braces behind a leading colon")]
    #[test_case("use ::error::E;"; "leading colon before a name that is no known crate")]
    #[test_case("use ::child::X;"; "leading colon before a child module")]
    #[test_case("fn g(_: &dyn core::fmt::Debug) {}"; "trait object")]
    #[test_case("fn g(_: &dyn ::core::fmt::Debug) {}"; "trait object behind a leading colon")]
    #[test_case("fn g(_: core::time::Duration) {}"; "type")]
    #[test_case("fn g() { core::mem::drop(1); }"; "expression")]
    #[test_case("fn g(x: S) { let core::ops::Bound::Included(_) = x; }"; "pattern")]
    #[test_case("fn g() { ::child::f(); }"; "expression behind a leading colon")]
    #[test_case("fn g() { ::error::make!(); }"; "macro name behind a leading colon")]
    #[test_case("fn g() { println!(\"{}\", core::mem::size_of::<u8>()) }"; "macro argument")]
    #[test_case("fn g() { println!(\"{}\", ::core::mem::size_of::<u8>()) }"; "macro argument behind a leading colon")]
    #[test_case("#[command(value = core::mem::X)] struct S;"; "attribute argument")]
    #[test_case("#[command(value = ::error::X)] struct S;"; "attribute argument behind a leading colon")]
    #[test_case("use std::error; fn g(_: &dyn error::Error) {}"; "external import in place")]
    #[test_case("use std::error; use error::Error;"; "external import in a use item")]
    #[test_case("use std::{error, fmt}; fn g(_: &dyn error::Error) {}"; "external import from a group")]
    #[test_case("use std::fmt as error; fn g(_: &dyn error::Debug) {}"; "external import under an alias")]
    #[test_case("use std::error; fn g() { info!(error::Error) }"; "external import in a macro argument")]
    #[test_case("macro_rules! error { () => {} } pub(crate) use error;"; "lone name of a macro")]
    #[test_case("macro_rules! warn_ { () => {} } pub(crate) use {warn_ as warn, error};"; "lone names in braces")]
    #[test_case("pub(crate) use error;"; "lone name of a macro defined above the module")]
    #[test_case("use super::*; macro_rules! error { () => {} } pub(crate) use error;"; "lone name of a macro beside a glob")]
    fn crate_import_or_macro_named_like_a_top_level_module_is_external(code: &str) {
        assert_eq!(
            paths_in_user(&edition_2018(), code)
                .into_iter()
                .filter(|path| path != "crate::*")
                .collect::<Vec<_>>(),
            Vec::<String>::new()
        );
    }

    #[test_case("use child::X;", &["crate::user::child::X"]; "child module")]
    #[test_case("fn g() { child::f(); }", &["crate::user::child::f"]; "child module in place")]
    #[test_case("use super::*; fn g(_: error::E) {}", &["crate::*", "crate::error::E"]; "in place after a glob")]
    #[test_case("use super::*; use error::E;", &["crate::*", "crate::error::E"]; "use item after a glob")]
    #[test_case("use super::*; use error as e;", &["crate::*", "crate::error as e"]; "lone name after a glob")]
    #[test_case("use super::*; fn g(_: core::Mine) {}", &["crate::*", "crate::core::Mine"]; "crate name in place after a super glob")]
    #[test_case("use crate::*; fn g(_: core::Mine) {}", &["crate::*", "crate::core::Mine"]; "crate name in place after a crate glob")]
    #[test_case("use crate::{log::X, *}; fn g() { p!(core::Mine) }", &["crate::{log::X, *}", "crate::core::Mine"]; "crate name in a macro argument after a glob in a group")]
    #[test_case("use crate::core; fn g(_: core::Mine) {}", &["crate::core", "crate::core::Mine"]; "crate name imported from the root")]
    #[test_case("use crate::log::error; use error::E;", &["crate::log::error", "crate::log::error::E"]; "import leads a use item")]
    #[test_case("use ::my_crate::a::X;", &["my_crate::a::X"]; "library behind a leading colon")]
    #[test_case("fn g() { ::my_crate::a::f(); p!(::my_crate::a::X) }", &["my_crate::a::f", "my_crate::a::X"]; "library in place behind a leading colon")]
    #[test_case("use my_crate::a::X;", &["my_crate::a::X"]; "library beside a module of its name")]
    #[test_case("use my_crate; use my_crate::a::X; fn g() { X::new(); }", &["my_crate", "my_crate::a::X", "my_crate::a::X::new"]; "import from the library after its lone name")]
    #[test_case("use my_crate::{self, a::X}; use my_crate::b::Y; fn g() { Y::new(); }", &["my_crate::{self, a::X}", "my_crate::b::Y", "my_crate::b::Y::new"]; "import from the library after its self import")]
    #[test_case("use my_crate::my_crate; fn g(_: my_crate::X) {}", &["my_crate::my_crate", "my_crate::X"]; "library after an import of its macro of the same name")]
    #[test_case("use my_crate::{my_crate, a::X}; fn g(_: my_crate::Y) {}", &["my_crate::{my_crate, a::X}", "my_crate::Y"]; "library after a group with its macro of the same name")]
    #[test_case("use crate as my_crate; fn g() { my_crate::f(); }", &["my_crate::f"]; "library name given to the crate itself")]
    fn module_or_library_in_scope_is_internal(code: &str, expected: &[&str]) {
        assert_eq!(paths_in_user(&edition_2018(), code), expected);
    }

    #[test_case("use std::io::*; fn g(_: core::Mine) {}"; "external glob")]
    #[test_case("use crate::log::*; fn g(_: core::Mine) {}"; "glob of a module")]
    #[test_case("fn f() { use super::*; } fn g(_: core::Mine) {}"; "glob inside a function")]
    #[test_case("use super::*; use core::fmt::Debug;"; "use item")]
    fn only_a_glob_of_the_root_in_place_beats_a_crate(code: &str) {
        let paths = paths_in_user(&edition_2018(), code);
        assert!(
            !paths.iter().any(|path| path.starts_with("crate::core")),
            "{paths:?}"
        );
    }

    #[test]
    fn library_reads_its_own_name_as_the_module() {
        let library = TargetScope {
            is_library: true,
            ..TargetScope::default()
        };
        let paths = paths_in_user(&library, "use super::*; fn g(_: my_crate::X) {}");
        assert_eq!(paths, ["crate::*", "crate::my_crate::X"]);
    }

    #[test_case("use error::E;", &["crate::error::E"]; "use item")]
    #[test_case("use ::error::E;", &["crate::error::E"]; "use item behind a leading colon")]
    #[test_case("use ::{error::E, core::Mine};", &["crate::error::E", "crate::core::Mine"]; "braces behind a leading colon")]
    #[test_case("use error as e;", &["crate::error as e"]; "lone name")]
    #[test_case("use core::Mine;", &["crate::core::Mine"]; "module named like a crate")]
    #[test_case("fn g(_: ::error::E) {}", &["crate::error::E"]; "in place behind a leading colon")]
    #[test_case("fn g() { p!(::error::E) }", &["crate::error::E"]; "macro argument behind a leading colon")]
    #[test_case("use super::*; fn g(_: error::E) {}", &["crate::*", "crate::error::E"]; "in place after a glob")]
    #[test_case("fn g(_: &dyn core::fmt::Debug) {}", &[]; "crate in place")]
    #[test_case("use std::error; fn g(_: &dyn error::Error) {}", &[]; "external import in place")]
    fn edition_2015_starts_use_items_and_global_paths_at_the_root(code: &str, expected: &[&str]) {
        assert_eq!(paths_in_user(&edition_2015(), code), expected);
    }

    // `child` is a module, so the path counts exactly when the `::` before it
    // continues a path instead of starting one.
    #[test_case("::child::X", false; "first token")]
    #[test_case("a, ::child::X", false; "after a comma")]
    #[test_case("const A: ::child::X", false; "after a type colon")]
    #[test_case("_ => ::child::X", false; "after a fat arrow")]
    #[test_case("fn f() -> ::child::X", false; "after a return arrow")]
    #[test_case("fn f() {} ::child::x()", false; "after a block")]
    #[test_case("(::child::X)", false; "inside a group")]
    #[test_case("child::X", true; "no leading colon")]
    #[test_case("$($path)*::child::X", true; "after a macro repetition")]
    #[test_case("[<a b>]::child::X", true; "after pasted identifiers")]
    fn leading_colon_is_told_apart_in_tokens(code: &str, counts: bool) {
        let mut v = visitor_with_children(&["child"]);
        v.extract_paths_from_tokens(&tokens(code));
        assert_eq!(!v.references.value_refs.is_empty(), counts);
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
            scope(children, HashSet::new()),
            Some("myapp".to_owned()),
        )
    }

    /// `syn::Path` entry point (type annotations, expressions, trait bounds).
    fn via_syn_path(path: &str) -> Option<String> {
        let parsed: syn::Path = syn::parse_str(path).expect("valid path");
        agreement_visitor()
            .build_reference(&parsed, Position::InPlace)
            .map(|r| r.to_path_string())
    }

    /// Token-stream entry point (macro arguments, attribute values).
    fn via_tokens(path: &str) -> Option<String> {
        agreement_visitor()
            .build_reference_from_segments(&segments(path), false)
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
    #[test_case("child::super::Bar", "crate::test_mod::child::super::Bar"; "super after a child module is an ordinary segment")]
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

        assert!(v.build_reference(&parsed, Position::InPlace).is_none());
        assert!(
            v.build_reference_from_segments(&segments("super::super"), false)
                .is_none()
        );
    }
}
