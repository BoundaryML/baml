//! Safe entrypoints appended to a staged binary crate, compiled as a library.
//! Only the shim can construct or inspect the private payload of a handle.
use super::{BodyScan, Param, Scalar, bridge, source_alias};
use crate::{
    Lower, Result,
    baml_codegen::{Arm, Body, Expr, Function, Item, Pattern, Stmt, Ty},
};
use hir::{
    def::{CtorKind, DefKind, Res},
    def_id::LocalDefId,
    intravisit::{self, Visitor},
};
use rustc_middle::ty::{self, TyCtxt};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    env, fs,
    path::PathBuf,
};

#[derive(Default)]
pub(super) struct Plan<'tcx> {
    exit_code: Option<hir::def_id::DefId>,
    pub(super) opaque: HashMap<ty::Ty<'tcx>, String>,
    pub(super) functions: HashMap<LocalDefId, Signature>,
    types: HashMap<String, String>,
    used: BTreeMap<String, String>,
    wrappers: Vec<String>,
}

pub(super) struct Signature {
    path: String,
    params: Vec<Param>,
    output: Output,
}

enum Output {
    Scalar(Scalar),
    Handle(String),
    Variants {
        path: String,
        payloads: Vec<Option<Payload>>,
    },
}

enum Payload {
    Handle(String),
    Scalar(Scalar),
}

type Paths = HashMap<LocalDefId, String>;

// Rebase references to a single opaque binding onto the borrowed handle's
// field. Using the field as a place keeps method resolution and formatting
// on the original type, and rustc rejects attempts to move out of the borrow.
struct BindingUses<'tcx> {
    types: &'tcx ty::TypeckResults<'tcx>,
    binding: hir::HirId,
    spans: Vec<rustc_span::Span>,
    closure: bool,
}

impl<'tcx> Visitor<'tcx> for BindingUses<'tcx> {
    fn visit_expr(&mut self, e: &'tcx hir::Expr<'tcx>) {
        match e.kind {
            crate::E::Path(ref path) if matches!(self.types.qpath_res(path,e.hir_id),Res::Local(id) if id == self.binding) => {
                self.spans.push(e.span)
            }
            crate::E::Closure(_) => self.closure = true,
            _ => {}
        }
        intravisit::walk_expr(self, e);
    }
}

// Render only names resolvable from the crate root, including re-exports.
// In particular, do not erase lifetimes from borrowed state to make it fit.
fn owned_path(t: ty::Ty<'_>, paths: &Paths) -> Option<String> {
    let ty::Adt(def, args) = t.kind() else {
        return None;
    };
    let name = paths.get(&def.did().as_local()?)?;
    let mut path = format!("crate::{name}");
    if !args.is_empty() {
        let params = args
            .iter()
            .map(|a| owned_path(a.as_type()?, paths))
            .collect::<Option<Vec<_>>>()?;
        path.push_str(&format!("<{}>", params.join(", ")));
    }
    Some(path)
}

