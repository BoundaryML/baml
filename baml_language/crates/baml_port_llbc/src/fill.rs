//! Turns the BEP-092 scaffold of a port into the crate that implements its
//! `rust function`s and `rust class`es, from the `shim.json` the port wrote.
//!
//! The port owns the `default` binding crate: each run regenerates its
//! scaffold with `baml-cli pack --native --codegen-only`, so the signatures
//! always match the BAML side, and then replaces every `todo!()` body and
//! unit `struct` the scaffold has with the shim's.

use crate::patch::Krate;
use crate::shim::{Outlined, PRELUDE, Spec};
use anyhow::{Context, Result, bail};
use quote::ToTokens;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use syn::ext::IdentExt;
use syn::spanned::Spanned;
use syn::visit::Visit;

/// The binding crate a package's `rust function`s go to by default.
const CRATE: &str = "default";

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
    /// relative to the native workspace.
    pub(crate) fn outline_at(&self, file: &Path, line: usize) -> Option<&str> {
        let (_, spans) = self.outlines.iter().find(|(f, _)| file.ends_with(f))?;
        Self::find(spans, line)
    }

    pub(crate) fn type_at(&self, line: usize) -> Option<&str> {
        Self::find(&self.types, line)
    }
}

/// What a fill made: the filled crate, or the BAML functions the compiler
/// could not generate code for.
pub(crate) enum Filled {
    Crate(RustLayout),
    /// The port keeps nothing in Rust, so there is no binding crate.
    Nothing,
    Ice(Vec<crate::checks::Diag>),
}

pub(crate) fn fill(out: &Path, baml_cli: &Path) -> Result<Filled> {
    let spec: Spec = serde_json::from_str(
        &std::fs::read_to_string(out.join("shim.json")).context("reading shim.json")?,
    )?;
    let native = out.join("baml_native");
    let krate = native.join("crates").join(CRATE);
    if krate.exists() {
        std::fs::remove_dir_all(&krate)?;
    }
    if let Err(text) = scaffold(out, baml_cli)? {
        let ices: Vec<_> = text.lines().filter_map(crate::checks::parse_ice).collect();
        if !ices.is_empty() {
            return Ok(Filled::Ice(ices));
        }
        bail!(
            "`baml-cli pack --native --codegen-only` failed in {}:\n{text}",
            out.display()
        );
    }
    let lib = krate.join("src/lib.rs");
    if spec.functions.is_empty() && spec.types.is_empty() && !lib.exists() {
        return Ok(Filled::Nothing);
    }
    let text =
        std::fs::read_to_string(&lib).with_context(|| format!("reading {}", lib.display()))?;
    let mut ast = syn::parse_file(&text)?;
    let mut missing = vec![];
    fill_items(&spec, &mut ast.items, &mut vec![], &mut missing)?;
    if !missing.is_empty() {
        bail!("the shim has no body for {}", missing.join(", "));
    }
    let types = format!(
        "#[doc(hidden)] pub mod port_types {{ {} }}",
        spec.conversions.concat()
    );
    let bodies = prettyplease::unparse(&ast);
    let types = prettyplease::unparse(&syn::parse_file(&types)?);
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
    let filled = format!("{bodies}{PRELUDE}{os}{process}{futures}{types}");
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
    depend(&native, Path::new(".."), &spec.crates, lock.as_deref())?;
    if !futures.is_empty()
        && let Some(tokio) = tokio
    {
        // The runtime of `port_futures` has threads.
        let mut tokio = tokio.clone();
        tokio.features.push("rt-multi-thread".into());
        tokio.features.sort();
        tokio.features.dedup();
        add_dependencies(&krate.join("Cargo.toml"), &up(3), [&tokio])?;
    }
    Ok(Filled::Crate(layout))
}

/// Has `baml_cli` write the scaffold of the BAML project in `out`, and
/// gives what it says if it fails.
pub(crate) fn scaffold(out: &Path, baml_cli: &Path) -> Result<Result<(), String>> {
    let output = Command::new(baml_cli)
        .current_dir(out)
        .args(["pack", "--native", "--codegen-only"])
        .output()
        .with_context(|| format!("running {}", baml_cli.display()))?;
    if output.status.success() {
        return Ok(Ok(()));
    }
    Ok(Err(String::from_utf8_lossy(&output.stdout).into_owned()
        + &String::from_utf8_lossy(&output.stderr)))
}

