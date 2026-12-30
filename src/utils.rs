//! Shared utility functions used across multiple modules.

use proc_macro2::TokenTree;
use syn::{Attribute, Item, ItemMod, Meta};

use crate::constants::{ATTR_CFG, MODULE_NAME_TEST};

/// Finds every body of the inline module at `path` below `items`.
///
/// One path can have several: `#[cfg(unix)] mod imp { … }` beside
/// `#[cfg(windows)] mod imp { … }`, at any level. All of them count, whatever the
/// `cfg`, except test code: without `include_tests`, a body standing behind a
/// `#[cfg(test)]` is left out, unless `path` names nothing else.
///
/// An empty `path` names `items` themselves. The result is empty if no variant has
/// the module, or only as a file (`mod foo;`).
pub(crate) fn inline_module_bodies<'a, T: AsRef<str>>(
    items: &'a [Item],
    path: &[T],
    include_tests: bool,
) -> Vec<&'a [Item]> {
    let mut bodies = vec![(items, false)];
    for segment in path {
        bodies = bodies
            .into_iter()
            .flat_map(|(items, in_test)| {
                items.iter().filter_map(move |item| match item {
                    Item::Mod(ItemMod {
                        attrs,
                        ident,
                        content: Some((_, body)),
                        ..
                    }) if ident == segment.as_ref() => {
                        Some((body.as_slice(), in_test || has_cfg_test(attrs)))
                    }
                    _ => None,
                })
            })
            .collect();
    }
    let keep_tests = include_tests || bodies.iter().all(|(_, in_test)| *in_test);
    bodies
        .into_iter()
        .filter(|(_, in_test)| keep_tests || !in_test)
        .map(|(body, _)| body)
        .collect()
}