impl<'tcx> Plan<'tcx> {
    // A binary's terminal Result match may inspect a native error (for
    // example, downcast its sources) and return early. Keep just that arm
    // in the original crate, with the same return type and macro scope.
    pub(super) fn entry_handler(
        &mut self,
        cx: &mut Lower<'_, 'tcx>,
        items: &mut Vec<Item>,
        package: &str,
    ) -> Result<()> {
        use crate::E;
        if self.opaque.is_empty() {
            return Ok(());
        }
        let tcx = cx.tcx;
        let body = tcx.hir_body_owned_by(cx.instance.def_id().expect_local());
        let E::Block(block, None) = body.value.kind else {
            return Ok(());
        };
        if !block.stmts.is_empty() {
            return Ok(());
        }
        let Some(E::Match(_, arms, hir::MatchSource::Normal)) = block.expr.map(|e| e.kind) else {
            return Ok(());
        };
        for arm in arms {
            let hir::PatKind::TupleStruct(ref path, [pat], _) = arm.pat.kind else {
                continue;
            };
            if arm.guard.is_some()
                || !matches!(arm.body.kind, E::Block(..))
                || cx
                    .types
                    .qpath_res(path, arm.pat.hir_id)
                    .opt_def_id()
                    .and_then(|id| cx.variant(id))
                    != Some(crate::LangItem::ResultErr)
            {
                continue;
            }
            let hir::PatKind::Binding(hir::BindingMode::NONE, id, ident, None) = pat.kind else {
                continue;
            };
            let t = cx.types.node_type(pat.hir_id);
            let Some(handle) = self.opaque.get(&t) else {
                continue;
            };
            let mut uses = BindingUses {
                types: cx.types,
                binding: id,
                spans: Vec::new(),
                closure: false,
            };
            uses.visit_expr(arm.body);
            if uses.closure || uses.spans.is_empty() {
                continue;
            }
            let span = arm.body.span;
            let invalid = || cx.error(span, "cannot isolate native error handler");
            let mut source = tcx
                .sess
                .source_map()
                .span_to_snippet(span)
                .map_err(|_| invalid())?;
            if span.from_expansion() || source.contains("__port_failure") {
                return Err(invalid());
            }
            uses.spans.sort_unstable_by_key(|s| (s.lo(), s.hi()));
            uses.spans.dedup_by_key(|s| (s.lo(), s.hi()));
            for use_span in uses.spans.into_iter().rev() {
                if !span.contains(use_span) {
                    return Err(invalid());
                }
                let range =
                    (use_span.lo() - span.lo()).0 as usize..(use_span.hi() - span.lo()).0 as usize;
                if source.get(range.clone()) != Some(ident.name.as_str()) {
                    return Err(invalid());
                }
                source.replace_range(range, "(__port_failure.0)");
            }
            self.used.insert(handle.clone(), self.types[handle].clone());
            self.wrappers.push(format!("pub fn __port_exit_error(__port_failure: &{handle}) -> ::std::process::ExitCode {source}"));
            let call = format!("{}::__port_exit_error(&arg0.0)", source_alias(tcx));
            items.extend(bridge(
                tcx,
                package,
                "__port_handle_error",
                "main::Err",
                &[Param::Handle(handle.clone())],
                Ty::Int,
                Scalar::ExitCode.output(&call),
            )?);
            cx.entry_handler = Some((
                arm.body.hir_id,
                cx.binding(pat)?,
                crate::Type::Named(handle.clone()),
            ));
            break;
        }
        Ok(())
    }

    fn handle(&mut self, tcx: TyCtxt<'tcx>, t: ty::Ty<'tcx>, rust: String) -> String {
        // A second entrypoint must not renumber existing native classes.
        let handle = self
            .opaque
            .entry(t)
            .or_insert_with(|| format!("PortHandle_{:032x}", tcx.type_id_hash(t)))
            .clone();
        self.types.insert(handle.clone(), rust);
        handle
    }

