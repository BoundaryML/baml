#![feature(rustc_private)]

extern crate rustc_abi;
extern crate rustc_ast;
extern crate rustc_driver;
extern crate rustc_hashes;
extern crate rustc_hir as hir;
extern crate rustc_index;
extern crate rustc_interface;
extern crate rustc_middle;
extern crate rustc_span;

mod baml_codegen;
mod builtins;
mod clone;
mod drops;
mod dynamic;
mod emit;
mod encode;
mod files;
mod format;
mod iterators;
mod ir;
mod mir;
mod native;
mod neon;
mod patterns;
mod time;
use patterns::{local, split_let_else};
mod wrapper;
use wrapper::Projection;

use builtins::{Adt, Builtin, Builtins, Constant};
use hir::{
    ExprKind as E, PatKind, StmtKind,
    attrs::lang_items::LangItem,
    def::{DefKind, Res},
    def_id::DefId,
    intravisit::{self, Visitor},
};
use ir::{
    ArmBody, Declaration, Expr, Function, Kind, MatchArm, Pattern, Program, ShouldPanic, Stmt, Test,
    Type,
};
use neon::Neon;
use rustc_ast::LitKind;
use rustc_driver::{Callbacks, Compilation};
use rustc_middle::ty::{
    self, Instance, TyCtxt, TypeckResults, TypingEnv,
    adjustment::{Adjust, AutoBorrow, AutoBorrowMutability, DerefAdjustKind, PointerCoercion},
};
use rustc_span::{Span, sym};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet},
};

type Result<T> = std::result::Result<T, String>;

fn main() -> std::process::ExitCode {
    if std::env::var_os("BAML_PORT_DIR").is_some() {
        return wrapper::run();
    }
    let mut args = std::env::args();
    let mut flags = vec![args.next().unwrap(), "--crate-type=lib".into()];
    let mut driver = Driver {
        target: args.next().unwrap(),
        formats: format::Templates::default(),
        result: Err("analysis failed".into()),
    };
    flags.extend(args);
    if std::env::var_os("BAML_PORT_MIR").is_some() {
        flags.extend(["-Zmir-opt-level=0".into(), "-Zinline-mir=no".into(), "-Zub-checks=no".into()]);
    }
    rustc_driver::run_compiler(&flags, &mut driver);
    match driver.result {
        Ok(source) => {
            print!("{source}");
            std::process::ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("{message}");
            std::process::ExitCode::FAILURE
        }
    }
}

struct Driver {
    target: String,
    formats: format::Templates,
    result: Result<String>,
}

impl Callbacks for Driver {
    fn after_expansion<'tcx>(
        &mut self,
        _: &rustc_interface::interface::Compiler,
        tcx: TyCtxt<'tcx>,
    ) -> Compilation {
        self.formats.collect(tcx);
        Compilation::Continue
    }

    fn after_analysis<'tcx>(
        &mut self,
        _: &rustc_interface::interface::Compiler,
        tcx: TyCtxt<'tcx>,
    ) -> Compilation {
        self.result = if std::env::var_os("BAML_PORT_MIR").is_some() {
            mir::port(tcx, &self.target)
        } else {
            extract(tcx, &self.target, None, std::mem::take(&mut self.formats))
                .and_then(|f| f.emit().map_err(|e| e.to_string()))
        };
        Compilation::Stop
    }
}

// Register before visiting a body so recursion terminates. Emit in discovery
// order, not hash table order.
#[derive(Default)]
struct Instances<'tcx> {
    opaque: HashMap<ty::Ty<'tcx>, String>,
    copied_handles: std::collections::BTreeSet<String>,
    formats: std::rc::Rc<format::Templates>,
    type_names: HashMap<ty::Ty<'tcx>, String>,
    variant_names: HashMap<(ty::Ty<'tcx>, DefId), String>,
    declarations: BTreeMap<String, Declaration>,
    names: HashMap<Instance<'tcx>, String>,
    pending: Vec<Instance<'tcx>>,
    helpers: BTreeMap<String, Function>,
    dependencies: BTreeMap<String, wrapper::Request>,
    prefix: String,
    dyn_traits: BTreeMap<String, dynamic::Trait<'tcx>>,
    // Any local body, for lowering types once no particular body is current.
    context: Option<Instance<'tcx>>,
}

impl<'tcx> Instances<'tcx> {
    fn register(&mut self, tcx: TyCtxt<'tcx>, instance: Instance<'tcx>) -> Result<String> {
        if let Some(name) = self.names.get(&instance) {
            return Ok(name.clone());
        }
        if tcx
            .hir_maybe_body_owned_by(instance.def_id().expect_local())
            .is_none()
        {
            return Err(format!(
                "no Rust body for `{}`",
                tcx.def_path_str(instance.def_id())
            ));
        }
        if self.names.len() >= 1024 {
            return Err("specialization limit exceeded (1024 functions)".into());
        }
        let base = format!("{}{}", self.prefix, tcx.item_name(instance.def_id()));
        let mut name = base.clone();
        let mut suffix = 1;
        while self.names.values().any(|n| *n == name) {
            suffix += 1;
            name = format!("{base}_{suffix}");
        }
        self.names.insert(instance, name.clone());
        self.pending.push(instance);
        Ok(name)
    }
}

fn extract(
    tcx: TyCtxt<'_>,
    target: &str,
    request: Option<&wrapper::Request>,
    formats: format::Templates,
) -> Result<Program> {
    let builtins = Builtins::new(tcx);
    let mut roots = Instances {
        formats: std::rc::Rc::new(formats),
        ..Instances::default()
    };
    let mut selected = Vec::new();
    if let Some(request) = request {
        let instance = request.resolve(tcx)?;
        roots.prefix = request.prefix();
        roots.register(tcx, instance)?;
    } else if !target.starts_with("tests:") && !target.starts_with("cases:") {
        let mut requested = target.split(',').collect::<std::collections::BTreeSet<_>>();
        for id in tcx
            .hir_body_owners()
            .filter(|&id| tcx.def_kind(id) == DefKind::Fn)
        {
            // `rustc --test` synthesizes a public main for the Rust test harness.
            if tcx.sess.opts.test
                && tcx
                    .entry_fn(())
                    .is_some_and(|(entry, _)| entry == id.to_def_id())
            {
                continue;
            }
            if target == "*" {
                if !tcx.effective_visibilities(()).is_exported(id)
                    || tcx.generics_of(id).requires_monomorphization(tcx)
                {
                    continue;
                }
            } else if requested.remove(tcx.def_path_str(id.to_def_id()).as_str()) {
                selected.push(id.to_def_id());
                if tcx.generics_of(id).requires_monomorphization(tcx) {
                    // Let concrete calls in the selected tests seed the worklist.
                    if tcx.sess.opts.test {
                        continue;
                    }
                    return Err(format!(
                        "`{}` needs concrete type arguments; select a non-generic caller or pass --tests",
                        tcx.def_path_str(id.to_def_id())
                    ));
                }
            } else {
                continue;
            }
            roots.register(tcx, Instance::mono(tcx, id.to_def_id()))?;
        }
        if target != "*"
            && let Some(missing) = requested.first()
        {
            return Err(format!("no free function `{missing}` in this crate"));
        }
    }
    let tests = if tcx.sess.opts.test && request.is_none() {
        let mut ids = selected_tests(tcx, &selected, target.strip_prefix("tests:"))?;
        if let Some(cases) = target.strip_prefix("cases:") {
            let mut requested = cases.split(',').collect::<std::collections::BTreeSet<_>>();
            ids.retain(|id| requested.remove(tcx.def_path_str(id.to_def_id()).as_str()));
            if let Some(missing) = requested.first() {
                return Err(format!("no test `{missing}` in this target"));
            }
        }
        ids
    } else {
        Vec::new()
    };
    lower_roots(tcx, &builtins, roots, tests, selected, request)
}

fn probe_tests(tcx: TyCtxt<'_>, formats: format::Templates) -> Result<String> {
    let builtins = Builtins::new(tcx);
    let formats = std::rc::Rc::new(formats);
    let mut report = String::new();
    // Share rustc's analysis and parsed templates, but not the IR, name
    // maps or worklist: one unsupported test must not block its siblings.
    for id in selected_tests(tcx, &[], None)? {
        let name = tcx.def_path_str(id.to_def_id());
        let roots = Instances {
            formats: formats.clone(),
            ..Instances::default()
        };
        let result = lower_roots(tcx, &builtins, roots, vec![id], vec![], None)
            .and_then(|program| program.emit().map_err(|e| e.to_string()));
        let reason = result
            .err()
            .unwrap_or_default()
            .replace(['\r', '\n', '\t'], " ");
        report.push_str(&format!("{name}\t{reason}\n"));
    }
    Ok(report)
}

fn lower_roots<'tcx>(
    tcx: TyCtxt<'tcx>,
    builtins: &Builtins,
    mut roots: Instances<'tcx>,
    tests: Vec<hir::def_id::LocalDefId>,
    selected: Vec<DefId>,
    request: Option<&wrapper::Request>,
) -> Result<Program> {
    let entries = roots
        .pending
        .iter()
        .map(|i| i.def_id().expect_local())
        .chain(tests.iter().copied())
        .collect();
    let mut boundaries = native::Boundaries::new(tcx, builtins, entries);
    roots.opaque = boundaries.opaque();
    let mut adapters = Vec::new();
    // Rust returns ExitCode, whereas a packed BAML entrypoint prints its
    // return value. Keep the original return sites in a callable helper.
    if let Some((entry, _)) = tcx.entry_fn(())
        && selected.contains(&entry)
        && !tcx.sess.opts.test
        && let ty::Adt(def, _) = tcx
            .fn_sig(entry)
            .instantiate_identity()
            .skip_binder()
            .output()
            .kind()
        && builtins.types.get(&def.did()) == Some(&Adt::ExitCode)
    {
        let main = Instance::mono(tcx, entry);
        let name = roots
            .names
            .get_mut(&main)
            .ok_or("missing binary entrypoint")?;
        *name = "__port_main".into();
        adapters.push(emit::entrypoint(name));
    }
    let instances = RefCell::new(roots);
    let tests = extract_tests(tcx, tests, &instances, builtins)?;
    let mut functions = Vec::new();
    let mut cursor = 0;
    // Linking trait object dispatch can discover more functions and
    // dependencies, whose bodies can coerce more types to trait objects.
    'link: loop {
        loop {
            let Some(instance) = instances.borrow().pending.get(cursor).copied() else {
                break;
            };
            cursor += 1;
            let name = instances.borrow().names[&instance].clone();
            let mut cx = Lower::new(tcx, instance, &instances, builtins);
            if name == "__port_main"
                && tcx
                    .entry_fn(())
                    .is_some_and(|(id, _)| id == instance.def_id())
            {
                boundaries.entry_handler(&mut cx, &mut adapters)?;
            }
            if let Some(adapter) = boundaries.adapter(
                &cx,
                &name,
                request.is_some_and(|r| r.projection == Projection::Count),
            )? {
                adapters.extend(adapter);
                // Do not discover the callees of a native implementation.
                continue;
            }
            let function = extract_function(&cx, name)
                .map_err(|e| format!("in `{}`: {e}", tcx.def_path_str(instance.def_id())))?;
            functions.push(function);
        }
        if request.is_none() {
            if std::env::var_os("BAML_PORT_DIR").is_some() {
                let requests: Vec<_> = instances.borrow().dependencies.values().cloned().collect();
                wrapper::dependencies(requests.into_iter(), std::iter::empty())?;
            }
            let context = instances.borrow().context;
            if let Some(context) = context
                && Lower::new(tcx, context, &instances, builtins).link_dyn()?
            {
                continue 'link;
            }
        }
        break;
    }
    boundaries.finish(&mut adapters, &instances.borrow().copied_handles)?;
    if functions.is_empty() && adapters.is_empty() && tests.is_empty() {
        return Err("no public non-generic free functions to port".into());
    }
    let mut instances = instances.into_inner();
    if request.is_none() {
        dynamic::emit(
            &instances.dyn_traits,
            &mut instances.declarations,
            &mut functions,
        )?;
    }
    for id in selected {
        if !instances
            .names
            .keys()
            .any(|instance| instance.def_id() == id)
        {
            return Err(format!(
                "no concrete calls to `{}` found in the selected tests",
                tcx.def_path_str(id)
            ));
        }
    }
    if let Some(request) = request {
        dynamic::write_manifest(
            &request.prefix(),
            instances.dependencies.values().map(|r| r.prefix()),
        )?;
    }
    if std::env::var_os("BAML_PORT_DIR").is_some() {
        wrapper::dependencies(
            instances.dependencies.into_values(),
            instances.helpers.into_values(),
        )?;
    } else {
        functions.extend(instances.helpers.into_values());
    }
    Ok(Program {
        adapters,
        functions,
        tests,
        declarations: instances.declarations,
    })
}

// The value of `Default::default()` for std types whose impls have no
// portable source. Classes need their own resolved impls.
// Bit width and signedness. BAML ints are 64-bit, so wider types are
// rejected by `Lower::ty` and 64-bit ones share one representation.
fn int_layout(t: ty::Ty<'_>) -> Option<(u64, bool)> {
    match t.kind() {
        ty::Int(i) => Some((i.bit_width().unwrap_or(64), true)),
        ty::Uint(u) => Some((u.bit_width().unwrap_or(64), false)),
        _ => None,
    }
}

// `as` between integers keeps the low bits of the target width.
fn int_cast(
    value: Expr,
    (from_bits, from_signed): (u64, bool),
    (bits, signed): (u64, bool),
) -> Kind {
    let fits = match (from_signed, signed) {
        (false, false) | (true, true) => from_bits <= bits,
        (false, true) => from_bits < bits,
        (true, false) => false,
    };
    if fits || bits >= 64 {
        return value.kind;
    }
    let int = |n: u128| Expr {
        ty: Type::Int,
        kind: Kind::Integer(n),
    };
    let binary = |op, a: Expr, b: Expr| Expr {
        ty: Type::Int,
        kind: Kind::Binary(op, Box::new(a), Box::new(b)),
    };
    let low = binary("&", value, int((1 << bits) - 1));
    if !signed {
        return low.kind;
    }
    // Flipping the sign bit and then subtracting its weight sign-extends.
    let half = 1 << (bits - 1);
    binary("-", binary("^", low, int(half)), int(half)).kind
}

// BAML has no negative literals.
fn int_literal(value: i64) -> Kind {
    let int = |kind| Expr {
        ty: Type::Int,
        kind,
    };
    let sub = |a: Expr, b: Expr| Kind::Binary("-", Box::new(a), Box::new(b));
    match value {
        0.. => Kind::Integer(value as u128),
        i64::MIN => sub(
            int(sub(
                int(Kind::Integer(0)),
                int(Kind::Integer(i64::MAX as u128)),
            )),
            int(Kind::Integer(1)),
        ),
        _ => sub(
            int(Kind::Integer(0)),
            int(Kind::Integer(value.unsigned_abs() as u128)),
        ),
    }
}

/// BAML heap objects: every holder sees mutations made through any other.
fn by_reference(t: &Type) -> bool {
    matches!(
        t,
        Type::Array(_) | Type::IntVec | Type::Named(_) | Type::Map(..)
    )
}

/// The class `fmt::Error` lowers to.
const FMT_ERROR: &str = "__port_fmt_error";

/// The call inside the blocks a panic macro wraps it in.
fn panic_call<'h>(mut e: &'h hir::Expr<'h>) -> &'h hir::Expr<'h> {
    while let E::Block(block, None) = e.kind {
        e = match (block.stmts, block.expr) {
            ([], Some(tail)) => tail,
            ([stmt], None) => match stmt.kind {
                StmtKind::Expr(x) | StmtKind::Semi(x) => x,
                StmtKind::Let(..) | StmtKind::Item(..) => return e,
            },
            _ => return e,
        };
    }
    e
}

/// Where a slot's value lives: read into the slot before a call, written
/// back after it.
enum SlotPlace<'h> {
    /// `&mut place` of a pure place expression.
    Place(&'h hir::Expr<'h>),
    /// An element of the pure sequence place with this id, at an index
    /// fixed in a local.
    Element(hir::HirId, String),
}

fn boolean_value(value: bool) -> Expr {
    Expr {
        ty: Type::Bool,
        kind: Kind::Bool(value),
    }
}

fn and(a: Expr, b: Expr) -> Expr {
    Expr {
        ty: Type::Bool,
        kind: Kind::Binary("&&", Box::new(a), Box::new(b)),
    }
}

/// Types whose BAML `==` agrees with Rust's derived `PartialEq`: BAML
/// compares arrays, tuples and optionals element by element.
fn structural_eq(t: &Type) -> bool {
    match t {
        Type::Int | Type::Byte | Type::Bool | Type::Char | Type::String => true,
        Type::IntVec | Type::Bytes => true,
        Type::Array(item) | Type::Optional(item) => structural_eq(item),
        Type::Tuple(items) => items.iter().all(structural_eq),
        _ => false,
    }
}

/// Contents that BAML copies on assignment, so `&mut` to them needs a slot.
fn slot_content(t: &Type) -> bool {
    matches!(
        t,
        Type::String
            | Type::Int
            | Type::Byte
            | Type::Float
            | Type::Bool
            | Type::Optional(_)
            | Type::Tuple(_)
    )
}

fn zero_value(t: &Type) -> Option<Kind> {
    Some(match t {
        Type::Int | Type::Byte => Kind::Integer(0),
        Type::Float => Kind::Float(0.0),
        Type::Bool => Kind::Bool(false),
        Type::String => Kind::String(String::new()),
        Type::Array(_) | Type::Bytes | Type::IntVec => Kind::Array(Vec::new()),
        Type::Optional(_) => Kind::Null,
        Type::Map(..) => Kind::EmptyMap,
        Type::Tuple(items) => Kind::Tuple(
            items
                .iter()
                .map(|t| {
                    Some(Expr {
                        ty: t.clone(),
                        kind: zero_value(t)?,
                    })
                })
                .collect::<Option<_>>()?,
        ),
        _ => return None,
    })
}