/// Checks if a slice of attributes contains `#[cfg(test)]` or a compound form
/// that includes `test` (e.g., `#[cfg(all(test, ...))]`, `#[cfg(any(test, ...))]`).
///
/// Returns `false` for `#[cfg(not(test))]` — the `not(...)` group is skipped.
pub(crate) fn has_cfg_test(attrs: &[Attribute]) -> bool {
    fn stream_contains_test(stream: proc_macro2::TokenStream) -> bool {
        let tokens: Vec<TokenTree> = stream.into_iter().collect();
        let mut i = 0;
        while i < tokens.len() {
            match &tokens[i] {
                TokenTree::Ident(ident) if ident == MODULE_NAME_TEST => return true,
                TokenTree::Ident(ident) if ident == "not" => {
                    // Skip the `not(...)` group entirely
                    if matches!(tokens.get(i + 1), Some(TokenTree::Group(_))) {
                        i += 2;
                        continue;
                    }
                }
                TokenTree::Group(group) if stream_contains_test(group.stream()) => {
                    return true;
                }
                _ => {}
            }
            i += 1;
        }
        false
    }

    for attr in attrs {
        if let Meta::List(meta_list) = &attr.meta
            && meta_list.path.is_ident(ATTR_CFG)
            && stream_contains_test(meta_list.tokens.clone())
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use syn::parse_quote;
    use test_case::test_case;

    #[test]
    fn test_simple_cfg_test() {
        let attrs: Vec<Attribute> = vec![parse_quote!(#[cfg(test)])];
        assert!(has_cfg_test(&attrs));
    }

    #[test]
    fn test_cfg_all_with_test() {
        let attrs: Vec<Attribute> = vec![parse_quote!(#[cfg(all(test, feature = "foo"))])];
        assert!(has_cfg_test(&attrs));
    }

    #[test]
    fn test_cfg_any_with_test() {
        let attrs: Vec<Attribute> = vec![parse_quote!(#[cfg(any(test, doc))])];
        assert!(has_cfg_test(&attrs));
    }

    #[test]
    fn test_cfg_test_among_multiple_attrs() {
        let attrs: Vec<Attribute> = vec![
            parse_quote!(#[derive(Debug)]),
            parse_quote!(#[cfg(test)]),
            parse_quote!(#[allow(unused)]),
        ];
        assert!(has_cfg_test(&attrs));
    }

    #[test]
    fn test_cfg_not_test_returns_false() {
        let attrs: Vec<Attribute> = vec![parse_quote!(#[cfg(not(test))])];
        assert!(!has_cfg_test(&attrs));
    }

    #[test]
    fn test_no_cfg_attr_returns_false() {
        let attrs: Vec<Attribute> = vec![parse_quote!(#[derive(Debug)])];
        assert!(!has_cfg_test(&attrs));
    }

    #[test]
    fn test_cfg_other_target_returns_false() {
        let attrs: Vec<Attribute> = vec![parse_quote!(#[cfg(target_os = "linux")])];
        assert!(!has_cfg_test(&attrs));
    }

    #[test]
    fn test_empty_attrs_returns_false() {
        assert!(!has_cfg_test(&[]));
    }

    #[test]
    fn test_cfg_all_with_not_test_returns_false() {
        let attrs: Vec<Attribute> = vec![parse_quote!(#[cfg(all(not(test)))])];
        assert!(!has_cfg_test(&attrs));
    }

    #[test]
    fn test_cfg_all_test_and_not_test() {
        let attrs: Vec<Attribute> = vec![parse_quote!(#[cfg(all(test, not(feature = "x")))])];
        assert!(has_cfg_test(&attrs));
    }

    // --- inline_module_bodies ---

    /// The names of the structs in each body of the module at `path`.
    fn bodies(code: &str, path: &[&str], include_tests: bool) -> Vec<String> {
        let items = syn::parse_file(code).unwrap().items;
        inline_module_bodies(&items, path, include_tests)
            .into_iter()
            .map(|body| {
                body.iter()
                    .filter_map(|item| match item {
                        Item::Struct(item) => Some(item.ident.to_string()),
                        _ => None,
                    })
                    .collect()
            })
            .collect()
    }

    #[test_case("struct Top;", &[], &["Top"]; "an empty path names the items themselves")]
    #[test_case("mod a { struct A; }", &["a"], &["A"]; "one level")]
    #[test_case("mod a { mod b { struct B; } }", &["a", "b"], &["B"]; "two levels")]
    #[test_case("mod a {}", &["a"], &[""]; "an empty body is a body")]
    #[test_case("mod a {}", &["b"], &[]; "missing")]
    #[test_case("mod a {}", &["a", "b"], &[]; "missing below an inline module")]
    #[test_case("mod a;", &["a"], &[]; "a file module has no body here")]
    #[test_case(
        "#[cfg(unix)] mod a { struct U; } #[cfg(windows)] mod a { struct W; }",
        &["a"], &["U", "W"]; "every variant")]
    #[test_case(
        "#[cfg(unix)] mod a { struct U; } #[cfg(windows)] mod a { mod b { struct W; } }",
        &["a", "b"], &["W"]; "only the second variant has the child")]
    #[test_case(
        "#[cfg(unix)] mod a { mod b { struct X; } mod b { struct Y; } } \
         #[cfg(windows)] mod a { mod b { struct Z; } }",
        &["a", "b"], &["X", "Y", "Z"]; "variants inside variants")]
    #[test_case(
        "#[cfg(unix)] mod a; #[cfg(windows)] mod a { struct W; }",
        &["a"], &["W"]; "the inline variant beside a file")]
    fn inline_module_bodies_finds(code: &str, path: &[&str], expected: &[&str]) {
        assert_eq!(bodies(code, path, false), expected);
    }

    #[test_case(
        "#[cfg(test)] mod a { struct T; } #[cfg(not(test))] mod a { struct P; }",
        &["a"], &["P"], &["T", "P"]; "a test variant")]
    #[test_case(
        "#[cfg(test)] mod a { mod b { struct T; } } mod a { mod b { struct P; } }",
        &["a", "b"], &["P"], &["T", "P"]; "below a test variant")]
    #[test_case(
        "mod a { #[cfg(test)] mod tests { struct T; } }",
        &["a", "tests"], &["T"], &["T"]; "a path that only test code has")]
    fn inline_module_bodies_with_and_without_tests(
        code: &str,
        path: &[&str],
        without: &[&str],
        with: &[&str],
    ) {
        assert_eq!(bodies(code, path, false), without);
        assert_eq!(bodies(code, path, true), with);
    }
}
