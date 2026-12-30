# How crawk Sees Dependencies

## Overview

Every analysis command — `use`, `why`, `deps` and `check` — runs on the same
model: crawk discovers the crate's modules, parses each one with `syn`,
collects the **paths** that point at other modules of the same crate, and maps
each path to the module that owns it. `list` stops after the first step.

The model is **syntactic**. crawk reads source text; it does not compile, expand
macros, evaluate `cfg`, or infer types. A dependency exists when a module
*writes a path* to another module. That is what makes crawk fast and
dependency-free, and it is also where every blind spot below comes from.

This document describes that shared model. Per-flag behavior lives in
`crawk <COMMAND> --help`; the `check` rule language lives in
[check.md](check.md).

## Modules

### Targets

crawk analyzes the package whose `Cargo.toml` sits at the crate root (`-p`,
default: cwd), using `cargo metadata` to find its targets:

| Target kind                  | Included       | Root module name                      |
|------------------------------|----------------|---------------------------------------|
| library (any crate type)     | always         | `lib`                                 |
| binary                       | always         | `bin@<name>`, cargo's target name     |
| integration test             | only with `-t` | `test@<name>`, cargo's target name    |
| example, bench, build script | never          | —                                     |

A package has at most one library, and it counts whatever its crate type:
`cargo metadata` reports a plain library as `lib`, but a proc-macro crate
(`[lib] proc-macro = true`) as `proc-macro` and an explicit `crate-type` as
`rlib`, `dylib`, `cdylib` or `staticlib` (possibly several, as in
`["cdylib", "rlib"]`). All of them are analyzed the same way, and a
`[lib] name` override renames the crate in paths either way.

The source path comes from `cargo metadata`, so it follows the manifest, not a
fixed layout. A binary is named after its target, **not** after its file:
`src/main.rs` of package `crawk` is `bin@crawk`, `src/bin/foo.rs` is `bin@foo`,
`src/bin/foo/main.rs` is `bin@foo` too, and `[[bin]] name = "modules-cli"` with
`path = "src/app.rs"` is `bin@modules-cli`. Cargo keeps binary names unique
within a package, so two binaries never share a name, whatever their files are
called. An integration test follows the same rule: `tests/integration.rs` is
`test@integration`, `tests/foo/main.rs` is `test@foo`, and `[[test]] name =
"integration"` with `path = "tests/mod.rs"` is `test@integration` too.

Library module paths are written **without** a target prefix and without
`crate::`: `parser::visitor`, not `crate::parser::visitor`. A binary's modules
go by their full path below its root, `bin@crawk::cli::overview`, so a binary's
`mod cli`, another binary's `mod cli` and a library's `mod cli` are three nodes
in the graph, even when two of them declare the same file. An integration test's
modules go by `test@integration::common` likewise, so `tests/cli.rs` and a library
module `cli` are two nodes. `list -T` shows which target each module belongs to.

One library module is the exception: a top-level module named `lib` (an inline
`mod lib` in `src/lib.rs`) would share its bare name with the root, so it goes by
`lib::lib`, its child by `lib::lib::inner`. The root's name leading it is no
segment of it: `--depth 1` keeps `lib::lib` whole, `list -d 1` shows it, and
`check --init` gives it its own entry. Read as a path, though, `lib::lib` lies
below `lib`, so `check` treats the two as parent and child: a loop between them
is containment, a `restrict` rule exempts their edges, and a layer listing `lib`
covers `lib::lib` too.

`check` rules take these names literally. On the command line (`use`, `why`,
`list`, `deps --route`) a bare path is accepted too:

- It reaches a module of the library or of a binary, and with `-t` of an
  integration test, when it names only one: `cli` is `bin@crawk::cli` when no other
  target has a `cli`, and the cargo name of a binary or test is its root (`my-tool`,
  `my-tool::cli`, `integration`).
- When it names several, the command fails and lists the full paths to pick
  from: `lib::cli, bin@a::cli, test@cli`. `lib::` spells the library's module.
  Without `-t` tests do not count, so the same `cli` can mean the library's module
  alone.
- The library's own names come first: `lib`, the crate name and the package name
  always mean the library, so the default binary, named like the package, is
  only reachable as `bin@<package>`. In a package without a library they mean its
  binary, or fail with the list if it has several.
- A library module named like one of them goes by its own name first: in crate
  `my_crate` with a module `my_crate`, `my_crate` and `my_crate::inner` are that
  module and its child, and `lib::my_crate` reaches it as well. `lib` alone is
  always the root. A module named `lib` goes by `lib::lib`, its child by
  `lib::lib::inner` (or `<crate name>::lib::inner`); `lib::inner` is a top-level
  `inner`.
