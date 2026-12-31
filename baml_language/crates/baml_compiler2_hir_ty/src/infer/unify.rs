//! The inference table: an ena union-find over [`InferVar`]s with
//! snapshot/rollback, eager occurs-checked `Eq` unification, and the ledger
//! of `Sub` bounds each open class has accumulated - the rust-analyzer
//! `InferenceTable` shape, per the constraint-system design in this crate's
//! README. What a relation MEANS lives in `relate`; when bounds become a
//! solution, in `solve`.
//!
//! Everything about an open class except its bounds lives INSIDE the ena
//! value (`OpenClass`), so the undo log governs it: a rollback that frees
//! an index for reuse also frees its state, and the variable that reuses it
//! starts clean.
//!
//! Unification discipline (rustc's `TypeVariableValue` model): both sides are
//! shallow-resolved before relating, so two solved roots never merge inside
//! ena's pure value-merge - a solved root is unified structurally against the
//! other side instead. `Error` unifies with everything (a diagnostic was
//! already emitted; never cascade). Unions unify positionally; `eq_piece`
//! keeps the pairs that need more than that away from the table.

use std::rc::Rc;

use baml_compiler2_ast::ExprId;
use baml_type::{
    ParamTy,
    interned::{InferTy, InferVar, Ty, for_each_child},
};
use ena::unify as ut;
use rustc_hash::FxHashMap;

use super::{collect_infer_vars, function_param_pairs};

/// Local ena key for [`InferVar`] (orphan rules keep `UnifyKey` out of
/// `baml_type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct VarKey(InferVar);

impl ut::UnifyKey for VarKey {
    type Value = VarValue;

    fn index(&self) -> u32 {
        self.0.index()
    }

    fn from_index(index: u32) -> VarKey {
        VarKey(InferVar::new(index))
    }

    fn tag() -> &'static str {
        "VarKey"
    }
}

/// What a variable IS - one total axis, from which every behavior derives
/// (the predicates below).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VarPolicy {
    /// An ordinary value variable (call instantiations, holes): demands
    /// must agree, and an unconstrained class is an error.
    #[default]
    Value,
    /// A throws-channel variable: unconstrained defaults to `never` at
    /// finalize - BAML's only defaulting rule.
    Effect,
    /// An unannotated lambda parameter: monomorphic source, initially
    /// untyped, so its first ground demand commits and later incompatible
    /// demands diagnose at their own use sites.
    LambdaParam,
    /// Element/value of an EMPTY container literal: first-demand order on
    /// disagreeing demands, and a ground `unknown` demand commits the slot
    /// to the top type.
    ContainerSlot,
    /// An empty map's key slot takes its first demand, but cannot absorb
    /// `unknown`: an erased container still needs a hashable key type.
    MapKeySlot,
}

impl VarPolicy {
    /// Whether the first ground demand commits the class, with later
    /// incompatible demands reporting at their own sites - where an
    /// ordinary var (a call instantiation) fails resolution instead.
    pub fn first_demand_commits(self) -> bool {
        matches!(
            self,
            VarPolicy::LambdaParam | VarPolicy::ContainerSlot | VarPolicy::MapKeySlot
        )
    }

    /// Whether a ground `unknown` demand commits the class to the top type.
    /// ONLY container-shaped slots absorb: committing an ordinary or
    /// lambda-parameter variable to `unknown` would poison its real
    /// solution (and launder "couldn't infer" into `unknown`).
    pub fn absorbs_unknown(self) -> bool {
        matches!(self, VarPolicy::ContainerSlot)
    }

    /// The class policy after a var-var union. `Value` is the identity; a
    /// lambda parameter absorbed into a container class takes that class's
    /// policy (its behavior set is a strict superset - real case:
    /// `let xs = []; xs.push(x)` inside a lambda unions the element slot with
    /// the parameter). An effect class joining any specialized class is not
    /// constructible under the current minting discipline (effects only ever
    /// unify with throws slots - ground, effect vars, or plain hole vars -
    /// and with the value slots invariance ties them to, which the effect
    /// default then leaves open: `InferenceContext::effect_default_keep_open`);
    /// debug-assert and keep the effect policy - a throws channel cannot
    /// afford to lose its `never` default.
    fn join(self, other: VarPolicy) -> VarPolicy {
        match (self, other) {
            (VarPolicy::Effect, VarPolicy::Effect) => VarPolicy::Effect,
            (VarPolicy::Effect, mixed) | (mixed, VarPolicy::Effect) => {
                debug_assert!(
                    matches!(mixed, VarPolicy::Value),
                    "effect class unified with a {mixed:?} class"
                );
                VarPolicy::Effect
            }
            (VarPolicy::Value, other) | (other, VarPolicy::Value) => other,
            (VarPolicy::LambdaParam, other) | (other, VarPolicy::LambdaParam) => other,
            (VarPolicy::MapKeySlot, _) | (_, VarPolicy::MapKeySlot) => VarPolicy::MapKeySlot,
            (VarPolicy::ContainerSlot, VarPolicy::ContainerSlot) => VarPolicy::ContainerSlot,
        }
    }
}

/// The state of a class with no solution yet.
#[derive(Debug, Clone, Copy, PartialEq)]
struct OpenClass {
    policy: VarPolicy,
    /// The block-scope depth the class was minted in (see
    /// [`InferenceTable::bind_scoped_param`]): a solution may mention a
    /// scoped `let type T = …` parameter only from a depth at most this.
    universe: u32,
    /// Whether the class has been related to the `Error` sentinel. The
    /// relation itself is a no-op (`Error` unifies with everything, the
    /// diagnostic for it was already reported), but the class then owes no
    /// "cannot infer" of its own: the evidence that would have determined it
    /// was the error.
    tainted: bool,
}

impl OpenClass {
    /// The class a var-var union leaves: the shallower universe, since the
    /// merged class is observable from the outer scope, and either taint.
    fn merge(self, other: OpenClass) -> OpenClass {
        OpenClass {
            policy: self.policy.join(other.policy),
            universe: self.universe.min(other.universe),
            tainted: self.tainted || other.tainted,
        }
    }
}

/// Solver state of a variable's equivalence class. Solving retires the open
/// state - a solved class IS its solution, nothing more - and a rollback of
/// the solving step restores it through the ena undo log.
#[derive(Debug, Clone, PartialEq)]
enum VarValue {
    Unsolved(OpenClass),
    Solved(Ty),
}

impl ut::UnifyValue for VarValue {
    type Error = ut::NoError;

    fn unify_values(a: &VarValue, b: &VarValue) -> Result<VarValue, ut::NoError> {
        Ok(match (a, b) {
            (VarValue::Solved(_), VarValue::Solved(_)) => unreachable!(
                "unify shallow-resolves before relating, so two solved roots never merge"
            ),
            (VarValue::Solved(ty), VarValue::Unsolved(_))
            | (VarValue::Unsolved(_), VarValue::Solved(ty)) => VarValue::Solved(ty.clone()),
            (VarValue::Unsolved(a), VarValue::Unsolved(b)) => VarValue::Unsolved(a.merge(*b)),
        })
    }
}

/// `left` and `right` zipped, when they are equally long.
fn zip_equal(left: &[Ty], right: &[Ty]) -> Option<Vec<(Ty, Ty)>> {
    (left.len() == right.len()).then(|| left.iter().cloned().zip(right.iter().cloned()).collect())
}