/// Has the binding crate of the scaffold `native` depend on `crates`, whose
/// copies are in the port's output, which is `out` from `native`. The
/// workspace starts from the lock file `lock` if it has none.
pub(crate) fn depend(
    native: &Path,
    out: &Path,
    crates: &[Krate],
    lock: Option<&Path>,
) -> Result<()> {
    let krate = native.join("crates").join(CRATE);
    add_dependencies(&krate.join("Cargo.toml"), &up(2).join(out), crates)?;
    add_patches(&native.join("Cargo.toml"), out, crates)?;
    configure(native)?;
    if let Some(lock) = lock
        && !native.join("Cargo.lock").exists()
    {
        std::fs::copy(lock, native.join("Cargo.lock"))?;
    }
    Ok(())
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
    let type_key = |modules: &[String], ident: &syn::Ident| {
        modules
            .iter()
            .cloned()
            .chain([ident.unraw().to_string()])
            .collect::<Vec<_>>()
            .join("::")
    };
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
            syn::Item::Struct(s) if !modules.is_empty() => {
                let (lo, hi) = lines(s.span());
                layout.types.push((lo, hi, type_key(modules, &s.ident)));
            }
            syn::Item::Impl(imp) => {
                let Some((_, p, _)) = &imp.trait_ else {
                    continue;
                };
                if let Some(ns) = functions_ns(p) {
                    for it in &imp.items {
                        let syn::ImplItem::Fn(f) = it else { continue };
                        let key = ns
                            .iter()
                            .cloned()
                            .chain([f.sig.ident.unraw().to_string()])
                            .collect::<Vec<_>>()
                            .join(".");
                        let (lo, hi) = lines(f.span());
                        layout.functions.push((lo, hi, key));
                    }
                } else if p.segments.last().is_some_and(|s| s.ident == "Methods")
                    && let syn::Type::Path(tp) = &*imp.self_ty
                {
                    // `impl ::baml_bindings::a::X::Methods for crate::a::X {}`
                    let segs: Vec<String> = tp
                        .path
                        .segments
                        .iter()
                        .skip_while(|s| s.ident == "crate")
                        .map(|s| s.ident.unraw().to_string())
                        .collect();
                    let (lo, hi) = lines(imp.span());
                    layout.types.push((lo, hi, segs.join("::")));
                }
            }
            _ => {}
        }
    }
}

