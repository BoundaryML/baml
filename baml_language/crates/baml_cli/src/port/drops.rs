//! BAML has no destructors, so a type with a `Drop` impl lowers only when
//! running that impl cannot be observed. That holds when the value owns
//! everything its drop can write to, and the drop (including the drop glue of
//! what it destroys) reaches no I/O, foreign code, mutable statics, dynamic
//! calls or code without MIR outside `core` and `alloc`. Freeing memory and
//! rearranging the value being destroyed, such as the explicit stack that
//! `regex_syntax::hir::Hir` uses to drop deep trees, are unobservable.
//!
//! The owning crate's session has the MIR of its own items, so each crate
//! records its unobservable drops when Cargo checks it; replays and the root
//! session analyze their local types directly.
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    env, fs,
    path::PathBuf,
};

use hir::{
    attrs::lang_items::LangItem,
    def::DefKind,
    def_id::{DefId, LOCAL_CRATE},
};
use rustc_middle::{
    mir::{self, visit::Visitor},
    ty::{self, Instance, InstanceKind, ShimKind, Ty, TyCtxt, TypingEnv},
};
use rustc_span::sym;

use crate::Result;

// Bound the walk through library code; reaching it means "observable".
const BODY_LIMIT: usize = 4096;

fn record_path(tcx: TyCtxt<'_>, krate: hir::def_id::CrateNum) -> Option<PathBuf> {
    let dir = PathBuf::from(env::var_os("BAML_PORT_DIR")?);
    Some(dir.join(format!("drops-{:x}", tcx.stable_crate_id(krate).as_u64())))
}

/// Records the local types whose drop is unobservable, by definition hash.
pub fn record(tcx: TyCtxt<'_>) -> Result<()> {
    let Some(path) = record_path(tcx, LOCAL_CRATE) else {
        return Ok(());
    };
    let mut lines = Vec::new();
    for id in tcx.hir_crate_items(()).definitions() {
        if matches!(tcx.def_kind(id), DefKind::Struct | DefKind::Enum)
            && tcx.adt_def(id).has_dtor(tcx)
            && analyze(tcx, id.to_def_id())
        {
            let hash = tcx.def_path_hash(id.to_def_id()).local_hash().as_u64();
            lines.push(format!("{hash:x}"));
        }
    }
    fs::write(path, lines.join("\n")).map_err(|e| e.to_string())
}

thread_local! {
    static CACHE: RefCell<HashMap<DefId, bool>> = RefCell::new(HashMap::new());
}

/// Whether dropping a value of the ADT `id` (which has a `Drop` impl) can be
/// left to the BAML garbage collector.
pub fn unobservable(tcx: TyCtxt<'_>, id: DefId) -> bool {
    if let Some(known) = CACHE.with(|c| c.borrow().get(&id).copied()) {
        return known;
    }
    let result = if id.is_local() {
        analyze(tcx, id)
    } else {
        let hash = format!("{:x}", tcx.def_path_hash(id).local_hash().as_u64());
        record_path(tcx, id.krate)
            .and_then(|path| fs::read_to_string(path).ok())
            .is_some_and(|text| text.lines().any(|line| line == hash))
    };
    CACHE.with(|c| c.borrow_mut().insert(id, result));
    result
}

fn analyze(tcx: TyCtxt<'_>, id: DefId) -> bool {
    let Some(destructor) = tcx.adt_destructor(id) else {
        return true;
    };
    let typing_env = TypingEnv::post_analysis(tcx, destructor.did);
    let adt = tcx.type_of(id).instantiate_identity().skip_norm_wip();
    let mut walk = Walk {
        tcx,
        typing_env,
        owned: HashSet::new(),
        dropped: HashSet::new(),
        seen: HashSet::new(),
        pending: Vec::new(),
    };
    walk.owns(adt, false) && walk.glue(adt) && walk.run()
}

struct Walk<'tcx> {
    tcx: TyCtxt<'tcx>,
    typing_env: TypingEnv<'tcx>,
    owned: HashSet<(Ty<'tcx>, bool)>,
    dropped: HashSet<Ty<'tcx>>,
    seen: HashSet<Instance<'tcx>>,
    pending: Vec<Instance<'tcx>>,
}

