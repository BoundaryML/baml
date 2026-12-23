//! Turns the starter code of a port's Rust into the code that implements its
//! `rust function`s and `rust class`es, from the `shim.json` the port wrote.
//!
//! The port owns `lib.rs` and `Cargo.toml`: each run has `baml check` write
//! them anew, so the signatures always match the BAML side, and then replaces
//! every `baml_todo!` and every struct without fields with the shim's.

use crate::patch::Krate;
use crate::shim::{HANDLES, Outlined, PRELUDE, Spec};
use anyhow::{Context, Result, bail};
use quote::ToTokens;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use syn::ext::IdentExt;
use syn::spanned::Spanned;
use syn::visit::Visit;

/// The package's crate root and its manifest, in the port's output.
pub(crate) const LIB: &str = "baml_src/lib.rs";
pub(crate) const MANIFEST: &str = "Cargo.toml";
/// The directory of the types crates, whose names end with the package's.
const GENERATED: &str = ".baml/rust/generated";

/// `(first line, last line, key)`; a key is a `Spec` key.
type KeyLines = (usize, usize, String);

/// The outlines in each patched file, by its path relative to the port's
/// output directory.
type PlacedOutlines = Vec<(PathBuf, Vec<KeyLines>)>;

/// Where each shim key sits in the filled `lib.rs`, by line range.
#[derive(Default)]
pub(crate) struct RustLayout {
    pub lib: PathBuf,
    pub functions: Vec<KeyLines>,
    pub types: Vec<KeyLines>,
    pub outlines: PlacedOutlines,
}

impl RustLayout {
    fn find(spans: &[KeyLines], line: usize) -> Option<&str> {
        spans
            .iter()
            .find(|(lo, hi, _)| (*lo..=*hi).contains(&line))
            .map(|(_, _, k)| k.as_str())
    }

    pub(crate) fn function_at(&self, line: usize) -> Option<&str> {
        Self::find(&self.functions, line)
    }

    /// The outline at `line` of `file`, whose path rustc gives in full or
    /// relative to the output.
    pub(crate) fn outline_at(&self, file: &Path, line: usize) -> Option<&str> {
        let (_, spans) = self.outlines.iter().find(|(f, _)| file.ends_with(f))?;
        Self::find(spans, line)
    }

    pub(crate) fn type_at(&self, line: usize) -> Option<&str> {
        Self::find(&self.types, line)
    }
}

