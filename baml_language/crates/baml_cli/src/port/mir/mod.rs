//! v2 porter: lowers monomorphized MIR to BAML (see `../DESIGN.md`).
//!
//! One session collects every reachable `Instance` from the roots, lowers
//! each body through `body.rs`, and declares the BAML types `repr.rs` maps
//! Rust types to. Output order is deterministic: functions in discovery order
//! from a deterministic traversal, declarations sorted by name.

mod body;
mod consts;
mod dynamic;
mod fmt;
mod leaf;
mod repr;
mod sync;

use crate::baml_codegen::{self as b, Item};
use crate::encode::digest;
use rustc_middle::ty::{self, Instance, Ty, TyCtxt, TypingEnv};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

pub type Result<T> = std::result::Result<T, String>;

pub struct Ctx<'tcx> {
    pub tcx: TyCtxt<'tcx>,
    pub env: TypingEnv<'tcx>,
    names: HashMap<Instance<'tcx>, String>,
    used_names: HashSet<String>,
    queue: VecDeque<Instance<'tcx>>,
    /// Lowered functions, each with the file it is written to.
    functions: Vec<(String, Item)>,
    /// Classes, aliases and generated helpers, keyed by their BAML name.
    pub decls: BTreeMap<String, Item>,
    type_names: HashMap<Ty<'tcx>, String>,
    /// The file of each declaration of a Rust type, by its BAML name.
    /// Other declarations go to `SUPPORT`.
    decl_files: HashMap<String, String>,
    /// Code that could not be lowered, by function: it panics if reached.
    holes: Vec<(String, String)>,
    current: String,
}

impl<'tcx> Ctx<'tcx> {
    fn new(tcx: TyCtxt<'tcx>) -> Self {
        Self {
            tcx,
            env: TypingEnv::fully_monomorphized(),
            names: HashMap::new(),
            used_names: HashSet::new(),
            queue: VecDeque::new(),
            functions: Vec::new(),
            decls: BTreeMap::new(),
            type_names: HashMap::new(),
            decl_files: HashMap::new(),
            holes: Vec::new(),
            current: String::new(),
        }
    }

    /// The BAML name of `instance`, queueing it for lowering on first use.
    /// Fails if its signature has no BAML types, so the caller is a hole.
    pub fn function(&mut self, instance: Instance<'tcx>) -> Result<String> {
        if let Some(name) = self.names.get(&instance) {
            return Ok(name.clone());
        }
        let (inputs, output) = body::signature(self, instance)?;
        body::params(self, &inputs)?;
        self.ty(output)?;
        let path = sanitize(&self.tcx.def_path_str(instance.def_id()));
        let plain = matches!(instance.def, ty::InstanceKind::Item(_)) && instance.args.is_empty();
        // Macro-generated items can share a path, so a taken name gets the
        // digest too.
        let name = if plain && !self.used_names.contains(&path) {
            path
        } else {
            format!("{path}__{}", digest(&format!("{instance:?}")))
        };
        self.used_names.insert(name.clone());
        self.names.insert(instance, name.clone());
        self.queue.push_back(instance);
        Ok(name)
    }

    /// A stable BAML name for a Rust type that becomes a declaration.
    pub fn type_name(&mut self, t: Ty<'tcx>, hint: &str) -> String {
        if let Some(name) = self.type_names.get(&t) {
            return name.clone();
        }
        let name = format!("{}__{}", sanitize(hint), digest(&format!("{t:?}")));
        let origin = match *t.kind() {
            ty::Adt(def, _) => Some(def.did()),
            ty::Closure(id, _) => Some(id),
            _ => None,
        };
        if let Some(id) = origin {
            self.decl_files.insert(name.clone(), file_of(self.tcx, id));
        }
        self.type_names.insert(t, name.clone());
        name
    }

    /// The name of a generated function specialized to `t`.
    pub fn helper_name(&self, prefix: &str, t: Ty<'tcx>) -> String {
        format!("__{prefix}__{}", digest(&format!("{t:?}")))
    }

    /// A statement standing for code that could not be lowered.
    pub fn hole(&mut self, reason: String) -> b::Stmt {
        let message = format!("baml port: cannot lower: {reason}");
        self.holes.push((self.current.clone(), reason));
        b::Stmt::Eval(repr::panic(&message))
    }

    pub fn error<T>(&self, message: impl Into<String>) -> Result<T> {
        Err(message.into())
    }

    fn drain(&mut self) -> Result<()> {
        while let Some(instance) = self.queue.pop_front() {
            let name = self.names[&instance].clone();
            self.current = self.tcx.def_path_str(instance.def_id());
            let function = match body::lower(self, instance, name.clone()) {
                Ok(function) => function,
                Err(reason) => body::stub(self, instance, name.clone(), reason)
                    .map_err(|e| format!("in `{}`: {e}", self.current))?,
            };
            self.functions.push((file_of(self.tcx, instance.def_id()), Item::Function(function)));
        }
        Ok(())
    }
}

/// Where what the port generates for no one Rust item goes.
const SUPPORT: &str = "baml_port/support.baml";

/// The BAML file for the Rust item `id`: its crate, then its source file's
/// path under that crate's `src` (`core/str/validations.baml`), or its
/// file name outside one. Items a macro expands go with where the macro is
/// called.
fn file_of(tcx: TyCtxt<'_>, id: rustc_span::def_id::DefId) -> String {
    let span = tcx.def_span(id).source_callsite();
    let name = tcx.sess.source_map().span_to_filename(span);
    let path = name.prefer_remapped_unconditionally().to_string();
    let relative = match path.rsplit_once("/src/") {
        Some((_, rest)) => rest,
        None => path.rsplit('/').next().unwrap_or(&path),
    };
    let Some(stem) = relative.strip_suffix(".rs") else {
        return SUPPORT.to_string();
    };
    let parts: Vec<String> = stem.split('/').map(sanitize).collect();
    format!("{}/{}.baml", tcx.crate_name(id.krate), parts.join("/"))
}