impl<'tcx> Walk<'tcx> {
    fn library(&self, id: DefId) -> bool {
        matches!(self.tcx.crate_name(id.krate), sym::core | sym::alloc)
    }

    fn std(&self, id: DefId) -> bool {
        self.library(id) || self.tcx.crate_name(id.krate) == sym::std
    }

    /// Whether every write reachable from a value of type `t` lands in memory
    /// that value owns. Behind a shared borrow or shared pointer (`shared`)
    /// nothing may be interior-mutable.
    fn owns(&mut self, t: Ty<'tcx>, shared: bool) -> bool {
        if !self.owned.insert((t, shared)) {
            return true;
        }
        if shared && !t.is_freeze(self.tcx, self.typing_env) {
            return false;
        }
        match t.kind() {
            ty::Bool | ty::Char | ty::Int(_) | ty::Uint(_) | ty::Float(_) | ty::Str | ty::Never => {
                true
            }
            // A drop can write to a field of parameter type only by moving
            // or replacing it, both of which stay inside the value. Using it
            // otherwise needs a call or drop that `run` rejects.
            ty::Param(_) => true,
            ty::Array(item, _) | ty::Slice(item) => self.owns(*item, shared),
            ty::Tuple(items) => items.iter().all(|item| self.owns(item, shared)),
            ty::Ref(_, inner, hir::Mutability::Not) => self.owns(*inner, true),
            ty::Adt(def, args) if self.std(def.did()) => {
                let name = self.tcx.get_diagnostic_name(def.did());
                let name = name.as_ref().map(|n| n.as_str());
                let shares = matches!(name, Some("Rc" | "Arc"));
                let owning = shares
                    || def.is_box()
                    // Field-less markers, such as the global allocator.
                    || (def.is_struct() && def.all_fields().next().is_none())
                    || self.tcx.is_lang_item(def.did(), LangItem::PhantomData)
                    || self.tcx.is_lang_item(def.did(), LangItem::String)
                    || matches!(
                        name,
                        Some(
                            "Vec"
                                | "VecDeque"
                                | "Option"
                                | "Result"
                                | "HashMap"
                                | "HashSet"
                                | "BTreeMap"
                                | "BTreeSet"
                                | "Cell"
                                | "RefCell"
                        )
                    );
                owning && args.types().all(|item| self.owns(item, shared || shares))
            }
            ty::Adt(def, args) => def.all_fields().all(|field| {
                self.tcx
                    .try_normalize_erasing_regions(self.typing_env, field.ty(self.tcx, args))
                    .is_ok_and(|t| self.owns(t, shared))
            }),
            _ => false,
        }
    }

    /// Queues what dropping a value of type `t` runs.
    fn glue(&mut self, t: Ty<'tcx>) -> bool {
        if !self.dropped.insert(t) || !t.needs_drop(self.tcx, self.typing_env) {
            return true;
        }
        match t.kind() {
            ty::Array(item, _) | ty::Slice(item) => self.glue(*item),
            ty::Tuple(items) => items.iter().all(|item| self.glue(item)),
            ty::Closure(_, args) => args
                .as_closure()
                .upvar_tys()
                .iter()
                .all(|item| self.glue(item)),
            ty::Adt(def, args) => {
                if let Some(destructor) = def.destructor(self.tcx) {
                    self.queue(Instance::new_raw(destructor.did, args));
                }
                if def.is_box() {
                    return self.glue(args.type_at(0));
                }
                def.all_fields().all(|field| {
                    self.tcx
                        .try_normalize_erasing_regions(self.typing_env, field.ty(self.tcx, args))
                        .is_ok_and(|t| self.glue(t))
                })
            }
            _ => false,
        }
    }

    fn queue(&mut self, instance: Instance<'tcx>) {
        if self.seen.insert(instance) {
            self.pending.push(instance);
        }
    }

