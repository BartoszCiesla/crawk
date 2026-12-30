//! Module for parsing Rust source files and extracting type references.
//!
//! Provides [`CrateAnalyzer`] for collecting [`TypeReference`]s from multiple
//! source files within a crate.

mod visitor;

use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::cache::{ParseCache, ParseSourceError};
use crate::utils::inline_module_bodies;

use syn::File;
use syn::visit::Visit;
use thiserror::Error;

use tracing::info;

use crate::reference::TypeReference;
use visitor::ModuleVisitor;
pub(crate) use visitor::{ModuleScope, TargetScope};

/// Errors that can occur while reading or parsing a Rust source file.
///
/// Internal to the crate: library callers see only its text, in the `message`
/// field of [`AnalysisError::ModuleAnalysisFailed`](crate::AnalysisError::ModuleAnalysisFailed).
#[derive(Debug, Error)]
pub(crate) enum AnalyzerError {
    /// The source file could not be read from disk.
    #[error("Failed to read file '{path}': {source}")]
    FileRead {
        /// Path to the file that could not be read.
        path: PathBuf,
        /// The underlying I/O error.
        #[source]
        source: std::io::Error,
    },

    /// The source file exceeds the maximum allowed size and was not parsed.
    ///
    /// This limit exists to prevent excessive memory usage on unexpectedly large files.
    #[error("File too large '{path}': {size} bytes (limit {limit} bytes)")]
    FileTooLarge {
        /// Path to the oversized file.
        path: PathBuf,
        /// Actual file size in bytes.
        size: u64,
        /// Maximum allowed size in bytes.
        limit: u64,
    },

    /// The source file could not be parsed as valid Rust syntax.
    #[error("Failed to parse file '{path}': {message}")]
    Parse {
        /// Path to the file that failed to parse.
        path: PathBuf,
        /// Description of the parse error from `syn`.
        message: String,
    },

    /// An inline module path could not be located within the parsed file.
    ///
    /// The file parsed cleanly, but descending `scope` through its inline
    /// `mod` items failed — the target inline module does not exist there
    /// (missing `mod`, or a `mod name;` without an inline body). Distinguishes
    /// a genuinely empty module from a scope that was never found.
    #[error("Inline module {scope:?} not found in file '{path}'")]
    InlineModuleNotFound {
        /// Path to the file that was searched.
        path: PathBuf,
        /// The inline scope segments that could not be resolved.
        scope: Vec<String>,
    },
}

impl From<ParseSourceError> for AnalyzerError {
    fn from(error: ParseSourceError) -> Self {
        match error {
            ParseSourceError::Io { path, source } => Self::FileRead { path, source },
            ParseSourceError::TooLarge { path, size, limit } => {
                Self::FileTooLarge { path, size, limit }
            }
            ParseSourceError::Parse { path, message } => Self::Parse { path, message },
        }
    }
}

/// Result type for analyzer operations.
pub(crate) type Result<T> = std::result::Result<T, AnalyzerError>;

/// Analyzer for collecting type references from a Rust crate.
///
/// Keeps no parsed references: a module path names a module only within its
/// target, so what [`parse_file`](Self::parse_file) finds belongs to the caller.
#[derive(Debug, Clone)]
pub(crate) struct CrateAnalyzer {
    /// Crate name of the package's library, which paths from other targets
    /// lead with; `None` for a package without a library.
    crate_name: Option<String>,
}

impl CrateAnalyzer {
    /// Creates a new analyzer for a package whose library has `crate_name`.
    ///
    /// Pass `None` for a package without a library: a path led by its own name
    /// then reaches nothing internal.
    pub(crate) fn new(crate_name: Option<&str>) -> Self {
        Self {
            crate_name: crate_name.map(str::to_owned),
        }
    }