    // Keep the enum discriminant in BAML. All payloads must have an owned
    // representation, or the entire return value remains a single handle.
    fn variants(&mut self, tcx: TyCtxt<'tcx>, t: ty::Ty<'tcx>, paths: &Paths) -> Option<Output> {
        let ty::Adt(def, args) = t.kind() else {
            return None;
        };
        if !def.is_enum() || def.variants().len() < 2 || def.has_dtor(tcx) {
            return None;
        }
        let path = if Some(def.did()) == tcx.get_diagnostic_item(rustc_span::sym::Result) {
            "::core::result::Result".to_owned()
        } else {
            format!("crate::{}", paths.get(&def.did().as_local()?)?)
        };
        let mut pending = Vec::new();
        let mut payloads = Vec::new();
        for variant in def.variants() {
            let field = match (variant.ctor_kind(), variant.fields.raw.as_slice()) {
                (Some(CtorKind::Const), []) => {
                    payloads.push(None);
                    continue;
                }
                (Some(CtorKind::Fn), [field]) => field,
                _ => return None,
            };
            let payload = tcx
                .try_instantiate_and_normalize_erasing_regions(
                    args,
                    ty::TypingEnv::fully_monomorphized(),
                    tcx.type_of(field.did),
                )
                .ok()?;
            let scalar = if matches!(payload.kind(),ty::Adt(d,_) if Some(d.did()) == self.exit_code)
            {
                Some(Scalar::ExitCode)
            } else {
                Scalar::of(payload)
            };
            if let Some(scalar) = scalar {
                payloads.push(Some(Payload::Scalar(scalar)));
                continue;
            }
            if let Some(h) = self.opaque.get(&payload) {
                payloads.push(Some(Payload::Handle(h.clone())));
                continue;
            }
            let rust = if let Some(rust) = owned_path(payload, paths) {
                rust
            } else if let ty::Adt(external, params) = payload.kind()
                && params.is_empty()
                && !external.did().is_local()
            {
                let root = external.did().krate.as_def_id();
                let export = tcx
                    .module_children(root)
                    .iter()
                    .find(|c| c.vis.is_public() && c.res.opt_def_id() == Some(external.did()))?;
                format!(
                    "::r#{}::r#{}",
                    tcx.crate_name(root.krate),
                    export.ident.name
                )
            } else {
                return None;
            };
            pending.push((payloads.len(), payload, rust));
            payloads.push(None);
        }
        if pending.is_empty() && payloads.iter().all(Option::is_none) {
            return None;
        }
        for (slot, ty, rust) in pending {
            payloads[slot] = Some(Payload::Handle(self.handle(tcx, ty, rust)));
        }
        Some(Output::Variants { path, payloads })
    }

    pub(super) fn discover(
        tcx: TyCtxt<'tcx>,
        paths: &Paths,
        builtins: &crate::Builtins,
        mut pending: Vec<LocalDefId>,
    ) -> Self {
        let mut plan = Self {
            exit_code: builtins
                .types
                .iter()
                .find_map(|(&id, &kind)| (kind == crate::Adt::ExitCode).then_some(id)),
            ..Self::default()
        };
        let mut callers = HashMap::<_, Vec<_>>::new();
        let mut unsafe_bodies = Vec::new();
        let mut owners = Vec::new();
        let mut reachable = HashSet::new();
        while let Some(id) = pending.pop() {
            if !reachable.insert(id) {
                continue;
            }
            let Some(body) = tcx.hir_maybe_body_owned_by(id) else {
                continue;
            };
            let mut scan = BodyScan {
                tcx,
                unsafe_block: false,
                reads_static: false,
                calls: vec![],
            };
            scan.visit_body(body);
            if scan.unsafe_block {
                unsafe_bodies.push(id);
            } else if scan.reads_static
                && matches!(tcx.def_kind(id), DefKind::Fn | DefKind::AssocFn)
                && Scalar::of(tcx.fn_sig(id).instantiate_identity().skip_binder().output())
                    .is_some()
                && let Some(sig) = plan.signature(tcx, id, paths, true)
            {
                // Read shared Rust state in its owning crate, not a BAML copy.
                plan.functions.insert(id, sig);
            }
            for child in scan.calls {
                pending.push(child);
                callers.entry(child).or_default().push(id);
            }
            owners.push(id);
        }
        // Walk backwards only until a safe signature is reachable. This keeps
        // the caller's control flow in BAML, even for private binary helpers.
        let mut seen = HashSet::new();
        while let Some(id) = unsafe_bodies.pop() {
            if !seen.insert(id) {
                continue;
            }
            if let Some(sig) = plan.signature(tcx, id, paths, true) {
                plan.functions.insert(id, sig);
            } else if let Some(parents) = callers.get(&id) {
                unsafe_bodies.extend(parents);
            }
        }
        // A consumer may produce a new handle used by an earlier method.
        let mut known = 0;
        while plan.opaque.len() > known {
            known = plan.opaque.len();
            for &id in &owners {
                if !plan.functions.contains_key(&id)
                    && let Some(sig) = plan.signature(tcx, id, paths, false)
                {
                    plan.functions.insert(id, sig);
                }
            }
        }
        plan
    }