/// The child pairs of two types with the same INVARIANT constructor (class,
/// list, map, future, tuple), which are related exactly when every pair is
/// equal. `None` for any other pair of heads.
pub(super) fn invariant_child_pairs(left: &Ty, right: &Ty) -> Option<Vec<(Ty, Ty)>> {
    match (left.kind(), right.kind()) {
        (InferTy::Class(l_name, l_args), InferTy::Class(r_name, r_args)) if l_name == r_name => {
            zip_equal(l_args, r_args)
        }
        (InferTy::List(l), InferTy::List(r)) => Some(vec![(l.clone(), r.clone())]),
        (InferTy::Tuple(l), InferTy::Tuple(r)) => zip_equal(l, r),
        (InferTy::Map { key: lk, value: lv }, InferTy::Map { key: rk, value: rv }) => {
            Some(vec![(lk.clone(), rk.clone()), (lv.clone(), rv.clone())])
        }
        (InferTy::Future(lv, le), InferTy::Future(rv, re)) => {
            Some(vec![(lv.clone(), rv.clone()), (le.clone(), re.clone())])
        }
        _ => None,
    }
}

/// The child pairs that must be equal for two types with the same constructor
/// to be: [`invariant_child_pairs`], and for interfaces and functions every
/// component. A function's required parameters pair by position whatever they
/// are called, its optional ones by name. `None` when the heads differ, and
/// for unions, which are sets.
pub(super) fn equal_child_pairs(left: &Ty, right: &Ty) -> Option<Vec<(Ty, Ty)>> {
    match (left.kind(), right.kind()) {
        (InferTy::Interface(ln, la, l_pins), InferTy::Interface(rn, ra, r_pins))
            if ln == rn
                && l_pins.len() == r_pins.len()
                && l_pins.iter().zip(r_pins).all(|((l, _), (r, _))| l == r) =>
        {
            let mut pairs = zip_equal(la, ra)?;
            let pins = l_pins.iter().zip(r_pins);
            pairs.extend(pins.map(|((_, l), (_, r))| (l.clone(), r.clone())));
            Some(pairs)
        }
        (
            InferTy::Function {
                params: lp,
                ret: lr,
                throws: le,
            },
            InferTy::Function {
                params: rp,
                ret: rr,
                throws: re,
            },
        ) if lp.len() == rp.len() => {
            let mut pairs = function_param_pairs(rp, lp)?;
            pairs.push((lr.clone(), rr.clone()));
            pairs.push((le.clone(), re.clone()));
            Some(pairs)
        }
        _ => invariant_child_pairs(left, right),
    }
}

/// A structural mismatch: the innermost pair of types that failed to unify.
/// `escaped` names the block-scoped parameter when the failure is a
/// solution that would leave its block (`right` mentions it; `left` is the
/// variable), rather than a shape mismatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnifyError {
    pub left: Ty,
    pub right: Ty,
    pub escaped: Option<ParamTy>,
}

/// One deposited bound and where it was deposited: the expression the
/// relation was checked at, when the road had one (a pattern walk has
/// none). A bound that turns out to carry a block-scoped parameter past
/// its block is reported at its anchor.
#[derive(Debug, Clone, PartialEq)]
pub struct Bound {
    pub ty: Ty,
    pub anchor: Option<ExprId>,
}

/// Sub-constraint evidence accumulated on an unsolved variable's class:
/// lower bounds are values flowing INTO the variable, upper bounds are
/// contexts it flows into. Resolution derives the solution from these
/// (the maximum lower, checked against the uppers).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VarBounds {
    pub lowers: Vec<Bound>,
    pub uppers: Vec<Bound>,
}

impl VarBounds {
    /// Every bound, lowers first.
    pub fn iter(&self) -> impl Iterator<Item = &Bound> {
        self.lowers.iter().chain(&self.uppers)
    }
}

/// Bounds per CLASS, keyed by the root's index. Shared twice over: a
/// snapshot holds the whole ledger, and a caller holds one class's bounds
/// while it relates them, so a write copies only what somebody still holds.
type BoundLedger = Rc<FxHashMap<u32, Rc<VarBounds>>>;

/// A revertible point in the table's history; see
/// [`InferenceTable::snapshot`]. With the ena undo log, which covers the
/// union-find and every class's `OpenClass`, the bound ledger is the whole
/// of the table's state, so nothing survives a rollback.
pub struct Snapshot {
    vars: ut::Snapshot<ut::InPlace<VarKey>>,
    bounds: BoundLedger,
    /// The scope depth the snapshot was taken at. Not restored - a probe is
    /// expected to open and close scopes symmetrically, and the rollback
    /// asserts it did.
    universe: u32,
}

#[derive(Default)]
pub struct InferenceTable {
    vars: ut::InPlaceUnificationTable<VarKey>,
    bounds: BoundLedger,
    /// The current block-scope depth: how many `let type T = …` bindings are
    /// open. Fresh variables record it; see
    /// [`InferenceTable::bind_scoped_param`]. Not part of a snapshot: the
    /// walk opens and closes scopes symmetrically inside any probe.
    universe: u32,
    /// The depth each scoped parameter was bound at, by parameter index.
    /// It needs no rollback either: a probe closes the scopes it opens, and
    /// a closed parameter stays registered at a depth nothing reaches.
    scoped_params: FxHashMap<u32, u32>,
}

impl InferenceTable {
    pub fn new() -> InferenceTable {
        InferenceTable::default()
    }

    /// Allocates a fresh, unconstrained VALUE variable.
    pub fn new_var(&mut self) -> InferVar {
        self.new_var_of(VarPolicy::Value)
    }

    pub fn new_var_of(&mut self, policy: VarPolicy) -> InferVar {
        self.vars
            .new_key(VarValue::Unsolved(OpenClass {
                policy,
                universe: self.universe,
                tainted: false,
            }))
            .0
    }

    /// The state of `var`'s class while it is open.
    fn open_class(&mut self, var: InferVar) -> Option<OpenClass> {
        match self.vars.probe_value(VarKey(var)) {
            VarValue::Unsolved(class) => Some(class),
            VarValue::Solved(_) => None,
        }
    }

    /// Changes the state of `var`'s class; a solved class is left alone. The
    /// result is [merged](OpenClass::merge) into the old state, so `update`
    /// can only move it the way a var-var union could.
    fn update_open(&mut self, var: InferVar, update: impl FnOnce(&mut OpenClass)) {
        let Some(class) = self.open_class(var) else {
            return;
        };
        let mut updated = class;
        update(&mut updated);
        if updated != class {
            self.vars
                .union_value(VarKey(var), VarValue::Unsolved(updated));
        }
    }

    /// The root of every open class with its state, in index order.
    fn open_classes(&mut self) -> Vec<(InferVar, OpenClass)> {
        let len = u32::try_from(self.vars.len())
            .unwrap_or_else(|_| unreachable!("ena keys are u32-indexed"));
        (0..len)
            .map(InferVar::new)
            .filter_map(|var| {
                if self.vars.find(VarKey(var)) != VarKey(var) {
                    return None;
                }
                Some((var, self.open_class(var)?))
            })
            .collect()
    }