    /// Parses a single source file and collects type references.
    ///
    /// When `inline_scope` is non-empty, only the items inside that inline module are
    /// visited instead of the entire file. For example, if parsing
    /// `glob_patterns::utilities` from `glob_patterns.rs`, `inline_scope` would be
    /// `["utilities"]`. Declared more than once, under exclusive `#[cfg]`s, the module
    /// has the references of all its bodies; those behind `#[cfg(test)]` count with
    /// `include_tests` only (see [`inline_module_bodies`]).
    ///
    /// `scope` holds the module names that can lead a path in `module`.
    ///
    /// Returns every reference found, external ones included;
    /// [`is_crate_reference`](Self::is_crate_reference) tells them apart.
    pub(crate) fn parse_file(
        &self,
        module: &str,
        path: &Path,
        inline_scope: &[String],
        scope: &ModuleScope,
        include_tests: bool,
        cache: &mut ParseCache,
    ) -> Result<Vec<TypeReference>> {
        let syntax: Rc<File> = cache.get_or_read(path)?;

        let bodies = inline_module_bodies(&syntax.items, inline_scope, include_tests);
        if bodies.is_empty() {
            return Err(AnalyzerError::InlineModuleNotFound {
                path: path.to_path_buf(),
                scope: inline_scope.to_vec(),
            });
        }

        // Each body is a module of its own to rustc: neither its imports nor its
        // child modules reach the other bodies.
        let mut result: Vec<TypeReference> = Vec::new();
        for body in bodies {
            let scope = scope.within(body, include_tests);
            let mut visitor = ModuleVisitor::new(module, scope, self.crate_name.clone());
            if inline_scope.is_empty() {
                visitor.visit_file(&syntax);
            } else {
                visitor.visit_items(body);
            }
            result.extend(visitor.references.into_all());
        }

        info!(
            "Parsed '{module}': {} references from {}{}",
            result.len(),
            path.display(),
            if inline_scope.is_empty() {
                String::new()
            } else {
                format!(" (inline {inline_scope:?})")
            }
        );

        Ok(result)
    }

    /// Whether `reference` stays inside the package.
    ///
    /// The visitor has already rewritten every path into the target to `crate::`,
    /// so an internal reference is one with a qualifier or one led by the library's
    /// crate name.
    pub(crate) fn is_crate_reference(&self, reference: &TypeReference) -> bool {
        reference.is_relative()
            || self
                .crate_name
                .as_deref()
                .is_some_and(|name| reference.is_from_crate(name))
    }
}