/// Has the next `baml check` write the starter code anew.
pub(crate) fn restart(out: &Path) -> Result<()> {
    for file in [LIB, MANIFEST] {
        match std::fs::remove_file(out.join(file)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(e).with_context(|| format!("removing the port's {file}"));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Fills the starter code in `out`, which it has none of when the port keeps
/// nothing in Rust.
pub(crate) fn fill(out: &Path) -> Result<Option<RustLayout>> {
    let spec: Spec = serde_json::from_str(
        &std::fs::read_to_string(out.join("shim.json")).context("reading shim.json")?,
    )?;
    let lib = out.join(LIB);
    if spec.functions.is_empty() && spec.types.is_empty() && !lib.exists() {
        return Ok(None);
    }
    let text =
        std::fs::read_to_string(&lib).with_context(|| format!("reading {}", lib.display()))?;
    let mut ast = syn::parse_file(&text)?;
    let filled = fill_items(&spec, &mut ast)?;
    let types = types_crate(&ast)?;
    let types_file = out.join(GENERATED).join(&types).join("src/lib.rs");
    let types_file = std::fs::read_to_string(&types_file)
        .with_context(|| format!("reading {}", types_file.display()))?;
    let readers = crate::owned::readers(&syn::parse_file(&types_file)?, filled.is_async);
    let mut own = format!(
        "#[doc(hidden)] pub use ::{types} as port_bindings;
         #[doc(hidden)] pub mod port_types {{ {} }}
         {}",
        spec.conversions.concat(),
        filled.handles.items(HANDLES)
    );
    let bodies = prettyplease::unparse(&ast);
    own.push_str(&readers);
    let own = prettyplease::unparse(&syn::parse_file(&own)?);
    let io = if [&bodies, &own]
        .iter()
        .any(|text| text.contains("port_io::"))
    {
        crate::shim::IO_ERRORS
    } else {
        ""
    };
    let os = if bodies.contains("port_os::") {
        crate::os::PRELUDE
    } else {
        ""
    };
    let process = if bodies.contains("port_process::") {
        crate::process::PRELUDE
    } else {
        ""
    };
    let tokio = |k: &&Krate| k.name == crate::tokio_table::CRATE;
    let tokio = spec.crates.iter().find(tokio);
    let futures = match (bodies.contains("port_futures::"), tokio) {
        (false, _) => "",
        (true, Some(_)) => crate::shim::BLOCK_ON_TOKIO,
        (true, None) => crate::shim::BLOCK_ON,
    };
    let filled = format!("{bodies}{PRELUDE}{io}{os}{process}{futures}{own}");
    std::fs::write(&lib, &filled)?;
    let mut outlines = spec.outlines.clone();
    for (file, fns) in &mut outlines {
        add_named_crates(out, file, fns, &spec.crates)?;
    }
    let mut layout = RustLayout {
        lib,
        outlines: place_outlines(out, &outlines)?,
        ..RustLayout::default()
    };
    locate(&syn::parse_file(&filled)?.items, &mut vec![], &mut layout);
    let lock = spec.lock.as_ref().map(|lock| out.join(lock));
    depend(out, &spec.crates, lock.as_deref())?;
    if !futures.is_empty()
        && let Some(tokio) = tokio
    {
        // The runtime of `port_futures` has threads.
        let mut tokio = tokio.clone();
        tokio.features.push("rt-multi-thread".into());
        tokio.features.sort();
        tokio.features.dedup();
        add_dependencies(&out.join(MANIFEST), Path::new(""), [&tokio])?;
    }
    Ok(Some(layout))
}

/// The types crate that the starter code uses.
fn types_crate(ast: &syn::File) -> Result<String> {
    let used = ast.items.iter().find_map(|item| match item {
        syn::Item::Macro(m) if m.mac.path.segments.last()?.ident == "link" => {
            Some(m.mac.path.segments.first()?.ident.to_string())
        }
        _ => None,
    });
    used.context("the starter code links no types crate")
}

/// Has the project in `project` depend on `crates`, whose copies are where
/// they are in a port's output. It starts from the lock file `lock` if it has
/// none.
///
/// A release build compiles what `cfg(debug_assertions)` has, as the build
/// that was ported did: the port reads the fields and calls the functions of
/// that one.
pub(crate) fn depend(project: &Path, crates: &[Krate], lock: Option<&Path>) -> Result<()> {
    let manifest = project.join(MANIFEST);
    add_dependencies(&manifest, Path::new(""), crates)?;
    add_patches(&manifest, crates)?;
    edit(&manifest, |doc| {
        // The copies are libraries, which build as those of a registry do.
        let workspace = table(doc, "workspace")?;
        workspace.insert(
            "exclude",
            toml_edit::value(toml_edit::Array::from_iter([crate::patch::DIR])),
        );
        let mut release = toml_edit::Table::new();
        release.insert("debug-assertions", toml_edit::value(true));
        let mut profile = toml_edit::Table::new();
        profile.set_implicit(true);
        profile.insert("release", toml_edit::Item::Table(release));
        doc.insert("profile", toml_edit::Item::Table(profile));
        Ok(())
    })?;
    if let Some(lock) = lock
        && !project.join("Cargo.lock").exists()
    {
        std::fs::copy(lock, project.join("Cargo.lock"))?;
    }
    Ok(())
}

fn edit(
    manifest: &Path,
    edit: impl FnOnce(&mut toml_edit::DocumentMut) -> Result<()>,
) -> Result<()> {
    let text = std::fs::read_to_string(manifest)
        .with_context(|| format!("reading {}", manifest.display()))?;
    let mut doc = text.parse()?;
    edit(&mut doc)?;
    std::fs::write(manifest, doc.to_string())?;
    Ok(())
}

fn table<'d>(doc: &'d mut toml_edit::DocumentMut, name: &str) -> Result<&'d mut toml_edit::Table> {
    doc.entry(name)
        .or_insert_with(toml_edit::table)
        .as_table_mut()
        .with_context(|| format!("`{name}` is not a table in the manifest"))
}

/// Starts a part of a patched file that holds outlines, and [`OUTLINES_END`]
/// ends it.
const OUTLINES: &str = "\n// Statements the port keeps in Rust.\n";
const OUTLINES_END: &str = "// End of the statements the port keeps in Rust.\n";

/// The module, among the outlines of a module, of the functions that stand
/// for those it may not have (see `Outlined::absent`): the module imports
/// all of them, and an item of its own comes before an import of all.
const ABSENT: &str = "absent";

/// The files that hold outlines, from one fill to the next.
const OUTLINED: &str = "outlined.json";

/// `text` without the parts that hold outlines.
fn without_outlines(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, part)) = rest.split_once(OUTLINES) {
        out.push_str(before);
        rest = part.split_once(OUTLINES_END).map_or("", |(_, after)| after);
    }
    out.push_str(rest);
    out
}