fn extract_function(cx: &Lower<'_, '_>, name: String) -> Result<Function> {
    let id = cx.instance.def_id().expect_local();
    let body = cx.tcx.hir_body_owned_by(id);
    // A constant is a nullary function: each use gets a fresh value, as each
    // use of a Rust constant is a fresh copy.
    if matches!(
        cx.tcx.def_kind(id),
        DefKind::Const { .. } | DefKind::AssocConst { .. } | DefKind::Static { .. }
    ) {
        let t = cx
            .tcx
            .try_instantiate_and_normalize_erasing_regions(
                cx.instance.args,
                TypingEnv::fully_monomorphized(),
                cx.tcx.type_of(id),
            )
            .map_err(|_| cx.error(body.value.span, "unresolved constant type"))?;
        return Ok(Function {
            name,
            params: vec![],
            result: cx.ty(t, body.value.span)?,
            body: vec![Stmt::Return(cx.expr(body.value)?)],
        });
    }
    let mut params = Vec::new();
    let mut statements = Vec::new();
    for param in body.params {
        let name = cx.binding(param.pat)?;
        let t = cx.types.node_type(param.pat.hir_id);
        if let ty::Ref(_, inner, hir::Mutability::Mut) = t.kind()
            && matches!(inner.kind(),ty::Slice(byte) if *byte == cx.tcx.types.u8)
            && let PatKind::Binding(mode, ..) = param.pat.kind
            && mode.1 == hir::Mutability::Mut
        {
            cx.suffixes.borrow_mut().insert(name.clone());
            statements.push(Stmt::Let(
                format!("__port_offset_{name}"),
                Expr {
                    ty: Type::Int,
                    kind: Kind::Integer(0),
                },
            ));
        }
        params.push((name, cx.ty(t, param.span)?));
    }
    // A returned borrow and the same type in the body must use one class.
    let signature = cx
        .tcx
        .try_instantiate_and_normalize_erasing_regions(
            cx.instance.args,
            TypingEnv::fully_monomorphized(),
            cx.tcx.fn_sig(id),
        )
        .map_err(|_| cx.error(body.value.span, "unresolved signature"))?;
    let result = cx.ty(
        cx.tcx
            .instantiate_bound_regions_with_erased(signature)
            .output(),
        body.value.span,
    )?;
    match cx.derived_clone_body(&params)? {
        Some(body) => statements.extend(body),
        None => statements.extend(cx.block(body.value, result != Type::Unit)?),
    }
    Ok(Function {
        name,
        params,
        body: statements,
        result,
    })
}

#[derive(Default)]
struct Calls(Vec<DefId>);

/// Whether an expression contains a `break` or `continue`.
#[derive(Default)]
struct LoopExits(bool);

impl<'tcx> Visitor<'tcx> for LoopExits {
    fn visit_expr(&mut self, e: &'tcx hir::Expr<'tcx>) {
        self.0 |= matches!(e.kind, E::Break(..) | E::Continue(..));
        intravisit::walk_expr(self, e);
    }
}

impl<'tcx> Visitor<'tcx> for Calls {
    fn visit_expr(&mut self, e: &'tcx hir::Expr<'tcx>) {
        if let E::Call(fun, _) = e.kind
            && let E::Path(hir::QPath::Resolved(_, path)) = fun.kind
            && let Res::Def(DefKind::Fn, id) = path.res
            && id.is_local()
        {
            self.0.push(id);
        }
        intravisit::walk_expr(self, e);
    }
}

// Follow assertion helpers, but don't claim tests for a different public API
// just because it uses the selected function internally.
fn tests_target(tcx: TyCtxt<'_>, test: DefId, target: DefId) -> bool {
    let mut calls = Calls(vec![test]);
    let mut visited = HashSet::new();
    while let Some(id) = calls.0.pop() {
        if id == target {
            return true;
        }
        if !visited.insert(id) || (id != test && tcx.visibility(id).is_public()) {
            continue;
        }
        if let Some(body) = tcx.hir_maybe_body_owned_by(id.expect_local()) {
            calls.visit_body(body);
        }
    }
    false
}

fn selected_tests(
    tcx: TyCtxt<'_>,
    targets: &[DefId],
    module: Option<&str>,
) -> Result<Vec<hir::def_id::LocalDefId>> {
    // #[test] expands to a marked descriptor constant and a separate function.
    let names: HashSet<_> = tcx
        .hir_body_owners()
        .filter_map(|id| hir::find_attr!(tcx, id, RustcTestMarker(name) => name.to_string()))
        .collect();
    let mut tests = Vec::new();
    for id in tcx
        .hir_body_owners()
        .filter(|&id| tcx.def_kind(id) == DefKind::Fn)
    {
        let name = tcx.def_path_str(id.to_def_id());
        if module.is_some_and(|m| {
            !name
                .strip_prefix(m)
                .is_some_and(|rest| rest.starts_with("::"))
        }) {
            continue;
        }
        if !names.contains(&name)
            || (!targets.is_empty()
                && !targets
                    .iter()
                    .any(|&t| tests_target(tcx, id.to_def_id(), t)))
        {
            continue;
        }
        tests.push(id);
    }
    if tests.is_empty()
        && let Some(module) = module
    {
        return Err(format!("no tests under module `{module}`"));
    }
    if tests.is_empty()
        && let Some(&target) = targets.first()
    {
        return Err(format!("no unit tests call `{}`", tcx.def_path_str(target)));
    }
    Ok(tests)
}

fn extract_tests<'tcx>(
    tcx: TyCtxt<'tcx>,
    selected: Vec<hir::def_id::LocalDefId>,
    instances: &RefCell<Instances<'tcx>>,
    builtins: &Builtins,
) -> Result<Vec<Test>> {
    let mut tests = Vec::new();
    for id in selected {
        let name = tcx.def_path_str(id.to_def_id());
        let body = tcx.hir_body_owned_by(id);
        let cx = Lower::new(
            tcx,
            Instance::mono(tcx, id.to_def_id()),
            instances,
            builtins,
        );
        if hir::find_attr!(tcx, id, Ignore { .. }) {
            return Err(cx.error(body.value.span, "ignored test"));
        }
        let should_panic = match hir::find_attr!(tcx, id, ShouldPanic { reason, .. } => *reason) {
            None => ShouldPanic::No,
            Some(None) => ShouldPanic::Yes,
            Some(Some(expected)) => ShouldPanic::Expected(expected.to_string()),
        };
        let body = cx
            .block(body.value, false)
            .map_err(|e| format!("test `{name}`: {e}"))?;
        tests.push(Test {
            name,
            body,
            should_panic,
        });
    }
    Ok(tests)
}

struct Lower<'a, 'tcx> {
    entry_handler: Option<(hir::HirId, String, Type)>,
    builtins: &'a Builtins,
    tcx: TyCtxt<'tcx>,
    types: &'tcx TypeckResults<'tcx>,
    instance: Instance<'tcx>,
    instances: &'a RefCell<Instances<'tcx>>,
    names: RefCell<HashMap<hir::HirId, String>>,
    suffixes: RefCell<HashSet<String>>,
    /// `&mut place` arguments that a call passes as a copied-in slot local.
    slot_args: RefCell<HashMap<hir::HirId, String>>,
    /// Bindings of slots copied from sequence elements, by binding id: the
    /// sequence's id, the index local and the slot type. The element is
    /// written back after every mutation through the binding.
    element_slots: RefCell<HashMap<hir::HirId, (hir::HirId, String, Type)>>,
}

impl<'a, 'tcx> Lower<'a, 'tcx> {
    fn new(
        tcx: TyCtxt<'tcx>,
        instance: Instance<'tcx>,
        instances: &'a RefCell<Instances<'tcx>>,
        builtins: &'a Builtins,
    ) -> Self {
        instances.borrow_mut().context.get_or_insert(instance);
        Self {
            entry_handler: None,
            builtins,
            tcx,
            types: tcx.typeck(instance.def_id().expect_local()),
            instance,
            instances,
            names: RefCell::default(),
            suffixes: RefCell::default(),
            slot_args: RefCell::default(),
            element_slots: RefCell::default(),
        }
    }