    /// Opens the scope of a block-level `let type T = …` binding: variables
    /// minted from here until the matching
    /// [`InferenceTable::close_scopes_to`] live one universe deeper and may
    /// be solved to `param`; variables minted outside may not (rustc's
    /// universe check on placeholders - an outer `let xs = []` must not
    /// become `T[]` through a push inside the block). The scope opens at
    /// the STATEMENT, not the block: a value created earlier in the same
    /// block has its type fixed at allocation, and the parameter's frame
    /// slot is bound only when the statement runs, so that value cannot
    /// carry `T` even though it dies with the block.
    ///
    /// Depths are reused: two sibling blocks each binding one parameter both
    /// open universe `n + 1`. That is sound because a universe only ever
    /// compares against the depth a parameter is registered at, and closing a
    /// scope retires its parameters to a depth no variable can reach (see
    /// [`InferenceTable::close_scopes_to`]) - so a sibling that reuses the
    /// depth cannot take the earlier block's parameter even though the two
    /// blocks opened the same number.
    pub fn bind_scoped_param(&mut self, param: &ParamTy) {
        self.universe += 1;
        let previous = self.scoped_params.insert(param.index(), self.universe);
        debug_assert!(
            previous.is_none(),
            "a statement binds its parameter once, so a depth is never overwritten"
        );
    }

    /// Closes every scope deeper than `depth`, the enclosing block's count of
    /// open bindings.
    ///
    /// A closed parameter is RETIRED rather than left at its old depth: it
    /// keeps a registration, so a later mention still counts as escaping, but
    /// at a depth deeper than any variable can be minted at, so the ordinary
    /// check refuses it for every variable - including one in a sibling block
    /// that reuses the depth this one just gave up.
    pub fn close_scopes_to(&mut self, depth: u32) {
        debug_assert!(depth <= self.universe, "scopes close innermost first");
        for registered in self.scoped_params.values_mut() {
            if *registered > depth {
                *registered = u32::MAX;
            }
        }
        self.universe = depth;
    }

    /// The root of every still-open class minted deeper than `depth`: the
    /// variables a closing block leaves behind, in index order.
    pub fn unsolved_vars_deeper_than(&mut self, depth: u32) -> Vec<InferVar> {
        self.open_classes()
            .into_iter()
            .filter(|(_, class)| class.universe > depth)
            .map(|(var, _)| var)
            .collect()
    }

    /// Moves `var`'s open class out to `depth`: the block that minted it
    /// has closed, so the class is observable from the enclosing scope and
    /// may no longer take that block's parameters as a solution. A class
    /// already at or above `depth`, or solved, is left alone.
    pub fn demote_to(&mut self, var: InferVar, depth: u32) {
        self.update_open(var, |class| class.universe = class.universe.min(depth));
    }

    /// The first block-scoped parameter in `ty` (through solved variables)
    /// that `var`'s class may not take as a solution: one bound deeper than
    /// the class was minted, or one this table never saw bound. `None` for
    /// a solved class - its solution was judged when it was made.
    pub fn escaping_scoped_param(&mut self, var: InferVar, ty: &Ty) -> Option<ParamTy> {
        // No body binds a scoped parameter in the common case, and this
        // sits on every solve and bound deposit: skip the resolution walk.
        if self.scoped_params.is_empty() {
            return None;
        }
        let universe = self.open_class(var)?.universe;
        let ty = self.resolve_completely(ty);
        super::first_scoped_param(&ty, &|param| {
            self.scoped_params
                .get(&param.index())
                .is_none_or(|depth| *depth > universe)
        })
    }

    /// Allocates a fresh variable of `policy`, as a type.
    pub fn new_var_ty_of(&mut self, policy: VarPolicy) -> Ty {
        Ty::infer_var(self.new_var_of(policy))
    }

    /// What `var`'s still-open equivalence class IS; behaviors derive
    /// from it ([`VarPolicy`]'s predicates). `None` once solved - policy
    /// retires at solution, so a solved class has none to ask about.
    pub fn unsolved_policy(&mut self, var: InferVar) -> Option<VarPolicy> {
        self.open_class(var).map(|class| class.policy)
    }

    /// [`InferenceTable::new_var`] wrapped as a type.
    pub fn new_var_ty(&mut self) -> Ty {
        Ty::infer_var(self.new_var())
    }

    /// Returns the canonical representative when `var`'s equivalence class
    /// still lacks a solution.
    pub fn unsolved_root_var(&mut self, var: InferVar) -> Option<InferVar> {
        let root = self.vars.find(VarKey(var));
        self.open_class(root.0).map(|_| root.0)
    }

    /// Marks every open class `ty` names (through solved variables) as
    /// related to the `Error` sentinel: see `OpenClass::tainted`.
    /// A solved class is left alone - its solution is its answer.
    pub fn taint_vars_in(&mut self, ty: &Ty) {
        for root in self.open_roots_in(ty) {
            self.taint_root(root);
        }
    }

    /// The roots of the open classes `ty` names (through solved
    /// variables), each once, in walk order.
    pub fn open_roots_in(&mut self, ty: &Ty) -> Vec<InferVar> {
        if !ty.has_infer() {
            return Vec::new();
        }
        let ty = self.resolve_completely(ty);
        let mut vars = Vec::new();
        collect_infer_vars(&ty, &mut vars);
        let mut roots: Vec<InferVar> = Vec::with_capacity(vars.len());
        for var in vars {
            if let Some(root) = self.unsolved_root_var(var)
                && !roots.contains(&root)
            {
                roots.push(root);
            }
        }
        roots
    }

    /// Makes `var`'s open VALUE class an EFFECT class: unconstrained, it
    /// defaults to `never` at finalize. Only a still-plain value class is
    /// promoted - a class that already took on another policy (a lambda
    /// parameter, a container slot) keeps it.
    pub fn promote_to_effect(&mut self, var: InferVar) {
        self.update_open(var, |class| {
            if class.policy == VarPolicy::Value {
                class.policy = VarPolicy::Effect;
            }
        });
    }

    /// Marks the open class rooted at `root` as related to the `Error`
    /// sentinel ([`Self::taint_vars_in`] for one class).
    pub fn taint_root(&mut self, root: InferVar) {
        self.update_open(root, |class| class.tainted = true);
    }

    /// Whether `var`'s open class was related to the `Error` sentinel. A
    /// solved class is never tainted: its solution stands on its own.
    pub fn is_tainted(&mut self, var: InferVar) -> bool {
        self.open_class(var).is_some_and(|class| class.tainted)
    }

    /// Defaults every still-unsolved effect class to `never`, except the
    /// classes of `keep_open` (a class that also holds a slot the
    /// program must determine is not an effect's to default). Returns
    /// whether any class was defaulted: a quiescence tier of the
    /// fulfillment loop, after which obligations re-run.
    pub fn default_unsolved_effects_to_never(&mut self, keep_open: &[InferVar]) -> bool {
        let keep_open: Vec<InferVar> = keep_open
            .iter()
            .map(|&var| self.vars.find(VarKey(var)).0)
            .collect();
        let mut defaulted = false;
        for (root, class) in self.open_classes() {
            if class.policy == VarPolicy::Effect && !keep_open.contains(&root) {
                self.solve(root, Ty::never());
                defaulted = true;
            }
        }
        defaulted
    }

    /// Replaces a solved variable at the ROOT of `ty` with its solution,
    /// repeatedly; never descends into children.
    pub fn shallow_resolve(&mut self, ty: &Ty) -> Ty {
        let mut ty = ty.clone();
        loop {
            let InferTy::InferVar { var, .. } = ty.kind() else {
                return ty;
            };
            match self.vars.probe_value(VarKey(*var)) {
                VarValue::Solved(solution) => ty = solution,
                VarValue::Unsolved(_) => return ty,
            }
        }
    }