/// Where the outlines of the functions in `modules` go in `file`: before the
/// closing brace of the innermost module, or at the end of the file for
/// those of the file's own module.
fn outlines_at(file: &syn::File, text: &str, modules: &[String]) -> Result<usize> {
    let mut items = &file.items;
    let mut close = None;
    for name in modules {
        let inner = items.iter().find_map(|i| match i {
            syn::Item::Mod(m) if m.ident.unraw() == name.as_str() => m.content.as_ref(),
            _ => None,
        });
        let (brace, inner) = inner.with_context(|| format!("no module `{name}`"))?;
        close = Some(brace.span.close().start());
        items = inner;
    }
    let Some(close) = close else {
        return Ok(text.len());
    };
    let line = text.split_inclusive('\n').take(close.line - 1);
    let line: usize = line.map(str::len).sum();
    let column = text[line..].char_indices().nth(close.column);
    Ok(line + column.map_or(0, |(at, _)| at))
}

/// Replaces the outlines of an earlier fill with `outlines`, and says which
/// lines of each file they are on.
fn place_outlines(
    out: &Path,
    outlines: &BTreeMap<PathBuf, Vec<Outlined>>,
) -> Result<PlacedOutlines> {
    let state = out.join(OUTLINED);
    let old: Vec<PathBuf> = if state.exists() {
        serde_json::from_str(&std::fs::read_to_string(&state)?)?
    } else {
        vec![]
    };
    for file in old.iter().filter(|f| !outlines.contains_key(*f)) {
        let path = out.join(file);
        std::fs::write(&path, without_outlines(&std::fs::read_to_string(&path)?))?;
    }
    std::fs::write(
        &state,
        serde_json::to_string(&outlines.keys().collect::<Vec<_>>())?,
    )?;
    let mut placed = vec![];
    for (file, fns) in outlines {
        let path = out.join(file);
        let source = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        let source = without_outlines(&source);
        let parsed =
            syn::parse_file(&source).with_context(|| format!("parsing {}", path.display()))?;
        let mut by_module: BTreeMap<usize, Vec<&Outlined>> = BTreeMap::new();
        for f in fns {
            let at = outlines_at(&parsed, &source, &f.modules)
                .with_context(|| format!("placing {} in {}", f.key, path.display()))?;
            by_module.entry(at).or_default().push(f);
        }
        let mut text = String::new();
        let mut done = 0;
        let mut spans = vec![];
        for (at, fns) in by_module {
            text.push_str(&source[done..at]);
            done = at;
            text.push_str(OUTLINES);
            writeln!(
                text,
                "#[doc(hidden)]\n#[allow(dead_code, missing_docs, unreachable_code, unused_imports, unused_mut)]\npub mod {} {{\nuse super::*;",
                crate::outline::MODULE
            )?;
            let written = |item: &str, key: &str| {
                let item = syn::parse_str(item).with_context(|| format!("parsing {key}:\n{item}"));
                item.map(|item| prettyplease::unparse(&item))
            };
            for f in &fns {
                let lo = text.lines().count() + 1;
                text.push_str(&written(&f.item, &f.key)?);
                spans.push((lo, text.lines().count(), f.key.clone()));
            }
            // What the module takes each name for that it has no item of.
            let absent: Vec<_> = fns.iter().filter(|f| f.absent.is_some()).collect();
            if !absent.is_empty() {
                writeln!(text, "#[doc(hidden)]\npub mod {ABSENT} {{")?;
                for f in &absent {
                    let lo = text.lines().count() + 1;
                    text.push_str(&written(f.absent.as_deref().unwrap_or_default(), &f.key)?);
                    spans.push((lo, text.lines().count(), f.key.clone()));
                }
                text.push_str("}\n");
            }
            text.push_str("}\n");
            if !absent.is_empty() {
                writeln!(
                    text,
                    "#[allow(unused_imports)]\nuse self::{}::{ABSENT}::*;",
                    crate::outline::MODULE
                )?;
            }
            text.push_str(OUTLINES_END);
        }
        text.push_str(&source[done..]);
        std::fs::write(&path, text)?;
        placed.push((file.clone(), spans));
    }
    Ok(placed)
}