/// Keeps `[A-Za-z0-9_]`, so a Rust path becomes one BAML identifier.
pub fn sanitize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut gap = false;
    for c in text.chars() {
        if c.is_ascii_alphanumeric() {
            if gap && !out.is_empty() {
                out.push('_');
            }
            gap = false;
            out.push(c);
        } else {
            gap = true;
        }
    }
    if out.is_empty() {
        out.push('_');
    }
    out
}

/// Ports `target` (comma-separated function names) and, under `--test`,
/// the tests that reach them.
pub fn port(tcx: TyCtxt<'_>, target: &str) -> Result<String> {
    let mut cx = Ctx::new(tcx);
    let mut roots = Vec::new();
    // `*`: every test. `cases:a,b`: the named tests. `tests:m`: the tests
    // under module `m`. Otherwise function names.
    let (functions, cases, module) = if target == "*" {
        ("", None, None)
    } else if let Some(cases) = target.strip_prefix("cases:") {
        ("", Some(cases.split(',').collect::<HashSet<_>>()), None)
    } else if let Some(module) = target.strip_prefix("tests:") {
        ("", None, Some(module))
    } else {
        (target, None, None)
    };
    for name in functions.split(',').filter(|n| !n.is_empty()) {
        let id = tcx
            .hir_body_owners()
            .find(|&id| {
                tcx.def_kind(id) == hir::def::DefKind::Fn
                    && tcx.item_name(id.to_def_id()).as_str() == name
            })
            .ok_or_else(|| format!("no free function `{name}` in this crate"))?;
        roots.push(id.to_def_id());
    }
    for &root in &roots {
        // A generic function has no code of its own: the tests that reach
        // it port its instances.
        if !tcx.generics_of(root).requires_monomorphization(tcx) {
            cx.function(Instance::mono(tcx, root))?;
        }
    }
    let mut tests = Vec::new();
    if tcx.sess.opts.test {
        for id in crate::selected_tests(tcx, &roots, module)? {
            if cases.as_ref().is_some_and(|c| !c.contains(tcx.def_path_str(id.to_def_id()).as_str()))
                || hir::find_attr!(tcx, id, Ignore { .. })
            {
                continue;
            }
            let instance = Instance::mono(tcx, id.to_def_id());
            let function = cx.function(instance)?;
            tests.push((id, function));
        }
    }
    cx.drain()?;
    let mut files: BTreeMap<String, Vec<Item>> = BTreeMap::new();
    if !cx.holes.is_empty() {
        let mut text = String::from("Holes: code that panics if reached.\n");
        for (function, reason) in &cx.holes {
            text.push_str(&format!("{function}: {reason}\n"));
        }
        files.entry(SUPPORT.to_string()).or_default().push(Item::Comment(text));
    }
    for (name, decl) in std::mem::take(&mut cx.decls) {
        let file = cx.decl_files.get(&name).cloned().unwrap_or_else(|| SUPPORT.to_string());
        files.entry(file).or_default().push(decl);
    }
    for (file, function) in std::mem::take(&mut cx.functions) {
        files.entry(file).or_default().push(function);
    }
    for (id, function) in tests {
        files.entry(file_of(tcx, id.to_def_id())).or_default().push(test_item(tcx, id, &function)?);
    }
    let mut rendered = Vec::new();
    for (file, items) in files {
        rendered.push((file, b::render(items).map_err(|e| e.to_string())?));
    }
    Ok(crate::files::join(rendered))
}

fn test_item(tcx: TyCtxt<'_>, id: hir::def_id::LocalDefId, function: &str) -> Result<Item> {
    let name = tcx.def_path_str(id.to_def_id()).replace("::", ".");
    if hir::find_attr!(tcx, id, Ignore { .. }) {
        return Err(format!("ignored test `{name}`"));
    }
    let call = b::Expr::var(function).call(vec![]);
    let expected = hir::find_attr!(tcx, id, ShouldPanic { reason, .. } => *reason);
    let body = match expected {
        None => vec![b::Stmt::Eval(call)],
        Some(reason) => {
            let run = b::Expr::Block(vec![b::Stmt::Eval(call)], Some(Box::new(b::Expr::Bool(false))));
            let panic = "__port_panic";
            let mut arms = Vec::new();
            match reason {
                Some(text) => arms.push(b::Arm {
                    pattern: b::Pattern::Type(b::Ty::Qualified(
                        ["baml", "panics", "UserPanic"].map(String::from).to_vec(),
                    )),
                    guard: None,
                    body: b::Expr::var(panic)
                        .field("message")
                        .method("includes", vec![b::Expr::String(text.to_string())]),
                }),
                None => {}
            }
            arms.push(b::Arm {
                pattern: b::Pattern::Wildcard,
                guard: None,
                body: b::Expr::Bool(reason.is_none()),
            });
            let caught = b::Expr::Catch(Box::new(run), b::Catch::AllPanics, panic.into(), arms);
            vec![
                b::Stmt::Let("__port_panicked".into(), None, caught),
                b::Stmt::Eval(
                    b::Expr::var("assert")
                        .field("equal")
                        .call(vec![b::Expr::var("__port_panicked"), b::Expr::Bool(true)]),
                ),
            ]
        }
    };
    Ok(Item::Test(name, body))
}