    /// Substitutes every solved variable in `ty`, at any depth. Unresolved
    /// variables remain as `Infer` nodes (finalization is what
    /// replaces them).
    pub fn resolve_completely(&mut self, ty: &Ty) -> Ty {
        if !ty.has_infer() {
            return ty.clone();
        }
        let ty = self.shallow_resolve(ty);
        if !ty.has_infer() || matches!(ty.kind(), InferTy::InferVar { .. }) {
            return ty;
        }
        Ty::intern(
            ty.kind()
                .map_children(|child| self.resolve_completely(child)),
        )
    }

    /// Eagerly unifies `left` and `right` structurally, solving variables.
    /// Symmetric; errors carry the innermost mismatching pair.
    pub fn unify(&mut self, left: &Ty, right: &Ty) -> Result<(), UnifyError> {
        let left = self.shallow_resolve(left);
        let right = self.shallow_resolve(right);
        // Interning makes structural equality pointer equality.
        if left == right {
            return Ok(());
        }
        match (left.kind(), right.kind()) {
            // Error unifies with everything: a diagnostic was already emitted.
            // The other side's open classes are tainted by it, so none of them
            // owes a "cannot infer" of its own (see `OpenClass::tainted`).
            (InferTy::Error, _) => {
                self.taint_vars_in(&right);
                Ok(())
            }
            (_, InferTy::Error) => {
                self.taint_vars_in(&left);
                Ok(())
            }
            (InferTy::InferVar { var: a, .. }, InferTy::InferVar { var: b, .. }) => {
                self.unify_vars(*a, *b);
                Ok(())
            }
            (InferTy::InferVar { var, .. }, _) => self.bind(*var, &right),
            (_, InferTy::InferVar { var, .. }) => self.bind(*var, &left),
            _ => self.unify_kinds(&left, &right),
        }
    }

    /// Merges two open classes, bounds included.
    fn unify_vars(&mut self, a: InferVar, b: InferVar) {
        let root_a = self.vars.find(VarKey(a));
        let root_b = self.vars.find(VarKey(b));
        if root_a == root_b {
            return;
        }
        self.vars.union(root_a, root_b);
        let merged_root = self.vars.find(root_a).0;
        let ledger = Rc::make_mut(&mut self.bounds);
        let bounds_a = ledger.remove(&root_a.0.index());
        let bounds_b = ledger.remove(&root_b.0.index());
        let merged = match (bounds_a, bounds_b) {
            (Some(mut merged), Some(other)) => {
                let bounds = Rc::make_mut(&mut merged);
                bounds.lowers.extend_from_slice(&other.lowers);
                bounds.uppers.extend_from_slice(&other.uppers);
                merged
            }
            (Some(only), None) | (None, Some(only)) => only,
            (None, None) => return,
        };
        ledger.insert(merged_root.index(), Rc::clone(&merged));
        // The merged class took the shallower universe; every variable its
        // bounds carry is observable through it now.
        for bound in merged.iter() {
            self.generalize_into(merged_root, &bound.ty);
        }
    }

    /// Opens a revertible point: relate freely, then discard the attempt with
    /// [`InferenceTable::rollback_to`] or keep it with
    /// [`InferenceTable::commit`].
    pub fn snapshot(&mut self) -> Snapshot {
        Snapshot {
            vars: self.vars.snapshot(),
            universe: self.universe,
            bounds: Rc::clone(&self.bounds),
        }
    }

    pub fn rollback_to(&mut self, snapshot: Snapshot) {
        debug_assert_eq!(
            self.universe, snapshot.universe,
            "a probe must leave the scope depth it found: nothing it relates \
             can outlive it, so an unbalanced scope would strand variables at \
             a depth no block will close"
        );
        self.vars.rollback_to(snapshot.vars);
        self.bounds = snapshot.bounds;
    }

    /// Keeps everything since `snapshot`.
    pub fn commit(&mut self, snapshot: Snapshot) {
        self.vars.commit(snapshot.vars);
    }

    /// Records a lower bound (a value flowing into the variable), deposited
    /// at `anchor`.
    pub fn add_lower_bound(&mut self, var: InferVar, ty: Ty, anchor: Option<ExprId>) {
        self.generalize_into(var, &ty);
        self.bounds_mut(var).lowers.push(Bound { ty, anchor });
    }

    /// Records an upper bound (a context the variable flows into),
    /// deposited at `anchor`.
    pub fn add_upper_bound(&mut self, var: InferVar, ty: Ty, anchor: Option<ExprId>) {
        self.generalize_into(var, &ty);
        self.bounds_mut(var).uppers.push(Bound { ty, anchor });
    }

    fn bounds_mut(&mut self, var: InferVar) -> &mut VarBounds {
        let root = self.vars.find(VarKey(var)).0.index();
        Rc::make_mut(Rc::make_mut(&mut self.bounds).entry(root).or_default())
    }

    /// rustc's generalizer at a relation: once `ty` is a bound or the
    /// solution of `var`'s class, every open variable inside it is
    /// observable through that class, so it may take no block-scoped
    /// parameter the class may not. Each is lowered to the class's
    /// universe, and so is everything that can flow into it (the open
    /// variables in its own bounds, transitively): a value reaches an
    /// outer class through any of them, and the universe check at its
    /// eventual solve is what refuses the parameter, at the deposit's
    /// anchor. A var-var union keeps the shallower depth for the same
    /// reason. Universes only differ while some binding is open, so the
    /// walk is skipped otherwise.
    fn generalize_into(&mut self, var: InferVar, ty: &Ty) {
        if self.scoped_params.is_empty() {
            return;
        }
        let Some(OpenClass { universe, .. }) = self.open_class(var) else {
            return;
        };
        let mut worklist = Vec::new();
        collect_infer_vars(&self.resolve_completely(ty), &mut worklist);
        while let Some(inner) = worklist.pop() {
            // A class already this shallow has been through here, or was
            // generalized when it received its own bounds.
            if self
                .open_class(inner)
                .is_none_or(|class| class.universe <= universe)
            {
                continue;
            }
            self.demote_to(inner, universe);
            for bound in self.var_bounds(inner).iter() {
                collect_infer_vars(&self.resolve_completely(&bound.ty), &mut worklist);
            }
        }
    }

    /// The accumulated bounds of `var`'s equivalence class (empty when
    /// none). Structural-resolution input.
    pub fn var_bounds(&mut self, var: InferVar) -> Rc<VarBounds> {
        let root = self.vars.find(VarKey(var)).0.index();
        self.bounds.get(&root).cloned().unwrap_or_default()
    }

    /// Bounds accumulated on classes that DIRECT unification has since
    /// solved, as `(solution, bounds)` pairs; the ledger entries are
    /// removed. Binding a variable must discharge its pending evidence by
    /// replay (the engine re-drives each bound against the solution),
    /// never by dropping it.
    pub fn take_solved_class_bounds(&mut self) -> Vec<(Ty, VarBounds)> {
        let solved: Vec<(u32, Ty)> = self
            .bounds
            .keys()
            .filter_map(
                |&root| match self.vars.probe_value(VarKey(InferVar::new(root))) {
                    VarValue::Solved(solution) => Some((root, solution)),
                    VarValue::Unsolved(_) => None,
                },
            )
            .collect();
        if solved.is_empty() {
            return Vec::new();
        }
        let ledger = Rc::make_mut(&mut self.bounds);
        solved
            .into_iter()
            .map(|(root, solution)| {
                let bounds = ledger.remove(&root).unwrap_or_default();
                (solution, Rc::unwrap_or_clone(bounds))
            })
            .collect()
    }