fn lines(s: proc_macro2::Span) -> (usize, usize) {
    (s.start().line, s.end().line)
}

/// Records the line range of every key `fill_items` filled.
fn locate(items: &[syn::Item], modules: &mut Vec<String>, layout: &mut RustLayout) {
    for item in items {
        match item {
            syn::Item::Mod(m) => {
                let Some((_, content)) = &m.content else {
                    continue;
                };
                modules.push(m.ident.unraw().to_string());
                locate(content, modules, layout);
                modules.pop();
            }
            syn::Item::Fn(f) if *modules == ["port_types"] => {
                let (lo, hi) = lines(f.span());
                layout
                    .functions
                    .push((lo, hi, format!("port_types.{}", f.sig.ident)));
            }
            syn::Item::Struct(s) if modules.first().is_some_and(|m| m == HANDLES) => {
                let (lo, hi) = lines(s.span());
                let ns = &modules[1..];
                layout.types.push((lo, hi, type_key(ns, &s.ident)));
            }
            syn::Item::Impl(imp) => {
                let Some(ns) = namespace(imp) else { continue };
                for it in &imp.items {
                    if let syn::ImplItem::Fn(f) = it {
                        let (lo, hi) = lines(f.span());
                        layout.functions.push((lo, hi, fn_key(&ns, &f.sig.ident)));
                    }
                }
            }
            _ => {}
        }
    }
}

fn fn_key(ns: &[String], name: &syn::Ident) -> String {
    let name = name.unraw().to_string();
    let path = ns.iter().chain([&name]).map(String::as_str);
    path.collect::<Vec<_>>().join(".")
}

fn type_key(ns: &[String], name: &syn::Ident) -> String {
    let name = name.unraw().to_string();
    let path = ns.iter().chain([&name]).map(String::as_str);
    path.collect::<Vec<_>>().join("::")
}

/// The handles of a port, in a module for each namespace, which can have the
/// name of a crate, and of the class of another.
#[derive(Default)]
struct Handles {
    here: Vec<String>,
    inside: BTreeMap<String, Handles>,
}