    fn signature(
        &mut self,
        tcx: TyCtxt<'tcx>,
        id: LocalDefId,
        paths: &Paths,
        producer: bool,
    ) -> Option<Signature> {
        if !matches!(tcx.def_kind(id), DefKind::Fn | DefKind::AssocFn)
            || tcx.generics_of(id).requires_monomorphization(tcx)
            || tcx
                .entry_fn(())
                .is_some_and(|(entry, _)| entry == id.to_def_id())
        {
            return None;
        }
        let sig = tcx.fn_sig(id).instantiate_identity().skip_binder();
        if sig.safety().is_unsafe() || sig.c_variadic() {
            return None;
        }
        let mut params = Vec::new();
        for t in sig.inputs() {
            if matches!(t.kind(),ty::Ref(region,_,_) if region.is_static()) {
                return None;
            }
            params.push(match t.kind() {
                ty::Ref(_,inner,hir::Mutability::Not) if inner.is_str() => Param::Str,
                ty::Ref(_,inner,hir::Mutability::Not) if matches!(inner.kind(),ty::Slice(elem) if *elem==tcx.types.u8) => Param::Bytes,
                ty::Ref(_,inner,hir::Mutability::Not) => Param::Handle(self.opaque.get(inner)?.clone()),
                _ if let Some(h) = self.opaque.get(t)
                    && tcx.type_is_copy_modulo_regions(ty::TypingEnv::fully_monomorphized(),*t) => Param::CopyHandle(h.clone()),
                _ => Param::Scalar(Scalar::of(*t)?),
            });
        }
        if !producer
            && !params
                .iter()
                .any(|p| matches!(p, Param::Handle(_) | Param::CopyHandle(_)))
        {
            return None;
        }
        let path = if let Some(name) = paths.get(&id) {
            format!("crate::{name}")
        } else if tcx.def_kind(id) == DefKind::AssocFn
            && tcx
                .visibility(id)
                .is_accessible_from(hir::def_id::LOCAL_CRATE.as_def_id(), tcx)
            && let Some(owner) = tcx.inherent_impl_of_assoc(id.to_def_id())
        {
            let owner = tcx
                .try_instantiate_and_normalize_erasing_regions(
                    ty::Instance::mono(tcx, id.to_def_id()).args,
                    ty::TypingEnv::fully_monomorphized(),
                    tcx.type_of(owner),
                )
                .ok()?;
            format!(
                "<{}>::r#{}",
                owned_path(owner, paths)?,
                tcx.item_name(id.to_def_id())
            )
        } else {
            return None;
        };
        let ret = tcx
            .try_instantiate_and_normalize_erasing_regions(
                ty::Instance::mono(tcx, id.to_def_id()).args,
                ty::TypingEnv::fully_monomorphized(),
                tcx.fn_sig(id),
            )
            .ok()?
            .skip_binder()
            .output();
        let output = if let Some(s) = Scalar::of(ret) {
            Output::Scalar(s)
        } else if let Some(output) = self.variants(tcx, ret, paths) {
            output
        } else {
            let rust = owned_path(ret, paths)?;
            Output::Handle(self.handle(tcx, ret, rust))
        };
        Some(Signature {
            path,
            params,
            output,
        })
    }