    /// Every still-unsolved class that has accumulated bounds, as
    /// `(representative var, bounds)`, in index order. Resolution input.
    pub fn unsolved_bounded_vars(&mut self) -> Vec<(InferVar, Rc<VarBounds>)> {
        let mut out: Vec<(InferVar, Rc<VarBounds>)> = self
            .bounds
            .iter()
            .filter_map(|(&root, bounds)| {
                let var = InferVar::new(root);
                match self.vars.probe_value(VarKey(var)) {
                    VarValue::Unsolved(_) => Some((var, Rc::clone(bounds))),
                    VarValue::Solved(_) => None,
                }
            })
            .collect();
        out.sort_unstable_by_key(|(var, _)| var.index());
        out
    }

    /// Whether `var`'s class already carries a solution. Resolution
    /// passes iterate a var list collected up front, and a
    /// generalization step can ALIAS two listed vars mid-pass - the
    /// later var must be re-checked before acting on it (rustc's
    /// shallow-resolve-before-relating discipline).
    pub fn is_solved(&mut self, var: InferVar) -> bool {
        self.open_class(var).is_none()
    }

    /// Solves `var := ty` directly (resolution-time binding; unlike
    /// [`InferenceTable::unify`] this performs no occurs check because the
    /// solution was derived from resolved bounds).
    pub fn solve(&mut self, var: InferVar, ty: Ty) {
        self.generalize_into(var, &ty);
        self.vars.union_value(VarKey(var), VarValue::Solved(ty));
    }

    /// Solves `var := ty` after the occurs and universe checks.
    fn bind(&mut self, var: InferVar, ty: &Ty) -> Result<(), UnifyError> {
        let refuse = |escaped| {
            Err(UnifyError {
                left: Ty::infer_var(var),
                right: ty.clone(),
                escaped,
            })
        };
        if self.occurs(var, ty) {
            return refuse(None);
        }
        if let Some(param) = self.escaping_scoped_param(var, ty) {
            return refuse(Some(param));
        }
        self.solve(var, ty.clone());
        Ok(())
    }

    /// Whether `var`'s equivalence class occurs anywhere inside `ty`
    /// (resolving through solved variables). Binding on occurrence would
    /// build an infinite type.
    fn occurs(&mut self, var: InferVar, ty: &Ty) -> bool {
        if !ty.has_infer() {
            return false;
        }
        let ty = self.shallow_resolve(ty);
        if let InferTy::InferVar { var: inner, .. } = ty.kind() {
            return self.vars.unioned(VarKey(*inner), VarKey(var));
        }
        let mut found = false;
        for_each_child(ty.kind(), |child| {
            found = found || self.occurs(var, child);
        });
        found
    }