- The file stem of a binary or test is no name of it: `main` fails, pointing at
  the binaries, and with `-t` the tests, with that stem.

### Discovery

Starting from each target root, crawk follows `mod` declarations:

- `mod foo;` resolves to `foo.rs` or `foo/mod.rs` in the declaring file's
  directory when that file is a target root, whatever it is called (a
  `[lib] path` such as `src/root.rs` too), or a `mod.rs`; under `<stem>/` for any
  other file, a `lib.rs` or `main.rs` below a root included (`mod x;` in
  `src/a/lib.rs` is `src/a/lib/x.rs`). Inside an inline module, under that
  module's name as well. A `mod` naming its own file, such as `mod lib;` in
  `src/lib.rs` (which rustc rejects as circular), is skipped.
- `mod foo { ... }` is an **inline module** — a module of its own, even though
  it shares a file with its parent. crawk tracks where inside the file it
  lives, so `self::` and `super::` resolve correctly there.
- `#[cfg(test)]` modules (including `cfg(all(test, …))`; `cfg(not(test))` is
  not a test module) are **skipped** unless `-t` is given.
- Every other `cfg` is **ignored**: `#[cfg(unix)] mod unix` and
  `#[cfg(windows)] mod windows` are both discovered, whatever the host, and so
  is code behind disabled features.
- One module can be declared several times under exclusive `cfg`s, each time in a
  file or inline: `#[cfg(unix)] mod imp;` beside
  `#[cfg(not(unix))] mod imp { ... }`. These are **variants** of one module `imp`,
  and all of them count, at any depth: its references, its child modules and the
  items a `-G` glob lists are those of every variant together. `list` shows the
  module once, with the file and visibility of the first variant. A variant behind
  `#[cfg(test)]` is test code like any other and counts with `-t` only.