    fn specialize<T: ty::TypeFoldable<TyCtxt<'tcx>>>(&self, value: T, span: Span) -> Result<T> {
        self.tcx
            .try_instantiate_and_normalize_erasing_regions(
                self.instance.args,
                TypingEnv::fully_monomorphized(),
                ty::EarlyBinder::bind(self.tcx, value),
            )
            .map_err(|_| self.error(span, "unresolved generic arguments"))
    }

    fn resolve(&self, id: DefId, node: &hir::Expr<'_>) -> Result<Instance<'tcx>> {
        let args = self.specialize(self.types.node_args(node.hir_id), node.span)?;
        Instance::try_resolve(self.tcx, TypingEnv::fully_monomorphized(), id, args)
            .ok()
            .flatten()
            .ok_or_else(|| {
                self.error(
                    node.span,
                    &format!("unresolved call to `{}`", self.tcx.def_path_str(id)),
                )
            })
    }

    fn call(&self, instance: Instance<'tcx>, args: Vec<Expr>) -> Result<Kind> {
        self.projected_call(instance, args, Projection::Direct)
    }

    fn projected_call(
        &self,
        instance: Instance<'tcx>,
        args: Vec<Expr>,
        projection: Projection,
    ) -> Result<Kind> {
        let mut instances = self.instances.borrow_mut();
        let name = if instance.def_id().is_local() {
            instances.register(self.tcx, instance)?
        } else {
            let request = wrapper::Request::new(self.tcx, instance, projection)?;
            let name = format!(
                "{}{}",
                request.prefix(),
                self.tcx.item_name(instance.def_id())
            );
            instances.dependencies.insert(name.clone(), request);
            name
        };
        Ok(Kind::Call(name, args))
    }

    fn error(&self, span: Span, what: &str) -> String {
        format!(
            "{}: unsupported {what}",
            self.tcx.sess.source_map().span_to_diagnostic_string(span)
        )
    }

    fn ty(&self, ty: ty::Ty<'tcx>, span: Span) -> Result<Type> {
        let ty = self.specialize(ty, span)?;
        if let Some(name) = self.instances.borrow().opaque.get(&ty) {
            return Ok(Type::Named(name.clone()));
        }
        match ty.kind() {
            _ if ty.is_unit() => Ok(Type::Unit),
            ty::Uint(ty::UintTy::Usize | ty::UintTy::U16 | ty::UintTy::U32 | ty::UintTy::U64)
            | ty::Int(
                ty::IntTy::I8 | ty::IntTy::I16 | ty::IntTy::I32 | ty::IntTy::I64 | ty::IntTy::Isize,
            ) => Ok(Type::Int),
            ty::Uint(ty::UintTy::U8) => Ok(Type::Byte),
            _ if self.byte_array(ty) => Ok(Type::Bytes16),
            ty::Ref(_, inner, hir::Mutability::Not) if self.byte_array(*inner) => Ok(Type::Bytes16),
            ty::Ref(_, inner, hir::Mutability::Not) if *inner == self.tcx.types.u8 => {
                Ok(Type::Byte)
            }
            _ if matches!(ty.peel_refs().kind(), ty::Slice(t) | ty::Array(t, _) if *t == self.tcx.types.u8) => {
                Ok(Type::Bytes)
            }
            // A slice is reached only through a shared borrow: a read-only
            // view of a sequence. Mutable slices keep their dedicated byte
            // lowering.
            ty::Array(t, _) | ty::Slice(t) => Ok(Type::Array(Box::new(self.ty(*t, span)?))),
            _ if ty.is_simd()
                && !ty.is_scalable_vector()
                && ty.simd_size_and_type(self.tcx) == (16, self.tcx.types.u8) =>
            {
                Ok(Type::U8x16)
            }
            ty::Float(ty::FloatTy::F64) => Ok(Type::Float),
            ty::Bool => Ok(Type::Bool),
            ty::Char => Ok(Type::Char),
            ty::Closure(_, args) => {
                // rust-call packages the closure's inputs into a single tuple.
                let signature = self
                    .tcx
                    .instantiate_bound_regions_with_erased(args.as_closure().sig());
                let [packed] = signature.inputs() else {
                    return Err(self.error(span, "closure signature"));
                };
                let ty::Tuple(items) = packed.kind() else {
                    return Err(self.error(span, "closure arguments"));
                };
                Ok(Type::Function(
                    items
                        .iter()
                        .map(|t| self.ty(t, span))
                        .collect::<Result<_>>()?,
                    Box::new(self.ty(signature.output(), span)?),
                ))
            }
            ty::Str => Ok(Type::String),
            ty::Ref(_, inner, hir::Mutability::Not) if inner.is_str() => Ok(Type::String),
            ty::Ref(_, inner, hir::Mutability::Not)
                if matches!(
                    inner.kind(),
                    ty::Tuple(_) | ty::Ref(_, _, hir::Mutability::Not)
                ) =>
            {
                self.ty(*inner, span)
            }
            ty::Ref(_, inner, _)
                if let ty::Adt(def, _) = inner.kind()
                    && (matches!(
                        self.builtins.types.get(&def.did()),
                        Some(
                            Adt::Vec
                                | Adt::Cow
                                | Adt::Result
                                | Adt::UnixOsStr
                                | Adt::UnixPath
                                | Adt::Box
                                | Adt::Shared
                        )
                    ) || def.did().is_local()
                        || wrapper::has_crate(self.tcx, def.did())) =>
            {
                self.ty(*inner, span)
            }
            ty::Ref(_, inner, hir::Mutability::Not) if self.string_wrapper(*inner) => {
                Ok(Type::String)
            }
            // A shared borrow has its referent's representation; see the
            // matching identity lowering of `&x` and `*r`.
            ty::Ref(_, inner, hir::Mutability::Not) => self.ty(*inner, span),
            // Writes through a mutable borrow of a heap object reach every
            // holder. Rebinding the referent (`*r = x`) stays unsupported.
            ty::Ref(_, inner, hir::Mutability::Mut)
                if let Ok(t) = self.ty(*inner, span)
                    && by_reference(&t) =>
            {
                Ok(t)
            }
            // A mutable borrow of a value is a slot holding it; see `slot`.
            ty::Ref(_, inner, hir::Mutability::Mut)
                if self.ty(*inner, span).is_ok_and(|t| slot_content(&t)) =>
            {
                self.cell_class(*inner, span)
            }
            ty::Adt(..) if self.string_wrapper(ty) => Ok(Type::String),
            ty::Dynamic(..) => self.dyn_type(ty, span),
            ty::Tuple(items) => Ok(Type::Tuple(
                items
                    .iter()
                    .map(|item| self.ty(item, span))
                    .collect::<Result<_>>()?,
            )),
            ty::Adt(def, args) => match self.builtins.types.get(&def.did()) {
                Some(Adt::UnixOsStr | Adt::UnixPath) => Ok(Type::Bytes),
                Some(Adt::Cow) if self.is_byte_cow(ty) => self.declare(*def, args, span),
                // A text `Cow` is its string, so its variants are unrepresented
                // and matching on them stays unsupported.
                Some(Adt::Cow) if args.type_at(1).is_str() => Ok(Type::String),
                Some(Adt::Cow) => Err(self.error(span, &format!("type `{ty}`"))),
                Some(Adt::Box | Adt::Shared) => self.ty(args.type_at(0), span),
                // A pool hands out values from its constructor; see `Adt::Pool`.
                Some(Adt::Pool) => Ok(Type::Function(
                    Vec::new(),
                    Box::new(self.ty(args.type_at(0), span)?),
                )),
                Some(Adt::PoolGuard) => {
                    let item = args.types().next().ok_or_else(|| self.error(span, "pool item"))?;
                    self.ty(item, span)
                }
                Some(Adt::Cell | Adt::Guard) => {
                    let inner = args
                        .types()
                        .next()
                        .ok_or_else(|| self.error(span, "cell contents"))?;
                    self.cell_class(inner, span)
                }
                Some(Adt::Result) => self.declare(*def, args, span),
                Some(Adt::ExitCode) => Ok(Type::ExitCode),
                Some(Adt::IoErrorKind) => Ok(Type::String),
                Some(Adt::ParseIntError) => Ok(self.ty_parse_int_error()),
                Some(Adt::Formatter) => Ok(self.string_slot()),
                Some(Adt::Once) => Ok(Type::Unit),
                Some(Adt::Lines) => Ok(Type::Array(Box::new(Type::String))),
                Some(Adt::Lazy) => Ok(Type::Function(
                    Vec::new(),
                    Box::new(self.ty(args.type_at(0), span)?),
                )),
                Some(Adt::AnyhowError) => {
                    self.instances
                        .borrow_mut()
                        .declarations
                        .entry(builtins::ANYHOW_ERROR.into())
                        .or_insert_with(|| {
                            Declaration::Class(vec![
                                ("message".into(), Type::String),
                                ("causes".into(), Type::Array(Box::new(Type::String))),
                            ])
                        });
                    Ok(Type::Named(builtins::ANYHOW_ERROR.into()))
                }
                Some(Adt::FmtError) => {
                    self.instances
                        .borrow_mut()
                        .declarations
                        .entry(FMT_ERROR.into())
                        .or_insert_with(|| Declaration::Class(Vec::new()));
                    Ok(Type::Named(FMT_ERROR.into()))
                }
                Some(Adt::IoError) => {
                    self.instances
                        .borrow_mut()
                        .declarations
                        .entry(builtins::IO_ERROR.into())
                        .or_insert_with(|| {
                            Declaration::Class(vec![
                                ("kind".into(), Type::String),
                                ("message".into(), Type::String),
                            ])
                        });
                    Ok(Type::Named(builtins::IO_ERROR.into()))
                }
                Some(Adt::String) => Ok(Type::String),
                Some(Adt::Instant) => Ok(Type::Named(time::INSTANT.into())),
                Some(Adt::Duration) => Ok(Type::Named(time::DURATION.into())),
                Some(Adt::Chars) => Ok(Type::Chars),
                Some(Adt::NonZero | Adt::PoisonError) => self.ty(args.type_at(0), span),
                Some(Adt::SliceIter) => {
                    let item = args.types().next().ok_or_else(|| self.error(span, "slice item"))?;
                    Ok(Type::Array(Box::new(self.ty(item, span)?)))
                }
                Some(Adt::Rev | Adt::TakeWhile) => self.ty(args.type_at(0), span),
                Some(Adt::Cursor) => self.cursor_class(args.type_at(0), span),
                Some(Adt::TryFromError) => Ok(self.try_from_error()),
                // Views and windows borrow: their element type follows a lifetime.
                Some(Adt::Set | Adt::SetView) => {
                    let element = args.types().next().ok_or_else(|| self.error(span, "set element"))?;
                    self.set_type(element, span)
                }
                Some(Adt::Windows) => Ok(Type::Array(Box::new(self.ty(
                    ty::Ty::new_imm_ref(
                        self.tcx,
                        self.tcx.lifetimes.re_erased,
                        ty::Ty::new_slice(
                            self.tcx,
                            args.types().next().ok_or_else(|| self.error(span, "window element"))?,
                        ),
                    ),
                    span,
                )?))),
                Some(Adt::MapIter) => self.map_iter_class(args.type_at(0), args.type_at(1), span),
                // The hasher parameter has no runtime representation.
                Some(Adt::Map) => Ok(Type::Map(
                    Box::new(self.ty(args.type_at(0), span)?),
                    Box::new(self.ty(args.type_at(1), span)?),
                )),
                Some(Adt::MapKeys) => Ok(Type::Array(Box::new(self.ty(args.type_at(0), span)?))),
                Some(Adt::MapValues) => Ok(Type::Array(Box::new(self.ty(args.type_at(1), span)?))),
                Some(Adt::MapEntries) => Ok(Type::Array(Box::new(Type::Tuple(vec![
                    self.ty(args.type_at(0), span)?,
                    self.ty(args.type_at(1), span)?,
                ])))),
                Some(Adt::Peekable) => {
                    let items = self.ty(args.type_at(0), span)?;
                    if !matches!(items, Type::Chars) {
                        return Err(self.error(span, "peekable over a non-sequence"));
                    }
                    let name = format!(
                        "__port_peekable_{}",
                        encode::digest(&items.baml().to_string())
                    );
                    self.instances
                        .borrow_mut()
                        .declarations
                        .entry(name.clone())
                        .or_insert_with(|| {
                            Declaration::Class(vec![
                                ("items".into(), items),
                                ("index".into(), Type::Int),
                            ])
                        });
                    Ok(Type::Named(name))
                }
                Some(Adt::Option) => {
                    let inner = self.ty(args.type_at(0), span)?;
                    if matches!(inner, Type::Optional(_) | Type::Unit) {
                        return Ok(self.some_class(inner));
                    }
                    Ok(Type::Optional(Box::new(inner)))
                }
                Some(Adt::Vec) if args.type_at(0).is_usize() => Ok(Type::IntVec),
                Some(Adt::Vec) if args.type_at(0) == self.tcx.types.u8 => Ok(Type::Bytes),
                None if def.did().is_local()
                    || wrapper::has_crate(self.tcx, def.did())
                    || self.tcx.is_lang_item(def.did(), LangItem::Range) =>
                {
                    self.declare(*def, args, span)
                }
                Some(Adt::Vec) => Ok(Type::Array(Box::new(self.ty(args.type_at(0), span)?))),
                None => Err(self.error(span, &format!("type `{ty}`"))),
            },
            ty::Int(..)
            | ty::Uint(..)
            | ty::Float(..)
            | ty::Foreign(..)
            | ty::Pat(..)
            | ty::RawPtr(..)
            | ty::Ref(..)
            | ty::FnDef(..)
            | ty::FnPtr(..)
            | ty::UnsafeBinder(..)
            | ty::CoroutineClosure(..)
            | ty::Coroutine(..)
            | ty::CoroutineWitness(..)
            | ty::Never
            | ty::Alias(..)
            | ty::Param(..)
            | ty::Bound(..)
            | ty::Placeholder(..)
            | ty::Infer(..)
            | ty::Error(..) => Err(self.error(span, &format!("type `{ty}`"))),
        }
    }

    fn declare(
        &self,
        def: ty::AdtDef<'tcx>,
        args: ty::GenericArgsRef<'tcx>,
        span: Span,
    ) -> Result<Type> {
        if def.is_union()
            || (def.has_dtor(self.tcx) && !drops::unobservable(self.tcx, def.did()))
            || def.variants().is_empty()
        {
            return Err(self.error(span, &self.tcx.def_path_str(def.did())));
        }
        let concrete = ty::Ty::new_adt(self.tcx, def, args);
        if let Some(name) = self.instances.borrow().type_names.get(&concrete) {
            return Ok(Type::Named(name.clone()));
        }
        // Reserve before visiting fields so recursive references terminate.
        // The caller and each replay of a dependency method must agree on
        // the identity of a shared record, independent of the method name.
        // A specialization's arguments are part of its identity, so encode
        // them; types that cannot cross sessions keep a session-local name.
        let generic = self
            .tcx
            .generics_of(def.did())
            .requires_monomorphization(self.tcx);
        // Only Cargo ports share declarations between sessions; a single
        // session keeps readable names for its specializations.
        let stable_args = if generic && std::env::var_os("BAML_PORT_DIR").is_none() {
            None
        } else if generic {
            encode::args(self.tcx, args)
                .ok()
                .map(|a| encode::digest(&a))
        } else {
            Some(String::new())
        };
        let base = if (!def.did().is_local() || !self.instances.borrow().prefix.is_empty())
            && let Some(stable_args) = stable_args
        {
            let hash = self.tcx.def_path_hash(def.did());
            let separator = if stable_args.is_empty() { "" } else { "_" };
            format!(
                "__port_type_{:x}_{:x}{separator}{stable_args}_{}",
                hash.stable_crate_id().as_u64(),
                hash.local_hash().as_u64(),
                self.tcx.item_name(def.did())
            )
        } else {
            format!(
                "{}{}",
                self.instances.borrow().prefix,
                self.tcx.item_name(def.did())
            )
        };
        let name = self.reserve_type(base);
        self.instances
            .borrow_mut()
            .type_names
            .insert(concrete, name.clone());
        let mut variants = Vec::new();
        for variant in def.variants() {
            let class = if def.is_enum() {
                self.reserve_type(format!("{name}_{}", variant.name))
            } else {
                name.clone()
            };
            self.instances
                .borrow_mut()
                .variant_names
                .insert((concrete, variant.def_id), class.clone());
            let mut fields = Vec::new();
            for field in &variant.fields {
                let t = self
                    .tcx
                    .try_instantiate_and_normalize_erasing_regions(
                        args,
                        TypingEnv::fully_monomorphized(),
                        self.tcx.type_of(field.did),
                    )
                    .map_err(|_| self.error(span, "unresolved field"))?;
                // `()` carries nothing; positional labels keep their index.
                if t.is_unit() {
                    continue;
                }
                let label = if field
                    .name
                    .as_str()
                    .starts_with(|c: char| c.is_ascii_digit())
                {
                    format!("item{}", field.name)
                } else {
                    field.name.to_string()
                };
                fields.push((label, self.ty(t, span)?));
            }
            self.instances
                .borrow_mut()
                .declarations
                .insert(class.clone(), Declaration::Class(fields));
            variants.push(class);
        }
        if def.is_enum() {
            self.instances
                .borrow_mut()
                .declarations
                .insert(name.clone(), Declaration::Union(variants));
        }
        Ok(Type::Named(name))
    }

    fn reserve_type(&self, base: String) -> String {
        let mut names = self.instances.borrow_mut();
        let mut name = base.clone();
        let mut suffix = 1;
        while names.declarations.contains_key(&name) {
            suffix += 1;
            name = format!("{base}_{suffix}");
        }
        names
            .declarations
            .insert(name.clone(), Declaration::Class(Vec::new()));
        name
    }

    // Constructors and destructuring must resolve to the same class, including
    // aliases, Self paths and different specializations of the same enum.
    fn class(&self, t: ty::Ty<'tcx>, res: Res, span: Span) -> Result<String> {
        let t = self.specialize(t, span)?.peel_refs();
        let ty::Adt(def, _) = t.kind() else {
            return Err(self.error(span, "non-ADT constructor"));
        };
        let variant = match res {
            Res::Def(DefKind::Ctor(..), id) => self.tcx.parent(id),
            Res::Def(DefKind::Variant, id) => id,
            _ if def.is_struct() => def.did(),
            _ => return Err(self.error(span, "unresolved variant")),
        };
        self.instances
            .borrow()
            .variant_names
            .get(&(t, variant))
            .cloned()
            .ok_or_else(|| self.error(span, "unrepresented variant"))
    }

    // `for x in xs` over an owned or shared Vec, slice or array visits the
    // elements in order without mutating them, like a BAML for-in loop.
    // Mutable iteration would need writes back through scalar elements.
    pub(crate) fn sequence_head(&self, head: &hir::Expr<'_>) -> Result<bool> {
        let t = self.specialize(self.types.expr_ty(head), head.span)?;
        let owned = match t.kind() {
            ty::Ref(_, inner, hir::Mutability::Not) => *inner,
            ty::Ref(..) => return Ok(false),
            _ => t,
        };
        Ok(match owned.kind() {
            ty::Slice(_) | ty::Array(..) => true,
            ty::Adt(def, _) => matches!(
                self.builtins.types.get(&def.did()),
                Some(
                    Adt::Vec
                        | Adt::Chars
                        | Adt::Windows
                        | Adt::Lines
                        | Adt::SliceIter
                        | Adt::Rev
                        | Adt::MapKeys
                        | Adt::MapValues
                        | Adt::MapEntries
                )
            ),
            _ => false,
        })
    }

    /// `for x in xs.iter_mut()` or `for x in &mut xs` over a sequence.
    /// Elements BAML shares are visited directly. A value element is copied
    /// into a slot for the body and written back after it, which `&mut`
    /// exclusivity makes indistinguishable from borrowing it; a `break` or
    /// `continue` would skip the write-back, so those stay unsupported.
    fn iter_mut_loop(
        &self,
        head: &hir::Expr<'_>,
        pat: &hir::Pat<'_>,
        body: &hir::Expr<'_>,
    ) -> Result<Option<Stmt>> {
        let sequence = match head.kind {
            E::MethodCall(_, recv, [], _) if self.builtin(head) == Some(Builtin::SliceIterMut) => {
                recv
            }
            E::AddrOf(_, hir::Mutability::Mut, place)
                if match self.specialize(self.types.expr_ty(place), place.span)?.kind() {
                    ty::Array(..) => true,
                    ty::Adt(def, _) => self.builtins.types.get(&def.did()) == Some(&Adt::Vec),
                    _ => false,
                } =>
            {
                place
            }
            _ => return Ok(None),
        };
        let PatKind::Binding(..) = pat.kind else {
            return Ok(None);
        };
        let name = self.binding(pat)?;
        let items = self.expr(sequence)?;
        let element = match &items.ty {
            Type::Array(element) => (**element).clone(),
            Type::Bytes => Type::Byte,
            Type::IntVec => Type::Int,
            _ => return Err(self.error(head.span, "mutable iteration")),
        };
        let Some(slot) = self.slot(self.types.node_type(pat.hir_id), pat.span)? else {
            return Ok(Some(Stmt::For {
                index: None,
                item: name,
                items,
                body: self.block(body, false)?,
            }));
        };
        let mut exits = LoopExits::default();
        exits.visit_expr(body);
        if exits.0 {
            return Err(self.error(body.span, "loop exit while borrowing an element"));
        }
        let Type::Named(class) = &slot else {
            unreachable!("slots are classes")
        };
        let id = head.hir_id.local_id.as_u32();
        let items_ty = items.ty.clone();
        let (sequence, index) = (format!("__port_items_{id}"), format!("__port_index_{id}"));
        let at = || Expr {
            ty: element.clone(),
            kind: Kind::Index(
                Box::new(local(&sequence, items_ty.clone())),
                Box::new(local(&index, Type::Int)),
            ),
        };
        let mut statements = vec![Stmt::Let(
            name.clone(),
            Expr {
                ty: slot.clone(),
                kind: Kind::Construct(class.clone(), vec![("value".into(), at())]),
            },
        )];
        statements.extend(self.block(body, false)?);
        statements.push(Stmt::Assign(
            at(),
            Expr {
                ty: element.clone(),
                kind: Kind::Field(Box::new(local(&name, slot.clone())), "value".into()),
            },
        ));
        Ok(Some(Stmt::Block(vec![
            Stmt::Let(sequence.clone(), items),
            Stmt::For {
                index: Some(index),
                item: format!("__port_unused_{id}"),
                items: local(&sequence, items_ty),
                body: statements,
            },
        ])))
    }

    /// `for pat in it` over a transpiled iterator class: a `while let` over
    /// its `next`, which mutates the shared iterator object.
    fn iterator_loop(
        &self,
        head: &hir::Expr<'_>,
        pat: &hir::Pat<'_>,
        body: &hir::Expr<'_>,
    ) -> Result<Option<Stmt>> {
        let t = self.specialize(self.types.expr_ty(head), head.span)?;
        let ty::Adt(def, _) = t.kind() else {
            return Ok(None);
        };
        if !(def.did().is_local() || wrapper::has_crate(self.tcx, def.did())) {
            return Ok(None);
        }
        let Some(next) = self.tcx.lang_items().iterator_trait().and_then(|owner| {
            self.tcx
                .associated_item_def_ids(owner)
                .iter()
                .copied()
                .find(|&id| self.tcx.item_name(id) == sym::next)
        }) else {
            return Ok(None);
        };
        let Ok(Some(instance)) = Instance::try_resolve(
            self.tcx,
            TypingEnv::fully_monomorphized(),
            next,
            self.tcx.mk_args(&[t.into()]),
        ) else {
            return Ok(None);
        };
        if !self.transpiled(instance) {
            return Ok(None);
        }
        let iterator = self.expr(head)?;
        if !matches!(iterator.ty, Type::Named(_)) {
            return Ok(None);
        }
        let mut guards = Vec::new();
        let payload = self.pattern(pat, false, &mut guards)?;
        if !guards.is_empty() {
            return Err(self.error(pat.span, "refutable loop pattern"));
        }
        let name = format!("__port_iter_{}", head.hir_id.local_id.as_u32());
        let signature = self
            .tcx
            .try_instantiate_and_normalize_erasing_regions(
                instance.args,
                TypingEnv::fully_monomorphized(),
                self.tcx.fn_sig(instance.def_id()),
            )
            .map_err(|_| self.error(head.span, "iterator signature"))?;
        let item = self.ty(
            self.tcx.instantiate_bound_regions_with_erased(signature).output(),
            head.span,
        )?;
        // `Some(pat)` against the lowered option, as `pattern` matches it.
        let pattern = match self.some_payload(&item) {
            Some((class, Type::Unit)) => Pattern::Class(class, vec![]),
            Some((class, _)) => Pattern::Class(class, vec![("value".into(), payload)]),
            None => {
                let element = self.ty(self.types.node_type(pat.hir_id), pat.span)?;
                match payload {
                    Pattern::Binding(name, None) => {
                        Pattern::Binding(name, Some(Box::new(Pattern::Type(element))))
                    }
                    Pattern::Wildcard => Pattern::Type(element),
                    other => other,
                }
            }
        };
        let advance = Expr {
            ty: item,
            kind: self.call(instance, vec![local(&name, iterator.ty.clone())])?,
        };
        Ok(Some(Stmt::Block(vec![
            Stmt::Let(name, iterator),
            Stmt::WhileLet(pattern, advance, self.block(body, false)?),
        ])))
    }

    // Iterating a map by reference visits its entries in insertion order,
    // which is one of the orders Rust's unspecified iteration may produce.
    fn map_entries(&self, head: &hir::Expr<'_>) -> Result<Option<Expr>> {
        let t = self.specialize(self.types.expr_ty(head), head.span)?;
        let ty::Ref(_, map, _) = t.kind() else {
            return Ok(None);
        };
        if !matches!(map.kind(), ty::Adt(def, _) if self.builtins.types.get(&def.did()) == Some(&Adt::Map))
        {
            return Ok(None);
        }
        let map = self.expr(head)?;
        let Type::Map(key, value) = &map.ty else {
            return Err(self.error(head.span, "map iteration"));
        };
        let ty = Type::Array(Box::new(Type::Tuple(vec![
            (**key).clone(),
            (**value).clone(),
        ])));
        let entries = Expr {
            ty: ty.clone(),
            kind: Kind::Method(Box::new(map), "entries", vec![]),
        };
        Ok(Some(Expr {
            ty,
            kind: Kind::Method(Box::new(entries), "collect", vec![]),
        }))
    }

    // Coercions lower to identity; trait objects still need to learn which
    // concrete types they hold.
    fn record_coercions(&self, e: &hir::Expr<'_>) -> Result<()> {
        let mut source = self.types.expr_ty(e);
        for adjustment in self.types.expr_adjustments(e) {
            if let Adjust::Pointer(PointerCoercion::Unsize) = adjustment.kind {
                self.record_unsize(source, adjustment.target, e.span)?;
            }
            source = adjustment.target;
        }
        if let E::Cast(inner, _) = e.kind {
            self.record_unsize(self.types.expr_ty(inner), self.types.expr_ty(e), e.span)?;
        }
        Ok(())
    }

    // One class per content type, named by its BAML rendering so that every
    // session that meets the same cell declares the same class.
    fn cell_class(&self, inner: ty::Ty<'tcx>, span: Span) -> Result<Type> {
        Ok(self.value_cell(self.ty(inner, span)?))
    }

    /// The slot class holding text, as `&mut String` and formatters lower.
    fn string_slot(&self) -> Type {
        self.value_cell(Type::String)
    }

    fn value_cell(&self, value: Type) -> Type {
        let name = format!("__port_cell_{}", encode::digest(&value.baml().to_string()));
        self.instances
            .borrow_mut()
            .declarations
            .entry(name.clone())
            .or_insert_with(|| Declaration::Class(vec![("value".into(), value)]));
        Type::Named(name)
    }

    /// The slot class of a `&mut T` whose `T` lowers to a BAML value.
    fn slot(&self, t: ty::Ty<'tcx>, span: Span) -> Result<Option<Type>> {
        let t = self.specialize(t, span)?;
        Ok(match t.kind() {
            ty::Ref(_, inner, hir::Mutability::Mut)
                if self.ty(*inner, span).is_ok_and(|t| slot_content(&t)) =>
            {
                Some(self.cell_class(*inner, span)?)
            }
            _ => None,
        })
    }

    /// Lowers a call that passes `&mut place` for value places: each place
    /// is copied into a slot before the call and back out after it, which
    /// `&mut` exclusivity makes indistinguishable from borrowing it.
    fn call_with_slots(&self, e: &hir::Expr<'_>, args: &[hir::Expr<'_>]) -> Result<Option<Expr>> {
        let mut copies = Vec::new();
        let mut stmts = Vec::new();
        let mut write_backs = Vec::new();
        for arg in args {
            if let Some(write_back) = self.element_write_back(arg)? {
                write_backs.push(write_back);
                continue;
            }
            let Some(slot) = self.slot(self.types.expr_ty(arg), arg.span)? else {
                continue;
            };
            let name = format!("__port_slot_{}", arg.hir_id.local_id.as_u32());
            let place = match arg.kind {
                E::AddrOf(_, hir::Mutability::Mut, place) if !self.slot_reborrow(place)? => {
                    if !self.pure_place(place) {
                        return Err(self.error(place.span, "mutable borrow of an impure place"));
                    }
                    SlotPlace::Place(place)
                }
                _ => match self.element_borrow(arg, &name)? {
                    Some((place, setup)) => {
                        stmts.push(setup);
                        place
                    }
                    None => continue,
                },
            };
            copies.push((arg.hir_id, place, name, slot));
        }
        if copies.is_empty() && write_backs.is_empty() {
            return Ok(None);
        }
        for (id, place, name, slot) in &copies {
            let Type::Named(class) = slot else {
                unreachable!("slots are classes")
            };
            stmts.push(Stmt::Let(
                name.clone(),
                Expr {
                    ty: slot.clone(),
                    kind: Kind::Construct(class.clone(), vec![("value".into(), self.slot_place(place)?)]),
                },
            ));
            self.slot_args.borrow_mut().insert(*id, name.clone());
        }
        let call = self.expr_unadjusted(e);
        for (id, ..) in &copies {
            self.slot_args.borrow_mut().remove(id);
        }
        let call = call?;
        let result = format!("__port_slot_result_{}", e.hir_id.local_id.as_u32());
        let ty = call.ty.clone();
        let tail = if ty == Type::Unit {
            stmts.push(Stmt::Eval(call));
            Expr {
                ty: Type::Unit,
                kind: Kind::Null,
            }
        } else {
            stmts.push(Stmt::Let(result.clone(), call));
            local(&result, ty.clone())
        };
        for (_, place, name, slot) in &copies {
            stmts.push(self.write_back(place, name, slot)?);
        }
        stmts.extend(write_backs);
        Ok(Some(Expr {
            ty,
            kind: Kind::Block(stmts, Box::new(tail)),
        }))
    }

    /// The value at a slot's place, as a BAML place expression.
    fn slot_place(&self, place: &SlotPlace<'_>) -> Result<Expr> {
        match place {
            SlotPlace::Place(place) => self.expr(place),
            SlotPlace::Element(sequence, index) => {
                let sequence = self.tcx.hir_expect_expr(*sequence);
                let items = self.expr(sequence)?;
                let Type::Array(element) = &items.ty else {
                    return Err(self.error(sequence.span, "borrowed element"));
                };
                Ok(Expr {
                    ty: (**element).clone(),
                    kind: Kind::Index(Box::new(items), Box::new(local(index, Type::Int))),
                })
            }
        }
    }

    /// Stores a slot's value back into its place.
    fn write_back(&self, place: &SlotPlace<'_>, name: &str, slot: &Type) -> Result<Stmt> {
        let target = self.slot_place(place)?;
        Ok(Stmt::Assign(
            Expr {
                ty: target.ty.clone(),
                kind: target.kind,
            },
            Expr {
                ty: target.ty,
                kind: Kind::Field(Box::new(local(name, slot.clone())), "value".into()),
            },
        ))
    }

    /// `xs.last_mut().unwrap()` and `xs.first_mut().unwrap()` over a pure
    /// place `xs` of value elements: the element's place, with the
    /// statement fixing its index (named after `name`).
    fn element_borrow<'h>(
        &self,
        e: &'h hir::Expr<'h>,
        name: &str,
    ) -> Result<Option<(SlotPlace<'h>, Stmt)>> {
        let E::MethodCall(_, borrow, [], _) = e.kind else {
            return Ok(None);
        };
        if !matches!(self.builtin(e), Some(Builtin::OptionUnwrap)) {
            return Ok(None);
        }
        let E::MethodCall(_, sequence, [], _) = borrow.kind else {
            return Ok(None);
        };
        let last = match self.builtin(borrow) {
            Some(Builtin::LastMut) => true,
            Some(Builtin::FirstMut) => false,
            _ => return Ok(None),
        };
        if !self.pure_place(sequence) {
            return Ok(None);
        }
        let items = self.expr(sequence)?;
        if !matches!(items.ty, Type::Array(_)) {
            return Ok(None);
        }
        let index = format!("{name}_index");
        let int = |n| Expr {
            ty: Type::Int,
            kind: Kind::Integer(n),
        };
        let value = if last {
            Expr {
                ty: Type::Int,
                kind: Kind::Binary(
                    "-",
                    Box::new(Expr {
                        ty: Type::Int,
                        kind: Kind::Length(Box::new(items)),
                    }),
                    Box::new(int(1)),
                ),
            }
        } else {
            int(0)
        };
        Ok(Some((
            SlotPlace::Element(sequence.hir_id, index.clone()),
            Stmt::Let(index, value),
        )))
    }

    /// `let r = xs.last_mut().unwrap()` binding a slot over a value
    /// element: the slot starts as a copy of the element, which is written
    /// back after each mutation through `r`.
    fn element_slot_let(&self, pat: &hir::Pat<'_>, init: &hir::Expr<'_>) -> Result<Option<Vec<Stmt>>> {
        let Some(slot) = self.slot(self.types.expr_ty(init), init.span)? else {
            return Ok(None);
        };
        let PatKind::Binding(hir::BindingMode(hir::ByRef::No, _), ..) = pat.kind else {
            return Ok(None);
        };
        let name = self.binding(pat)?;
        let Some((place, setup)) = self.element_borrow(init, &name)? else {
            return Ok(None);
        };
        let Type::Named(class) = &slot else {
            unreachable!("slots are classes")
        };
        let value = self.slot_place(&place)?;
        let SlotPlace::Element(sequence, index) = place else {
            unreachable!("element borrows are elements")
        };
        self.element_slots
            .borrow_mut()
            .insert(pat.hir_id, (sequence, index, slot.clone()));
        Ok(Some(vec![
            setup,
            Stmt::Let(
                name,
                Expr {
                    ty: slot.clone(),
                    kind: Kind::Construct(class.clone(), vec![("value".into(), value)]),
                },
            ),
        ]))
    }

    /// The write-back of the element slot `e` refers to (through `*`, `&mut`,
    /// fields or indexing), if any.
    fn element_write_back(&self, mut e: &hir::Expr<'_>) -> Result<Option<Stmt>> {
        loop {
            e = match e.kind {
                E::Field(base, _)
                | E::Index(base, ..)
                | E::Unary(hir::UnOp::Deref, base)
                | E::AddrOf(_, _, base) => base,
                _ => break,
            };
        }
        let E::Path(ref path) = e.kind else {
            return Ok(None);
        };
        let Res::Local(id) = self.types.qpath_res(path, e.hir_id) else {
            return Ok(None);
        };
        let Some((sequence, index, slot)) = self.element_slots.borrow().get(&id).cloned() else {
            return Ok(None);
        };
        let name = self.local(e)?;
        Ok(Some(self.write_back(&SlotPlace::Element(sequence, index), &name, &slot)?))
    }

    /// `&mut *r` where `r` is already a slot passes `r` itself.
    fn slot_reborrow(&self, place: &hir::Expr<'_>) -> Result<bool> {
        Ok(match place.kind {
            E::Unary(hir::UnOp::Deref, inner) => {
                self.slot(self.types.expr_ty(inner), inner.span)?.is_some()
            }
            _ => false,
        })
    }

    // `T?` cannot tell `Some(None)` from `None`, nor carry `()`, so such
    // options box their payload in a class.
    fn some_class(&self, payload: Type) -> Type {
        let name = format!(
            "__port_option_{}",
            encode::digest(&payload.baml().to_string())
        );
        let fields = if payload == Type::Unit {
            vec![]
        } else {
            vec![("value".into(), payload)]
        };
        self.instances
            .borrow_mut()
            .declarations
            .entry(name.clone())
            .or_insert_with(|| Declaration::Class(fields));
        Type::Optional(Box::new(Type::Named(name)))
    }

    /// The boxing class and payload type of an option lowered by `some_class`.
    fn some_payload(&self, ty: &Type) -> Option<(String, Type)> {
        let Type::Optional(inner) = ty else {
            return None;
        };
        let Type::Named(name) = &**inner else {
            return None;
        };
        if !name.starts_with("__port_option_") {
            return None;
        }
        match self.instances.borrow().declarations.get(name)? {
            Declaration::Class(fields) => Some((
                name.clone(),
                fields.first().map_or(Type::Unit, |(_, t)| t.clone()),
            )),
            Declaration::Union(_) => None,
        }
    }

    // Closures and the trait objects they coerce to are BAML functions,
    // whether held directly, by reference or through an erased pointer.
    fn callable_value(&self, t: ty::Ty<'tcx>, span: Span) -> Result<bool> {
        let mut t = self.specialize(t, span)?.peel_refs();
        while let ty::Adt(_, args) = t.kind()
            && matches!(self.pointer(t), Some(Adt::Box | Adt::Shared))
        {
            t = args.type_at(0).peel_refs();
        }
        Ok(matches!(t.kind(), ty::Closure(..)) || self.callable_object(t, span)?.is_some())
    }

    // std forwards compound assignment of a referenced primitive operand,
    // as in `sum += &x`, to the by-value impl.
    fn primitive_assign_op(
        &self,
        e: &hir::Expr<'_>,
        place: &hir::Expr<'_>,
        value: &hir::Expr<'_>,
    ) -> Result<bool> {
        if self.types.type_dependent_def_id(e.hir_id).is_none() {
            return Ok(true);
        }
        let lhs = self.specialize(self.types.expr_ty(place), place.span)?;
        let rhs = self.specialize(self.types.expr_ty(value), value.span)?;
        Ok(lhs.is_numeric() && rhs.peel_refs() == lhs)
    }

    // The message of a call into std's panic entry points: its first string
    // literal, since formatted arguments are not evaluated.
    /// The message of a `panic_fmt` call (what `panic!` with arguments
    /// expands to), formatted.
    fn formatted_panic(&self, e: &hir::Expr<'_>) -> Result<Option<Expr>> {
        let e = panic_call(e);
        if let E::Call(fun, [arguments]) = e.kind
            && let E::Path(ref path) = fun.kind
            && let Some(id) = self.types.qpath_res(path, fun.hir_id).opt_def_id()
            && self.tcx.item_name(id).as_str() == "panic_fmt"
        {
            return self.format_arguments(arguments).map(Some);
        }
        Ok(None)
    }

    fn panic_message(&self, e: &hir::Expr<'_>) -> Option<String> {
        let e = panic_call(e);
        let E::Call(fun, args) = e.kind else {
            return None;
        };
        let E::Path(ref path) = fun.kind else {
            return None;
        };
        let id = self.types.qpath_res(path, fun.hir_id).opt_def_id()?;
        let krate = self.tcx.crate_name(id.krate);
        if !(krate == sym::core || krate == sym::std)
            || !matches!(
                self.tcx.item_name(id).as_str(),
                "panic"
                    | "panic_fmt"
                    | "panic_display"
                    | "panic_str_2015"
                    | "panic_explicit"
                    | "unreachable_display"
                    | "begin_panic"
            )
        {
            return None;
        }
        fn literal(e: &hir::Expr<'_>) -> Option<String> {
            match e.kind {
                E::Lit(lit) => match lit.node {
                    LitKind::Str(text, _) => Some(text.to_string()),
                    _ => None,
                },
                E::Call(f, xs) => std::iter::once(f).chain(xs).find_map(literal),
                E::MethodCall(_, r, xs, _) => std::iter::once(r).chain(xs).find_map(literal),
                E::AddrOf(_, _, x) => literal(x),
                E::Block(block, _) => block.expr.and_then(literal),
                E::Array(xs) => xs.iter().find_map(literal),
                _ => None,
            }
        }
        Some(
            args.iter()
                .find_map(literal)
                .unwrap_or_else(|| "explicit panic".into()),
        )
    }

    // A `Deref` or `DerefMut` impl with a body to port. std's own pointer and
    // container impls are representation changes that lower to identity.
    fn user_deref(
        &self,
        source: ty::Ty<'tcx>,
        mutable: bool,
        span: Span,
    ) -> Result<Option<Instance<'tcx>>> {
        let source = self.specialize(source, span)?.peel_refs();
        if self.pointer(source).is_some() {
            return Ok(None);
        }
        let lang = self.tcx.lang_items();
        let (owner, name) = if mutable {
            (lang.deref_mut_trait(), "deref_mut")
        } else {
            (lang.deref_trait(), "deref")
        };
        let Some(method) = owner.and_then(|t| {
            self.tcx
                .associated_item_def_ids(t)
                .iter()
                .copied()
                .find(|&id| self.tcx.item_name(id).as_str() == name)
        }) else {
            return Ok(None);
        };
        let Ok(Some(instance)) = Instance::try_resolve(
            self.tcx,
            TypingEnv::fully_monomorphized(),
            method,
            self.tcx.mk_args(&[source.into()]),
        ) else {
            return Ok(None);
        };
        Ok(
            self.transpiled(instance)
                .then_some(instance),
        )
    }

    fn pure_place(&self, place: &hir::Expr<'_>) -> bool {
        match place.kind {
            E::Path(_) => true,
            E::Field(base, _) | E::Unary(hir::UnOp::Deref, base) => self.pure_place(base),
            E::MethodCall(_, recv, [], _) => {
                self.builtin(place) == Some(Builtin::CellBorrow) && self.pure_place(recv)
            }
            _ => false,
        }
    }

    // Derived `PartialEq` and `PartialOrd` on a struct of scalars compare
    // fields in declaration order.
    fn derived_comparison(
        &self,
        op: hir::BinOpKind,
        a: &hir::Expr<'_>,
        b: &hir::Expr<'_>,
        t: ty::Ty<'tcx>,
    ) -> Result<Option<Kind>> {
        use hir::BinOpKind::{Eq, Ge, Gt, Le, Lt, Ne};
        let ty::Adt(def, args) = t.kind() else {
            return Ok(None);
        };
        let trait_item = if matches!(op, Eq | Ne) {
            LangItem::PartialEq
        } else if matches!(op, Lt | Le | Gt | Ge) {
            LangItem::PartialOrd
        } else {
            return Ok(None);
        };
        let Some(owner) = self.tcx.lang_items().get(trait_item) else {
            return Ok(None);
        };
        if !self.derives(def.did(), owner) {
            return Ok(None);
        }
        if matches!(op, Eq | Ne) {
            let Some(helper) = self.derived_eq_helper(t, a.span)? else {
                return Ok(None);
            };
            let equal = Expr {
                ty: Type::Bool,
                kind: Kind::Call(helper, vec![self.expr(a)?, self.expr(b)?]),
            };
            return Ok(Some(if op == Ne {
                Kind::Not(Box::new(equal))
            } else {
                equal.kind
            }));
        }
        if !def.is_struct() {
            return Ok(None);
        }
        let Some(fields) = self.scalar_fields(def.non_enum_variant(), args, op, a.span)? else {
            return Ok(None);
        };
        let id = a.hir_id.local_id.as_u32();
        let (x, y) = (format!("__port_lhs_{id}"), format!("__port_rhs_{id}"));
        let (left, right) = (self.expr(a)?, self.expr(b)?);
        let side = |n: &str, side_ty: &Type, field: &str, field_ty: &Type| Expr {
            ty: field_ty.clone(),
            kind: Kind::Field(Box::new(local(n, side_ty.clone())), field.into()),
        };
        let compare = |o: &'static str, field: &str, field_ty: &Type| Expr {
            ty: Type::Bool,
            kind: Kind::Binary(
                o,
                Box::new(side(&x, &left.ty, field, field_ty)),
                Box::new(side(&y, &right.ty, field, field_ty)),
            ),
        };
        let boolean = |v| Expr {
            ty: Type::Bool,
            kind: Kind::Bool(v),
        };
        let join = |o, p: Expr, q: Expr| Expr {
            ty: Type::Bool,
            kind: Kind::Binary(o, Box::new(p), Box::new(q)),
        };
        let result = match op {
            Eq | Ne => {
                let all = fields.iter().rev().fold(boolean(true), |acc, (f, t)| {
                    join("&&", compare("==", f, t), acc)
                });
                if op == Ne {
                    Expr {
                        ty: Type::Bool,
                        kind: Kind::Not(Box::new(all)),
                    }
                } else {
                    all
                }
            }
            _ => {
                let strict = if matches!(op, Lt | Le) { "<" } else { ">" };
                fields
                    .iter()
                    .rev()
                    .fold(boolean(matches!(op, Le | Ge)), |acc, (f, t)| {
                        join(
                            "||",
                            compare(strict, f, t),
                            join("&&", compare("==", f, t), acc),
                        )
                    })
            }
        };
        Ok(Some(Kind::Block(
            vec![Stmt::Let(x.clone(), left), Stmt::Let(y.clone(), right)],
            Box::new(result),
        )))
    }

    // The fields of a variant when each is a scalar the operator compares:
    // integers for ordering, any scalar for equality. `()` fields are not stored.
    fn scalar_fields(
        &self,
        variant: &ty::VariantDef,
        args: ty::GenericArgsRef<'tcx>,
        op: hir::BinOpKind,
        span: Span,
    ) -> Result<Option<Vec<(String, Type)>>> {
        let mut fields = Vec::new();
        for (i, field) in variant.fields.iter().enumerate() {
            let Ok(field_ty) = self.tcx.try_instantiate_and_normalize_erasing_regions(
                args,
                TypingEnv::fully_monomorphized(),
                self.tcx.type_of(field.did),
            ) else {
                return Ok(None);
            };
            if field_ty.is_unit() {
                continue;
            }
            let field_ty = self.ty(field_ty, span)?;
            let ordered = matches!(field_ty, Type::Int | Type::Byte);
            let equality = matches!(op, hir::BinOpKind::Eq | hir::BinOpKind::Ne);
            if !(ordered || (equality && structural_eq(&field_ty))) {
                return Ok(None);
            }
            let name = if variant.ctor_kind() == Some(hir::def::CtorKind::Fn) {
                format!("item{i}")
            } else {
                field.name.to_string()
            };
            fields.push((name, field_ty));
        }
        Ok(Some(fields))
    }

    /// Whether every impl of `trait_id` for the ADT `adt` is derived.
    fn derives(&self, adt: DefId, trait_id: DefId) -> bool {
        self.tcx
            .trait_impls_of(trait_id)
            .non_blanket_impls()
            .get(&ty::fast_reject::SimplifiedType::Adt(adt))
            .is_some_and(|impls| impls.iter().all(|&i| self.tcx.is_automatically_derived(i)))
    }

    /// A generated function testing derived `PartialEq` of the local ADT `t`.
    /// One function per type lets recursive types compare recursively.
    fn derived_eq_helper(&self, t: ty::Ty<'tcx>, span: Span) -> Result<Option<String>> {
        let ty::Adt(def, args) = t.kind() else {
            return Ok(None);
        };
        let Some(partial_eq) = self.tcx.lang_items().get(LangItem::PartialEq) else {
            return Ok(None);
        };
        if !def.did().is_local() || !self.derives(def.did(), partial_eq) {
            return Ok(None);
        }
        let lowered = self.ty(t, span)?;
        let name = format!("__port_eq_{}", encode::digest(&lowered.baml().to_string()));
        if self.instances.borrow().helpers.contains_key(&name) {
            return Ok(Some(name));
        }
        let placeholder = Function {
            name: name.clone(),
            params: Vec::new(),
            result: Type::Bool,
            body: Vec::new(),
        };
        self.instances
            .borrow_mut()
            .helpers
            .insert(name.clone(), placeholder);
        let body = (|| -> Result<Option<Expr>> {
            if def.is_struct() {
                return self.fields_eq(def.non_enum_variant(), args, &lowered, span);
            }
            let mut arms = Vec::new();
            for variant in def.variants() {
                let class = self.class(t, Res::Def(DefKind::Variant, variant.def_id), span)?;
                let fields = self.stored_fields(variant, args, span)?;
                let bind = |side: &str| {
                    fields
                        .iter()
                        .map(|(f, _, _)| (f.clone(), Pattern::Binding(format!("{side}_{f}"), None)))
                        .collect::<Vec<_>>()
                };
                let mut checks = Vec::new();
                for (f, rust, field_ty) in &fields {
                    let Some(same) = self.value_eq(
                        *rust,
                        local(&format!("l_{f}"), field_ty.clone()),
                        local(&format!("r_{f}"), field_ty.clone()),
                        span,
                    )?
                    else {
                        return Ok(None);
                    };
                    checks.push(same);
                }
                let all = checks.into_iter().reduce(and).unwrap_or(boolean_value(true));
                let same = Expr {
                    ty: Type::Bool,
                    kind: Kind::Match(
                        Box::new(local("b", lowered.clone())),
                        vec![
                            MatchArm {
                                pattern: Pattern::Class(class.clone(), bind("r")),
                                guard: None,
                                body: ArmBody::Value(all),
                            },
                            MatchArm {
                                pattern: Pattern::Wildcard,
                                guard: None,
                                body: ArmBody::Value(boolean_value(false)),
                            },
                        ],
                    ),
                };
                arms.push(MatchArm {
                    pattern: Pattern::Class(class, bind("l")),
                    guard: None,
                    body: ArmBody::Value(same),
                });
            }
            Ok(Some(Expr {
                ty: Type::Bool,
                kind: Kind::Match(Box::new(local("a", lowered.clone())), arms),
            }))
        })();
        let mut instances = self.instances.borrow_mut();
        match body {
            Ok(Some(body)) => {
                instances.helpers.insert(
                    name.clone(),
                    Function {
                        name: name.clone(),
                        params: vec![("a".into(), lowered.clone()), ("b".into(), lowered)],
                        result: Type::Bool,
                        body: vec![Stmt::Return(body)],
                    },
                );
                Ok(Some(name))
            }
            other => {
                instances.helpers.remove(&name);
                other.map(|_| None)
            }
        }
    }

    /// The stored fields of a variant: label, Rust type and BAML type.
    fn stored_fields(
        &self,
        variant: &ty::VariantDef,
        args: ty::GenericArgsRef<'tcx>,
        span: Span,
    ) -> Result<Vec<(String, ty::Ty<'tcx>, Type)>> {
        let mut fields = Vec::new();
        for (i, field) in variant.fields.iter().enumerate() {
            let rust = self
                .tcx
                .try_instantiate_and_normalize_erasing_regions(
                    args,
                    TypingEnv::fully_monomorphized(),
                    self.tcx.type_of(field.did),
                )
                .map_err(|_| self.error(span, "field type"))?;
            if rust.is_unit() {
                continue;
            }
            let label = if variant.ctor_kind() == Some(hir::def::CtorKind::Fn) {
                format!("item{i}")
            } else {
                field.name.to_string()
            };
            fields.push((label, rust, self.ty(rust, span)?));
        }
        Ok(fields)
    }

    fn fields_eq(
        &self,
        variant: &ty::VariantDef,
        args: ty::GenericArgsRef<'tcx>,
        lowered: &Type,
        span: Span,
    ) -> Result<Option<Expr>> {
        let mut checks = Vec::new();
        for (f, rust, field_ty) in self.stored_fields(variant, args, span)? {
            let field = |side: &str| Expr {
                ty: field_ty.clone(),
                kind: Kind::Field(Box::new(local(side, lowered.clone())), f.clone()),
            };
            let Some(same) = self.value_eq(rust, field("a"), field("b"), span)? else {
                return Ok(None);
            };
            checks.push(same);
        }
        Ok(Some(checks.into_iter().reduce(and).unwrap_or(boolean_value(true))))
    }

    /// `x == y` for values of the Rust type `t` under derived `PartialEq`.
    pub(crate) fn value_eq(&self, t: ty::Ty<'tcx>, x: Expr, y: Expr, span: Span) -> Result<Option<Expr>> {
        let local_adt = t.walk().any(|arg| {
            arg.as_type()
                .is_some_and(|t| matches!(t.kind(), ty::Adt(def, _) if def.did().is_local()))
        });
        if !local_adt && structural_eq(&self.ty(t, span)?) {
            return Ok(Some(Expr {
                ty: Type::Bool,
                kind: Kind::Binary("==", Box::new(x), Box::new(y)),
            }));
        }
        let helper = match t.kind() {
            ty::Ref(_, inner, hir::Mutability::Not) => return self.value_eq(*inner, x, y, span),
            ty::Adt(def, args) => match self.builtins.types.get(&def.did()) {
                Some(Adt::Box | Adt::Shared) => return self.value_eq(args.type_at(0), x, y, span),
                Some(Adt::Vec) => self.array_eq_helper(args.type_at(0), span)?,
                Some(Adt::Duration | Adt::Instant) => {
                    let (Some(x), Some(y)) = (self.time_key(t, x), self.time_key(t, y)) else {
                        return Ok(None);
                    };
                    return Ok(Some(Expr {
                        ty: Type::Bool,
                        kind: Kind::Binary("==", Box::new(x), Box::new(y)),
                    }));
                }
                _ => self.derived_eq_helper(t, span)?,
            },
            ty::Slice(item) | ty::Array(item, _) => self.array_eq_helper(*item, span)?,
            _ => None,
        };
        Ok(helper.map(|name| Expr {
            ty: Type::Bool,
            kind: Kind::Call(name, vec![x, y]),
        }))
    }

    /// A generated function comparing sequences of `item` element by element.
    fn array_eq_helper(&self, item: ty::Ty<'tcx>, span: Span) -> Result<Option<String>> {
        let element = self.ty(item, span)?;
        let array = Type::Array(Box::new(element.clone()));
        let name = format!("__port_eq_{}", encode::digest(&array.baml().to_string()));
        if self.instances.borrow().helpers.contains_key(&name) {
            return Ok(Some(name));
        }
        let at = |side: &str| Expr {
            ty: element.clone(),
            kind: Kind::Index(
                Box::new(local(side, array.clone())),
                Box::new(local("i", Type::Int)),
            ),
        };
        let Some(same) = self.value_eq(item, at("a"), at("b"), span)? else {
            return Ok(None);
        };
        let length = |side: &str| Expr {
            ty: Type::Int,
            kind: Kind::Length(Box::new(local(side, array.clone()))),
        };
        let compare = |op, x, y| Expr {
            ty: Type::Bool,
            kind: Kind::Binary(op, Box::new(x), Box::new(y)),
        };
        let body = vec![
            Stmt::If(
                compare("!=", length("a"), length("b")),
                vec![Stmt::Return(boolean_value(false))],
            ),
            Stmt::Let(
                "i".into(),
                Expr {
                    ty: Type::Int,
                    kind: Kind::Integer(0),
                },
            ),
            Stmt::While(
                compare("<", local("i", Type::Int), length("a")),
                vec![
                    Stmt::If(
                        Expr {
                            ty: Type::Bool,
                            kind: Kind::Not(Box::new(same)),
                        },
                        vec![Stmt::Return(boolean_value(false))],
                    ),
                    Stmt::Update(
                        "i".into(),
                        "+=",
                        Expr {
                            ty: Type::Int,
                            kind: Kind::Integer(1),
                        },
                    ),
                ],
            ),
            Stmt::Return(boolean_value(true)),
        ];
        self.instances.borrow_mut().helpers.insert(
            name.clone(),
            Function {
                name: name.clone(),
                params: vec![("a".into(), array.clone()), ("b".into(), array)],
                result: Type::Bool,
                body,
            },
        );
        Ok(Some(name))
    }

    // Integer constants, such as `usize::MAX`, are evaluated by rustc.
    fn integer_const(&self, id: DefId, e: &hir::Expr<'_>) -> Result<Option<Kind>> {
        if !matches!(
            self.tcx.def_kind(id),
            DefKind::Const { .. } | DefKind::AssocConst { .. }
        ) {
            return Ok(None);
        }
        let Some((bits, signed)) = int_layout(self.specialize(self.types.expr_ty(e), e.span)?)
        else {
            return Ok(None);
        };
        let Some(scalar) = self
            .tcx
            .const_eval_poly(id)
            .ok()
            .and_then(|value| value.try_to_scalar_int())
        else {
            return Ok(None);
        };
        let raw = scalar.to_bits_unchecked();
        let shift = 128 - bits;
        // BAML holds every integer type in 64-bit two's complement.
        let value = if signed {
            ((raw << shift) as i128 >> shift) as i64
        } else {
            raw as u64 as i64
        };
        Ok(Some(int_literal(value)))
    }

    fn is_nonzero(&self, t: ty::Ty<'tcx>) -> bool {
        matches!(t.kind(), ty::Adt(def, _)
            if self.builtins.types.get(&def.did()) == Some(&Adt::NonZero))
    }

    /// Whether `t` (through references) is a `LazyCell` or `LazyLock`.
    fn lazy(&self, t: ty::Ty<'tcx>) -> bool {
        matches!(t.peel_refs().kind(), ty::Adt(def, _)
            if self.builtins.types.get(&def.did()) == Some(&Adt::Lazy))
    }

    /// Whether the static `id` can be a nullary function: a fresh value per
    /// use is indistinguishable from the one static only when nothing can
    /// mutate it. Lazily initialized statics rerun their pure initializer.
    fn static_as_function(&self, id: DefId) -> bool {
        if !matches!(
            self.tcx.def_kind(id),
            DefKind::Static {
                mutability: hir::Mutability::Not,
                nested: false,
                ..
            }
        ) || !id.is_local()
        {
            return false;
        }
        let Ok(t) = self.tcx.try_instantiate_and_normalize_erasing_regions(
            ty::List::empty(),
            TypingEnv::fully_monomorphized(),
            self.tcx.type_of(id),
        ) else {
            return false;
        };
        t.is_freeze(self.tcx, TypingEnv::fully_monomorphized())
            || matches!(t.kind(), ty::Adt(def, _)
                if matches!(self.builtins.types.get(&def.did()), Some(Adt::Once | Adt::Lazy)))
    }

    fn is_guard(&self, t: ty::Ty<'tcx>) -> bool {
        matches!(t.peel_refs().kind(), ty::Adt(def, _)
            if self.builtins.types.get(&def.did()) == Some(&Adt::Guard))
    }

    // Reading through a borrow guard, explicitly or by autoderef, is the
    // cell's value field.
    fn guard_value(&self, guard: Expr, target: ty::Ty<'tcx>, span: Span) -> Result<Expr> {
        Ok(Expr {
            ty: self.ty(target, span)?,
            kind: Kind::Field(Box::new(guard), "value".into()),
        })
    }

    /// Whether a call lowers by transpiling its Rust body. A registered
    /// builtin replaces even a body the session could transpile.
    fn transpiled(&self, instance: Instance<'tcx>) -> bool {
        !self.builtins.calls.contains_key(&instance.def_id())
            && (instance.def_id().is_local() || wrapper::has_source(self.tcx, instance))
    }

    /// Whether `id` is a variant (or its constructor) of `std::io::ErrorKind`.
    fn io_error_kind(&self, id: DefId) -> bool {
        let variant = match self.tcx.def_kind(id) {
            DefKind::Ctor(..) => self.tcx.parent(id),
            DefKind::Variant => id,
            _ => return false,
        };
        self.builtins.types.get(&self.tcx.parent(variant)) == Some(&Adt::IoErrorKind)
    }

    fn pointer(&self, t: ty::Ty<'tcx>) -> Option<Adt> {
        match t.kind() {
            ty::Adt(def, _) => self
                .builtins
                .types
                .get(&def.did())
                .copied()
                .filter(|a| matches!(a, Adt::Box | Adt::Shared | Adt::PoolGuard)),
            _ => None,
        }
    }

    // Box, Arc and Rc are erased to their contents, so constructing, borrowing
    // through and sharing them are identities. Box::clone deep-copies, and
    // reference counts or pointer equality observe the allocation; those stay
    // unsupported rather than silently aliasing.
    fn pointer_identity(&self, instance: Instance<'tcx>) -> bool {
        let id = instance.def_id();
        let Some(owner) = self.tcx.impl_of_assoc(id) else {
            return false;
        };
        // Only the impl's self ADT is inspected, which normalization cannot change.
        let owner = self
            .tcx
            .type_of(owner)
            .instantiate_identity()
            .skip_normalization();
        let Some(kind) = self.pointer(owner) else {
            return false;
        };
        let name = self.tcx.item_name(id);
        matches!(
            name.as_str(),
            "new" | "from" | "deref" | "as_ref" | "borrow"
        ) || (kind == Adt::Shared && name == sym::clone)
    }

    fn byte_array(&self, ty: ty::Ty<'tcx>) -> bool {
        matches!(ty.kind(), ty::Array(elem, len)
            if *elem == self.tcx.types.u8 && len.try_to_target_usize(self.tcx) == Some(16))
    }

    // A single shared str field needs no runtime object. Methods still resolve
    // on the original Rust type before representation lowering.
    fn string_wrapper(&self, t: ty::Ty<'tcx>) -> bool {
        let ty::Adt(def, args) = t.kind() else {
            return false;
        };
        if !def.is_struct() || !def.did().is_local() || def.has_dtor(self.tcx) {
            return false;
        }
        let [field] = def.non_enum_variant().fields.raw.as_slice() else {
            return false;
        };
        let field_ty = self.tcx.try_instantiate_and_normalize_erasing_regions(
            args,
            TypingEnv::fully_monomorphized(),
            self.tcx.type_of(field.did),
        );
        matches!(field_ty.as_ref().map(|t| t.kind()),
            Ok(ty::Ref(_, inner, hir::Mutability::Not)) if inner.is_str())
    }

    fn binding(&self, pat: &hir::Pat<'_>) -> Result<String> {
        let PatKind::Binding(_, id, name, _) = pat.kind else {
            return Err(self.error(pat.span, "binding pattern"));
        };
        let mut names = self.names.borrow_mut();
        if let Some(name) = names.get(&id) {
            return Ok(name.clone());
        }
        let mut candidate = name.name.to_string();
        if candidate == "self" {
            candidate = "receiver".into();
        }
        while candidate.starts_with("__port_") || names.values().any(|n| *n == candidate) {
            candidate = format!("v_{candidate}");
        }
        names.insert(id, candidate.clone());
        Ok(candidate)
    }

    fn local(&self, e: &hir::Expr<'_>) -> Result<String> {
        if let E::Path(ref path) = e.kind
            && let Res::Local(id) = self.types.qpath_res(path, e.hir_id)
            && let hir::Node::Pat(pat) = self.tcx.hir_node(id)
        {
            return self.binding(pat);
        }
        Err(self.error(e.span, "non-local place"))
    }

    pub(crate) fn builtin(&self, e: &hir::Expr<'_>) -> Option<Builtin> {
        let id = match e.kind {
            E::Path(ref path) => self.types.qpath_res(path, e.hir_id).opt_def_id(),
            E::MethodCall(..) => self.types.type_dependent_def_id(e.hir_id),
            _ => None,
        }?;
        self.builtins.calls.get(&id).copied()
    }

    fn scalar_helper(&self, op: Neon, args: Vec<Expr>, span: Span) -> Result<Kind> {
        let helper = neon::helper(op)
            .ok_or_else(|| self.error(span, &format!("NEON intrinsic `{}`", op.name())))?;
        let name = helper.name.clone();
        self.instances
            .borrow_mut()
            .helpers
            .entry(name.clone())
            .or_insert(helper);
        Ok(Kind::Call(name, args))
    }

    fn neon_call(
        &self,
        op: Neon,
        instance: Instance<'tcx>,
        args: &[hir::Expr<'_>],
        span: Span,
    ) -> Result<Kind> {
        match (op, args) {
            (Neon::Load, [ptr]) => {
                // Only erase a pointer when its origin proves the entire load is in bounds.
                if let E::MethodCall(_, array, [], _) = ptr.kind
                    && self.builtin(ptr) == Some(Builtin::SlicePtr)
                    && self.byte_array(
                        self.specialize(self.types.expr_ty(array), span)?
                            .peel_refs(),
                    )
                {
                    return Ok(Kind::Load16(Box::new(self.expr(array)?)));
                }
                Err(self.error(span, "NEON load (expected [u8; 16].as_ptr())"))
            }
            (Neon::Lane, [vector]) => {
                let index = instance
                    .args
                    .consts()
                    .next()
                    .and_then(|c| c.try_to_value())
                    .and_then(|v| v.try_to_bits(self.tcx, TypingEnv::fully_monomorphized()))
                    .filter(|i| *i < 16)
                    .ok_or_else(|| self.error(span, "NEON lane index"))?;
                Ok(Kind::Index(
                    Box::new(self.expr(vector)?),
                    Box::new(Expr {
                        ty: Type::Int,
                        kind: Kind::Integer(index),
                    }),
                ))
            }
            _ => {
                let args = args
                    .iter()
                    .map(|arg| self.expr(arg))
                    .collect::<Result<Vec<_>>>()?;
                self.scalar_helper(op, args, span)
            }
        }
    }

    fn expr(&self, e: &hir::Expr<'_>) -> Result<Expr> {
        if self.types.expr_ty(e).is_never()
            && let Some(message) = self.panic_message(e)
        {
            // A diverging expression takes the type its context expects.
            let target = self
                .types
                .expr_adjustments(e)
                .iter()
                .find(|a| matches!(a.kind, Adjust::NeverToAny))
                .map(|a| a.target);
            let ty = match target {
                Some(t) => self.ty(t, e.span)?,
                None => Type::Unit,
            };
            let kind = match self.formatted_panic(e)? {
                Some(message) if !matches!(message.kind, Kind::String(_)) => {
                    Kind::PanicWith(Box::new(message))
                }
                Some(Expr {
                    kind: Kind::String(message),
                    ..
                }) => Kind::Panic(message),
                _ => Kind::Panic(message),
            };
            return Ok(Expr { ty, kind });
        }
        let mut lowered = match e.peel_drop_temps().kind {
            E::Call(_, args) | E::MethodCall(_, _, args, _) => self.call_with_slots(e, args)?,
            _ => None,
        }
        .map_or_else(|| self.expr_unadjusted(e), Ok)?;
        let mut source = self.types.expr_ty(e);
        let adjustments = self.types.expr_adjustments(e);
        for (i, adjustment) in adjustments.iter().enumerate() {
            if let Adjust::Deref(DerefAdjustKind::Builtin) = adjustment.kind
                && self.slot(source, e.span)?.is_some()
            {
                // A reborrow of a slot passes the slot; any other read
                // through it is its contents.
                let reborrow = matches!(
                    adjustments.get(i + 1).map(|a| &a.kind),
                    Some(Adjust::Borrow(AutoBorrow::Ref(AutoBorrowMutability::Mut { .. })))
                );
                if !reborrow {
                    lowered = Expr {
                        ty: self.ty(adjustment.target, e.span)?,
                        kind: Kind::Field(Box::new(lowered), "value".into()),
                    };
                }
            } else if let Adjust::Deref(DerefAdjustKind::Overloaded(_)) = adjustment.kind
                && self.lazy(self.specialize(source, e.span)?)
            {
                lowered = Expr {
                    ty: self.ty(adjustment.target, e.span)?,
                    kind: Kind::Invoke(Box::new(lowered), Vec::new()),
                };
            } else if let Adjust::Deref(DerefAdjustKind::Overloaded(overloaded)) = adjustment.kind {
                if self.is_guard(self.specialize(source, e.span)?) {
                    lowered = self.guard_value(lowered, adjustment.target, e.span)?;
                } else if let Some(instance) =
                    self.user_deref(source, overloaded.mutbl == hir::Mutability::Mut, e.span)?
                {
                    lowered = Expr {
                        ty: self.ty(adjustment.target, e.span)?,
                        kind: self.call(instance, vec![lowered])?,
                    };
                }
            }
            source = adjustment.target;
        }
        Ok(lowered)
    }

    fn expr_unadjusted(&self, e: &hir::Expr<'_>) -> Result<Expr> {
        self.record_coercions(e)?;
        let outer = e.hir_id;
        let e = e.peel_drop_temps();
        if e.hir_id != outer {
            self.record_coercions(e)?;
        }
        if let Some((id, binding, ty)) = &self.entry_handler
            && e.hir_id == *id
        {
            return Ok(Expr {
                ty: Type::ExitCode,
                kind: Kind::Call(
                    "__port_handle_error".into(),
                    vec![Expr {
                        ty: ty.clone(),
                        kind: Kind::Local(binding.clone()),
                    }],
                ),
            });
        }
        let ty = self.ty(self.types.expr_ty(e), e.span)?;
        let child = |x| self.expr(x).map(Box::new);
        let kind = match e.kind {
            E::Closure(closure) => {
                let Type::Function(_, output) = &ty else {
                    return Err(self.error(e.span, "non-function closure"));
                };
                let body = self.tcx.hir_body(closure.body);
                let Type::Function(inputs, _) = &ty else {
                    unreachable!("checked above")
                };
                let mut params = Vec::new();
                // Destructuring parameters bind from a whole-value parameter.
                let mut statements = Vec::new();
                for (param, input) in body.params.iter().zip(inputs) {
                    let mut pat = param.pat;
                    while let PatKind::Ref(inner, ..) = pat.kind {
                        pat = inner;
                    }
                    if let PatKind::Binding(..) = pat.kind {
                        params.push(self.binding(pat)?);
                        continue;
                    }
                    let name = format!("__port_param_{}", param.hir_id.local_id.as_u32());
                    let mut guards = Vec::new();
                    let pattern = self.pattern(pat, false, &mut guards)?;
                    if !guards.is_empty() {
                        return Err(self.error(pat.span, "refutable closure parameter"));
                    }
                    statements.push(Stmt::Destructure(pattern, local(&name, input.clone())));
                    params.push(name);
                }
                let returns = **output != Type::Unit;
                statements.extend(if matches!(body.value.kind, E::Block(..)) {
                    self.block(body.value, returns)?
                } else if returns {
                    vec![Stmt::Return(self.expr(body.value)?)]
                } else {
                    vec![self.statement(body.value)?]
                });
                Kind::Lambda(params, statements)
            }
            E::Block(block, None) if let Some(tail) = block.expr => {
                self.value_block(block.stmts, tail)?
            }
            E::Tup(items) if !items.is_empty() => Kind::Tuple(
                items
                    .iter()
                    .map(|item| self.expr(item))
                    .collect::<Result<_>>()?,
            ),
            E::Array(items) if matches!(ty, Type::Bytes16 | Type::Bytes | Type::Array(_)) => {
                Kind::Array(
                    items
                        .iter()
                        .map(|item| self.expr(item))
                        .collect::<Result<_>>()?,
                )
            }
            E::Repeat(value, _) if ty == Type::Bytes16 => {
                self.scalar_helper(Neon::Splat, vec![self.expr(value)?], e.span)?
            }
            // `[value; N]` of values BAML copies on assignment, so each
            // element is an independent copy.
            E::Repeat(value, _)
                if let ty::Array(_, len) = self.specialize(self.types.expr_ty(e), e.span)?.kind()
                    && let Some(len) = len.try_to_target_usize(self.tcx)
                    && matches!(ty, Type::Bytes | Type::IntVec | Type::Array(_)) =>
            {
                let value = self.expr(value)?;
                if !slot_content(&value.ty) {
                    return Err(self.error(e.span, "repeated non-copied value"));
                }
                Kind::Call(
                    "baml.Array.filled".into(),
                    vec![
                        Expr {
                            ty: Type::Int,
                            kind: Kind::Integer(len.into()),
                        },
                        value,
                    ],
                )
            }
            // A shared borrow cannot mutate, and BAML values are either
            // immutable scalars or shared references, so borrowing is identity.
            E::AddrOf(_, hir::Mutability::Not, inner) => return self.expr(inner),
            _ if let Some(name) = self.slot_args.borrow().get(&e.hir_id) => {
                Kind::Local(name.clone())
            }
            E::AddrOf(_, hir::Mutability::Mut, place) if self.slot_reborrow(place)? => {
                let E::Unary(_, slot) = place.kind else {
                    unreachable!("checked by `slot_reborrow`")
                };
                return self.expr(slot);
            }
            E::Unary(hir::UnOp::Deref, inner)
                if self.slot(self.types.expr_ty(inner), inner.span)?.is_some() =>
            {
                Kind::Field(child(inner)?, "value".into())
            }
            E::AddrOf(_, hir::Mutability::Mut, inner)
                if by_reference(&self.ty(self.types.expr_ty(inner), inner.span)?) =>
            {
                return self.expr(inner);
            }
            E::AddrOf(_, hir::Mutability::Mut, inner)
                if matches!(
                    ty,
                    Type::Bytes | Type::IntVec | Type::Array(_) | Type::Named(_)
                ) && matches!(inner.kind, E::Path(_)) =>
            {
                return self.expr(inner);
            }
            // An owned `Vec` place is the BAML array every borrow shares.
            E::AddrOf(_, hir::Mutability::Mut, inner)
                if matches!(ty, Type::Bytes | Type::IntVec | Type::Array(_))
                    && self.pure_place(inner)
                    && matches!(
                        self.specialize(self.types.expr_ty(inner), inner.span)?.kind(),
                        ty::Adt(def, _) if self.builtins.types.get(&def.did()) == Some(&Adt::Vec)
                    ) =>
            {
                return self.expr(inner);
            }
            E::Unary(hir::UnOp::Deref, inner)
                if ty == Type::Byte || self.is_byte_cow(self.types.expr_ty(e)) =>
            {
                return self.expr(inner);
            }
            E::Unary(hir::UnOp::Deref, inner)
                if self.is_guard(self.specialize(self.types.expr_ty(inner), inner.span)?) =>
            {
                return self.guard_value(self.expr(inner)?, self.types.expr_ty(e), e.span);
            }
            E::Unary(hir::UnOp::Deref, inner)
                if self.lazy(self.specialize(self.types.expr_ty(inner), inner.span)?) =>
            {
                Kind::Invoke(child(inner)?, Vec::new())
            }
            // `*x` through a user `Deref` impl calls it.
            E::Unary(hir::UnOp::Deref, inner)
                if let Some(method) = self.types.type_dependent_def_id(e.hir_id)
                    && let Some(instance) = self.user_deref(
                        self.types.expr_ty(inner),
                        self.tcx.item_name(method).as_str() == "deref_mut",
                        e.span,
                    )? =>
            {
                self.call(instance, vec![self.expr(inner)?])?
            }
            // `Vec<T>` and `String` lower like the slices they deref to.
            E::Unary(hir::UnOp::Deref, inner)
                if let ty::Adt(def, _) =
                    self.specialize(self.types.expr_ty(inner), inner.span)?.kind()
                    && matches!(
                        self.builtins.types.get(&def.did()),
                        Some(Adt::Vec | Adt::String)
                    ) =>
            {
                return self.expr(inner);
            }
            // Reading through a shared reference or an erased pointer is the
            // referent itself. Writes through `&mut` stay with place lowering.
            E::Unary(hir::UnOp::Deref, inner)
                if {
                    let t = self.specialize(self.types.expr_ty(inner), inner.span)?;
                    matches!(t.kind(), ty::Ref(_, _, hir::Mutability::Not))
                        || self.pointer(t.peel_refs()).is_some()
                } =>
            {
                return self.expr(inner);
            }
            E::Unary(hir::UnOp::Not, inner) if ty == Type::Bool => Kind::Not(child(inner)?),
            // BAML has no unary minus. Scaling keeps the sign of float zero.
            E::Unary(hir::UnOp::Neg, inner) if matches!(ty, Type::Int | Type::Float) => {
                let (op, unit) = if ty == Type::Int {
                    ("-", Kind::Integer(0))
                } else {
                    ("*", Kind::Float(-1.0))
                };
                Kind::Binary(
                    op,
                    Box::new(Expr {
                        ty: ty.clone(),
                        kind: unit,
                    }),
                    child(inner)?,
                )
            }
            E::If(cond, yes, Some(no)) if let E::Let(binding) = cond.peel_drop_temps().kind => {
                let mut guards = Vec::new();
                let pattern = self.pattern(binding.pat, false, &mut guards)?;
                Kind::Match(
                    child(binding.init)?,
                    vec![
                        ir::MatchArm {
                            pattern,
                            guard: guards.into_iter().reduce(|a, b| Expr {
                                ty: Type::Bool,
                                kind: Kind::Binary("&&", Box::new(a), Box::new(b)),
                            }),
                            body: self.branch(yes)?,
                        },
                        ir::MatchArm {
                            pattern: ir::Pattern::Wildcard,
                            guard: None,
                            body: self.branch(no)?,
                        },
                    ],
                )
            }
            // A diverging branch, such as an early `return`, needs statements.
            E::If(cond, yes, Some(no))
                if self.types.expr_ty(yes).is_never() || self.types.expr_ty(no).is_never() =>
            {
                Kind::Match(
                    child(cond)?,
                    vec![
                        ir::MatchArm {
                            pattern: ir::Pattern::Literal(boolean_value(true)),
                            guard: None,
                            body: self.branch(yes)?,
                        },
                        ir::MatchArm {
                            pattern: ir::Pattern::Wildcard,
                            guard: None,
                            body: self.branch(no)?,
                        },
                    ],
                )
            }
            E::If(cond, yes, Some(no)) => Kind::Select(child(cond)?, child(yes)?, child(no)?),
            E::Match(input, arms, hir::MatchSource::Normal) => self.match_value(input, arms)?,
            E::Match(branch, [residual, _], hir::MatchSource::TryDesugar(_))
                if let E::Ret(Some(returned)) = residual.body.kind =>
            {
                self.try_value(branch, returned)?
            }
            E::Struct(path, fields, hir::StructTailExpr::None) if matches!(ty, Type::Named(_)) => {
                let class = self.class(
                    self.types.expr_ty(e),
                    self.types.qpath_res(path, e.hir_id),
                    e.span,
                )?;
                // `()` fields are not stored; their initializers still run.
                let mut effects = Vec::new();
                let mut values = Vec::new();
                for field in fields {
                    let value = self.expr(field.expr)?;
                    if value.ty == Type::Unit {
                        if !matches!(value.kind, Kind::Null) {
                            effects.push(Stmt::Eval(value));
                        }
                    } else {
                        values.push((field.ident.to_string(), value));
                    }
                }
                let construct = Kind::Construct(class, values);
                if effects.is_empty() {
                    construct
                } else {
                    Kind::Block(
                        effects,
                        Box::new(Expr {
                            ty: ty.clone(),
                            kind: construct,
                        }),
                    )
                }
            }
            E::Path(ref p) if matches!(self.types.qpath_res(p, e.hir_id), Res::Local(_)) => {
                let n = self.local(e)?;
                if self.suffixes.borrow().contains(&n) {
                    // Only indexing can write through the view. Other consumers
                    // receive a snapshot and must borrow it immutably.
                    let indexed = matches!(self.tcx.parent_hir_node(e.hir_id),
                        hir::Node::Expr(parent) if matches!(parent.kind,E::Index(base,_,_) if base.hir_id == e.hir_id));
                    if !indexed
                        && !matches!(
                            self.types.expr_ty_adjusted(e).kind(),
                            ty::Ref(_, _, hir::Mutability::Not)
                        )
                    {
                        return Err(self.error(e.span, "escaping mutable slice view"));
                    }
                    Kind::ByteSuffix(n)
                } else {
                    Kind::Local(n)
                }
            }
            E::Path(ref p) => {
                let id = self
                    .types
                    .qpath_res(p, e.hir_id)
                    .opt_def_id()
                    .ok_or_else(|| self.error(e.span, "unresolved path"))?;
                if let Some(kind) = self.integer_const(id, e)? {
                    return Ok(Expr { ty, kind });
                }
                match self.builtins.constants.get(&id) {
                    None if id.is_local()
                        && matches!(self.tcx.def_kind(id), DefKind::Const { .. })
                        && let E::Lit(lit) =
                            self.tcx.hir_body_owned_by(id.expect_local()).value.kind
                        && let LitKind::Str(text, _) = lit.node =>
                    {
                        Kind::String(text.to_string())
                    }
                    None if matches!(
                        self.tcx.def_kind(id),
                        DefKind::Const { .. } | DefKind::AssocConst { .. }
                    ) && !self.tcx.generics_of(id).requires_monomorphization(self.tcx)
                        && self.transpiled(Instance::mono(self.tcx, id)) =>
                    {
                        self.call(Instance::mono(self.tcx, id), vec![])?
                    }
                    None if self.static_as_function(id) => {
                        self.call(Instance::mono(self.tcx, id), vec![])?
                    }
                    Some(Constant::CharMax) => Kind::CharMax,
                    Some(Constant::Success) => Kind::Integer(0),
                    Some(Constant::Failure) => Kind::Integer(1),
                    None if self.variant(id) == Some(LangItem::OptionNone) => Kind::Null,
                    None if self.io_error_kind(id) => {
                        Kind::String(self.tcx.item_name(id).to_string())
                    }
                    None if matches!(
                        self.tcx.def_kind(id),
                        DefKind::Ctor(..) | DefKind::Variant
                    ) =>
                    {
                        Kind::Construct(
                            self.class(
                                self.types.expr_ty(e),
                                self.types.qpath_res(p, e.hir_id),
                                e.span,
                            )?,
                            vec![],
                        )
                    }
                    None => return Err(self.error(e.span, &self.tcx.def_path_str(id))),
                }
            }
            E::Lit(lit) => match lit.node {
                // `u64` values past `i64::MAX` share the bits of negative ints.
                LitKind::Int(n, _) if n.get() > i64::MAX as u128 && n.get() <= u64::MAX as u128 => {
                    int_literal(n.get() as u64 as i64)
                }
                LitKind::Int(n, _) => Kind::Integer(n.get()),
                LitKind::Byte(n) => Kind::Integer(n.into()),
                LitKind::ByteStr(bytes, _) if matches!(ty, Type::Bytes16 | Type::Bytes) => {
                    Kind::Array(
                        bytes
                            .as_byte_str()
                            .iter()
                            .map(|&b| Expr {
                                ty: Type::Byte,
                                kind: Kind::Integer(b.into()),
                            })
                            .collect(),
                    )
                }
                LitKind::Bool(b) => Kind::Bool(b),
                LitKind::Char(c) => Kind::String(c.to_string()),
                LitKind::Str(value, _) => Kind::String(value.to_string()),
                LitKind::Float(value, _) => {
                    let value = value
                        .as_str()
                        .replace('_', "")
                        .parse::<f64>()
                        .map_err(|_| self.error(e.span, "float literal"))?;
                    if !value.is_finite() {
                        return Err(self.error(e.span, "non-finite float"));
                    }
                    Kind::Float(value)
                }
                _ => return Err(self.error(e.span, "literal")),
            },
            E::Cast(value, _)
                if let Some(from) =
                    int_layout(self.specialize(self.types.expr_ty(value), e.span)?)
                    && let Some(to) =
                        int_layout(self.specialize(self.types.expr_ty(e), e.span)?) =>
            {
                return Ok(Expr {
                    kind: int_cast(self.expr(value)?, from, to),
                    ty,
                });
            }
            E::Cast(value, _)
                if self.types.expr_ty(value).is_char()
                    && let Some(to) =
                        int_layout(self.specialize(self.types.expr_ty(e), e.span)?) =>
            {
                let points = Expr {
                    ty: Type::IntVec,
                    kind: Kind::Method(child(value)?, "to_code_points", vec![]),
                };
                let point = Expr {
                    ty: Type::Int,
                    kind: Kind::Index(
                        Box::new(points),
                        Box::new(Expr {
                            ty: Type::Int,
                            kind: Kind::Integer(0),
                        }),
                    ),
                };
                int_cast(point, (32, false), to)
            }
            E::Cast(value, _) if ty == Type::Int && self.types.expr_ty(value).is_bool() => {
                Kind::BoolToInt(child(value)?)
            }
            E::Cast(value, _)
                if ty == Type::Float
                    && self.ty(self.types.expr_ty(value), value.span)? == Type::Int =>
            {
                Kind::ToFloat(child(value)?)
            }
            E::Binary(op, a, b) => {
                if self.types.type_dependent_def_id(e.hir_id).is_some() {
                    if let Some(kind) = self.time_binary(op.node, a, b)? {
                        return Ok(Expr { ty, kind });
                    }
                    let lhs = self.specialize(self.types.expr_ty(a), a.span)?;
                    let rhs = self.specialize(self.types.expr_ty(b), b.span)?;
                    let byte_slice = |t: ty::Ty<'tcx>| matches!(t.peel_refs().kind(),ty::Slice(elem)|ty::Array(elem,_) if *elem==self.tcx.types.u8);
                    if matches!(op.node, hir::BinOpKind::Eq | hir::BinOpKind::Ne)
                        && byte_slice(lhs)
                        && byte_slice(rhs)
                    {
                        return Ok(Expr {
                            ty,
                            kind: Kind::Binary(op.node.as_str(), child(a)?, child(b)?),
                        });
                    }
                    if matches!(op.node, hir::BinOpKind::Eq | hir::BinOpKind::Ne)
                        && (self.is_byte_cow(lhs) || self.is_byte_cow(rhs))
                    {
                        let left = self.byte_value(a)?;
                        let right = self.byte_value(b)?;
                        if matches!(left.ty, Type::Bytes | Type::Bytes16)
                            && matches!(right.ty, Type::Bytes | Type::Bytes16)
                        {
                            return Ok(Expr {
                                ty,
                                kind: Kind::Binary(
                                    op.node.as_str(),
                                    Box::new(left),
                                    Box::new(right),
                                ),
                            });
                        }
                    }
                    // An option of a scalar lowers to a nullable scalar,
                    // which BAML compares by value.
                    let optional_scalar_eq = matches!(
                        op.node,
                        hir::BinOpKind::Eq | hir::BinOpKind::Ne
                    ) && matches!(lhs.kind(),ty::Adt(def, args) if Some(def.did()) == self.tcx.lang_items().option_type()
                    && {
                        let inner = args.type_at(0).peel_refs();
                        inner.is_numeric() || inner.is_char() || inner.is_bool()
                    });
                    // std forwards primitive operators on references to the
                    // by-value impl, so only the referents need to agree.
                    let (lhs, rhs) = (lhs.peel_refs(), rhs.peel_refs());
                    if lhs == rhs
                        && let Some(kind) = self.derived_comparison(op.node, a, b, lhs)?
                    {
                        return Ok(Expr { ty, kind });
                    }
                    // Standard equality between standard types that lower to
                    // structurally compared BAML values, such as `String == &str`.
                    if matches!(op.node, hir::BinOpKind::Eq | hir::BinOpKind::Ne)
                        && ![lhs, rhs].iter().any(|t| {
                            t.walk().any(|arg| {
                                arg.as_type().is_some_and(
                                    |t| matches!(t.kind(), ty::Adt(def, _) if def.did().is_local()),
                                )
                            })
                        })
                        && let (Ok(left), Ok(right)) = (self.ty(lhs, a.span), self.ty(rhs, b.span))
                        && left == right
                        && structural_eq(&left)
                    {
                        return Ok(Expr {
                            ty,
                            kind: Kind::Binary(op.node.as_str(), child(a)?, child(b)?),
                        });
                    }
                    if lhs != rhs
                        || !(lhs.is_numeric()
                            || self.is_nonzero(lhs)
                            || lhs.is_char()
                            || lhs.is_bool()
                            || optional_scalar_eq)
                    {
                        return Err(self.error(e.span, "overloaded operator"));
                    }
                }
                Kind::Binary(op.node.as_str(), child(a)?, child(b)?)
            }
            E::Field(base, _)
                if self.string_wrapper(
                    self.specialize(self.types.expr_ty_adjusted(base), base.span)?,
                ) =>
            {
                return self.expr(base);
            }
            E::Field(base, field) => {
                // Positional struct fields are declared as `item{N}`; tuples
                // keep BAML's own positional access.
                let adt = matches!(
                    self.specialize(self.types.expr_ty_adjusted(base), base.span)?
                        .peel_refs()
                        .kind(),
                    ty::Adt(..)
                );
                let name = if adt && field.as_str().starts_with(|c: char| c.is_ascii_digit()) {
                    format!("item{field}")
                } else {
                    field.to_string()
                };
                Kind::Field(child(base)?, name)
            }
            E::Index(base, index, _)
                if matches!(
                    ty,
                    Type::Bytes | Type::String | Type::Array(_) | Type::IntVec
                ) && !self.types.expr_ty(index).is_integral() =>
            {
                // A custom Index implementation can give the index type
                // arbitrary semantics. Follow it before lowering std ranges.
                if let Some(id) = self.types.type_dependent_def_id(e.hir_id) {
                    let instance = self.resolve(id, e)?;
                    if self.transpiled(instance) {
                        let kind =
                            self.call(instance, vec![self.expr(base)?, self.expr(index)?])?;
                        return Ok(Expr { ty, kind });
                    }
                }
                self.byte_slice(base, index)?
            }
            E::Index(base, index, _) => Kind::Index(child(base)?, child(index)?),
            E::Call(fun, args) if self.callable_value(self.types.expr_ty(fun), fun.span)? => {
                Kind::Invoke(
                    child(fun)?,
                    args.iter()
                        .map(|arg| self.expr(arg))
                        .collect::<Result<_>>()?,
                )
            }
            E::Call(fun, [boxed]) if self.builtin(fun) == Some(Builtin::VecLiteral) => {
                // The pinned vec! expansion moves its array into a fresh box.
                if let E::Call(write, [_, items]) = boxed.kind
                    && let E::Path(ref path) = write.kind
                    && let Some(id) = self.types.qpath_res(path, write.hir_id).opt_def_id()
                    && self
                        .tcx
                        .intrinsic(id)
                        .is_some_and(|intr| intr.name == sym::write_box_via_move)
                    && let E::Array(items) = items.kind
                {
                    Kind::Array(
                        items
                            .iter()
                            .map(|item| self.expr(item))
                            .collect::<Result<_>>()?,
                    )
                } else {
                    return Err(self.error(e.span, "vector allocation"));
                }
            }
            E::Call(fun, args) => {
                let E::Path(ref path) = fun.kind else {
                    return Err(self.error(fun.span, "indirect call"));
                };
                let Res::Def(kind, id) = self.types.qpath_res(path, fun.hir_id) else {
                    return Err(self.error(fun.span, "indirect call"));
                };
                if matches!(kind, DefKind::Ctor(..))
                    && let [arg] = args
                    && self.string_wrapper(self.specialize(self.types.expr_ty(e), e.span)?)
                {
                    return self.expr(arg);
                }
                if matches!(kind, DefKind::Ctor(..))
                    && let [arg] = args
                {
                    if self.variant(id) == Some(LangItem::OptionSome)
                        && let Some((class, payload)) = self.some_payload(&ty)
                    {
                        let fields = if payload == Type::Unit {
                            if !matches!(arg.kind, E::Tup([])) {
                                return Err(self.error(arg.span, "computed unit payload"));
                            }
                            vec![]
                        } else {
                            vec![("value".into(), self.expr(arg)?)]
                        };
                        return Ok(Expr {
                            ty,
                            kind: Kind::Construct(class, fields),
                        });
                    }
                    if self.variant(id) == Some(LangItem::OptionSome) {
                        return Ok(Expr {
                            ty,
                            kind: self.expr(arg)?.kind,
                        });
                    }
                }
                if matches!(kind, DefKind::Ctor(..)) && matches!(ty, Type::Named(_)) {
                    let class = self.class(self.types.expr_ty(e), Res::Def(kind, id), e.span)?;
                    let mut effects = Vec::new();
                    let mut fields = Vec::new();
                    for (i, arg) in args.iter().enumerate() {
                        if self.types.expr_ty(arg).is_unit() {
                            if !matches!(arg.kind, E::Tup([])) {
                                effects.push(self.statement(arg)?);
                            }
                            continue;
                        }
                        fields.push((format!("item{i}"), self.expr(arg)?));
                    }
                    let construct = Expr {
                        kind: Kind::Construct(class, fields),
                        ty: ty.clone(),
                    };
                    return Ok(if effects.is_empty() {
                        construct
                    } else {
                        Expr {
                            kind: Kind::Block(effects, Box::new(construct)),
                            ty,
                        }
                    });
                }
                if !matches!(kind, DefKind::Fn | DefKind::AssocFn) {
                    return Err(self.error(fun.span, "call target"));
                }
                let instance = self.resolve(id, fun)?;
                if let ty::InstanceKind::Virtual(method, _) = instance.def {
                    let values = args
                        .iter()
                        .map(|arg| self.expr(arg))
                        .collect::<Result<Vec<_>>>()?;
                    let kind = self.dyn_call(method, values, e.span)?;
                    return Ok(Expr { ty, kind });
                }
                if args.is_empty()
                    && self
                        .tcx
                        .trait_of_assoc(id)
                        .is_some_and(|t| self.tcx.is_diagnostic_item(sym::Default, t))
                    && !self.transpiled(instance)
                    && let Some(kind) = zero_value(&ty)
                {
                    return Ok(Expr { ty, kind });
                }
                // `Box`, `Arc` and `Rc` are erased, so their default is
                // their contents' default.
                if args.is_empty()
                    && self
                        .tcx
                        .trait_of_assoc(id)
                        .is_some_and(|t| self.tcx.is_diagnostic_item(sym::Default, t))
                    && let pointer = self.specialize(self.types.expr_ty(e), e.span)?
                    && matches!(self.pointer(pointer), Some(Adt::Box | Adt::Shared))
                    && let ty::Adt(_, pointer_args) = pointer.kind()
                    && let Ok(Some(inner)) = Instance::try_resolve(
                        self.tcx,
                        TypingEnv::fully_monomorphized(),
                        id,
                        self.tcx.mk_args(&[pointer_args.type_at(0).into()]),
                    )
                {
                    let kind = if self.transpiled(inner) {
                        self.call(inner, Vec::new())?
                    } else {
                        zero_value(&ty).ok_or_else(|| self.error(e.span, "pointer default"))?
                    };
                    return Ok(Expr { ty, kind });
                }
                if matches!(
                    self.builtin(fun),
                    Some(Builtin::BorrowBytes | Builtin::CopyBytes)
                ) {
                    return Ok(Expr {
                        kind: self.builtin_call(id, &args.iter().collect::<Vec<_>>(), &ty, e)?,
                        ty,
                    });
                }
                if self.builtin(fun) == Some(Builtin::Unescape)
                    && let [text] = args
                    && matches!(self.types.expr_ty(text).kind(),ty::Ref(_,inner,hir::Mutability::Not) if inner.is_str())
                    && ty == Type::Bytes
                {
                    return Ok(Expr {
                        ty,
                        kind: self.projected_call(
                            instance,
                            vec![self.expr(text)?],
                            Projection::Unescape,
                        )?,
                    });
                }
                if self.pointer_identity(instance)
                    && let [inner] = args
                {
                    let inner = self.expr(inner)?;
                    return Ok(Expr {
                        ty,
                        kind: inner.kind,
                    });
                }
                if self.transpiled(instance) {
                    self.call(
                        instance,
                        args.iter()
                            .map(|arg| self.expr(arg))
                            .collect::<Result<_>>()?,
                    )?
                } else {
                    if let Some(Builtin::Neon(op)) = self.builtin(fun) {
                        self.neon_call(op, instance, args, e.span)?
                    } else {
                        // Trait functions resolve to an impl item when one is registered.
                        let id = if self.builtins.calls.contains_key(&instance.def_id()) {
                            instance.def_id()
                        } else {
                            id
                        };
                        self.builtin_call(id, &args.iter().collect::<Vec<_>>(), &ty, e)?
                    }
                }
            }
            E::MethodCall(_, recv, args, _) => {
                let id = self
                    .types
                    .type_dependent_def_id(e.hir_id)
                    .ok_or_else(|| self.error(e.span, "method"))?;
                let instance = self.resolve(id, e)?;
                if let ty::InstanceKind::Virtual(method, _) = instance.def {
                    let mut values = vec![self.expr(recv)?];
                    values.extend(
                        args.iter()
                            .map(|x| self.expr(x))
                            .collect::<Result<Vec<_>>>()?,
                    );
                    let kind = self.dyn_call(method, values, e.span)?;
                    return Ok(Expr { ty, kind });
                }
                // EscapeBytes borrows its input. Keep it in Rust through Display.
                if self.builtin(e) == Some(Builtin::ToString)
                    && self.builtin(recv) == Some(Builtin::Escape)
                    && let E::MethodCall(_, bytes, [], _) = recv.kind
                    && let Some(method) = self.types.type_dependent_def_id(recv.hir_id)
                    && self.ty(self.types.expr_ty(bytes), bytes.span)? == Type::Bytes
                {
                    let kind = self.projected_call(
                        self.resolve(method, recv)?,
                        vec![self.expr(bytes)?],
                        Projection::EscapeDisplay,
                    )?;
                    return Ok(Expr { ty, kind });
                }
                // Keep a dependency-owned iterator and its count together on
                // the Rust side. The iterator itself never crosses the ABI.
                if self.builtin(e) == Some(Builtin::Count)
                    && let E::Call(factory, inputs) = recv.kind
                    && let E::Path(ref path) = factory.kind
                    && let Res::Def(DefKind::Fn, factory_id) =
                        self.types.qpath_res(path, factory.hir_id)
                    && !factory_id.is_local()
                    && wrapper::has_crate(self.tcx, factory_id)
                    && self.types.expr_ty(recv) == self.types.expr_ty_adjusted(recv)
                    && !self
                        .tcx
                        .generics_of(factory_id)
                        .requires_monomorphization(self.tcx)
                {
                    let kind = self.projected_call(
                        self.resolve(factory_id, factory)?,
                        inputs
                            .iter()
                            .map(|arg| self.expr(arg))
                            .collect::<Result<_>>()?,
                        Projection::Count,
                    )?;
                    return Ok(Expr { ty, kind });
                }
                if self.pointer_identity(instance) && args.is_empty() {
                    let inner = self.expr(recv)?;
                    return Ok(Expr {
                        ty,
                        kind: inner.kind,
                    });
                }
                if self.transpiled(instance) {
                    let receiver = if matches!(self.types.expr_ty_adjusted(recv).peel_refs().kind(),ty::Slice(t) if *t == self.tcx.types.u8)
                    {
                        self.byte_value(recv)?
                    } else {
                        self.expr(recv)?
                    };
                    let mut values = vec![receiver];
                    values.extend(
                        args.iter()
                            .map(|x| self.expr(x))
                            .collect::<Result<Vec<_>>>()?,
                    );
                    self.call(instance, values)?
                } else {
                    // Trait methods resolve to an impl item when one is registered.
                    let id = if self.builtins.calls.contains_key(&instance.def_id()) {
                        instance.def_id()
                    } else {
                        id
                    };
                    self.builtin_call(
                        id,
                        &std::iter::once(recv).chain(args).collect::<Vec<_>>(),
                        &ty,
                        e,
                    )?
                }
            }
            E::ConstBlock(..)
            | E::Array(..)
            | E::Use(..)
            | E::Tup(..)
            | E::Unary(..)
            | E::Cast(..)
            | E::Type(..)
            | E::DropTemps(..)
            | E::Let(..)
            | E::If(..)
            | E::Loop(..)
            | E::Match(..)
            | E::Block(..)
            | E::Assign(..)
            | E::AssignOp(..)
            | E::AddrOf(..)
            | E::Break(..)
            | E::Continue(..)
            | E::Ret(..)
            | E::Become(..)
            | E::InlineAsm(..)
            | E::OffsetOf(..)
            | E::Struct(..)
            | E::Repeat(..)
            | E::Yield(..)
            | E::UnsafeBinderCast(..)
            | E::Err(..) => return Err(self.error(e.span, "expression")),
        };
        Ok(Expr { ty, kind })
    }

    // A BAML assignment shares a Rust class. Rust Copy bindings instead have
    // distinct storage, observable when native code borrows both locals.
    /// `place = value`. BAML tuples are immutable, so assigning a tuple field
    /// rebuilds the tuple around the new value.
    fn assign(&self, place: &hir::Expr<'_>, value: Expr) -> Result<Stmt> {
        if let E::Field(base, field) = place.kind
            && let Ok(position) = field.as_str().parse::<usize>()
            && let ty::Tuple(_) = self.types.expr_ty_adjusted(base).kind()
        {
            if !self.pure_place(base) {
                return Err(self.error(base.span, "tuple field assignment of an impure place"));
            }
            let tuple = self.expr(base)?;
            let Type::Tuple(types) = tuple.ty.clone() else {
                return Err(self.error(base.span, "tuple field assignment"));
            };
            let mut value = Some(value);
            let items = types
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    if i == position {
                        Ok(value.take().expect("one position"))
                    } else {
                        Ok(Expr {
                            ty: t.clone(),
                            kind: Kind::Field(Box::new(self.expr(base)?), i.to_string()),
                        })
                    }
                })
                .collect::<Result<Vec<_>>>()?;
            return self.assign(
                base,
                Expr {
                    ty: tuple.ty,
                    kind: Kind::Tuple(items),
                },
            );
        }
        Ok(Stmt::Assign(self.expr(place)?, value))
    }

    fn assigned_value(&self, value: &hir::Expr<'_>) -> Result<Expr> {
        let expr = self.expr(value)?;
        let ty = self.specialize(self.types.expr_ty(value), value.span)?;
        let handle = self.instances.borrow().opaque.get(&ty).cloned();
        if let Some(handle) = handle
            && self
                .tcx
                .type_is_copy_modulo_regions(TypingEnv::fully_monomorphized(), ty)
            && !matches!(expr.kind, Kind::Call(..))
        {
            self.instances
                .borrow_mut()
                .copied_handles
                .insert(handle.clone());
            return Ok(Expr {
                ty: expr.ty.clone(),
                kind: Kind::Call(format!("__port_copy_{handle}"), vec![expr]),
            });
        }
        Ok(expr)
    }

    fn let_stmt(&self, pat: &hir::Pat<'_>, init: &hir::Expr<'_>) -> Result<Stmt> {
        let name = self.binding(pat)?;
        if self.ty(self.types.expr_ty(init), init.span)? == Type::IntVec {
            match init.kind {
                E::Call(fun, [value, len]) if self.builtin(fun) == Some(Builtin::FromElem) => {
                    return Ok(Stmt::Repeat(name, self.expr(value)?, self.expr(len)?));
                }
                E::MethodCall(_, recv, [], _) if self.builtin(init) == Some(Builtin::Collect) => {
                    if let E::Struct(path, [start, end], _) = recv.kind
                        && let Res::Def(_, id) = self.types.qpath_res(path, recv.hir_id)
                        && self.tcx.is_lang_item(id, LangItem::Range)
                        && start.ident.name == sym::start
                        && end.ident.name == sym::end
                    {
                        return Ok(Stmt::Range(
                            name,
                            self.expr(start.expr)?,
                            self.expr(end.expr)?,
                        ));
                    }
                    // Other sources lower as a general `collect`.
                }
                _ => {}
            }
        }
        let mut value = self.assigned_value(init)?;
        // A coercion at the binding (such as to a trait object) widens the
        // variable beyond its initializer.
        let declared = self.types.node_type(pat.hir_id);
        if declared != self.types.expr_ty(init)
            && declared
                .walk()
                .any(|arg| arg.as_type().is_some_and(|t| t.is_trait()))
        {
            value.ty = self.ty(declared, pat.span)?;
        }
        Ok(Stmt::Let(name, value))
    }

    /// Lowers `stmts` followed by `rest`. A `let ... else` nests everything
    /// after it in the arm its pattern matches.
    fn statements_then(
        &self,
        stmts: &[hir::Stmt<'_>],
        rest: &mut dyn FnMut() -> Result<Vec<Stmt>>,
    ) -> Result<Vec<Stmt>> {
        let (before, split) = split_let_else(stmts);
        let mut out = self.plain_statements(before)?;
        match split {
            Some((local, after)) => {
                let matched = ArmBody::Statements(self.statements_then(after, rest)?);
                out.push(Stmt::Eval(Expr {
                    ty: Type::Unit,
                    kind: self.let_else(local, matched)?,
                }));
            }
            None => out.extend(rest()?),
        }
        Ok(out)
    }

    /// A block's value: its statements, then its tail as the result.
    fn value_block(&self, stmts: &[hir::Stmt<'_>], tail: &hir::Expr<'_>) -> Result<Kind> {
        let (before, split) = split_let_else(stmts);
        let prefix = self.plain_statements(before)?;
        let value = match split {
            Some((local, after)) => Expr {
                ty: self.ty(self.types.expr_ty(tail), tail.span)?,
                kind: self.let_else(
                    local,
                    ArmBody::Value(Expr {
                        ty: self.ty(self.types.expr_ty(tail), tail.span)?,
                        kind: self.value_block(after, tail)?,
                    }),
                )?,
            },
            None if prefix.is_empty() => return Ok(self.expr(tail)?.kind),
            None => self.expr(tail)?,
        };
        Ok(if prefix.is_empty() {
            value.kind
        } else {
            Kind::Block(prefix, Box::new(value))
        })
    }

    /// A branch of a value-producing `if`: its value, or statements when it
    /// diverges.
    fn branch(&self, body: &hir::Expr<'_>) -> Result<ArmBody> {
        if !self.types.expr_ty(body).is_never() {
            return Ok(ArmBody::Value(self.expr(body)?));
        }
        Ok(ArmBody::Statements(if matches!(body.kind, E::Block(..)) {
            self.block(body, false)?
        } else {
            vec![self.statement(body)?]
        }))
    }

    fn plain_statements(&self, stmts: &[hir::Stmt<'_>]) -> Result<Vec<Stmt>> {
        let mut out = Vec::new();
        for stmt in stmts {
            out.push(match stmt.kind {
                StmtKind::Let(local) if local.els.is_none() => {
                    let init = local
                        .init
                        .ok_or_else(|| self.error(stmt.span, "uninitialized binding"))?;
                    if let Some(stmts) = self.element_slot_let(local.pat, init)? {
                        out.extend(stmts);
                        continue;
                    }
                    if matches!(local.pat.kind, PatKind::Tuple(..)) {
                        let mut guards = Vec::new();
                        let pattern = self.pattern(local.pat, false, &mut guards)?;
                        if !guards.is_empty() {
                            return Err(self.error(stmt.span, "refutable let pattern"));
                        }
                        Stmt::Destructure(pattern, self.expr(init)?)
                    } else {
                        self.let_stmt(local.pat, init)?
                    }
                }
                StmtKind::Expr(e) | StmtKind::Semi(e) => self.statement(e)?,
                // Imports and nested items have no runtime effect. Calls to
                // nested functions are discovered via their resolved DefId,
                // and nested types are declared where they are used.
                StmtKind::Item(id)
                    if matches!(
                        self.tcx.hir_item(id).kind,
                        hir::ItemKind::Use(..)
                            | hir::ItemKind::Fn { .. }
                            | hir::ItemKind::Const(..)
                            | hir::ItemKind::Static(..)
                            | hir::ItemKind::Enum(..)
                            | hir::ItemKind::Struct(..)
                            | hir::ItemKind::TyAlias(..)
                            | hir::ItemKind::Impl(..)
                            | hir::ItemKind::Trait { .. }
                            | hir::ItemKind::Macro(..)
                    ) =>
                {
                    continue;
                }
                StmtKind::Let(..) | StmtKind::Item(..) => {
                    return Err(self.error(stmt.span, "statement"));
                }
            });
        }
        Ok(out)
    }

    fn block(&self, expr: &hir::Expr<'_>, returns: bool) -> Result<Vec<Stmt>> {
        let E::Block(block, None) = expr.kind else {
            return Err(self.error(expr.span, "block"));
        };
        self.block_statements(block, returns)
    }

    fn block_statements(&self, block: &hir::Block<'_>, returns: bool) -> Result<Vec<Stmt>> {
        self.statements_then(block.stmts, &mut || {
            Ok(match block.expr {
                Some(tail) if returns && !self.types.expr_ty(tail).is_never() => {
                    vec![Stmt::Return(self.expr(tail)?)]
                }
                Some(tail) => vec![self.statement(tail)?],
                None => Vec::new(),
            })
        })
    }

    // Assertion macros can expand to `if condition { panic!(...) }`. Only
    // discard the formatting machinery when the entire branch is a panic.
    fn only_panics(&self, mut e: &hir::Expr<'_>) -> bool {
        while let E::Block(block, None) = e.kind {
            e = match (block.stmts, block.expr) {
                ([], Some(tail)) => tail,
                ([stmt], None) => match stmt.kind {
                    StmtKind::Expr(x) | StmtKind::Semi(x) => x,
                    StmtKind::Let(..) | StmtKind::Item(..) => return false,
                },
                _ => return false,
            };
        }
        matches!(e.kind, E::Call(fun, _) if matches!(fun.kind, E::Path(ref path)
            if matches!(self.types.qpath_res(path, fun.hir_id), Res::Def(_, id)
                if matches!(self.tcx.lang_items().from_def_id(id), Some(LangItem::PanicFmt | LangItem::Panic)))))
    }

    fn statement(&self, expr: &hir::Expr<'_>) -> Result<Stmt> {
        let e = expr.peel_drop_temps();
        // Recover the operands from the standard assert_eq! expansion before
        // lowering its synthetic borrows, pattern bindings and panic machinery.
        if let Some(id) = e.span.ctxt().outer_expn_data().macro_def_id
            && self.tcx.is_diagnostic_item(sym::assert_eq_macro, id)
            && let E::Block(block, _) = e.kind
            && let Some(tail) = block.expr
            && let E::Match(pair, _, _) = tail.kind
            && let E::Tup([left, right]) = pair.kind
            && let E::AddrOf(_, _, left) = left.kind
            && let E::AddrOf(_, _, right) = right.kind
        {
            return Ok(Stmt::AssertEqual(
                self.byte_value(left)?,
                self.byte_value(right)?,
            ));
        }
        if self.types.expr_ty(e).is_never() && self.panic_message(e).is_some() {
            return Ok(Stmt::Eval(self.expr(e)?));
        }
        match e.kind {
            E::Assign(place, value, _)
                if let Ok(n) = self.local(place)
                    && self.suffixes.borrow().contains(&n) =>
            {
                if let E::AddrOf(_, hir::Mutability::Mut, sub) = value.kind
                    && let E::Index(base, index, _) = sub.kind
                    && self.local(base)? == n
                    && let Kind::Slice(_, Some(start), None) = self.byte_slice(base, index)?
                {
                    return Ok(Stmt::Advance(n, *start));
                }
                Err(self.error(
                    value.span,
                    "mutable slice reassignment other than a suffix reborrow",
                ))
            }
            E::Assign(place, value, _) => {
                let assign = self.assign(place, self.assigned_value(value)?)?;
                let through = !matches!(place.kind, E::Path(_));
                Ok(match self.element_write_back(place)?.filter(|_| through) {
                    Some(write_back) => Stmt::Block(vec![assign, write_back]),
                    None => assign,
                })
            }
            E::AssignOp(op, place, value)
                if let Some(stmt) = self.time_assign_op(op.node, place, value)? =>
            {
                Ok(stmt)
            }
            E::AssignOp(_, place, value) if !self.primitive_assign_op(e, place, value)? => {
                Err(self.error(e.span, "overloaded compound assignment"))
            }
            E::AssignOp(op, place, value)
                if self.local(place).is_err() && self.pure_place(place) =>
            {
                // `place op= value` on a primitive, re-reading a place whose
                // evaluation has no effects.
                let target = self.expr(place)?;
                let current = self.expr(place)?;
                let value = self.expr(value)?;
                let op = op
                    .node
                    .as_str()
                    .strip_suffix('=')
                    .expect("compound assignment");
                Ok(Stmt::Assign(
                    target,
                    Expr {
                        ty: current.ty.clone(),
                        kind: Kind::Binary(op, Box::new(current), Box::new(value)),
                    },
                ))
            }
            E::AssignOp(op, place, value) => Ok(Stmt::Update(
                self.local(place)?,
                op.node.as_str(),
                self.expr(value)?,
            )),
            E::Break(dest, None) if dest.label.is_none() => Ok(Stmt::Break),
            E::Continue(dest) if dest.label.is_none() => Ok(Stmt::Continue),
            E::Block(_, None) if self.types.expr_ty(e).is_unit() => {
                Ok(Stmt::Block(self.block(e, false)?))
            }
            E::Loop(block, None, hir::LoopSource::Loop, _)
                if self.types.expr_ty(e).is_never() || self.types.expr_ty(e).is_unit() =>
            {
                let body = self.block_statements(block, false)?;
                Ok(Stmt::While(
                    Expr {
                        ty: Type::Bool,
                        kind: Kind::Bool(true),
                    },
                    body,
                ))
            }
            E::Loop(block, None, hir::LoopSource::While, _) => {
                let Some(test) = block.expr else {
                    return Err(self.error(e.span, "while loop"));
                };
                let E::If(cond, body, _) = test.kind else {
                    return Err(self.error(test.span, "while condition"));
                };
                if let E::Let(binding) = cond.peel_drop_temps().kind {
                    let input = self.expr(binding.init)?;
                    let mut guards = Vec::new();
                    let pattern = self.pattern(binding.pat, false, &mut guards)?;
                    if !guards.is_empty() {
                        return Err(self.error(binding.span, "range guard in while let"));
                    }
                    return Ok(Stmt::WhileLet(pattern, input, self.block(body, false)?));
                }
                Ok(Stmt::While(self.expr(cond)?, self.block(body, false)?))
            }
            E::If(condition, yes, Some(no)) => {
                let other = if matches!(no.kind, E::Block(..)) {
                    self.block(no, false)?
                } else {
                    vec![self.statement(no)?]
                };
                Ok(Stmt::IfElse(
                    self.expr(condition)?,
                    self.block(yes, false)?,
                    other,
                ))
            }
            E::If(condition, yes, None)
                if let E::Let(binding) = condition.peel_drop_temps().kind =>
            {
                let input = self.expr(binding.init)?;
                let mut guards = Vec::new();
                let pattern = self.pattern(binding.pat, false, &mut guards)?;
                if !guards.is_empty() {
                    return Err(self.error(binding.span, "range guard in if let"));
                }
                Ok(Stmt::IfLet(pattern, input, self.block(yes, false)?))
            }
            E::If(condition, yes, None) if self.only_panics(yes) => {
                Ok(Stmt::AssertFalse(self.expr(condition)?))
            }
            E::If(condition, yes, None) => {
                Ok(Stmt::If(self.expr(condition)?, self.block(yes, false)?))
            }
            E::Ret(Some(value)) => Ok(Stmt::Return(self.expr(value)?)),
            E::Ret(None) => Ok(Stmt::Return(Expr {
                ty: Type::Unit,
                kind: Kind::Null,
            })),
            E::MethodCall(_, write, [], _)
                if self.builtin(e) == Some(Builtin::Unwrap)
                    && self.builtin(write) == Some(Builtin::WriteFmt)
                    && let E::MethodCall(_, dst, [args], _) = write.kind
                    && self.ty(self.types.expr_ty(dst), dst.span)? == Type::String =>
            {
                Ok(Stmt::Update(
                    self.local(dst)?,
                    "+=",
                    self.format_arguments(args)?,
                ))
            }
            E::MethodCall(_, recv, [value, _ordering], _)
                if self.builtin(e) == Some(Builtin::AtomicStore) =>
            {
                Ok(Stmt::Assign(
                    Expr {
                        ty: self.ty(self.types.expr_ty(value), value.span)?,
                        kind: Kind::Field(Box::new(self.expr(recv)?), "value".into()),
                    },
                    self.expr(value)?,
                ))
            }
            E::MethodCall(_, recv, [value], _) if self.builtin(e) == Some(Builtin::CellSet) => {
                Ok(Stmt::Assign(
                    Expr {
                        ty: self.ty(self.types.expr_ty(value), value.span)?,
                        kind: Kind::Field(Box::new(self.expr(recv)?), "value".into()),
                    },
                    self.assigned_value(value)?,
                ))
            }
            E::MethodCall(_, recv, [], _)
                if self.builtin(e) == Some(Builtin::StringClear)
                    && self.pure_place(recv)
                    && !self.types.expr_ty(recv).is_ref() =>
            {
                Ok(Stmt::Assign(
                    self.expr(recv)?,
                    Expr {
                        ty: Type::String,
                        kind: Kind::String(String::new()),
                    },
                ))
            }
            // BAML strings are immutable values, so appending rebinds an owned
            // place. Through `&mut String` the rebinding would not reach the owner.
            E::MethodCall(_, recv, [value], _)
                if self.builtin(e) == Some(Builtin::StringPush)
                    && self.pure_place(recv)
                    && (!self.types.expr_ty(recv).is_ref()
                        || self.slot(self.types.expr_ty(recv), recv.span)?.is_some()) =>
            {
                let text = || -> Result<Expr> {
                    Ok(if self.types.expr_ty(recv).is_ref() {
                        Expr {
                            ty: Type::String,
                            kind: Kind::Field(Box::new(self.expr_unadjusted(recv)?), "value".into()),
                        }
                    } else {
                        self.expr(recv)?
                    })
                };
                let place = text()?;
                let current = text()?;
                Ok(Stmt::Assign(
                    place,
                    Expr {
                        ty: Type::String,
                        kind: Kind::Binary("+", Box::new(current), Box::new(self.expr(value)?)),
                    },
                ))
            }
            E::MethodCall(_, recv, [value], _) if self.builtin(e) == Some(Builtin::Push) => {
                // A mutable borrow or a borrow guard aliases its owner.
                let borrowed = matches!(
                    self.types.expr_ty(recv).kind(),
                    ty::Ref(_, _, hir::Mutability::Mut)
                ) || self
                    .is_guard(self.specialize(self.types.expr_ty(recv), recv.span)?);
                if !self.pure_place(recv) && !borrowed {
                    return Err(self.error(recv.span, "push onto a computed value"));
                }
                Ok(Stmt::Push(self.expr(recv)?, self.expr(value)?))
            }
            E::MethodCall(_, recv, [values], _) if self.builtin(e) == Some(Builtin::Extend) => {
                let items = self.expr(values)?;
                if !matches!(items.ty, Type::Bytes | Type::Bytes16)
                    || self.ty(self.types.expr_ty(recv), recv.span)? != Type::Bytes
                {
                    return Err(self.error(e.span, "non-byte Extend"));
                }
                let item = format!("__port_byte_{}", e.hir_id.local_id.as_u32());
                Ok(Stmt::For {
                    index: None,
                    item: item.clone(),
                    items,
                    body: vec![Stmt::Push(
                        if self.local(recv).is_err() && self.pure_place(recv) {
                            self.expr(recv)?
                        } else {
                            Expr {
                                ty: Type::Bytes,
                                kind: Kind::Local(self.local(recv)?),
                            }
                        },
                        Expr {
                            ty: Type::Byte,
                            kind: Kind::Local(item),
                        },
                    )],
                })
            }
            E::Call(fun, [a, b]) if self.builtin(fun) == Some(Builtin::Swap) => {
                let borrowed = |x: &hir::Expr<'_>| match x.kind {
                    E::AddrOf(_, hir::Mutability::Mut, place) => self.local(place),
                    _ => Err(self.error(x.span, "swap argument")),
                };
                Ok(Stmt::Swap(borrowed(a)?, borrowed(b)?))
            }
            E::Call(..)
            | E::MethodCall(..)
            | E::Match(_, _, hir::MatchSource::Normal | hir::MatchSource::TryDesugar(_)) => {
                Ok(Stmt::Eval(self.expr(e)?))
            }
            E::Match(iter, [arm], hir::MatchSource::ForLoopDesugar) => {
                // rustc lowers `for pat in xs` to `match IntoIterator::into_iter(xs)`
                // around a loop matching `next()` against `None` and `Some(pat)`.
                if let E::Call(_, [head]) = iter.kind
                    && let E::Loop(block, ..) = arm.body.kind
                    && let [stmt] = block.stmts
                    && let StmtKind::Expr(next) = stmt.kind
                    && let E::Match(_, [_, some], _) = next.kind
                    && let PatKind::Struct(_, [field], _) = some.pat.kind
                {
                    // References are erased, so `for &x in xs` binds the element itself.
                    let mut item_pat = field.pat;
                    while let PatKind::Ref(inner, _, hir::Mutability::Not) = item_pat.kind {
                        item_pat = inner;
                    }
                    if matches!(head.kind, E::Array(_))
                        && matches!(item_pat.kind, PatKind::Tuple(..))
                    {
                        let mut guards = Vec::new();
                        let pattern = self.pattern(item_pat, false, &mut guards)?;
                        if !guards.is_empty() {
                            return Err(self.error(item_pat.span, "refutable loop pattern"));
                        }
                        let item = format!("__port_item_{}", item_pat.hir_id.local_id.as_u32());
                        let items = self.expr(head)?;
                        let Type::Array(elem) = &items.ty else {
                            return Err(self.error(head.span, "non-array loop"));
                        };
                        let mut body = vec![Stmt::Destructure(
                            pattern,
                            Expr {
                                ty: *elem.clone(),
                                kind: Kind::Local(item.clone()),
                            },
                        )];
                        body.extend(self.block(some.body, false)?);
                        return Ok(Stmt::For {
                            index: None,
                            item,
                            items,
                            body,
                        });
                    }
                    if let Some(stmt) = self.iter_mut_loop(head, field.pat, some.body)? {
                        return Ok(stmt);
                    }
                    if let Some(stmt) = self.iterator_loop(head, field.pat, some.body)? {
                        return Ok(stmt);
                    }
                    let (index, item, items) = if let E::MethodCall(_, chars, [], _) = head.kind
                        && self.builtin(head) == Some(Builtin::Enumerate)
                        && let PatKind::Tuple([index, item], _) = item_pat.kind
                    {
                        (
                            Some(self.binding(index)?),
                            self.binding(item)?,
                            self.expr(chars)?,
                        )
                    } else if let E::MethodCall(_, inner, [mapper], _) = head.kind
                        && self.builtin(head) == Some(Builtin::IterMap)
                        && !matches!(field.pat.kind, PatKind::Tuple(..))
                    {
                        // `for x in items.map(f)` maps each item just before
                        // the body runs, as the lazy adapter does.
                        let items = if self.sequence_head(inner)? {
                            self.expr(inner)?
                        } else {
                            self.range_iter(inner)?
                        };
                        let element = match (&items.ty, &items.kind) {
                            (Type::Array(element), _) => (**element).clone(),
                            (Type::Bytes, _) => Type::Byte,
                            (Type::IntVec, _) => Type::Int,
                            (_, Kind::RangeIter(lo, ..)) => lo.ty.clone(),
                            _ => return Err(self.error(inner.span, "mapped loop items")),
                        };
                        let source = format!("__port_item_{}", head.hir_id.local_id.as_u32());
                        let target = self.ty(self.types.node_type(field.pat.hir_id), field.pat.span)?;
                        let mapped = self.apply_callable(mapper, local(&source, element), &target)?;
                        let mut body = vec![Stmt::Let(self.binding(field.pat)?, mapped)];
                        body.extend(self.block(some.body, false)?);
                        return Ok(Stmt::For {
                            index: None,
                            item: source,
                            items,
                            body,
                        });
                    } else {
                        let items = if self.sequence_head(head)? {
                            self.expr(head)?
                        } else if let Some(entries) = self.map_entries(head)? {
                            entries
                        } else {
                            self.range_iter(head)?
                        };
                        if let PatKind::Tuple(..) = item_pat.kind {
                            let mut guards = Vec::new();
                            let pattern = self.pattern(item_pat, false, &mut guards)?;
                            if !guards.is_empty() {
                                return Err(self.error(item_pat.span, "refutable loop pattern"));
                            }
                            let Type::Array(elem) = &items.ty else {
                                return Err(self.error(head.span, "destructured non-array loop"));
                            };
                            let item =
                                format!("__port_item_{}", item_pat.hir_id.local_id.as_u32());
                            let mut body =
                                vec![Stmt::Destructure(pattern, local(&item, (**elem).clone()))];
                            body.extend(self.block(some.body, false)?);
                            return Ok(Stmt::For {
                                index: None,
                                item,
                                items,
                                body,
                            });
                        }
                        let item = if matches!(item_pat.kind, PatKind::Wild) {
                            format!("__port_unused_{}", item_pat.hir_id.local_id.as_u32())
                        } else {
                            self.binding(item_pat)?
                        };
                        (None, item, items)
                    };
                    return Ok(Stmt::For {
                        index,
                        item,
                        items,
                        body: self.block(some.body, false)?,
                    });
                }
                Err(self.error(e.span, "for loop"))
            }
            E::ConstBlock(..)
            | E::Array(..)
            | E::Use(..)
            | E::Tup(..)
            | E::Binary(..)
            | E::Unary(..)
            | E::Lit(..)
            | E::Cast(..)
            | E::Type(..)
            | E::DropTemps(..)
            | E::Let(..)
            | E::Loop(..)
            | E::Match(..)
            | E::Closure(..)
            | E::Block(..)
            | E::Field(..)
            | E::Index(..)
            | E::Path(..)
            | E::AddrOf(..)
            | E::Break(..)
            | E::Continue(..)
            | E::Become(..)
            | E::InlineAsm(..)
            | E::OffsetOf(..)
            | E::Struct(..)
            | E::Repeat(..)
            | E::Yield(..)
            | E::UnsafeBinderCast(..)
            | E::Err(..) => Err(self.error(e.span, "statement expression")),
        }
    }
}