    /// Structural unification of two non-var, non-equal heads: the same
    /// constructor ([`equal_child_pairs`]) recurses on children; anything else
    /// is a mismatch. Leaf pairs never match here - equal leaves were caught by
    /// pointer equality in [`InferenceTable::unify`].
    fn unify_kinds(&mut self, left: &Ty, right: &Ty) -> Result<(), UnifyError> {
        let pairs = match (left.kind(), right.kind()) {
            (InferTy::Union(l), InferTy::Union(r)) => zip_equal(l, r),
            _ => equal_child_pairs(left, right),
        };
        let Some(pairs) = pairs else {
            return Err(UnifyError {
                left: left.clone(),
                right: right.clone(),
                escaped: None,
            });
        };
        for (l, r) in pairs {
            self.unify(&l, &r)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn fresh_vars_are_distinct_and_unsolved() {
        let mut table = InferenceTable::new();
        let a = table.new_var_ty();
        let b = table.new_var_ty();
        assert_ne!(a, b);
        assert_eq!(table.shallow_resolve(&a), a);
    }

    #[test]
    fn unsolved_root_var_tracks_equivalence_classes() {
        let mut table = InferenceTable::new();
        let a = table.new_var();
        let b = table.new_var();
        assert_ne!(table.unsolved_root_var(a), table.unsolved_root_var(b));

        table.unify(&Ty::infer_var(a), &Ty::infer_var(b)).unwrap();
        assert_eq!(table.unsolved_root_var(a), table.unsolved_root_var(b));

        table.unify(&Ty::infer_var(a), &Ty::int()).unwrap();
        assert_eq!(table.unsolved_root_var(a), None);
        assert_eq!(table.unsolved_root_var(b), None);
    }

    #[test]
    fn binding_a_var_solves_it() {
        let mut table = InferenceTable::new();
        let a = table.new_var_ty();
        table.unify(&a, &Ty::int()).unwrap();
        assert_eq!(table.shallow_resolve(&a), Ty::int());
    }

    #[test]
    fn var_var_union_shares_the_solution() {
        let mut table = InferenceTable::new();
        let a = table.new_var_ty();
        let b = table.new_var_ty();
        table.unify(&a, &b).unwrap();
        table.unify(&b, &Ty::string()).unwrap();
        assert_eq!(table.shallow_resolve(&a), Ty::string());
    }

    #[test]
    fn structural_unification_decomposes_and_solves() {
        let mut table = InferenceTable::new();
        let elem = table.new_var_ty();
        table
            .unify(&Ty::list(elem.clone()), &Ty::list(Ty::int()))
            .unwrap();
        assert_eq!(table.shallow_resolve(&elem), Ty::int());

        let err = table
            .unify(&Ty::list(Ty::int()), &Ty::list(Ty::string()))
            .unwrap_err();
        assert_eq!(
            err,
            UnifyError {
                left: Ty::int(),
                right: Ty::string(),
                escaped: None,
            }
        );
    }

    #[test]
    fn known_var_unifies_through_its_solution() {
        let mut table = InferenceTable::new();
        let a = table.new_var_ty();
        let b = table.new_var_ty();
        table.unify(&a, &Ty::int()).unwrap();
        table.unify(&b, &Ty::int()).unwrap();
        // Both known: relate the solutions, never merge known roots.
        table.unify(&a, &b).unwrap();
        assert!(table.unify(&a, &Ty::string()).is_err());
    }

    #[test]
    fn occurs_check_rejects_infinite_types() {
        let mut table = InferenceTable::new();
        let a = table.new_var_ty();
        assert!(table.unify(&a, &Ty::list(a.clone())).is_err());
        // Also through a chain: ?b := ?a, ?a = List(?b).
        let b = table.new_var_ty();
        table.unify(&a, &b).unwrap();
        assert!(table.unify(&a, &Ty::list(b.clone())).is_err());
    }

    #[test]
    fn error_unifies_with_anything() {
        let mut table = InferenceTable::new();
        let a = table.new_var_ty();
        table.unify(&Ty::error(), &Ty::int()).unwrap();
        table.unify(&a, &Ty::error()).unwrap();
        // The var stays unsolved rather than being poisoned with Error.
        assert_eq!(table.shallow_resolve(&a), a);
    }

    #[test]
    fn error_taints_the_open_classes_it_relates_to() {
        let mut table = InferenceTable::new();
        let a = table.new_var();
        let elem = table.new_var();
        let untouched = table.new_var();
        assert!(!table.is_tainted(a));
        table.unify(&Ty::infer_var(a), &Ty::error()).unwrap();
        assert!(table.is_tainted(a));
        // Nested: the error relates to a type that names the class.
        table
            .unify(&Ty::error(), &Ty::list(Ty::infer_var(elem)))
            .unwrap();
        assert!(table.is_tainted(elem));
        assert!(!table.is_tainted(untouched));
        // The taint is a property of the open class: an alias sees it,
        // and a solution retires it.
        let alias = table.new_var();
        table
            .unify(&Ty::infer_var(alias), &Ty::infer_var(a))
            .unwrap();
        assert!(table.is_tainted(alias));
        table.unify(&Ty::infer_var(a), &Ty::int()).unwrap();
        assert!(!table.is_tainted(a));
    }

    #[test]
    fn var_var_union_keeps_either_taint() {
        let mut table = InferenceTable::new();
        let clean = table.new_var();
        let dirty = table.new_var();
        table.unify(&Ty::infer_var(dirty), &Ty::error()).unwrap();
        table
            .unify(&Ty::infer_var(clean), &Ty::infer_var(dirty))
            .unwrap();
        assert!(table.is_tainted(clean));
        assert!(table.is_tainted(dirty));
    }

    #[test]
    fn rollback_reverts_taint() {
        let mut table = InferenceTable::new();
        let a = table.new_var();
        let snapshot = table.snapshot();
        table.unify(&Ty::infer_var(a), &Ty::error()).unwrap();
        assert!(table.is_tainted(a));
        table.rollback_to(snapshot);
        assert!(!table.is_tainted(a));
    }

    #[test]
    fn resolve_completely_folds_nested_solutions() {
        let mut table = InferenceTable::new();
        let elem = table.new_var_ty();
        let ty = Ty::list(Ty::union([Ty::int(), elem.clone()]));
        table.unify(&elem, &Ty::string()).unwrap();
        let resolved = table.resolve_completely(&ty);
        assert_eq!(resolved, Ty::list(Ty::union([Ty::int(), Ty::string()])));
        assert!(!resolved.has_infer());
    }

    fn class(name: &str, args: impl IntoIterator<Item = Ty>) -> Ty {
        use baml_type::Name;
        Ty::intern(InferTy::Class(
            crate::test_heads::local(Name::new(name)),
            args.into_iter().collect(),
        ))
    }

    fn map(key: Ty, value: Ty) -> Ty {
        Ty::intern(InferTy::Map { key, value })
    }

    fn func(params: impl IntoIterator<Item = Ty>, ret: Ty, throws: Ty) -> Ty {
        use baml_type::interned::InferFunctionParamTy;
        Ty::intern(InferTy::Function {
            params: params
                .into_iter()
                .map(|ty| InferFunctionParamTy::required(None, ty))
                .collect(),
            ret,
            throws,
        })
    }

    #[test]
    fn vars_solve_through_deep_nesting() {
        // Map<?k, List<Box<?e>>> = Map<string, List<Box<int | null>>>
        let mut table = InferenceTable::new();
        let k = table.new_var_ty();
        let e = table.new_var_ty();
        let left = map(k.clone(), Ty::list(class("Box", [e.clone()])));
        let right = map(
            Ty::string(),
            Ty::list(class("Box", [Ty::union([Ty::int(), Ty::null()])])),
        );
        table.unify(&left, &right).unwrap();
        assert_eq!(table.shallow_resolve(&k), Ty::string());
        assert_eq!(
            table.shallow_resolve(&e),
            Ty::union([Ty::int(), Ty::null()])
        );
        assert_eq!(table.resolve_completely(&left), right);
    }

    #[test]
    fn union_members_solve_positionally() {
        // (int | ?a | ?b) = (int | string | bool), including a nested union
        // member: List(int | (string | ?x)) = List(int | (string | bool)).
        let mut table = InferenceTable::new();
        let a = table.new_var_ty();
        let b = table.new_var_ty();
        table
            .unify(
                &Ty::union([Ty::int(), a.clone(), b.clone()]),
                &Ty::union([Ty::int(), Ty::string(), Ty::bool()]),
            )
            .unwrap();
        assert_eq!(table.shallow_resolve(&a), Ty::string());
        assert_eq!(table.shallow_resolve(&b), Ty::bool());

        let x = table.new_var_ty();
        let nested_left = Ty::list(Ty::union([Ty::int(), Ty::union([Ty::string(), x.clone()])]));
        let nested_right = Ty::list(Ty::union([
            Ty::int(),
            Ty::union([Ty::string(), Ty::bool()]),
        ]));
        table.unify(&nested_left, &nested_right).unwrap();
        assert_eq!(table.shallow_resolve(&x), Ty::bool());
    }

    /// The table relates unions positionally, so a reordered but equal union
    /// is a mismatch here: a ground pair is the oracle's to judge
    /// (`eq_piece`) and never reaches the table.
    #[test]
    fn reordered_unions_do_not_unify() {
        let mut table = InferenceTable::new();
        assert!(
            table
                .unify(
                    &Ty::union([Ty::int(), Ty::string()]),
                    &Ty::union([Ty::string(), Ty::int()]),
                )
                .is_err()
        );
    }

    #[test]
    fn repeated_var_constrains_both_positions() {
        // Pair<?a, ?a> = Pair<int, ?b>: the second position relates the
        // now-solved ?a against ?b, so ?b := int.
        let mut table = InferenceTable::new();
        let a = table.new_var_ty();
        let b = table.new_var_ty();
        table
            .unify(
                &class("Pair", [a.clone(), a]),
                &class("Pair", [Ty::int(), b.clone()]),
            )
            .unwrap();
        assert_eq!(table.shallow_resolve(&b), Ty::int());
        // And a later contradiction on either alias is caught.
        assert!(table.unify(&b, &Ty::string()).is_err());
    }

    #[test]
    fn diamond_of_var_unions_resolves_from_one_binding() {
        let mut table = InferenceTable::new();
        let vars: Vec<Ty> = (0..6).map(|_| table.new_var_ty()).collect();
        // Chain pairs, then cross-link into a diamond, then bind one end.
        table.unify(&vars[0], &vars[1]).unwrap();
        table.unify(&vars[2], &vars[3]).unwrap();
        table.unify(&vars[4], &vars[5]).unwrap();
        table.unify(&vars[1], &vars[2]).unwrap();
        table.unify(&vars[3], &vars[4]).unwrap();
        table.unify(&vars[5], &Ty::never()).unwrap();
        for var in &vars {
            assert_eq!(table.shallow_resolve(var), Ty::never());
        }
    }

    #[test]
    fn var_bound_to_composite_containing_other_vars() {
        // ?b = List(?a); ?b = List(int) => ?a := int, and a type mentioning
        // ?b resolves through both hops.
        let mut table = InferenceTable::new();
        let a = table.new_var_ty();
        let b = table.new_var_ty();
        table.unify(&b, &Ty::list(a.clone())).unwrap();
        table.unify(&b, &Ty::list(Ty::int())).unwrap();
        assert_eq!(table.shallow_resolve(&a), Ty::int());
        let wrapper = map(Ty::string(), Ty::union([b.clone(), Ty::null()]));
        assert_eq!(
            table.resolve_completely(&wrapper),
            map(Ty::string(), Ty::union([Ty::list(Ty::int()), Ty::null()]))
        );
    }

    #[test]
    fn function_types_solve_params_ret_and_throws() {
        let mut table = InferenceTable::new();
        let p = table.new_var_ty();
        let r = table.new_var_ty();
        let e = table.new_var_ty();
        table
            .unify(
                &func([p.clone(), Ty::string()], r.clone(), e.clone()),
                &func([Ty::int(), Ty::string()], Ty::bool(), Ty::never()),
            )
            .unwrap();
        assert_eq!(table.shallow_resolve(&p), Ty::int());
        assert_eq!(table.shallow_resolve(&r), Ty::bool());
        assert_eq!(table.shallow_resolve(&e), Ty::never());
        // Arity mismatch is a head mismatch, not a partial solve.
        assert!(
            table
                .unify(
                    &func([Ty::int()], Ty::int(), Ty::never()),
                    &func([Ty::int(), Ty::int()], Ty::int(), Ty::never())
                )
                .is_err()
        );
    }

    #[test]
    fn occurs_check_rejects_deeply_buried_cycles() {
        // ?a = Map<string, List<(int | Box<?a>)>> must be rejected, however
        // deep the occurrence and even through an aliased var.
        let mut table = InferenceTable::new();
        let a = table.new_var_ty();
        let alias = table.new_var_ty();
        table.unify(&a, &alias).unwrap();
        let cyclic = map(
            Ty::string(),
            Ty::list(Ty::union([Ty::int(), class("Box", [alias.clone()])])),
        );
        assert!(table.unify(&a, &cyclic).is_err());
    }

    #[test]
    fn hundred_levels_of_nesting_unify_and_resolve() {
        let mut table = InferenceTable::new();
        let core = table.new_var_ty();
        let mut left = core.clone();
        let mut right = Ty::union([Ty::int(), Ty::string()]);
        let expected_core = right.clone();
        for _ in 0..100 {
            left = Ty::list(left);
            right = Ty::list(right);
        }
        table.unify(&left, &right).unwrap();
        assert_eq!(table.shallow_resolve(&core), expected_core);
        assert_eq!(table.resolve_completely(&left), right);
    }

    #[test]
    fn nested_probes_roll_back_independently() {
        let mut table = InferenceTable::new();
        let a = table.new_var_ty();
        let b = table.new_var_ty();
        let outer = table.snapshot();
        table.unify(&a, &Ty::int()).unwrap();
        // The inner probe must roll back only its own work.
        let inner = table.snapshot();
        table.unify(&b, &Ty::string()).unwrap();
        table.rollback_to(inner);
        assert_eq!(table.shallow_resolve(&b), b, "inner rollback");
        assert_eq!(table.shallow_resolve(&a), Ty::int(), "outer intact");
        table.rollback_to(outer);
        assert_eq!(table.shallow_resolve(&a), a, "outer rollback");
        assert_eq!(table.shallow_resolve(&b), b);
    }

    #[test]
    fn resolution_is_idempotent_and_identity_on_var_free_types() {
        let mut table = InferenceTable::new();
        let e = table.new_var_ty();
        let ty = Ty::list(Ty::union([Ty::int(), e.clone()]));
        table.unify(&e, &Ty::string()).unwrap();
        let once = table.resolve_completely(&ty);
        let twice = table.resolve_completely(&once);
        assert_eq!(once, twice);
        // Var-free input returns the same interned handle, no rebuild.
        let ground = map(Ty::string(), Ty::list(Ty::bool()));
        assert_eq!(table.resolve_completely(&ground), ground);
    }

    #[test]
    fn rollback_reverts_var_kinds_with_their_indices() {
        // A rolled-back probe frees its variable indices for reuse. The
        // kind must be freed WITH the index: when it lived in side tables,
        // the fresh value variable below inherited the dead effect var's
        // kind and was silently defaulted to `never`.
        let mut table = InferenceTable::new();
        let snapshot = table.snapshot();
        let _effect = table.new_var_ty_of(VarPolicy::Effect);
        table.rollback_to(snapshot);

        let value = table.new_var_ty();
        table.default_unsolved_effects_to_never(&[]);
        assert_eq!(
            table.shallow_resolve(&value),
            value,
            "a value variable reusing a rolled-back effect var's index must not default"
        );

        let snapshot = table.snapshot();
        let _slot = table.new_var_ty_of(VarPolicy::ContainerSlot);
        table.rollback_to(snapshot);
        let plain = table.new_var();
        assert_eq!(table.unsolved_policy(plain), Some(VarPolicy::Value));
    }

    #[test]
    fn an_effect_class_is_kept_open_by_any_of_its_variables() {
        let mut table = InferenceTable::new();
        let vars = [table.new_var(), table.new_var()];
        let [slot, effect] = vars.map(Ty::infer_var);
        table.unify(&slot, &effect).unwrap();
        table.promote_to_effect(vars[1]);
        for var in vars {
            assert!(!table.default_unsolved_effects_to_never(&[var]));
        }
        assert!(table.default_unsolved_effects_to_never(&[]));
    }

    #[test]
    fn policy_joins_over_unions_and_retires_at_solution() {
        let mut table = InferenceTable::new();
        let slot = table.new_var_ty_of(VarPolicy::ContainerSlot);
        let plain = table.new_var_ty();
        // Unioning a plain var into a container-slot class adopts the
        // class's policy (`Value` is the join identity).
        table.unify(&slot, &plain).unwrap();
        let InferTy::InferVar { var: plain_var, .. } = plain.kind().clone() else {
            unreachable!("fresh var");
        };
        assert_eq!(
            table.unsolved_policy(plain_var),
            Some(VarPolicy::ContainerSlot)
        );
        // Solving retires the policy: a solved class IS its solution.
        table.unify(&plain, &Ty::int()).unwrap();
        assert_eq!(table.unsolved_policy(plain_var), None);
        // A rollback of the solving step restores it, policy included.
        let mut table = InferenceTable::new();
        let slot = table.new_var_ty_of(VarPolicy::ContainerSlot);
        let InferTy::InferVar { var, .. } = slot.kind().clone() else {
            unreachable!("fresh var");
        };
        let snapshot = table.snapshot();
        table.unify(&slot, &Ty::int()).unwrap();
        assert_eq!(table.unsolved_policy(var), None);
        table.rollback_to(snapshot);
        assert_eq!(table.unsolved_policy(var), Some(VarPolicy::ContainerSlot));
    }

    #[test]
    fn lambda_param_joining_container_slot_takes_the_stronger_policy() {
        // `let xs = []; xs.push(x)` inside a lambda: the element slot and
        // the parameter var union, and the class must keep BOTH behaviors
        // (first-demand order AND unknown absorption).
        let mut table = InferenceTable::new();
        let param = table.new_var_ty_of(VarPolicy::LambdaParam);
        let slot = table.new_var_ty_of(VarPolicy::ContainerSlot);
        table.unify(&param, &slot).unwrap();
        let InferTy::InferVar { var, .. } = param.kind().clone() else {
            unreachable!("fresh var");
        };
        let policy = table.unsolved_policy(var).expect("still open");
        assert_eq!(policy, VarPolicy::ContainerSlot);
        assert!(policy.first_demand_commits());
        assert!(policy.absorbs_unknown());
    }

    #[test]
    fn a_scoped_parameter_solves_only_variables_minted_in_its_scope() {
        let mut table = InferenceTable::new();
        let outer = table.new_var();
        let param = ParamTy::new(
            super::super::SCOPED_PARAM_BIT | 7,
            baml_type::Name::new("T"),
        );
        let scoped = Ty::intern(InferTy::TypeVar(param.clone()));

        table.bind_scoped_param(&param);
        let inner = table.new_var();
        // Minted inside the binding's scope: may take the parameter.
        table.unify(&Ty::infer_var(inner), &scoped).unwrap();
        assert_eq!(table.shallow_resolve(&Ty::infer_var(inner)), scoped);
        // Minted outside: may not, even under a constructor, and stays open.
        let err = table
            .unify(&Ty::infer_var(outer), &Ty::list(scoped.clone()))
            .unwrap_err();
        assert_eq!(err.escaped.as_ref(), Some(&param));
        assert!(table.unsolved_root_var(outer).is_some());
        assert_eq!(
            table.escaping_scoped_param(outer, &Ty::list(scoped.clone())),
            Some(param.clone())
        );
        assert_eq!(table.escaping_scoped_param(inner, &scoped), None);

        // A var-var union is observable from the shallower scope, so the
        // merged class takes the shallower universe.
        let inner_alias = table.new_var();
        table
            .unify(&Ty::infer_var(inner_alias), &Ty::infer_var(outer))
            .unwrap();
        assert_eq!(
            table.escaping_scoped_param(inner_alias, &scoped),
            Some(param.clone())
        );

        // After the block closes, a fresh variable is outer again, and the
        // closed parameter still counts as escaping.
        table.close_scopes_to(0);
        let later = table.new_var();
        assert_eq!(
            table.escaping_scoped_param(later, &scoped),
            Some(param.clone())
        );
        // A rollback restores the universe with the rest of the var state.
        let snapshot = table.snapshot();
        table.unify(&Ty::infer_var(later), &Ty::int()).unwrap();
        table.rollback_to(snapshot);
        assert_eq!(table.escaping_scoped_param(later, &scoped), Some(param));
    }

    #[test]
    fn a_closing_block_leaves_its_open_variables_to_the_enclosing_universe() {
        let mut table = InferenceTable::new();
        let param = ParamTy::new(
            super::super::SCOPED_PARAM_BIT | 9,
            baml_type::Name::new("T"),
        );
        let scoped = Ty::intern(InferTy::TypeVar(param.clone()));
        let before = table.new_var();
        table.bind_scoped_param(&param);
        let inner = table.new_var();
        let solved = table.new_var();
        assert_eq!(table.escaping_scoped_param(inner, &scoped), None);
        assert_eq!(
            table.escaping_scoped_param(before, &scoped),
            Some(param.clone())
        );
        assert_eq!(table.unsolved_vars_deeper_than(0), vec![inner, solved]);

        // Closing: a class the block leaves open moves out, and from there
        // the closed parameter is an escape for it too.
        table.close_scopes_to(0);
        table.demote_to(inner, 0);
        assert_eq!(table.unsolved_vars_deeper_than(0), vec![solved]);
        assert_eq!(
            table.escaping_scoped_param(inner, &scoped),
            Some(param.clone())
        );
        // Demotion never lifts a class deeper or touches a solved one.
        table.demote_to(before, 0);
        assert_eq!(table.escaping_scoped_param(before, &scoped), Some(param));
        table.unify(&Ty::infer_var(solved), &Ty::int()).unwrap();
        table.demote_to(solved, 0);
        assert!(table.is_solved(solved));
        assert!(table.unsolved_vars_deeper_than(0).is_empty());
    }

    #[test]
    fn a_deposit_generalizes_the_variables_it_carries_to_the_receiving_class() {
        let mut table = InferenceTable::new();
        let outer = table.new_var();
        let outer_union = table.new_var();
        let param = ParamTy::new(
            super::super::SCOPED_PARAM_BIT | 3,
            baml_type::Name::new("T"),
        );
        let scoped = Ty::intern(InferTy::TypeVar(param.clone()));

        table.bind_scoped_param(&param);
        let inner = table.new_var();
        let carried = table.new_var();
        table.add_lower_bound(inner, Ty::infer_var(carried), None);
        // Minted inside the binding's scope: both may take the parameter.
        assert_eq!(table.escaping_scoped_param(inner, &scoped), None);
        assert_eq!(table.escaping_scoped_param(carried, &scoped), None);

        // Depositing `inner[]` into the outer class makes `inner` observable
        // from outside, and through its own bound so is `carried`: neither may
        // take the parameter any more (rustc's generalizer).
        table.add_lower_bound(outer, Ty::list(Ty::infer_var(inner)), None);
        assert_eq!(
            table.escaping_scoped_param(inner, &scoped),
            Some(param.clone())
        );
        assert_eq!(
            table.escaping_scoped_param(carried, &scoped),
            Some(param.clone())
        );

        // A SOLUTION carries its variables out the same way a bound does.
        let via_solution = table.new_var();
        assert_eq!(table.escaping_scoped_param(via_solution, &scoped), None);
        table.solve(outer, Ty::list(Ty::infer_var(via_solution)));
        assert_eq!(
            table.escaping_scoped_param(via_solution, &scoped),
            Some(param.clone())
        );

        // So does a var-var union, which takes the shallower depth: the merged
        // class's own bounds are generalized with it.
        let holder = table.new_var();
        let deep = table.new_var();
        table.add_upper_bound(holder, Ty::infer_var(deep), None);
        assert_eq!(table.escaping_scoped_param(deep, &scoped), None);
        table
            .unify(&Ty::infer_var(outer_union), &Ty::infer_var(holder))
            .unwrap();
        assert_eq!(
            table.escaping_scoped_param(deep, &scoped),
            Some(param.clone())
        );

        // Closing the scope RETIRES the parameter: a variable minted after it,
        // at the very depth a sibling block reuses, still cannot take it.
        table.close_scopes_to(0);
        let sibling_depth = table.new_var();
        table.bind_scoped_param(&ParamTy::new(
            super::super::SCOPED_PARAM_BIT | 4,
            baml_type::Name::new("U"),
        ));
        let in_sibling_block = table.new_var();
        assert_eq!(
            table.escaping_scoped_param(sibling_depth, &scoped),
            Some(param.clone())
        );
        assert_eq!(
            table.escaping_scoped_param(in_sibling_block, &scoped),
            Some(param)
        );
    }

    #[test]
    fn rollback_undoes_and_work_outside_a_probe_stays() {
        let mut table = InferenceTable::new();
        let a = table.new_var_ty();

        let snapshot = table.snapshot();
        table.unify(&a, &Ty::int()).unwrap();
        table.rollback_to(snapshot);
        assert_eq!(table.shallow_resolve(&a), a, "rollback must unsolve");

        table.unify(&a, &Ty::string()).unwrap();
        let snapshot = table.snapshot();
        let b = table.new_var_ty();
        table.unify(&b, &Ty::int()).unwrap();
        table.rollback_to(snapshot);
        assert_eq!(table.shallow_resolve(&a), Ty::string());
    }

    #[test]
    fn rollback_restores_the_bounds_a_probe_added_merged_or_took() {
        let mut table = InferenceTable::new();
        let a = table.new_var();
        let b = table.new_var();
        table.add_lower_bound(a, Ty::int(), None);
        table.add_upper_bound(b, Ty::string(), None);
        let before = table.unsolved_bounded_vars();

        let snapshot = table.snapshot();
        table.add_lower_bound(a, Ty::bool(), None);
        table.unify(&Ty::infer_var(a), &Ty::infer_var(b)).unwrap();
        let merged = table.var_bounds(b);
        assert_eq!((merged.lowers.len(), merged.uppers.len()), (2, 1));
        table.solve(a, Ty::int());
        assert_eq!(table.take_solved_class_bounds().len(), 1);
        table.rollback_to(snapshot);

        assert_eq!(table.unsolved_bounded_vars(), before);
    }
}