fn fill_items(
    spec: &Spec,
    items: &mut [syn::Item],
    modules: &mut Vec<String>,
    missing: &mut Vec<String>,
) -> Result<()> {
    for item in items {
        match item {
            syn::Item::Mod(m) => {
                let Some((_, content)) = &mut m.content else {
                    continue;
                };
                modules.push(m.ident.unraw().to_string());
                fill_items(spec, content, modules, missing)?;
                modules.pop();
            }
            // The root `Functions` is the scaffold's own implementor.
            syn::Item::Struct(s) if modules.is_empty() && s.ident == "Functions" => {}
            syn::Item::Struct(s) if matches!(s.fields, syn::Fields::Unit) => {
                let key = modules
                    .iter()
                    .cloned()
                    .chain([s.ident.unraw().to_string()])
                    .collect::<Vec<_>>()
                    .join("::");
                match spec.types.get(&key) {
                    Some(def) => *item = syn::parse_str(def)?,
                    None => missing.push(key),
                }
            }
            syn::Item::Impl(imp) => {
                let Some(ns) = imp.trait_.as_ref().and_then(|(_, p, _)| functions_ns(p)) else {
                    continue;
                };
                for it in &mut imp.items {
                    let syn::ImplItem::Fn(f) = it else { continue };
                    let key = ns
                        .iter()
                        .cloned()
                        .chain([f.sig.ident.unraw().to_string()])
                        .collect::<Vec<_>>()
                        .join(".");
                    let Some(body) = spec.functions.get(&key) else {
                        missing.push(key);
                        continue;
                    };
                    let mut lets = String::new();
                    for (i, arg) in f.sig.inputs.iter().enumerate() {
                        let syn::FnArg::Typed(pt) = arg else {
                            bail!("{key} takes `self`");
                        };
                        let syn::Pat::Ident(pi) = &*pt.pat else {
                            bail!("{key} has a pattern parameter");
                        };
                        writeln!(lets, "let __p{i} = {};", pi.ident)?;
                    }
                    f.block = syn::parse_str(&format!("{{\n{lets}{body}\n}}"))
                        .with_context(|| format!("parsing the body of {key}:\n{body}"))?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// The namespace of `::baml_bindings::a::b::Functions`: `[a, b]`.
fn functions_ns(p: &syn::Path) -> Option<Vec<String>> {
    let segs: Vec<String> = p
        .segments
        .iter()
        .map(|s| s.ident.unraw().to_string())
        .collect();
    match segs.as_slice() {
        [first, ns @ .., last] if first == "baml_bindings" && last == "Functions" => {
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

/// `path`, which is relative to the port's output, from a directory that
/// the output is `out` from.
fn from_out(out: &Path, path: &Path) -> String {
    out.join(path).display().to_string()
}

/// Adds `crates` to the manifest, from whose directory the port's output is
/// `out`.
fn add_dependencies<'k>(
    manifest: &Path,
    out: &Path,
    crates: impl IntoIterator<Item = &'k Krate>,
) -> Result<()> {
    let mut doc: toml_edit::DocumentMut = std::fs::read_to_string(manifest)?.parse()?;
    let deps = doc
        .entry("dependencies")
        .or_insert_with(toml_edit::table)
        .as_table_mut()
        .context("`dependencies` is not a table in the manifest")?;
    for k in crates {
        let mut t = dep_table(k);
        if k.member {
            t.insert("path", from_out(out, &k.path).into());
        } else {
            t.insert("version", format!("={}", k.version).into());
        }
        deps.insert(&k.name, toml_edit::value(t));
    }
    std::fs::write(manifest, doc.to_string())?;
    Ok(())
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

/// Has every build in the workspace `native` cap lints at warnings, as Cargo
/// does for the crates of a registry: their copies are local packages, whose
/// lints a `deny` in a manifest, or one newer than the crate, would make
/// errors. And has a release build compile what `cfg(debug_assertions)` has,
/// as the build that was ported did: the port reads the fields and calls the
/// functions of that one. Cargo reads the configuration of the directories
/// above the one it runs in, which for `baml pack` is in the workspace's
/// target directory.
fn configure(native: &Path) -> Result<()> {
    let dir = native.join(".cargo");
    std::fs::create_dir_all(&dir)?;
    let config = "[target.'cfg(all())']\nrustflags = [\"--cap-lints\", \"warn\"]\n\n[profile.release]\ndebug-assertions = true\n";
    std::fs::write(dir.join("config.toml"), config)?;
    Ok(())
}

/// Has the workspace of `manifest`, from whose directory the port's output
/// is `out`, take the copies for the packages they are of.
fn add_patches(manifest: &Path, out: &Path, crates: &[Krate]) -> Result<()> {
    let mut doc: toml_edit::DocumentMut = std::fs::read_to_string(manifest)?.parse()?;
    // The bindings name each copy as a crate of the registry; a member of
    // the ported workspace can name one in its repository.
    let mut sources: BTreeMap<&str, toml_edit::Table> = BTreeMap::new();
    for k in crates.iter().filter(|k| !k.member) {
        let mut t = toml_edit::InlineTable::new();
        t.insert("package", k.package.as_str().into());
        t.insert("path", from_out(out, &k.path).into());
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
    doc.insert("patch", toml_edit::Item::Table(patch));
    std::fs::write(manifest, doc.to_string())?;
    Ok(())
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

    #[test]
    fn bodies_and_handles_replace_the_scaffold() {
        let mut spec = Spec::default();
        spec.functions.insert("a.f".into(), "__p0 + 1".into());
        spec.types.insert(
            "a::H".into(),
            "pub struct H(pub ::std::sync::Mutex<::core::option::Option<u8>>);".into(),
        );
        let mut ast: syn::File = syn::parse_str(
            r#"
            pub mod a { pub struct H; }
            impl ::baml_bindings::a::Functions for Functions {
                type H = crate::a::H;
                fn f(r#type: i64) -> i64 { todo!("implement port.a.f") }
            }
            "#,
        )
        .unwrap();
        let mut missing = vec![];
        fill_items(&spec, &mut ast.items, &mut vec![], &mut missing).unwrap();
        assert!(missing.is_empty());
        let text = prettyplease::unparse(&ast);
        assert!(text.contains("let __p0 = r#type;"), "{text}");
        assert!(text.contains("__p0 + 1"), "{text}");
        assert!(
            text.contains("pub struct H(pub ::std::sync::Mutex"),
            "{text}"
        );
    }

    #[test]
    fn locate_finds_functions_and_handles_by_line() {
        let text = "\
impl ::baml_bindings::a::Functions for Functions {
    fn f(x: i64) -> i64 {
        x
    }
}
pub mod a {
    pub struct H;
}
impl ::baml_bindings::a::H::Methods for crate::a::H {}
";
        let mut layout = RustLayout::default();
        locate(
            &syn::parse_file(text).unwrap().items,
            &mut vec![],
            &mut layout,
        );
        assert_eq!(layout.function_at(3), Some("a.f"));
        assert_eq!(layout.function_at(1), None);
        assert_eq!(layout.type_at(7), Some("a::H"));
        assert_eq!(layout.type_at(9), Some("a::H"));
    }
}