    pub(super) fn emit(
        &mut self,
        cx: &Lower<'_, 'tcx>,
        id: LocalDefId,
        name: &str,
        package: &str,
    ) -> Result<Vec<Item>> {
        let tcx = cx.tcx;
        let sig = &self.functions[&id];
        let mut params = Vec::new();
        let mut inputs = Vec::new();
        let mut args = Vec::new();
        for (i, p) in sig.params.iter().enumerate() {
            let var = format!("arg{i}");
            let (ty, input, arg) = match p {
                Param::Handle(h) | Param::CopyHandle(h) => {
                    self.used.insert(h.clone(), self.types[h].clone());
                    let borrow = if matches!(p, Param::Handle(_)) {
                        "&"
                    } else {
                        ""
                    };
                    (
                        format!("&{h}"),
                        format!("&{var}.0"),
                        format!("{borrow}{var}.0"),
                    )
                }
                Param::Scalar(s) => (s.rust().to_owned(), s.input(&var), var.clone()),
                Param::Str => ("&str".into(), var.clone(), var.clone()),
                Param::Bytes => ("&[u8]".into(), var.clone(), var.clone()),
            };
            params.push(format!("{var}: {ty}"));
            inputs.push(input);
            args.push(arg);
        }
        let wrapper = format!("__port_wrap_{name}");
        let call = format!("{}({})", sig.path, args.join(", "));
        let invoke = format!("{}::{wrapper}({})", source_alias(tcx), inputs.join(", "));
        let (ret, body, expr, ty) = match &sig.output {
            Output::Scalar(s) => (s.rust().to_owned(), call, s.output(&invoke), s.baml()),
            Output::Handle(h) => {
                self.used.insert(h.clone(), self.types[h].clone());
                (
                    h.clone(),
                    format!("{h}({call})"),
                    format!("crate::{h}({invoke})"),
                    Ty::Named(h.clone()),
                )
            }
            Output::Variants { path, payloads } => {
                let span = tcx.def_span(id);
                let output = cx.specialize(
                    tcx.fn_sig(id).instantiate_identity().skip_binder().output(),
                    span,
                )?;
                let ty::Adt(def, _) = output.kind() else {
                    return Err(cx.error(span, "non-enum shim output"));
                };
                let crate::Type::Named(union) = cx.ty(output, span)? else {
                    return Err(cx.error(span, "unnamed shim output"));
                };
                let mut arms = Vec::new();
                let mut cases = Vec::new();
                let mut ret = vec!["i64".to_owned()];
                let mut values = vec!["values.0".to_owned()];
                let mut types = vec![Ty::Int];
                // Tags index all variants; only payload variants occupy slots.
                let slots = payloads.iter().flatten().count();
                for (tag, (variant, payload)) in def.variants().iter().zip(payloads).enumerate() {
                    let class = cx
                        .instances
                        .borrow()
                        .variant_names
                        .get(&(output, variant.def_id))
                        .cloned()
                        .ok_or_else(|| cx.error(span, "unrepresented shim variant"))?;
                    let mut row = vec!["None".to_owned(); slots + 1];
                    row[0] = tag.to_string();
                    // A tuple of literals alone is a type test in BAML. Bind
                    // the tag even for unit variants to force destructuring.
                    let mut pattern = vec![Pattern::Binding(
                        "_tag".into(),
                        Some(Box::new(Pattern::Literal(Expr::Integer(tag as u128)))),
                    )];
                    pattern.extend((0..slots).map(|_| Pattern::Literal(Expr::Null)));
                    let mut ctor = format!("{path}::r#{}", variant.name);
                    let mut fields = Vec::new();
                    if let Some(payload) = payload {
                        let slot = types.len();
                        let (rust, ty, wrapped, converted) = match payload {
                            Payload::Handle(h) => {
                                self.used.insert(h.clone(), self.types[h].clone());
                                (
                                    h.clone(),
                                    Ty::Named(h.clone()),
                                    format!("{h}(value)"),
                                    format!("::std::sync::Arc::new(crate::{h}(v))"),
                                )
                            }
                            Payload::Scalar(s) => {
                                (s.rust().to_owned(), s.baml(), "value".into(), s.output("v"))
                            }
                        };
                        ret.push(format!("Option<{rust}>"));
                        values.push(format!("values.{slot}.map(|v| {converted})"));
                        types.push(Ty::Optional(Box::new(ty.clone())));
                        ctor.push_str("(value)");
                        row[slot] = format!("Some({wrapped})");
                        pattern[slot] =
                            Pattern::Binding("payload".into(), Some(Box::new(Pattern::Type(ty))));
                        fields.push(("item0".into(), Expr::var("payload")));
                    }
                    arms.push(format!("{ctor} => ({})", row.join(", ")));
                    cases.push(Arm {
                        pattern: Pattern::Tuple(pattern),
                        guard: None,
                        body: Expr::Construct(class, vec![], fields),
                    });
                }
                let ret = ret.join(", ");
                self.wrappers.push(format!(
                    "pub fn {wrapper}({}) -> ({ret}) {{ match {call} {{ {} }} }}",
                    params.join(", "),
                    arms.join(", ")
                ));
                let expr = format!("let values = {invoke}; ({})", values.join(", "));
                let ty = Ty::Tuple(types);
                let raw = format!("__port_variants_{name}");
                let mut items = bridge(tcx, package, &raw, &sig.path, &sig.params, ty, expr)?;
                items.push(reconstruct(name, union, &raw, &sig.params, cases));
                return Ok(items);
            }
        };
        self.wrappers.push(format!(
            "pub fn {wrapper}({}) -> {ret} {{ {body} }}",
            params.join(", ")
        ));
        bridge(tcx, package, name, &sig.path, &sig.params, ty, expr)
    }