#[cfg(test)]
impl CrateAnalyzer {
    pub(crate) fn crate_name(&self) -> Option<&str> {
        self.crate_name.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reference::PathPrefix;
    use std::collections::HashSet;
    use std::io::Write;
    use std::path::Path;
    use tempfile::NamedTempFile;
    use test_case::test_case;

    fn parse_use(code: &str) -> Vec<TypeReference> {
        let syntax: File = syn::parse_file(code).unwrap();
        let mut visitor = ModuleVisitor::new("", ModuleScope::default(), None);
        visitor.visit_file(&syntax);
        visitor.references.into_all().collect()
    }

    #[test]
    fn test_simple_use() {
        let refs = parse_use("use std::collections::HashMap;");
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].to_path_string(), "std::collections::HashMap");
    }

    #[test]
    fn test_use_alias() {
        let refs = parse_use("use std::collections::HashMap as Map;");
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].to_path_string(), "std::collections::HashMap as Map");
    }

    #[test]
    fn test_use_glob() {
        let refs = parse_use("use std::collections::*;");
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].to_path_string(), "std::collections::*");
        assert!(refs[0].has_glob());
    }

    #[test]
    fn test_use_crate() {
        let refs = parse_use("use crate::module::Type;");
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].to_path_string(), "crate::module::Type");
        assert!(refs[0].is_relative());
    }

    #[test]
    fn test_use_self() {
        // self:: at crate root resolves to crate::
        let refs = parse_use("use self::submodule::Type;");
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].to_path_string(), "crate::submodule::Type");
        assert_eq!(refs[0].prefix(), PathPrefix::Crate);
    }

    #[test]
    fn test_use_super() {
        // super:: at crate root cannot be resolved (invalid), stays as super::
        let refs = parse_use("use super::sibling::Type;");
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].to_path_string(), "super::sibling::Type");
        assert_eq!(refs[0].prefix(), PathPrefix::Super(1));
    }

    #[test]
    fn test_use_super_multiple() {
        // super::super:: at crate root cannot be resolved, stays as super::super::
        let refs = parse_use("use super::super::ancestor::Type;");
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].to_path_string(), "super::super::ancestor::Type");
        assert_eq!(refs[0].prefix(), PathPrefix::Super(2));
    }

    #[test]
    fn test_use_group() {
        let refs = parse_use("use std::collections::{HashMap, HashSet};");
        assert_eq!(refs.len(), 1);
        assert!(refs[0].has_group());
        assert_eq!(
            refs[0].to_path_string(),
            "std::collections::{HashMap, HashSet}"
        );
    }

    #[test]
    fn test_use_group_with_self() {
        let refs = parse_use("use std::collections::{self, HashMap};");
        assert_eq!(refs.len(), 1);
        assert!(refs[0].has_group());
    }

    #[test]
    fn test_use_nested_group() {
        let refs = parse_use("use std::{collections::{HashMap, HashSet}, io::Read};");
        assert_eq!(refs.len(), 1);
        assert!(refs[0].has_group());
    }

    #[test]
    fn test_use_group_path_items_produce_nested_with_items() {
        // Regression: `client::ClientAction` inside a group must produce
        // Nested { prefix: ["client"], items: [Simple("ClientAction")] }
        // so that expand_groups can expand it correctly.
        use crate::analyzer::expand_groups;
        use crate::reference::GroupItem;

        let refs = parse_use(
            "use crate::args::{client::ClientAction, system::{PingArgs, StatsArgs}, topic::TopicAction};",
        );
        assert_eq!(refs.len(), 1);
        assert!(refs[0].has_group());

        let expanded = expand_groups(&refs[0]);
        let paths: Vec<String> = expanded.iter().map(TypeReference::to_path_string).collect();

        assert!(
            paths.contains(&"crate::args::client::ClientAction".to_owned()),
            "client::ClientAction missing from expanded: {paths:?}"
        );
        assert!(
            paths.contains(&"crate::args::topic::TopicAction".to_owned()),
            "topic::TopicAction missing from expanded: {paths:?}"
        );
        assert!(
            paths.contains(&"crate::args::system::PingArgs".to_owned()),
            "system::PingArgs missing from expanded: {paths:?}"
        );
        assert!(
            paths.contains(&"crate::args::system::StatsArgs".to_owned()),
            "system::StatsArgs missing from expanded: {paths:?}"
        );
        assert_eq!(expanded.len(), 4);

        // Verify the group items are Nested with non-empty items
        if let crate::reference::PathSuffix::Group(items) = refs[0].suffix() {
            for item in items {
                if let GroupItem::Nested { prefix, items } = item {
                    assert!(
                        !items.is_empty(),
                        "Nested group item {prefix:?} has empty items"
                    );
                }
            }
        }
    }

    #[test]
    fn test_crate_analyzer() {
        let analyzer = CrateAnalyzer::new(Some("test_crate"));
        assert_eq!(analyzer.crate_name(), Some("test_crate"));
    }

    #[test]
    fn test_type_path_collection() {
        let code = "
            fn foo(x: crate::MyType) -> crate::Result {
                let y: crate::Other = x;
                y
            }
        ";
        let refs = parse_use(code);
        assert!(refs.len() >= 2, "Should capture type annotations");

        // Should capture both MyType and Result (and possibly Other)
        let paths: Vec<String> = refs.iter().map(TypeReference::to_path_string).collect();
        assert!(paths.iter().any(|p| p.contains("MyType")));
        assert!(paths.iter().any(|p| p.contains("Result")));
    }

    #[test]
    fn test_expr_path_collection() {
        let code = "
            fn foo() {
                crate::module::function();
                let x = crate::module::Type::new();
            }
        ";
        let refs = parse_use(code);
        assert!(refs.len() >= 2, "Should capture expression paths");

        let paths: Vec<String> = refs.iter().map(TypeReference::to_path_string).collect();
        assert!(paths.iter().any(|p| p.contains("function")));
        assert!(paths.iter().any(|p| p.contains("Type")));
    }

    #[test]
    fn test_impl_trait_collection() {
        let code = "
            impl crate::MyTrait for Foo {
                fn bar() {}
            }
        ";
        let refs = parse_use(code);
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].to_path_string(), "crate::MyTrait");
    }

    #[test]
    fn test_struct_pattern_collection() {
        let code = "
            fn foo(x: Something) {
                match x {
                    crate::module::Variant { field } => field,
                }
            }
        ";
        let refs = parse_use(code);
        assert!(refs.iter().any(|r| r.to_path_string().contains("Variant")));
    }

    #[test]
    fn test_macro_path_collection() {
        let code = "
            fn foo() {
                crate::macros::my_macro!();
            }
        ";
        let refs = parse_use(code);
        assert_eq!(refs.len(), 1);
        assert!(refs[0].to_path_string().contains("my_macro"));
    }

    #[test]
    fn test_resolve_self_in_module() {
        // Test resolution of self:: in a nested module
        let code = "use self::submodule::Type;";
        let syntax: File = syn::parse_file(code).unwrap();
        let mut visitor = ModuleVisitor::new("utils::parser", ModuleScope::default(), None);
        visitor.visit_file(&syntax);

        let uses = &visitor.references.use_statements;
        assert_eq!(uses.len(), 1);
        assert_eq!(
            uses[0].to_path_string(),
            "crate::utils::parser::submodule::Type"
        );
        assert_eq!(uses[0].prefix(), PathPrefix::Crate);
    }

    #[test]
    fn test_resolve_super_in_nested_module() {
        // Test resolution of super:: in a nested module
        let code = "use super::sibling::Type;";
        let syntax: File = syn::parse_file(code).unwrap();
        let mut visitor = ModuleVisitor::new("utils::parser", ModuleScope::default(), None);
        visitor.visit_file(&syntax);

        let uses = &visitor.references.use_statements;
        assert_eq!(uses.len(), 1);
        assert_eq!(uses[0].to_path_string(), "crate::utils::sibling::Type");
        assert_eq!(uses[0].prefix(), PathPrefix::Crate);
    }

    #[test]
    fn test_resolve_super_multiple_in_deeply_nested_module() {
        // Test resolution of super::super:: in a deeply nested module
        let code = "use super::super::ancestor::Type;";
        let syntax: File = syn::parse_file(code).unwrap();
        let mut visitor = ModuleVisitor::new("a::b::c", ModuleScope::default(), None);
        visitor.visit_file(&syntax);

        let uses = &visitor.references.use_statements;
        assert_eq!(uses.len(), 1);
        assert_eq!(uses[0].to_path_string(), "crate::a::ancestor::Type");
        assert_eq!(uses[0].prefix(), PathPrefix::Crate);
    }

    #[test]
    fn test_resolve_preserves_groups() {
        // Test that resolution works with grouped imports
        let code = "use self::{foo, bar::Baz};";
        let syntax: File = syn::parse_file(code).unwrap();
        let mut visitor = ModuleVisitor::new("utils", ModuleScope::default(), None);
        visitor.visit_file(&syntax);

        let uses = &visitor.references.use_statements;
        assert_eq!(uses.len(), 1);
        assert_eq!(uses[0].to_path_string(), "crate::utils::{foo, bar::Baz}");
        assert_eq!(uses[0].prefix(), PathPrefix::Crate);
    }

    #[test]
    fn test_resolve_preserves_glob() {
        // Test that resolution works with glob imports
        let code = "use self::submodule::*;";
        let syntax: File = syn::parse_file(code).unwrap();
        let mut visitor = ModuleVisitor::new("utils", ModuleScope::default(), None);
        visitor.visit_file(&syntax);

        let uses = &visitor.references.use_statements;
        assert_eq!(uses.len(), 1);
        assert_eq!(uses[0].to_path_string(), "crate::utils::submodule::*");
        assert_eq!(uses[0].prefix(), PathPrefix::Crate);
        assert!(uses[0].has_glob());
    }

    #[test]
    fn test_resolve_preserves_alias() {
        // Test that resolution works with aliased imports
        let code = "use self::submodule::Type as MyType;";
        let syntax: File = syn::parse_file(code).unwrap();
        let mut visitor = ModuleVisitor::new("utils", ModuleScope::default(), None);
        visitor.visit_file(&syntax);

        let uses = &visitor.references.use_statements;
        assert_eq!(uses.len(), 1);
        assert_eq!(
            uses[0].to_path_string(),
            "crate::utils::submodule::Type as MyType"
        );
        assert_eq!(uses[0].prefix(), PathPrefix::Crate);
    }

    #[test]
    fn test_resolve_expression_paths() {
        // Test that resolution works for paths in expressions
        let code = "
            fn foo() {
                self::helper::do_something();
                super::sibling::bar();
            }
        ";
        let syntax: File = syn::parse_file(code).unwrap();
        let mut visitor = ModuleVisitor::new("utils::parser", ModuleScope::default(), None);
        visitor.visit_file(&syntax);

        assert!(visitor.references.value_refs.len() >= 2);

        // Check that paths are resolved
        let paths: Vec<String> = visitor
            .references
            .value_refs
            .iter()
            .map(TypeReference::to_path_string)
            .collect();

        assert!(
            paths
                .iter()
                .any(|p| p.contains("crate::utils::parser::helper"))
        );
        assert!(paths.iter().any(|p| p.contains("crate::utils::sibling")));
    }

    #[test]
    fn parse_file_returns_file_read_error_for_nonexistent_file() {
        let analyzer = CrateAnalyzer::new(Some("test"));
        let mut cache = ParseCache::new();
        let err = analyzer
            .parse_file(
                "mod",
                Path::new("/nonexistent/file.rs"),
                &[],
                &ModuleScope::default(),
                false,
                &mut cache,
            )
            .unwrap_err();
        assert!(matches!(err, AnalyzerError::FileRead { .. }));
    }

    #[test]
    fn parse_file_returns_parse_error_for_invalid_syntax() {
        let mut f = NamedTempFile::new().unwrap();
        writeln!(f, "this is not valid rust !!!").unwrap();
        let analyzer = CrateAnalyzer::new(Some("test"));
        let mut cache = ParseCache::new();
        let err = analyzer
            .parse_file(
                "mod",
                f.path(),
                &[],
                &ModuleScope::default(),
                false,
                &mut cache,
            )
            .unwrap_err();
        assert!(matches!(err, AnalyzerError::Parse { .. }));
    }

    #[test]
    fn parse_file_returns_inline_module_not_found_for_missing_scope() {
        let mut f = NamedTempFile::new().unwrap();
        writeln!(f, "mod real {{ pub struct Real; }}").unwrap();
        f.flush().unwrap();
        let analyzer = CrateAnalyzer::new(Some("test"));
        let mut cache = ParseCache::new();
        let err = analyzer
            .parse_file(
                "test::missing",
                f.path(),
                &["missing".to_owned()],
                &ModuleScope::default(),
                false,
                &mut cache,
            )
            .unwrap_err();
        assert!(matches!(
            err,
            AnalyzerError::InlineModuleNotFound { scope, .. } if scope == ["missing"]
        ));
    }

    #[test]
    fn parse_file_returns_collected_references() {
        let mut f = NamedTempFile::new().unwrap();
        writeln!(f, "use crate::a::B;\nuse crate::c::D;").unwrap();
        f.flush().unwrap();
        let analyzer = CrateAnalyzer::new(Some("test"));
        let mut cache = ParseCache::new();
        let refs = analyzer
            .parse_file(
                "mod",
                f.path(),
                &[],
                &ModuleScope::default(),
                false,
                &mut cache,
            )
            .unwrap();

        let paths: Vec<String> = refs.iter().map(TypeReference::to_path_string).collect();
        assert_eq!(paths, ["crate::a::B", "crate::c::D"]);
    }

    #[test]
    fn parse_file_for_a_target_root_skips_its_inline_modules() {
        // A target root is parsed as module `""`. Its inline modules (test
        // module included) are children parsed on their own, so none of their
        // references may land in the root's.
        let mut f = NamedTempFile::new().unwrap();
        writeln!(
            f,
            "use crate::top::Top;\n\
             pub mod a {{ pub mod b {{ use crate::bar::Bar; }} }}\n\
             #[cfg(test)]\nmod tests {{ use crate::baz::Baz; }}"
        )
        .unwrap();
        f.flush().unwrap();
        let analyzer = CrateAnalyzer::new(Some("test"));
        let mut cache = ParseCache::new();
        let refs = analyzer
            .parse_file(
                "",
                f.path(),
                &[],
                &ModuleScope::default(),
                false,
                &mut cache,
            )
            .unwrap();

        let paths: Vec<String> = refs.iter().map(TypeReference::to_path_string).collect();
        assert_eq!(paths, ["crate::top::Top"]);
    }

    // The same module path names a different module in each target.
    #[test]
    fn parse_file_keeps_nothing_between_modules_of_one_name() {
        let mut lib = NamedTempFile::new().unwrap();
        writeln!(lib, "use crate::a::B;").unwrap();
        lib.flush().unwrap();
        let mut bin = NamedTempFile::new().unwrap();
        writeln!(bin, "use crate::c::D;").unwrap();
        bin.flush().unwrap();
        let analyzer = CrateAnalyzer::new(Some("test"));
        let mut cache = ParseCache::new();

        let mut parse = |file: &NamedTempFile| -> Vec<String> {
            analyzer
                .parse_file(
                    "m",
                    file.path(),
                    &[],
                    &ModuleScope::default(),
                    false,
                    &mut cache,
                )
                .unwrap()
                .iter()
                .map(TypeReference::to_path_string)
                .collect()
        };

        assert_eq!(parse(&lib), ["crate::a::B"]);
        assert_eq!(parse(&bin), ["crate::c::D"]);
        assert_eq!(parse(&lib), ["crate::a::B"]);
    }

    // The library's crate name leads a `use` item and a qualified call alike.
    // Without a library the name reaches nothing in the package, so neither is
    // internal.
    #[test_case(Some("tool"), &["tool::greet", "tool::greet"] ; "package with a library")]
    #[test_case(None, &[] ; "package without a library")]
    fn crate_name_references_are_internal_only_with_a_library(
        crate_name: Option<&str>,
        expected: &[&str],
    ) {
        let mut f = NamedTempFile::new().unwrap();
        writeln!(f, "use tool::greet;\nfn main() {{ tool::greet(); }}").unwrap();
        f.flush().unwrap();
        let analyzer = CrateAnalyzer::new(crate_name);
        let mut cache = ParseCache::new();
        let refs = analyzer
            .parse_file(
                "main",
                f.path(),
                &[],
                &ModuleScope::default(),
                false,
                &mut cache,
            )
            .unwrap();

        let paths: Vec<String> = refs
            .iter()
            .filter(|r| analyzer.is_crate_reference(r))
            .map(TypeReference::to_path_string)
            .collect();
        assert_eq!(paths, expected);
    }

    /// Two bodies of one module, as under exclusive `#[cfg]`s: the child `kid` and the
    /// import `x` of the first mean nothing in the second.
    #[test]
    fn parse_file_reads_every_body_of_an_inline_module_by_itself() {
        let mut f = NamedTempFile::new().unwrap();
        writeln!(
            f,
            "#[cfg(unix)] mod imp {{ mod kid; use crate::a as x; fn f() {{ x::A; kid::K; }} }}\n\
             #[cfg(windows)] mod imp {{ use crate::b::B; fn f() {{ x::Y; kid::Z; }} }}\n\
             #[cfg(test)] mod imp {{ use crate::mock::M; }}"
        )
        .unwrap();
        f.flush().unwrap();
        let analyzer = CrateAnalyzer::new(None);
        let mut cache = ParseCache::new();
        let scope = ModuleScope {
            children: HashSet::from(["kid".to_owned()]),
            root_children: HashSet::from(["kid".to_owned()]),
            ..ModuleScope::default()
        };
        let mut paths = |include_tests| -> Vec<String> {
            let refs = analyzer
                .parse_file(
                    "imp",
                    f.path(),
                    &["imp".to_owned()],
                    &scope,
                    include_tests,
                    &mut cache,
                )
                .unwrap();
            refs.iter()
                .filter(|r| analyzer.is_crate_reference(r))
                .map(TypeReference::to_path_string)
                .collect()
        };

        let platforms = [
            "crate::a as x",
            "crate::a::A",
            "crate::imp::kid::K",
            "crate::b::B",
            "crate::kid::Z",
        ];
        assert_eq!(paths(false), platforms);
        assert_eq!(paths(true), [&platforms[..], &["crate::mock::M"]].concat());
    }

    // The items of a `use` that starts with braces share no path, so each one
    // passes or fails the internal filter by itself.
    #[test]
    fn items_of_a_use_that_starts_with_braces_are_filtered_one_by_one() {
        let mut f = NamedTempFile::new().unwrap();
        writeln!(
            f,
            "mod kid; use {{std::fmt, crate::a::X, kid::K, {{serde::de, tool::greet}}}};"
        )
        .unwrap();
        f.flush().unwrap();
        let analyzer = CrateAnalyzer::new(Some("tool"));
        let mut cache = ParseCache::new();
        let children = HashSet::from(["kid".to_owned()]);
        let refs = analyzer
            .parse_file(
                "user",
                f.path(),
                &[],
                &ModuleScope {
                    children,
                    ..ModuleScope::default()
                },
                false,
                &mut cache,
            )
            .unwrap();

        let paths: Vec<String> = refs
            .iter()
            .filter(|r| analyzer.is_crate_reference(r))
            .map(TypeReference::to_path_string)
            .collect();
        assert_eq!(paths, ["crate::a::X", "crate::user::kid::K", "tool::greet"]);
    }

    #[test]
    fn parse_file_returns_file_too_large_when_size_exceeds_limit() {
        use crate::cache::MAX_FILE_BYTES;
        let f = NamedTempFile::new().unwrap();
        f.as_file().set_len(MAX_FILE_BYTES + 1).unwrap();
        let analyzer = CrateAnalyzer::new(Some("test"));
        let mut cache = ParseCache::new();
        let err = analyzer
            .parse_file(
                "mod",
                f.path(),
                &[],
                &ModuleScope::default(),
                false,
                &mut cache,
            )
            .unwrap_err();
        assert!(matches!(
            err,
            AnalyzerError::FileTooLarge { size, limit, .. }
                if size == MAX_FILE_BYTES + 1 && limit == MAX_FILE_BYTES
        ));
    }

    /// Each way a source file can fail keeps its own variant and message on
    /// the analysis path.
    #[test]
    fn parse_source_error_maps_onto_analyzer_error() {
        let path = PathBuf::from("src/foo.rs");
        let io = AnalyzerError::from(ParseSourceError::Io {
            path: path.clone(),
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "gone"),
        });
        assert!(matches!(&io, AnalyzerError::FileRead { path: p, .. } if *p == path));
        assert_eq!(io.to_string(), "Failed to read file 'src/foo.rs': gone");

        let too_large = AnalyzerError::from(ParseSourceError::TooLarge {
            path: path.clone(),
            size: 11,
            limit: 10,
        });
        assert!(matches!(
            &too_large,
            AnalyzerError::FileTooLarge { path: p, size: 11, limit: 10 } if *p == path
        ));
        assert_eq!(
            too_large.to_string(),
            "File too large 'src/foo.rs': 11 bytes (limit 10 bytes)"
        );

        let parse = AnalyzerError::from(ParseSourceError::Parse {
            path: path.clone(),
            message: "expected `;`".to_owned(),
        });
        assert!(matches!(&parse, AnalyzerError::Parse { path: p, .. } if *p == path));
        assert_eq!(
            parse.to_string(),
            "Failed to parse file 'src/foo.rs': expected `;`"
        );
    }
}