impl Handles {
    fn add(&mut self, ns: &[String], definition: &str) {
        match ns {
            [] => self.here.push(definition.to_owned()),
            [first, rest @ ..] => {
                let inside = self.inside.entry(first.clone()).or_default();
                inside.add(rest, definition);
            }
        }
    }

    /// The module `name` of them.
    fn items(&self, name: &str) -> String {
        let inside = self.inside.iter().map(|(name, h)| h.items(name));
        format!(
            "#[doc(hidden)] pub mod {} {{ {} {} }}",
            crate::shim::ident(name),
            self.here.concat(),
            inside.collect::<String>()
        )
    }
}

/// What the starter code was filled with.
struct FilledItems {
    handles: Handles,
    /// Whether some binding is `async`.
    is_async: bool,
}

/// Puts the bodies of `spec` in the starter code `ast`, whose struct for each
/// `rust class` becomes a name of the handle.
fn fill_items(spec: &Spec, ast: &mut syn::File) -> Result<FilledItems> {
    let mut filled = FilledItems {
        handles: Handles::default(),
        is_async: false,
    };
    let mut missing = vec![];
    // The key of each class, by the struct the starter code has for it.
    let mut classes: BTreeMap<String, String> = BTreeMap::new();
    for item in &mut ast.items {
        let syn::Item::Impl(imp) = item else { continue };
        let Some(ns) = namespace(imp) else { continue };
        for it in &mut imp.items {
            match it {
                syn::ImplItem::Type(t) => {
                    // A class of another namespace is named too, by a name
                    // that the namespace has no class of.
                    let key = type_key(&ns, &t.ident);
                    if let (Some(definition), syn::Type::Path(of)) = (spec.types.get(&key), &t.ty)
                        && let Some(of) = of.path.get_ident()
                    {
                        filled.handles.add(&ns, definition);
                        classes.insert(of.to_string(), key);
                    }
                }
                syn::ImplItem::Fn(f) => {
                    let key = fn_key(&ns, &f.sig.ident);
                    let Some(body) = spec.functions.get(&key) else {
                        missing.push(key);
                        continue;
                    };
                    filled.is_async |= crate::owned::is_async(&f.sig);
                    let lets = crate::owned::parameters(&f.sig).map_err(anyhow::Error::msg)?;
                    let body = if crate::owned::is_async(&f.sig) && !throws(&f.sig) {
                        format!("::core::result::Result::Ok({{ {body} }})")
                    } else {
                        body.clone()
                    };
                    f.block = syn::parse_str(&format!("{{\n{lets}{body}\n}}"))
                        .with_context(|| format!("parsing the body of {key}:\n{body}"))?;
                }
                _ => {}
            }
        }
    }
    for item in &mut ast.items {
        match item {
            syn::Item::Struct(s) if matches!(s.fields, syn::Fields::Unit) => {
                let Some(key) = classes.get(&s.ident.to_string()) else {
                    missing.push(s.ident.to_string());
                    continue;
                };
                let path = key.split("::").map(crate::shim::ident);
                let path = path.collect::<Vec<_>>().join("::");
                let name = &s.ident;
                *item = syn::parse_str(&format!("use crate::{HANDLES}::{path} as {name};"))?;
            }
            // Every function has a body.
            syn::Item::Use(u) => leave_out(&mut u.tree, "baml_todo"),
            _ => {}
        }
    }
    if !missing.is_empty() {
        bail!("the shim has nothing for {}", missing.join(", "));
    }
    Ok(filled)
}

/// Whether the `async` binding `sig` throws anything: its `Throws` then says
/// what.
fn throws(sig: &syn::Signature) -> bool {
    struct Throws(bool);
    impl Visit<'_> for Throws {
        fn visit_path_segment(&mut self, s: &syn::PathSegment) {
            self.0 |= s.ident == "Throws" && !s.arguments.is_empty();
            syn::visit::visit_path_segment(self, s);
        }
    }
    let mut throws = Throws(false);
    throws.visit_return_type(&sig.output);
    throws.0
}