    pub(super) fn finish(
        self,
        tcx: TyCtxt<'tcx>,
        items: &mut Vec<Item>,
        package: &str,
        copies: &std::collections::BTreeSet<String>,
    ) -> Result<()> {
        if self.wrappers.is_empty() {
            return Ok(());
        }
        // Native class finalization follows BAML reachability, not Rust's
        // lexical scope. Do not move a user-defined destructor across it.
        for (ty, handle) in &self.opaque {
            if self.used.contains_key(handle)
                && let ty::Adt(def, _) = ty.kind()
                && def.did().is_local()
                && def.has_dtor(tcx)
            {
                return Err(format!(
                    "cannot expose `{ty}` as an opaque handle: its Drop implementation requires Rust scope exit"
                ));
            }
        }
        let dir = PathBuf::from(env::var_os("BAML_PORT_DIR").ok_or("missing port directory")?);
        let mut source = String::new();
        for (name, rust) in self.used {
            if copies.contains(&name) {
                source.push_str("#[derive(Clone, Copy)]\n");
                items.extend(bridge(
                    tcx,
                    package,
                    &format!("__port_copy_{name}"),
                    "Copy",
                    &[Param::Handle(name.clone())],
                    Ty::Named(name.clone()),
                    format!("crate::{name}(arg0.0)"),
                )?);
            }
            source.push_str(&format!("pub struct {name}({rust});\n"));
            fs::write(dir.join(format!("{name}.handle")), source_alias(tcx))
                .map_err(|e| e.to_string())?;
            items.push(Item::RustClass {
                package: Some("port".into()),
                name,
            });
        }
        source.push_str(&self.wrappers.join("\n"));
        fs::write(dir.join("binary.rs"), source).map_err(|e| e.to_string())?;
        crate::wrapper::record_inputs(tcx, "binary.inputs")
    }
}

// Rust-class payloads are supported inside owned tuples, not owned unions.
fn reconstruct(
    name: &str,
    union: String,
    raw: &str,
    params: &[Param],
    mut cases: Vec<Arm>,
) -> Item {
    let params = params
        .iter()
        .enumerate()
        .map(|(i, p)| (format!("arg{i}"), p.public_type()))
        .collect::<Vec<_>>();
    let args = params.iter().map(|(name, _)| Expr::var(name)).collect();
    cases.push(Arm {
        pattern: Pattern::Wildcard,
        guard: None,
        body: Expr::var("baml").field("sys").method(
            "panic",
            vec![Expr::String("invalid Rust enum tag or payload".into())],
        ),
    });
    let body = vec![Stmt::Return(Expr::Match(
        Box::new(Expr::var(raw).call(args)),
        cases,
    ))];
    Item::Function(Function {
        name: name.into(),
        params,
        result: Ty::Named(union),
        body: Body::Block(body),
    })
}