- `#[path = "..."]` is **not supported**. A module declared that way is not
  discovered (`crawk use <it>` reports "not found"), and references to it fall
  back to `lib` (see [From reference to edge](#from-reference-to-edge)).

## What counts as a reference

The parser visits each module's own items — child modules are visited
separately and never attributed to the parent — and records a path when it
appears in one of these positions:

| Position                    | Example                                        |
|-----------------------------|------------------------------------------------|
| `use` declaration           | `use crate::graph::{Cycle, DependencyGraph};`  |
| type annotation             | `fn f(x: crate::model::AnalysisResult)`        |
| trait bound                 | `T: crate::reference::Render`                  |
| implemented trait           | `impl crate::fmt::Render for X`                |
| expression path             | `crate::parser::parse(src)`, `Kind::Plain`     |
| struct literal              | `crate::model::Options { .. }`                 |
| struct / tuple pattern      | `crate::model::Kind::Named(n) => …`            |
| macro path                  | `crate::log_edge!(…)`                          |
| macro arguments             | `info!("{}", crate::version::NAME)`            |
| attribute arguments         | `#[command(version = version::VERSION)]`       |

`use` declarations count anywhere, including inside function bodies.

Macro and attribute arguments are opaque token streams, not syntax trees, so
crawk scans them for `a::b[::c…]` sequences instead. This also covers
`macro_rules!` bodies: a `$crate::foo::bar` inside a macro **definition** counts
as a dependency of the module that *defines* the macro. The modules that invoke
it do not get that dependency. Doc comments and string literals are never
scanned, so an intra-doc link like ``[`crate::foo`]`` creates no edge.

### Internal vs external

Only paths into the analyzed package are kept. A path is internal when its
first segment is:

- `crate`, `self` or `super`;
- the name of a **direct child module** of the current module
  (`use child::Item`, the 2018-edition relative form). A child declared in one
  `cfg` variant of the module leads paths in that variant only;
- the name of a **top-level module** of the crate (`sibling::Item`, common under
  `use super::*;` in test modules), unless the name means something else there;
  see [below](#a-top-level-module-or-something-else);
- the **crate name of the library**. That is how a binary or test target
  reaches into the library, in a `use` item or in a path written out in place
  (`use crawk::Analyzer`, `.map(crawk::ModuleInfo::target)`). It is the name of
  the lib target, not of the package: `my-crate` is written `my_crate`, and a
  `[lib] name` setting replaces it. Inside the library such a path compiles
  only under `extern crate self as my_crate;`, and counts there too. A package
  without a library has no such name, so a path led by its own name is
  external.

Written out in place, these three names count only in a path of at least two
segments. A lone identifier is a local variable, a parameter, a function or a
macro — `let child = …; child.len()`, `child()`, `format!` — never a module,
even when it is spelled like one. A `use` item is different: it can name a module
with one segment, so `use child as c;` counts.

Everything else — `std::`, `serde::`, other workspace crates — is dropped.

#### A top-level module or something else

A crate, an import or a macro can share its name with a top-level module: a
crate with its own `mod error` still writes `use std::error;`. The name is then
read as rustc reads it, by the edition of the target (cargo's, so
`[[bin]] edition = "…"` counts). The first rule that fits decides:

1. Behind a **leading `::`** (`use ::core::fmt;`, `::core::mem::swap`) stands a
   crate, never a module. Only the library's own name is internal there. In
   edition 2015 such a path starts at the crate root, so a top-level module
   counts too.
2. In a **`use` item of edition 2015** the name is the top-level module.
3. An **import** of the name wins, wherever it leads: after `use std::error;`,
   `error::Error` is external, and after `use crate::log::error;`, `error::E` is
   `crate::log::error::E`.
4. The **library's crate name** in a binary or test is the library.
5. A **known crate** wins: `std`, `core`, `proc_macro` in a proc-macro crate, and
   the package's dependencies except build dependencies, under the names source
   uses (`rename` and `[lib] name` included). The exception is a path written in
   place in a module that globs the crate root (`use crate::*;`, or `use super::*;`
   right below the root): there rustc takes the module.
6. Otherwise it is the **top-level module**, except for a lone name in a `use`
   item. `use error;` counts only when the module has a glob import that can have
   brought `error` in and defines no `macro_rules! error` itself; without them the
   item re-exports a macro.

A child module comes before rules 2–6.

### Normalization

Before anything else, relative paths are rewritten to absolute ones:

- `self::x` in `a::b` becomes `crate::a::b::x`;
- `super::x` in `a::b` becomes `crate::a::x`, and `super::super::` climbs
  further. A `super` that would climb above the crate root stays unresolved
  (logged at debug level) and never becomes an edge;
- a bare child path `child::x` in `a::b` becomes `crate::a::b::child::x`. When a
  name is both a child and a top-level module, the child wins.

Names imported from the crate are remembered, so a path of at least two
segments that starts with an imported name resolves through the import, in code
as well as in macro and attribute arguments: after `use crate::version;`, both
`let n = version::NAME;` and `info!("{}", version::NAME)` yield
`crate::version::NAME`. An alias (`use crate::version as v;`) and a group
(`use crate::{a::b, version::{self, NAME}};`) work the same way, and so does an
imported type: after `use crate::shapes::Circle;`, `Circle::new()` yields
`crate::shapes::Circle::new`. A lone imported name adds nothing to its `use`
item. When a name is both imported and a child module, the module wins; an import
wins over a top-level module.

The resolved path can reach further than the import. After `use crate::x::io;`,
`io::util::read()` is an edge to `x::io::util`, next to the one to `x::io`.

## From reference to edge

`deps`, `why` and `check` do not work with references; they work with
**module → module edges**. Each reference is mapped to its target module like
this:

1. Take the reference's segments (`graph`, `Cycle`).
2. Find the **longest prefix that is a known module** (`graph`). That module is
   the target; the remaining segments (`Cycle`) are the **API name** shown by
   `-a` / `--show-apis`.
3. If no prefix is a known module, the target is the synthetic **`lib`** node.

Inside a binary or an integration test, a `crate::` path is looked up below that
target's root and falls back to the root itself, since there `crate` is the target:
`use crate::cli::Args` in `bin@crawk` is `bin@crawk -> bin@crawk::cli`, and an item
at the root of the file is `… -> bin@crawk`. A path led by the library's crate name
goes to the library as above.

`use` and `why` print the reference, not this mapping, so `crate::` stays in
their output, meaning the target that was queried. Dropping `crate::` gives the
module name only in the library: `crate::graph::Cycle` belongs to `graph`, but
`crate::cli::Args` printed for `bin@crawk` belongs to `bin@crawk::cli`. To process
results by module name, read `deps -a`, which has full names on both ends and the
symbols on the edge: `bin@crawk -> bin@crawk::cli [Args]`.

Two consequences follow, and both are deliberate:

- **The edge points at the module named in the path, not at the module that
  defines the item.** `use crate::graph::Cycle` creates `rules::eval -> graph`,
  even though `Cycle` is defined in `graph::cycles` and only re-exported by
  `graph`. A facade module is exactly as visible as it is in the source: if
  callers go through the facade, the graph shows them depending on the facade.
- **Crate-root re-exports land on `lib`.** `use crawk::AnnotatedEdges` in a
  binary, or `use crate::Standalone` for an item re-exported from `lib.rs`,
  produces `… -> lib`. The same fallback catches paths into modules crawk did
  not discover (a `#[path]` module shows up as `-> lib [aliased]`).

After mapping, self-loops (`a -> a`) are dropped and duplicate edges merge,
with their API names unioned. With `--depth N`, both ends are truncated first,
so edges that collapse onto one pair, or onto a self-loop, merge or disappear
too. A binary's root is the first segment of its modules, so `--depth 1` shows
each binary as a single node and `--depth 2` its top-level modules.

## Test code

Test code is excluded by default at two levels:

- `#[cfg(test)] mod …` blocks are neither discovered nor visited — nothing
  inside them counts;
- integration-test targets (`tests/*.rs`) are not analyzed at all.

`-t` / `--include-tests` turns both on. The test module then becomes a module
of its own (`parser::tests`) with its own outgoing edges, which is why `-t`
can add nodes, edges and even new cycles to the graph.

The `cfg(test)` check applies to **modules only**. A `#[cfg(test)]` on a single
item — a helper function, a `use` — is not recognized, so its references count
in every mode.

## Blind spots

The syntactic model cannot see dependencies that are never written as a
path. It misses:

- **method calls and field access**: `x.render()` names no module; the edge
  exists only if the type or trait is imported or written out somewhere in the
  module (which is usually the case);
- **inferred types**: `let g = build();` records `build`'s module, not the
  module of the type it returns;
- **macro expansion**: derives, attribute macros and `macro_rules!` output are
  never expanded (see the definition-site rule above), and a bare
  `my_macro!()` reached through `#[macro_use]` has no path to follow;
- **the scope of an import**: imported names are remembered per module, in
  source order, not per function or block. After `use crate::x::io;` inside one
  function, `io::stdin()` in a later one reads as `crate::x::io::stdin`, even if
  that function has its own `use std::io;`. The API name is then wrong, and if
  the path happens to match a child of the imported module, so is the edge. A
  `use std::error;` inside one function likewise hides a top-level `error` in the
  rest of the module. A path written above its `use` item does not resolve, or
  reads as the top-level module of that name;
- **what a glob brings in**: globs are not followed. With a top-level module
  `core`, `core::Mine` after `use super::*;` two levels below the root reads as the
  crate `core`, even when the parent module globs the root itself;
- **conditional compilation**: every `cfg` branch counts except `cfg(test)`
  modules, so a platform- or feature-gated edge is always present, and a module
  with several `cfg` variants has the edges of them all, though no build has;
- **modules declared by a macro**: a `mod` inside `cfg_if! { ... }` or another
  macro call is not discovered, so `list`, `deps` and `check` lack the module. `use`
  finds it by name if its file is in the default place;
- **`#[path]` modules**: not discovered; see [Discovery](#discovery);
- **other crates**: workspace siblings are external. Run crawk once per
  package.

In practice, a module that really uses another one almost always names it in
at least one `use` or type position, so the module graph is reliable. What is
approximate is the **API list** from `--show-apis`: it contains the names that
were written, not every item the module touches.

## How the commands use the model

| Command | Scope                                   | Groups `{A, B}`       | Globs `foo::*`                          | Output unit              |
|---------|-----------------------------------------|-----------------------|-----------------------------------------|--------------------------|
| `list`  | every target, or one subtree            | —                     | —                                       | module                   |
| `use`   | one module; `-r` adds its subtree       | kept, `-e` expands    | kept, `-G` expands                      | reference, as written    |
| `why`   | SOURCE (`-r` adds subtree) → one TARGET | always expanded       | kept (the edge goes to `foo`)           | reference                |
| `deps`  | every module in every target            | always expanded       | kept (the edge goes to `foo`)           | module → module edge     |
| `check` | same graph as `deps`                    | always expanded       | kept (the edge goes to `foo`)           | violated edge            |

Things that follow from this table:

- **`use -r` and `deps` can disagree.** `use` prints references (`crate::graph::Cycle`),
  `deps` prints edges (`rules::eval -> graph`). `use` without `-e` also shows a
  grouped import as one line, unless the braces come first: the items of
  `use {crate::a::X, crate::b::Y};` share no path, so each gets its own line.
  And `use` analyzes the library target unless you
  name a binary (`bin@crawk`) or one of its modules, or with `-t` a test root
  (`test@integration`), while `deps` always covers all targets.
- **`-G` exists only on `use`.** It reads the glob target's source and lists
  the items visible to the importing module: `pub`, `pub(crate)`, and
  `pub(super)` / `pub(in path)` when the importer is inside the allowed scope.
  `pub use` re-exports are listed by their exported name, and glob re-exports
  (`pub use x::*`) are not followed. The graph commands do not need `-G`,
  because a glob already names its module.
- **`why` accepts `lib` as a TARGET**, since crate-root re-exports resolve
  there. A TARGET that is not a module gives an empty answer, not an error.
- **`check` sees exactly the `deps` graph**, so every blind spot above is a
  blind spot of the architectural gate too. An edge hidden from `deps` cannot
  violate a rule.