/// Leaves `name` out of the import `tree`.
fn leave_out(tree: &mut syn::UseTree, name: &str) {
    match tree {
        syn::UseTree::Path(p) => leave_out(&mut p.tree, name),
        syn::UseTree::Group(g) => {
            let kept = std::mem::take(&mut g.items).into_iter();
            g.items = kept
                .filter(|t| !matches!(t, syn::UseTree::Name(n) if n.ident == name))
                .collect();
            for tree in &mut g.items {
                leave_out(tree, name);
            }
        }
        _ => {}
    }
}

/// The namespace of `impl impls::root::a::b::Namespace for Package`: `[a, b]`.
fn namespace(imp: &syn::ItemImpl) -> Option<Vec<String>> {
    let (_, path, _) = imp.trait_.as_ref()?;
    let segs = path.segments.iter().map(|s| s.ident.unraw().to_string());
    match segs.collect::<Vec<_>>().as_slice() {
        [impls, root, ns @ .., last]
            if impls == "impls" && root == "root" && last == "Namespace" =>
        {
            Some(ns.to_vec())
        }
        _ => None,
    }
}

/// A `{ ... }` table with `default-features = false` and `features`.
fn dep_table(k: &Krate) -> toml_edit::InlineTable {
    let mut t = toml_edit::InlineTable::new();
    t.insert("package", k.package.as_str().into());
    t.insert("default-features", false.into());
    let features: toml_edit::Array = k.features.iter().map(String::as_str).collect();
    t.insert("features", toml_edit::Value::Array(features));
    t
}

/// The directory `depth` directories above another, from that one.
fn up(depth: usize) -> PathBuf {
    std::iter::repeat_n("..", depth).collect()
}

/// Adds `crates` to the manifest, from whose directory the port's output is
/// `out`.
fn add_dependencies<'k>(
    manifest: &Path,
    out: &Path,
    crates: impl IntoIterator<Item = &'k Krate>,
) -> Result<()> {
    edit(manifest, |doc| {
        let deps = table(doc, "dependencies")?;
        for k in crates {
            let mut t = dep_table(k);
            if k.member {
                let path = out.join(&k.path).display().to_string();
                t.insert("path", path.into());
            } else {
                t.insert("version", format!("={}", k.version).into());
            }
            deps.insert(&k.name, toml_edit::value(t));
        }
        Ok(())
    })
}