    fn run(&mut self) -> bool {
        while let Some(instance) = self.pending.pop() {
            if self.seen.len() > BODY_LIMIT || !self.body(instance) {
                return false;
            }
        }
        true
    }

    fn body(&mut self, instance: Instance<'tcx>) -> bool {
        let id = instance.def_id();
        if matches!(self.tcx.def_kind(id), DefKind::Ctor(..)) {
            return true;
        }
        if self.tcx.is_foreign_item(id) {
            // Allocator entry points.
            return self.library(id);
        }
        if !self.tcx.is_mir_available(id) {
            // `core` and `alloc` do no I/O of their own; a callback would be
            // generic, and so have MIR, or dynamic, which a caller rejects.
            return self.library(id);
        }
        let body = self.tcx.instance_mir(instance.def);
        let mut statics = Statics {
            tcx: self.tcx,
            typing_env: self.typing_env,
            found: false,
        };
        statics.visit_body(body);
        if statics.found {
            return false;
        }
        let (tcx, typing_env) = (self.tcx, self.typing_env);
        let subst = |t: Ty<'tcx>| {
            instance.try_instantiate_mir_and_normalize_erasing_regions(
                tcx,
                typing_env,
                ty::EarlyBinder::bind(tcx, t),
            )
        };
        for block in body.basic_blocks.iter() {
            match &block.terminator().kind {
                mir::TerminatorKind::Drop { place, .. } => {
                    let Ok(t) = subst(place.ty(body, self.tcx).ty) else {
                        return false;
                    };
                    if !self.glue(t) {
                        return false;
                    }
                }
                mir::TerminatorKind::Call { func, .. }
                | mir::TerminatorKind::TailCall { func, .. } => {
                    let Ok(callee) = subst(func.ty(body, self.tcx)) else {
                        return false;
                    };
                    let ty::FnDef(callee, args) = *callee.kind() else {
                        return false;
                    };
                    let Some(args) = args.no_bound_vars() else {
                        return false;
                    };
                    let Ok(Some(target)) =
                        Instance::try_resolve(self.tcx, self.typing_env, callee, args)
                    else {
                        return false;
                    };
                    match target.def {
                        InstanceKind::Item(_) => self.queue(target),
                        InstanceKind::Intrinsic(_) => {}
                        InstanceKind::Shim(ShimKind::DropGlue(_, None)) => {}
                        // A function item called through an `Fn*` trait.
                        InstanceKind::Shim(ShimKind::FnPtr(_, item))
                            if let ty::FnDef(item, args) = *item.kind()
                                && let Some(args) = args.no_bound_vars()
                                && let Ok(Some(item)) =
                                    Instance::try_resolve(self.tcx, self.typing_env, item, args) =>
                        {
                            self.queue(item)
                        }
                        InstanceKind::Shim(ShimKind::DropGlue(_, Some(t))) => {
                            if !self.glue(t) {
                                return false;
                            }
                        }
                        _ => return false,
                    }
                }
                mir::TerminatorKind::InlineAsm { .. } => return false,
                _ => {}
            }
        }
        true
    }
}

/// Finds thread-locals and statics that can change.
struct Statics<'tcx> {
    tcx: TyCtxt<'tcx>,
    typing_env: TypingEnv<'tcx>,
    found: bool,
}

impl<'tcx> Visitor<'tcx> for Statics<'tcx> {
    fn visit_const_operand(&mut self, constant: &mir::ConstOperand<'tcx>, _: mir::Location) {
        if let Some(id) = constant.check_static_ptr(self.tcx)
            && (self.tcx.is_mutable_static(id)
                || !self
                    .tcx
                    .type_of(id)
                    .instantiate_identity()
                    .skip_norm_wip()
                    .is_freeze(self.tcx, self.typing_env))
        {
            self.found = true;
        }
    }

    fn visit_rvalue(&mut self, rvalue: &mir::Rvalue<'tcx>, location: mir::Location) {
        if matches!(rvalue, mir::Rvalue::ThreadLocalRef(_)) {
            self.found = true;
        }
        self.super_rvalue(rvalue, location);
    }
}