/// Makes the crate of the patched `file` depend on the crates its outlines
/// name. It can know one only through another that re-exports its items, as
/// `grep` does for `grep_searcher`, while an outline's types name the crate an
/// item is declared in. One it depends on by another name goes by that in
/// `fns`.
fn add_named_crates(out: &Path, file: &Path, fns: &mut [Outlined], crates: &[Krate]) -> Result<()> {
    struct Named(BTreeSet<String>);
    impl syn::visit::Visit<'_> for Named {
        fn visit_path(&mut self, p: &syn::Path) {
            if p.leading_colon.is_some()
                && let Some(first) = p.segments.first()
            {
                self.0.insert(first.ident.unraw().to_string());
            }
            syn::visit::visit_path(self, p);
        }
    }
    struct Rename<'a>(&'a BTreeMap<String, String>);
    impl syn::visit_mut::VisitMut for Rename<'_> {
        fn visit_path_mut(&mut self, p: &mut syn::Path) {
            if p.leading_colon.is_some()
                && let Some(first) = p.segments.first_mut()
                && let Some(to) = self.0.get(&first.ident.unraw().to_string())
            {
                first.ident = syn::Ident::new(to, first.ident.span());
            }
            syn::visit_mut::visit_path_mut(self, p);
        }
    }
    let own = crates
        .iter()
        .filter(|k| file.starts_with(&k.path))
        .max_by_key(|k| k.path.components().count());
    let Some(own) = own else {
        return Ok(());
    };
    let mut named = Named(BTreeSet::new());
    for text in fns.iter().flat_map(Outlined::items) {
        let item: syn::Item = syn::parse_str(text)?;
        named.visit_item(&item);
    }
    let mut missing: Vec<&Krate> = crates
        .iter()
        .filter(|k| k.name != own.name && named.0.contains(&k.name))
        .collect();
    let aliases: BTreeMap<String, String> = missing
        .iter()
        .filter_map(|k| Some((k.name.clone(), own.externs.get(&k.name)?.clone())))
        .collect();
    if aliases.iter().any(|(name, to)| name != to) {
        for text in fns.iter_mut().flat_map(Outlined::items_mut) {
            let mut parsed: syn::Item = syn::parse_str(text)?;
            syn::visit_mut::VisitMut::visit_item_mut(&mut Rename(&aliases), &mut parsed);
            *text = parsed.to_token_stream().to_string();
        }
    }
    missing.retain(|k| !aliases.contains_key(&k.name));
    if missing.is_empty() {
        return Ok(());
    }
    let manifest = out.join(&own.path).join("Cargo.toml");
    add_dependencies(&manifest, &up(own.path.components().count()), missing)
}

/// Has the workspace of `manifest`, from whose directory the port's output
/// is `out`, take the copies for the packages they are of.
fn add_patches(manifest: &Path, crates: &[Krate]) -> Result<()> {
    // The bindings name each copy as a crate of the registry; a member of
    // the ported workspace can name one in its repository.
    let mut sources: BTreeMap<&str, toml_edit::Table> = BTreeMap::new();
    for k in crates.iter().filter(|k| !k.member) {
        let mut t = toml_edit::InlineTable::new();
        t.insert("package", k.package.as_str().into());
        t.insert("path", k.path.display().to_string().into());
        for source in std::iter::once("crates-io").chain(k.git.as_deref()) {
            let table = sources.entry(source).or_default();
            table.insert(&k.name, toml_edit::value(t.clone()));
        }
    }
    let mut patch = toml_edit::Table::new();
    patch.set_implicit(true);
    for (source, table) in sources {
        patch.insert(source, toml_edit::Item::Table(table));
    }
    edit(manifest, |doc| {
        doc.insert("patch", toml_edit::Item::Table(patch));
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outlines_go_in_the_module_of_their_function() {
        let out = tempfile::tempdir().unwrap();
        let file = PathBuf::from("lib.rs");
        let source = "fn f() {}\nmod inner {\n    fn g() {}\n}\nfn last() {}\n";
        std::fs::write(out.path().join(&file), source).unwrap();
        let outlined = |key: &str, modules: &[&str]| Outlined {
            key: key.into(),
            modules: modules.iter().map(|m| (*m).to_owned()).collect(),
            item: format!("pub fn {key}() {{}}"),
            absent: None,
        };
        let fns = vec![outlined("of_g", &["inner"]), outlined("of_f", &[])];
        let outlines = BTreeMap::from([(file.clone(), fns)]);
        let placed = place_outlines(out.path(), &outlines).unwrap();
        let text = std::fs::read_to_string(out.path().join(&file)).unwrap();
        let parsed = syn::parse_file(&text).unwrap();
        let has = |items: &[syn::Item], name: &str| {
            items.iter().any(|i| match i {
                syn::Item::Mod(m) if m.ident == crate::outline::MODULE => {
                    let inner = &m.content.as_ref().unwrap().1;
                    inner
                        .iter()
                        .any(|i| matches!(i, syn::Item::Fn(f) if f.sig.ident == name))
                }
                _ => false,
            })
        };
        assert!(has(&parsed.items, "of_f"), "{text}");
        let inner = parsed.items.iter().find_map(|i| match i {
            syn::Item::Mod(m) if m.ident == "inner" => m.content.as_ref(),
            _ => None,
        });
        assert!(has(&inner.unwrap().1, "of_g"), "{text}");
        let lines: Vec<&str> = text.lines().collect();
        for (lo, hi, key) in &placed[0].1 {
            assert_eq!(lo, hi);
            assert_eq!(lines[lo - 1], format!("pub fn {key}() {{}}"));
        }
        // Another fill replaces them, and one with none leaves the source.
        place_outlines(out.path(), &outlines).unwrap();
        let again = std::fs::read_to_string(out.path().join(&file)).unwrap();
        assert_eq!(again, text);
        place_outlines(out.path(), &BTreeMap::new()).unwrap();
        let none = std::fs::read_to_string(out.path().join(&file)).unwrap();
        assert_eq!(none, source);
    }

    const STARTER: &str = r#"
        use baml_port::{Arc, baml_todo, impls};
        baml_port::link!(pub struct Package);
        pub struct RootAH;
        pub struct K;
        impl impls::root::a::Namespace for Package {
            type H = RootAH;
            type K = K;
            fn f(r#type: i64) -> i64 { baml_todo!("root.a.f") }
            async fn g<'s>(baml: &mut AsyncBaml<'s>) -> Result<(), Throws> { baml_todo!("root.a.g") }
        }
        impl impls::root::b::Namespace for Package {
            type H = RootAH;
        }
    "#;

    fn starter_spec() -> Spec {
        let mut spec = Spec::default();
        spec.functions.insert("a.f".into(), "__p0 + 1".into());
        spec.functions.insert("a.g".into(), "wait().await".into());
        for (key, name) in [("a::H", "H"), ("a::K", "K")] {
            spec.types
                .insert(key.into(), format!("pub struct {name}(pub u8);"));
        }
        spec
    }

    #[test]
    fn bodies_and_handles_replace_the_starter_code() {
        let mut ast: syn::File = syn::parse_str(STARTER).unwrap();
        let filled = fill_items(&starter_spec(), &mut ast).unwrap();
        assert!(filled.is_async);
        assert_eq!(types_crate(&ast).unwrap(), "baml_port");
        let text = prettyplease::unparse(&ast);
        for part in [
            "let __p0 = crate::port_own::Own::own(r#type);",
            "__p0 + 1",
            "::core::result::Result::Ok({ wait().await })",
            "use crate::port_handles::a::H as RootAH;",
            "use baml_port::{Arc, impls};",
        ] {
            assert!(text.contains(part), "no `{part}` in {text}");
        }
        let handles = filled.handles.items(HANDLES);
        let handles: syn::File = syn::parse_str(&handles).unwrap();
        let handles = prettyplease::unparse(&handles);
        assert_eq!(handles.matches("pub struct H").count(), 1, "{handles}");
        let mut spec = starter_spec();
        spec.functions.remove("a.f");
        spec.types.remove("a::K");
        let mut ast: syn::File = syn::parse_str(STARTER).unwrap();
        let missing = fill_items(&spec, &mut ast).err().unwrap().to_string();
        assert_eq!(missing, "the shim has nothing for a.f, K");
    }

    #[test]
    fn locate_finds_functions_and_handles_by_line() {
        let text = "\
impl impls::root::a::Namespace for Package {
    fn f(x: i64) -> i64 {
        x
    }
}
pub mod port_handles {
    pub mod a {
        pub struct H;
    }
}
";
        let mut layout = RustLayout::default();
        locate(
            &syn::parse_file(text).unwrap().items,
            &mut vec![],
            &mut layout,
        );
        assert_eq!(layout.function_at(3), Some("a.f"));
        assert_eq!(layout.function_at(1), None);
        assert_eq!(layout.type_at(8), Some("a::H"));
    }
}
