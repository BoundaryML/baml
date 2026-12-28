//! Which `narrow`s of a body its type tests prove.
//!
//! A `narrow` reads a value at a smaller type than its source declares and
//! tests nothing, so something before it must have shown that the value is
//! of that type. This walks the body forward over every path and keeps, for
//! each value, the types it can still be: what its place declares, less what
//! the tests passed on the way there rule out. A `narrow` is proven when each
//! type left is a subtype of the one narrowed to.
//!
//! Only a local and the slots of a tuple in a local keep what a test showed.
//! A field, an element or a captured variable is another task's to write at
//! any time, so each read of one is a value of its declared type, whatever
//! an earlier read was.
//!
//! Subtyping and disjointness are the checker's own relations.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashMap},
};

use baml_compiler2_hir_ty::{facts::Facts, layout};
use baml_type::{DeclName, Freshness, Literal, ParamTy, Ty, normalize::TypeContext as _, typetag};

use super::{
    contract::{Site, constant_ty},
    scalar_replace::terminator_destination,
};
use crate::{
    BcuLookup, BinOp, BlockId, Constant, DeclRuntimeTy, IntrinsicOp, Local, MirFunctionBody,
    Operand, Place, Rvalue, StatementKind, SwitchKey, Terminator, TypeTest, UnaryOp,
};

/// Numbers of places of the body.
type Places = BTreeSet<usize>;
/// Numbers of what a value can still be. Empty where no value gets.
type Possible = BTreeSet<usize>;

/// The index of the type parameter last bound to each slot by the body.
type Frame = BTreeMap<u32, u32>;

/// One thing a value can be.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Member {
    /// Of this type: never a union, an alias, an enum or `bool`, each of
    /// which is its own members.
    Is(DeclRuntimeTy),
    /// Of this kind, as a test of the tag alone shows: some list, not of what.
    OfKind(SwitchKey),
    /// A tuple of this many slots, not of what.
    TupleOf(usize),
    /// Each of these at once, none of which says another: a `T` that is also
    /// a `string`, a value of one interface that is also of a second.
    All(Possible),
}

/// A `narrow` whose source can still be something else.
pub(super) struct Unproven {
    pub(super) site: Site,
    pub(super) destination: Place,
    pub(super) source: Operand,
    pub(super) to: DeclRuntimeTy,
    /// What the source can be that the type narrowed to does not hold.
    pub(super) rest: Vec<DeclRuntimeTy>,
}

fn read(operand: &Operand) -> Option<&Place> {
    match operand {
        Operand::Copy(place) | Operand::Move(place) => Some(place),
        Operand::Constant(_) => None,
    }
}

fn read_local(operand: &Operand) -> Option<Local> {
    match read(operand)? {
        Place::Local(local) => Some(*local),
        _ => None,
    }
}

/// The types met in a body, each once, with the relations between them.
struct Types<'a, 'db, L: ?Sized> {
    lookup: &'a L,
    facts: &'a Facts<'db>,
    /// The type parameters the function has a slot for, in slot order.
    params: &'a [ParamTy],
    /// Those bound in the body (`let type T = ..`) that its locals name, by
    /// index.
    scoped: HashMap<u32, ParamTy>,
    all: RefCell<Vec<Member>>,
    ids: RefCell<HashMap<Member, usize>>,
    subtypes: RefCell<HashMap<(usize, usize), bool>>,
    disjoint: RefCell<HashMap<(usize, usize), bool>>,
}

impl<'db, L: BcuLookup<'db> + ?Sized> Types<'_, 'db, L> {
    fn get(&self, id: usize) -> Member {
        self.all.borrow()[id].clone()
    }

    fn id(&self, member: Member) -> usize {
        if let Some(id) = self.ids.borrow().get(&member) {
            return *id;
        }
        let mut all = self.all.borrow_mut();
        all.push(member.clone());
        self.ids.borrow_mut().insert(member, all.len() - 1);
        all.len() - 1
    }

    fn type_id(&self, ty: &DeclRuntimeTy) -> usize {
        self.id(Member::Is(ty.clone()))
    }

    /// A value that is `member` and also `other`.
    fn both(&self, member: usize, other: usize) -> usize {
        let parts = |id: usize| match self.get(id) {
            Member::All(parts) => parts,
            _ => Possible::from([id]),
        };
        let says = |sub: usize, sup: usize| match self.get(sup) {
            Member::Is(sup) => self.is_subtype(sub, &sup),
            _ => false,
        };
        let mut all = parts(member);
        for part in parts(other) {
            if !all.iter().any(|own| says(*own, part)) {
                all.retain(|own| !says(part, *own));
                all.insert(part);
            }
        }
        match all.first() {
            Some(only) if all.len() == 1 => *only,
            _ => self.id(Member::All(all)),
        }
    }

    /// Whether every value of `member` is a `sup`, as a run-time test decides.
    fn is_subtype(&self, member: usize, sup: &DeclRuntimeTy) -> bool {
        let key = (member, self.type_id(sup));
        if let Some(known) = self.subtypes.borrow().get(&key) {
            return *known;
        }
        let checker = |sub: &DeclRuntimeTy| self.facts.is_subtype(&Ty::from(sub), &Ty::from(sup));
        let is = match self.get(member) {
            Member::Is(DeclRuntimeTy::Literal(Literal::Float(text), _))
                if text
                    .parse::<f64>()
                    .is_ok_and(|value| holds_float(sup, value.to_bits())) =>
            {
                true
            }
            Member::Is(sub) => checker(&sub),
            Member::All(parts) => parts.iter().any(|part| self.is_subtype(*part, sup)),
            Member::OfKind(_) | Member::TupleOf(_) => checker(&DeclRuntimeTy::Unknown),
        };
        self.subtypes.borrow_mut().insert(key, is);
        is
    }

    /// Whether a `narrow` may read every value of `member` at `ty`: as a
    /// supertype of it, as a tuple whose every slot reads so, or as a list or
    /// map of `unknown`s. No test finds an `int[]` to be an `unknown[]`, for
    /// one can be written what the other cannot, but a tuple is never written
    /// and lowering only reads what a pattern takes apart.
    fn reads_at(&self, member: usize, ty: &DeclRuntimeTy) -> bool {
        if self.is_subtype(member, ty) {
            return true;
        }
        let unknown = |ty: &DeclRuntimeTy| matches!(ty, DeclRuntimeTy::Unknown);
        let own = self.get(member);
        let of_kind = |tag| self.kind_matches(&own, SwitchKey::Int(tag)) == Some(true);
        match ty {
            DeclRuntimeTy::List(element) => unknown(element) && of_kind(typetag::LIST),
            DeclRuntimeTy::Map { key, value } => {
                unknown(key) && unknown(value) && of_kind(typetag::MAP)
            }
            DeclRuntimeTy::Tuple(slots) => match &own {
                Member::Is(DeclRuntimeTy::Tuple(own)) => {
                    own.len() == slots.len()
                        && own.iter().zip(slots.iter()).all(|(own, slot)| {
                            self.members(own)
                                .iter()
                                .all(|own| self.reads_at(*own, slot))
                        })
                }
                Member::All(parts) => parts.iter().any(|part| self.reads_at(*part, ty)),
                own => slots.iter().all(unknown) && self.length(own) == Some(slots.len()),
            },
            _ => false,
        }
    }

    /// Whether no value is both a `member` and a `ty`.
    fn are_disjoint(&self, member: usize, ty: &DeclRuntimeTy) -> bool {
        let key = (member, self.type_id(ty));
        if let Some(known) = self.disjoint.borrow().get(&key) {
            return *known;
        }
        let is = Member::Is(ty.clone());
        let are = match (self.get(member), ty) {
            // The checker's relation is about `==`, which an enum may make
            // true of two variants. A test tells them apart.
            (
                Member::Is(DeclRuntimeTy::EnumVariant(a, left)),
                DeclRuntimeTy::EnumVariant(b, right),
            ) => (&a, &left) != (b, right),
            (Member::Is(own), _) => {
                // Only a class can implement `Panic`, in its own body: a type
                // whose values are panics has none in common with a `string`.
                let panic = SwitchKey::Int(typetag::PANIC);
                let own_is_panic = self.kind_matches(&Member::Is(own.clone()), panic);
                let are_panics = own_is_panic.zip(self.kind_matches(&is, panic));
                are_panics.is_some_and(|(own, other)| own != other)
                    || self
                        .facts
                        .definitely_disjoint(&Ty::from(&own), &Ty::from(ty))
            }
            (Member::All(parts), _) => parts.iter().any(|part| self.are_disjoint(*part, ty)),
            (Member::OfKind(kind), _) => self.kind_matches(&is, kind) == Some(false),
            (Member::TupleOf(arity), DeclRuntimeTy::Tuple(slots)) => slots.len() != arity,
            (Member::TupleOf(_), _) => {
                self.kind_matches(&is, SwitchKey::Int(typetag::TUPLE)) == Some(false)
            }
        };
        self.disjoint.borrow_mut().insert(key, are);
        are
    }

    fn declared(&self, body: &MirFunctionBody, place: &Place) -> Possible {
        let ty = crate::dispatch::place_ty(self.lookup, body.declared(), place);
        self.members(&ty.unwrap_or(DeclRuntimeTy::Unknown))
    }

    /// `ty` as the set of types it is the union of.
    fn members(&self, ty: &DeclRuntimeTy) -> Possible {
        let mut members = Possible::new();
        self.add_members(ty, &mut Vec::new(), &mut members);
        members
    }

    fn add_members(
        &self,
        ty: &DeclRuntimeTy,
        unfolding: &mut Vec<DeclName>,
        members: &mut Possible,
    ) {
        let db = self.lookup.db();
        match ty {
            DeclRuntimeTy::Union(parts) => {
                for part in parts {
                    self.add_members(part, unfolding, members);
                }
            }
            DeclRuntimeTy::Bool => {
                for value in [false, true] {
                    members.insert(self.type_id(&DeclRuntimeTy::Literal(
                        Literal::Bool(value),
                        Freshness::Regular,
                    )));
                }
            }
            DeclRuntimeTy::Literal(literal, _) => {
                members.insert(
                    self.type_id(&DeclRuntimeTy::Literal(literal.clone(), Freshness::Regular)),
                );
            }
            DeclRuntimeTy::Enum(name) if let Some(of) = layout::enum_ref_of(db, name) => {
                for variant in layout::enum_variants(db, of) {
                    members
                        .insert(self.type_id(&DeclRuntimeTy::EnumVariant(name.clone(), variant)));
                }
            }
            DeclRuntimeTy::TypeAlias(name) if !unfolding.contains(name) => {
                let aliases = &crate::resolved_aliases_for_package(db, name.root()).0;
                let target = aliases
                    .aliases
                    .get(name)
                    .and_then(|target| baml_type::lower_to_runtime(target, aliases).ok());
                match target {
                    Some(target) => {
                        unfolding.push(name.clone());
                        self.add_members(&target, unfolding, members);
                        unfolding.pop();
                    }
                    None => {
                        members.insert(self.type_id(ty));
                    }
                }
            }
            _ => {
                members.insert(self.type_id(ty));
            }
        }
    }

    /// What a value that can be `possible` can be where `test` failed, and
    /// where it passed.
    fn sides(&self, frame: &Frame, possible: &Possible, test: &TypeTest) -> [Possible; 2] {
        // With no arguments, the test is whether the value is of the class.
        if let TypeTest::Class { class, args } = test
            && args.is_empty()
        {
            return [false, true]
                .map(|passed| self.of_kind(possible, SwitchKey::Class(*class), passed));
        }
        self.sides_of(possible, &self.tested(frame, test))
    }

    /// What a value that can be `possible` can be where it is not a
    /// `tested`, and where it is one.
    fn sides_of(&self, possible: &Possible, tested: &DeclRuntimeTy) -> [Possible; 2] {
        let failed = possible
            .iter()
            .copied()
            .filter(|member| !self.is_subtype(*member, tested))
            .collect();
        [failed, self.all_both(possible, &self.members(tested))]
    }

    /// The type `test` decides membership in, where `frame` holds what is
    /// bound.
    fn tested(&self, frame: &Frame, test: &TypeTest) -> DeclRuntimeTy {
        let resolve = |template| {
            let template = self.lookup.resolve_template(template);
            let mut slots = 0;
            template.for_each_type_arg_ref(&mut |slot| slots = slots.max(slot + 1));
            let args: Vec<DeclRuntimeTy> = (0..slots)
                .map(|slot| DeclRuntimeTy::TypeVar(self.param_in(frame, slot)))
                .collect();
            template.substitute_symbolic(&args)
        };
        let declared = |id| {
            self.lookup
                .resolve_type_def(id)
                .expect("a body names types that are declared")
        };
        match test {
            TypeTest::Class { class, args } => {
                DeclRuntimeTy::Class(declared(*class), args.iter().map(resolve).collect())
            }
            TypeTest::Enum(id) => DeclRuntimeTy::Enum(declared(*id)),
            TypeTest::Template(template) => resolve(template),
        }
    }

    /// The type parameter `slot` holds. One that no local's type names, or
    /// that differs by the path taken, is made up: it equals no other.
    fn param_in(&self, frame: &Frame, slot: u32) -> ParamTy {
        if let Some(param) = self.params.get(slot as usize) {
            return param.clone();
        }
        let index = frame.get(&slot).copied().unwrap_or(u32::MAX - slot);
        self.scoped
            .get(&index)
            .cloned()
            .unwrap_or_else(|| ParamTy::new(index, baml_base::Name::new("_")))
    }

    /// What `possible` can be past a test on a value's kind: each member of
    /// that kind where the test `passed`, each of another where it did not.
    /// A member whose kind is not known stays, and is also of the kind where
    /// the test passed.
    fn of_kind(&self, possible: &Possible, key: SwitchKey, passed: bool) -> Possible {
        let mut left = Possible::new();
        for &member in possible {
            match self.kind_matches(&self.get(member), key) {
                Some(matches) if matches != passed => {}
                None if passed => match self.only_type_of(key) {
                    Some(ty) => {
                        left.extend(self.members(&ty).iter().map(|of| self.both(member, *of)));
                    }
                    None => {
                        left.insert(self.both(member, self.id(Member::OfKind(key))));
                    }
                },
                _ => {
                    left.insert(member);
                }
            }
        }
        left
    }

    /// The type every value of kind `key` is of, where its kind says it all.
    fn only_type_of(&self, key: SwitchKey) -> Option<DeclRuntimeTy> {
        let db = self.lookup.db();
        match key {
            SwitchKey::Class(class) => {
                let head = self.lookup.resolve_type_def(class)?;
                layout::class_generic_params(db, layout::class_ref_of(db, &head)?)
                    .is_empty()
                    .then(|| DeclRuntimeTy::Class(head, Box::new([])))
            }
            SwitchKey::Int(typetag::INT) => Some(DeclRuntimeTy::Int),
            SwitchKey::Int(typetag::BIGINT) => Some(DeclRuntimeTy::Bigint),
            SwitchKey::Int(typetag::STRING) => Some(DeclRuntimeTy::String),
            SwitchKey::Int(typetag::BOOL) => Some(DeclRuntimeTy::Bool),
            SwitchKey::Int(typetag::NULL) => Some(DeclRuntimeTy::Null),
            SwitchKey::Int(typetag::FLOAT) => Some(DeclRuntimeTy::Float),
            SwitchKey::Int(typetag::UINT8ARRAY) => Some(DeclRuntimeTy::Uint8Array),
            SwitchKey::Int(typetag::TYPE) => Some(DeclRuntimeTy::Type),
            SwitchKey::Int(typetag::PANIC) => layout::panic_interface_head(db)
                .map(|head| DeclRuntimeTy::Interface(head, Box::new([]), Box::new([]))),
            SwitchKey::Int(_) => None,
        }
    }

    /// Whether every value of `member` is of kind `key`, or none is. `None`
    /// where that is not known.
    fn kind_matches(&self, member: &Member, key: SwitchKey) -> Option<bool> {
        use DeclRuntimeTy as T;
        let is_panic = |head: &DeclName| layout::class_head_is_panic(self.lookup.db(), head);
        let kind = match member {
            Member::OfKind(kind) => *kind,
            Member::TupleOf(_) => SwitchKey::Int(typetag::TUPLE),
            Member::All(parts) => {
                return parts
                    .iter()
                    .find_map(|part| self.kind_matches(&self.get(*part), key));
            }
            Member::Is(T::Class(head, _)) => {
                return match key {
                    SwitchKey::Class(class) => {
                        Some(self.lookup.resolve_type_def(class).as_ref() == Some(head))
                    }
                    SwitchKey::Int(typetag::PANIC) => Some(is_panic(head)),
                    SwitchKey::Int(_) => Some(false),
                };
            }
            Member::Is(ty) => SwitchKey::Int(match ty {
                T::Interface(name, ..)
                    if layout::interface_head_is_panic(self.lookup.db(), name) =>
                {
                    typetag::PANIC
                }
                T::Int | T::Literal(Literal::Int(_), _) => typetag::INT,
                T::Bigint | T::Literal(Literal::Bigint(_), _) => typetag::BIGINT,
                T::Float | T::Literal(Literal::Float(_), _) => typetag::FLOAT,
                T::String | T::Literal(Literal::String(_), _) => typetag::STRING,
                T::Bool | T::Literal(Literal::Bool(_), _) => typetag::BOOL,
                T::Null => typetag::NULL,
                T::Uint8Array => typetag::UINT8ARRAY,
                T::Enum(_) | T::EnumVariant(..) => typetag::ENUM,
                T::List(_) => typetag::LIST,
                T::Map { .. } => typetag::MAP,
                T::Tuple(_) => typetag::TUPLE,
                T::Function { .. } => typetag::FUNCTION,
                T::Future(..) => typetag::FUTURE,
                T::Type => typetag::TYPE,
                _ => return None,
            }),
        };
        match (kind, key) {
            (kind, key) if kind == key => Some(true),
            // A panic is an instance of some class.
            (SwitchKey::Class(class), SwitchKey::Int(typetag::PANIC)) => {
                self.lookup.resolve_type_def(class).as_ref().map(is_panic)
            }
            // A panic may be an instance of any class that is one.
            (SwitchKey::Int(typetag::PANIC), SwitchKey::Class(class)) => {
                let head = self.lookup.resolve_type_def(class);
                head.filter(|head| !is_panic(head)).map(|_| false)
            }
            _ => Some(false),
        }
    }

    /// How many slots every value of `member` has, where that is known.
    fn length(&self, member: &Member) -> Option<usize> {
        match member {
            Member::Is(DeclRuntimeTy::Tuple(slots)) => Some(slots.len()),
            Member::TupleOf(arity) => Some(*arity),
            Member::All(parts) => parts.iter().find_map(|part| self.length(&self.get(*part))),
            Member::Is(_) | Member::OfKind(_) => None,
        }
    }

    /// What `possible` can be where a length is not `arity`, and where it is.
    /// A value not known to be a tuple may be a list of that length.
    fn of_length(&self, possible: &Possible, arity: usize) -> [Possible; 2] {
        let mut sides = [Possible::new(), Possible::new()];
        for &id in possible {
            let member = self.get(id);
            let is_tuple = self.kind_matches(&member, SwitchKey::Int(typetag::TUPLE)) == Some(true);
            match self.length(&member) {
                Some(length) => {
                    sides[usize::from(length == arity)].insert(id);
                }
                None => {
                    sides[0].insert(id);
                    sides[1].insert(if is_tuple {
                        self.both(id, self.id(Member::TupleOf(arity)))
                    } else {
                        id
                    });
                }
            }
        }
        sides
    }

    /// Whether one of `possible` spells out the slots of a tuple.
    fn may_be_tuple(&self, possible: &Possible) -> bool {
        possible
            .iter()
            .any(|member| matches!(self.get(*member), Member::Is(DeclRuntimeTy::Tuple(_))))
    }

    /// What slot `field` of `tuples` can be, where each spells its slots.
    fn slot_of(&self, tuples: &Possible, field: usize) -> Option<Possible> {
        let mut held = Possible::new();
        for tuple in tuples {
            let Member::Is(DeclRuntimeTy::Tuple(slots)) = self.get(*tuple) else {
                return None;
            };
            held.extend(self.members(slots.get(field)?));
        }
        Some(held)
    }

    /// What a value that can be `possible`, and also `held`, can be.
    fn all_both(&self, possible: &Possible, held: &Possible) -> Possible {
        let mut both = Possible::new();
        for &member in possible {
            for &is in held {
                let disjoint = match (self.get(member), self.get(is)) {
                    (_, Member::Is(ty)) => self.are_disjoint(member, &ty),
                    (Member::Is(ty), _) => self.are_disjoint(is, &ty),
                    _ => false,
                };
                if !disjoint {
                    both.insert(self.both(member, is));
                }
            }
        }
        both
    }

    /// What `add_shown` makes of one place.
    fn shown_at(
        &self,
        known: &BTreeMap<usize, Possible>,
        shown: &BTreeMap<usize, Possible>,
        place: usize,
    ) -> Option<Possible> {
        let Some(shown) = shown.get(&place) else {
            return known.get(&place).cloned();
        };
        Some(match known.get(&place) {
            Some(known) if known.is_subset(shown) => known.clone(),
            Some(known) if !shown.is_subset(known) => self.all_both(known, shown),
            _ => shown.clone(),
        })
    }

    /// Where two paths meet, what one side of a test shows beyond `met`,
    /// which holds either way: on each path, what is known there with what
    /// the test shows added. Only the places a test names can differ from
    /// `met`, so only those are visited.
    fn shown_on_both(
        &self,
        here: &BTreeMap<usize, Possible>,
        here_shown: &BTreeMap<usize, Possible>,
        there: &BTreeMap<usize, Possible>,
        there_shown: &BTreeMap<usize, Possible>,
        met: &BTreeMap<usize, Possible>,
    ) -> BTreeMap<usize, Possible> {
        let places: BTreeSet<usize> = here_shown
            .keys()
            .chain(there_shown.keys())
            .copied()
            .collect();
        let mut side = BTreeMap::new();
        for place in places {
            let (Some(a), Some(b)) = (
                self.shown_at(here, here_shown, place),
                self.shown_at(there, there_shown, place),
            ) else {
                continue;
            };
            let both = &a | &b;
            if met.get(&place) != Some(&both) {
                side.insert(place, both);
            }
        }
        side
    }

    /// Adds what is `shown` of places to what is known of them, both of
    /// which hold.
    fn add_shown(&self, known: &mut BTreeMap<usize, Possible>, shown: &BTreeMap<usize, Possible>) {
        for (place, shown) in shown {
            match known.get_mut(place) {
                Some(known) if known.is_subset(shown) => {}
                Some(known) if !shown.is_subset(known) => *known = self.all_both(known, shown),
                _ => {
                    known.insert(*place, shown.clone());
                }
            }
        }
    }

    /// Whether `member` names a type parameter the body binds, which a later
    /// binding can make another type.
    fn names_bound_param(&self, member: usize) -> bool {
        let bound = |param: &ParamTy| !self.params.contains(param);
        match self.get(member) {
            Member::Is(ty) => baml_type_runtime::contains_typevar_where(&Ty::from(&ty), &bound),
            Member::All(parts) => parts.iter().any(|part| self.names_bound_param(*part)),
            Member::OfKind(_) | Member::TupleOf(_) => false,
        }
    }

    /// A type every value of `member` is of, to name it by.
    fn one_type_of(&self, member: usize) -> DeclRuntimeTy {
        match self.get(member) {
            Member::Is(ty) => ty,
            Member::All(parts) => self.one_type_of(*parts.first().expect("two parts or more")),
            Member::OfKind(_) | Member::TupleOf(_) => DeclRuntimeTy::Unknown,
        }
    }

    /// The truthiness every value of `member` has, where its type decides it.
    /// Matches the checker's `truthiness`: only scalars, containers and
    /// interfaces can hold either.
    fn literal_truthiness(&self, member: usize) -> Option<bool> {
        match self.get(member) {
            Member::Is(DeclRuntimeTy::Null) => Some(false),
            Member::Is(DeclRuntimeTy::Literal(literal, _)) => Some(literal.is_truthy()),
            Member::Is(
                DeclRuntimeTy::Class(..)
                | DeclRuntimeTy::Enum(_)
                | DeclRuntimeTy::EnumVariant(..)
                | DeclRuntimeTy::Function { .. }
                | DeclRuntimeTy::Future(..)
                | DeclRuntimeTy::Type
                | DeclRuntimeTy::Resource
                | DeclRuntimeTy::PromptAst
                | DeclRuntimeTy::Tuple(_),
            )
            | Member::TupleOf(_) => Some(true),
            // A value of each part at once is falsy when any part says so.
            Member::All(parts) => parts
                .iter()
                .any(|part| self.literal_truthiness(*part) == Some(false))
                .then_some(false),
            _ => None,
        }
    }
}

/// The places the body copies or tests that only this body writes, numbered.
struct Numbered<'a> {
    ids: HashMap<&'a Place, usize>,
    places: Vec<&'a Place>,
    /// What each place's declaration says its value can be.
    declared: Vec<Possible>,
    /// Whether more than one block names the place.
    carried: Vec<bool>,
    /// The locals more than one block names. Without dropping the others at
    /// the end of each block, the largest bodies take minutes.
    carried_locals: BTreeSet<Local>,
}

/// What a local that came from one value says of it.
#[derive(Clone, PartialEq)]
enum Says {
    /// A `bool`: what the named places can be where it is false, and where
    /// it is true. `None` where it never is.
    When([Option<BTreeMap<usize, Possible>>; 2]),
    /// The kind of the value the places hold.
    KindOf(Places),
    /// The variant index of the enum value the places hold.
    VariantOf(Places),
    /// The length of the value the places hold.
    LengthOf(Places),
}

/// What holds at a point.
#[derive(Clone, Default, PartialEq)]
struct Known {
    /// Per place, the others that hold the same value.
    same: BTreeMap<usize, Places>,
    /// What a place can be, where that is less than it declares.
    possible: BTreeMap<usize, Possible>,
    says: BTreeMap<Local, Says>,
    frame: Frame,
}

impl Known {
    /// `place` and the places that hold its value.
    fn holders(&self, place: usize) -> Places {
        let mut holders = self.same.get(&place).cloned().unwrap_or_default();
        holders.insert(place);
        holders
    }

    fn forget(&mut self, place: usize) {
        for other in self.same.remove(&place).unwrap_or_default() {
            if let Some(others) = self.same.get_mut(&other) {
                others.remove(&place);
            }
        }
        self.same.retain(|_, others| !others.is_empty());
        self.possible.remove(&place);
        self.says_nothing_of(place);
    }

    /// Forgets what any local says of `place`.
    fn says_nothing_of(&mut self, place: usize) {
        for says in self.says.values_mut() {
            match says {
                Says::When(sides) => {
                    for side in sides.iter_mut().flatten() {
                        side.remove(&place);
                    }
                }
                Says::KindOf(places) | Says::VariantOf(places) | Says::LengthOf(places) => {
                    places.remove(&place);
                }
            }
        }
    }

    /// Forgets what reads `local`, which is written.
    fn write(&mut self, numbered: &Numbered<'_>, local: Local) {
        for (place, at) in numbered.places.iter().enumerate() {
            if at.base_local() == Some(local) {
                self.forget(place);
            }
        }
        self.says.remove(&local);
    }

    /// `place` now holds what `holders` hold.
    fn join(&mut self, place: usize, holders: &Places) {
        for &holder in holders {
            if holder == place {
                continue;
            }
            self.same.entry(holder).or_default().insert(place);
            self.same.entry(place).or_default().insert(holder);
            for says in self.says.values_mut() {
                match says {
                    Says::When(sides) => {
                        for side in sides.iter_mut().flatten() {
                            if let Some(possible) = side.get(&holder).cloned() {
                                side.insert(place, possible);
                            }
                        }
                    }
                    Says::KindOf(places) | Says::VariantOf(places) | Says::LengthOf(places) => {
                        if places.contains(&holder) {
                            places.insert(place);
                        }
                    }
                }
            }
        }
    }

    /// Drops what no other block can ask about.
    fn leave(&mut self, numbered: &Numbered<'_>) {
        let carried = |place: &usize| numbered.carried[*place];
        self.same.retain(|place, others| {
            others.retain(carried);
            carried(place) && !others.is_empty()
        });
        // What is all a place declares says nothing.
        let adds = |place: &usize, possible: &mut Possible| {
            carried(place) && numbered.declared[*place] != *possible
        };
        self.possible.retain(adds);
        self.says.retain(|local, says| {
            match says {
                Says::When(sides) => {
                    for side in sides.iter_mut().flatten() {
                        side.retain(|place, _| carried(place));
                    }
                }
                Says::KindOf(places) | Says::VariantOf(places) | Says::LengthOf(places) => {
                    places.retain(carried);
                }
            }
            numbered.carried_locals.contains(local)
        });
    }

    /// What holds on both of two paths that meet.
    fn meet<'db, L: BcuLookup<'db> + ?Sized>(
        &self,
        other: &Self,
        types: &Types<'_, 'db, L>,
    ) -> Self {
        // What is less than declared on both: a place missing on either side
        // can be all it declares.
        fn either(
            here: &BTreeMap<usize, Possible>,
            there: &BTreeMap<usize, Possible>,
        ) -> BTreeMap<usize, Possible> {
            here.iter()
                .filter_map(|(place, here)| Some((*place, here | there.get(place)?)))
                .collect()
        }
        let mut same = BTreeMap::new();
        for (place, others) in &self.same {
            if let Some(there) = other.same.get(place) {
                let both = others & there;
                if !both.is_empty() {
                    same.insert(*place, both);
                }
            }
        }
        let possible = either(&self.possible, &other.possible);
        let mut says = BTreeMap::new();
        let locals: BTreeSet<&Local> = self.says.keys().chain(other.says.keys()).collect();
        for local in locals {
            let met = match (self.says.get(local), other.says.get(local)) {
                (Some(Says::KindOf(here)), Some(Says::KindOf(there))) => Says::KindOf(here & there),
                (Some(Says::VariantOf(here)), Some(Says::VariantOf(there))) => {
                    Says::VariantOf(here & there)
                }
                (Some(Says::LengthOf(here)), Some(Says::LengthOf(there))) => {
                    Says::LengthOf(here & there)
                }
                (here @ (None | Some(Says::When(_))), there @ (None | Some(Says::When(_)))) => {
                    // What a side shows: `None` where the local never is
                    // it, else the places it narrows (none without a test).
                    static NOTHING: BTreeMap<usize, Possible> = BTreeMap::new();
                    fn shown(says: Option<&Says>, at: usize) -> Option<&BTreeMap<usize, Possible>> {
                        match says {
                            Some(Says::When(sides)) => sides[at].as_ref(),
                            _ => Some(&NOTHING),
                        }
                    }
                    let fast = [0, 1].map(|at| match (shown(here, at), shown(there, at)) {
                        (Some(here_shown), Some(there_shown)) => Some(types.shown_on_both(
                            &self.possible,
                            here_shown,
                            &other.possible,
                            there_shown,
                            &possible,
                        )),
                        _ => None,
                    });
                    if let [Some(false_side), Some(true_side)] = fast {
                        if false_side.is_empty() && true_side.is_empty() {
                            continue;
                        }
                        says.insert(*local, Says::When([Some(false_side), Some(true_side)]));
                        continue;
                    }
                    let side = |known: &Self, says: Option<&Says>, side: usize| match says {
                        Some(Says::When(sides)) => sides[side].as_ref().map(|says| {
                            let mut possible = known.possible.clone();
                            types.add_shown(&mut possible, says);
                            possible
                        }),
                        _ => Some(known.possible.clone()),
                    };
                    let sides = [0, 1].map(|at| {
                        let mut side = match (side(self, here, at), side(other, there, at)) {
                            (Some(here), Some(there)) => Some(either(&here, &there)),
                            (here, there) => here.or(there),
                        };
                        // Only what it adds to what holds either way.
                        if let Some(side) = &mut side {
                            side.retain(|place, says| possible.get(place) != Some(says));
                        }
                        side
                    });
                    if sides
                        .iter()
                        .all(|side| side.as_ref().is_some_and(BTreeMap::is_empty))
                    {
                        continue;
                    }
                    Says::When(sides)
                }
                _ => continue,
            };
            says.insert(*local, met);
        }
        // A slot bound to different parameters holds no one of them.
        let frame = self
            .frame
            .iter()
            .filter(|(slot, param)| other.frame.get(slot) == Some(param))
            .map(|(slot, param)| (*slot, *param))
            .collect();
        Self {
            same,
            possible,
            says,
            frame,
        }
    }
}

struct Walk<'a, 'db, L: ?Sized> {
    body: &'a MirFunctionBody,
    types: Types<'a, 'db, L>,
    numbered: Numbered<'a>,
}

impl<'db, L: BcuLookup<'db> + ?Sized> Walk<'_, 'db, L> {
    /// The places that hold what `place` reads, those copied from it and the
    /// same slot of a base that holds the same value, and what that value
    /// can be.
    fn value_of(&self, known: &Known, place: &Place) -> (Places, Possible) {
        self.value_besides(known, place, &mut Vec::new())
    }

    /// [`Self::value_of`], for a value in a tuple whose slots `seen` are
    /// being asked about already.
    fn value_besides<'p>(
        &'p self,
        known: &Known,
        place: &'p Place,
        seen: &mut Vec<&'p Place>,
    ) -> (Places, Possible) {
        let mut holders = self
            .numbered
            .ids
            .get(place)
            .map(|id| known.holders(*id))
            .unwrap_or_default();
        if let Place::Field { base, field } = place
            && let Some(base) = self.numbered.ids.get(&**base)
        {
            for base in known.holders(*base) {
                let slot = Place::Field {
                    base: Box::new(self.numbered.places[base].clone()),
                    field: *field,
                };
                if let Some(slot) = self.numbered.ids.get(&slot) {
                    holders.extend(known.holders(*slot));
                }
            }
        }
        let shown = holders
            .iter()
            .filter_map(|holder| known.possible.get(holder))
            .min_by_key(|possible| possible.len());
        let mut possible = match shown {
            Some(possible) => possible.clone(),
            None => self.declared(place),
        };
        // A test of one slot can leave fewer tuple types, and so fewer types
        // for another: no slot is ever written.
        let places = holders.iter().map(|holder| self.numbered.places[*holder]);
        for slot in places.chain([place]) {
            let Place::Field { base, field } = slot else {
                continue;
            };
            if seen.contains(&slot) {
                continue;
            }
            seen.push(slot);
            let (_, tuples) = self.value_besides(known, base, seen);
            if let Some(held) = self.types.slot_of(&tuples, *field)
                && !possible.is_subset(&held)
            {
                possible = self.types.all_both(&possible, &held);
            }
        }
        (holders, possible)
    }

    /// [`Self::value_of`] what `operand` reads, or of the constant it is.
    fn operand_value(&self, known: &Known, operand: &Operand) -> (Places, Possible) {
        match operand {
            Operand::Copy(place) | Operand::Move(place) => self.value_of(known, place),
            Operand::Constant(constant) => {
                // A float literal type keeps its written digits, so a float
                // constant is the literal type of its value, which
                // `is_subtype` compares by value.
                let ty = match constant {
                    Constant::Float(value) => Some(DeclRuntimeTy::Literal(
                        Literal::Float(format!("{value:?}")),
                        Freshness::Regular,
                    )),
                    _ => constant_ty(self.types.lookup, constant),
                };
                let possible = self.types.members(&ty.unwrap_or(DeclRuntimeTy::Unknown));
                (Places::new(), possible)
            }
        }
    }

    /// What the declaration of `place` says its value can be.
    fn declared(&self, place: &Place) -> Possible {
        match self.numbered.ids.get(place) {
            Some(id) => self.numbered.declared[*id].clone(),
            None => self.types.declared(self.body, place),
        }
    }

    /// `known`, where the value `holders` hold can only be `possible`.
    fn knowing(mut known: Known, holders: &Places, possible: &Possible) -> Known {
        for holder in holders {
            known.possible.insert(*holder, possible.clone());
        }
        known
    }

    /// Where a slot of a tuple was shown to be no value of one of the tuple
    /// types it can be, the tuple is not of that type: no slot is ever
    /// written.
    fn narrow_tuples(&self, known: &mut Known) {
        let slots: Vec<(usize, Possible)> = known
            .possible
            .iter()
            .map(|(slot, possible)| (*slot, possible.clone()))
            .collect();
        for (slot, shown) in slots {
            let Place::Field { base, field } = self.numbered.places[slot] else {
                continue;
            };
            let (tuples, possible) = self.value_of(known, base);
            let can_hold = |tuple: &usize| {
                let Member::Is(DeclRuntimeTy::Tuple(own)) = self.types.get(*tuple) else {
                    return true;
                };
                own.get(*field).is_none_or(|own| {
                    self.types.members(own).iter().any(|own| {
                        let Member::Is(own) = self.types.get(*own) else {
                            return true;
                        };
                        !shown.iter().all(|is| self.types.are_disjoint(*is, &own))
                    })
                })
            };
            let left: Possible = possible.iter().copied().filter(can_hold).collect();
            if left != possible {
                for tuple in tuples {
                    known.possible.insert(tuple, left.clone());
                }
            }
        }
    }

    /// [`Self::narrow_tuples`], for what a later branch on each `bool` that
    /// another block names will show.
    fn narrow_tuples_said(&self, known: &mut Known) {
        let is_slot = |place: &usize| matches!(self.numbered.places[*place], Place::Field { .. });
        let mut says = std::mem::take(&mut known.says);
        for (local, says) in &mut says {
            let Says::When(sides) = says else { continue };
            if !self.numbered.carried_locals.contains(local) {
                continue;
            }
            for side in sides.iter_mut().flatten() {
                if !side.keys().any(is_slot) {
                    continue;
                }
                let mut shown = known.clone();
                self.types.add_shown(&mut shown.possible, side);
                self.narrow_tuples(&mut shown);
                shown
                    .possible
                    .retain(|place, possible| known.possible.get(place) != Some(possible));
                side.extend(shown.possible);
            }
        }
        known.says = says;
    }

    /// The two sides of a test that leaves `when_false` and `when_true`.
    fn sides(holders: &Places, when_false: &Possible, when_true: &Possible) -> Says {
        Says::When([when_false, when_true].map(|possible| {
            (!possible.is_empty()).then(|| {
                holders
                    .iter()
                    .map(|holder| (*holder, possible.clone()))
                    .collect()
            })
        }))
    }

    /// The one literal `operand` is, by its type. Not of a `float`, whose
    /// literals are spellings: two can name one value.
    fn literal_of(&self, known: &Known, operand: &Operand) -> Option<DeclRuntimeTy> {
        let (_, possible) = self.operand_value(known, operand);
        let only = possible.first().filter(|_| possible.len() == 1)?;
        match self.types.get(*only) {
            Member::Is(DeclRuntimeTy::Literal(Literal::Float(_), _)) => None,
            Member::Is(ty @ DeclRuntimeTy::Literal(..)) => Some(ty),
            _ => None,
        }
    }

    /// The `int` that `operand` is, where that is known.
    fn int_value(&self, known: &Known, operand: &Operand) -> Option<i64> {
        let place = match operand {
            Operand::Constant(Constant::Int(value)) => return Some(*value),
            Operand::Constant(_) => return None,
            Operand::Copy(place) | Operand::Move(place) => place,
        };
        let (_, possible) = self.value_of(known, place);
        let only = possible.first().filter(|_| possible.len() == 1)?;
        match self.types.get(*only) {
            Member::Is(DeclRuntimeTy::Literal(Literal::Int(value), _)) => Some(value),
            _ => None,
        }
    }

    /// What `operand` says as a condition: what the test that computed it
    /// says or, for a value no test computed (a `bool` local), its
    /// truthiness.
    fn tested(&self, known: &Known, operand: &Operand) -> Option<Says> {
        self.says(known, &Rvalue::Use(operand.clone())).or_else(|| {
            let truthy = Rvalue::UnaryOp {
                op: UnaryOp::Truthy,
                operand: operand.clone(),
            };
            self.says(known, &truthy)
        })
    }

    /// What the boolean or tag `value` computes says of the value it reads.
    fn says(&self, known: &Known, value: &Rvalue) -> Option<Says> {
        match value {
            Rvalue::Use(Operand::Constant(Constant::Bool(value))) => {
                let mut sides = [Some(BTreeMap::new()), Some(BTreeMap::new())];
                sides[usize::from(!*value)] = None;
                Some(Says::When(sides))
            }
            Rvalue::Use(operand) => known.says.get(&read_local(operand)?).cloned(),
            Rvalue::UnaryOp {
                op: UnaryOp::Not,
                operand,
            } => match self.tested(known, operand)? {
                Says::When([when_false, when_true]) => Some(Says::When([when_true, when_false])),
                _ => None,
            },
            Rvalue::UnaryOp {
                op: UnaryOp::Truthy,
                operand,
            } => {
                let (holders, possible) = self.operand_value(known, operand);
                let side = |truthy: bool| -> Possible {
                    possible
                        .iter()
                        .copied()
                        .filter(|member| self.types.literal_truthiness(*member) != Some(!truthy))
                        .collect()
                };
                Some(Self::sides(&holders, &side(false), &side(true)))
            }
            Rvalue::IsType { operand, test } => {
                let (holders, possible) = self.operand_value(known, operand);
                let [failed, passed] = self.types.sides(&known.frame, &possible, test);
                Some(Self::sides(&holders, &failed, &passed))
            }
            Rvalue::IsTypeTag { operand, tag } => {
                let (holders, possible) = self.operand_value(known, operand);
                let side = |passed| self.types.of_kind(&possible, SwitchKey::Int(*tag), passed);
                Some(Self::sides(&holders, &side(false), &side(true)))
            }
            Rvalue::TypeTag(place) => Some(Says::KindOf(self.value_of(known, place).0)),
            Rvalue::Len(place) => Some(Says::LengthOf(self.value_of(known, place).0)),
            Rvalue::BinaryOp {
                op: op @ (BinOp::Eq | BinOp::Ne),
                left,
                right,
                ..
            } => {
                let length_of = read_local(left).and_then(|left| known.says.get(&left));
                let Some(Says::LengthOf(holders)) = length_of else {
                    // Equal to a value of one literal's type is of that type.
                    let (tested, literal) = [(left, right), (right, left)].into_iter().find_map(
                        |(tested, value)| Some((tested, self.literal_of(known, value)?)),
                    )?;
                    let (holders, possible) = self.operand_value(known, tested);
                    let mut sides = self.types.sides_of(&possible, &literal);
                    if matches!(op, BinOp::Ne) {
                        sides.reverse();
                    }
                    let [when_false, when_true] = sides;
                    return Some(Self::sides(&holders, &when_false, &when_true));
                };
                if !matches!(op, BinOp::Eq) {
                    return None;
                }
                let holder = self.numbered.places[*holders.first()?];
                let (_, possible) = self.value_of(known, holder);
                let arity = usize::try_from(self.int_value(known, right)?).ok()?;
                let [other, same] = self.types.of_length(&possible, arity);
                Some(Self::sides(holders, &other, &same))
            }
            Rvalue::Discriminant(place) => Some(Says::VariantOf(self.value_of(known, place).0)),
            _ => None,
        }
    }

    fn step(&self, known: &mut Known, statement: &StatementKind) {
        let (destination, value) = match statement {
            StatementKind::Assign { destination, value } => (destination, value),
            StatementKind::Intrinsic {
                op: IntrinsicOp::BindType { slot, param },
                ..
            } => {
                // A value shown to be a `T` was one of what `T` was before.
                let stays = |_: &usize, possible: &mut Possible| {
                    !possible.iter().any(|is| self.types.names_bound_param(*is))
                };
                known.possible.retain(stays);
                for says in known.says.values_mut() {
                    if let Says::When(sides) = says {
                        for side in sides.iter_mut().flatten() {
                            side.retain(stays);
                        }
                    }
                }
                known.frame.insert(*slot, *param);
                return;
            }
            _ => return,
        };
        let Place::Local(destination) = destination else {
            // Nothing is kept of any other place that is written.
            return;
        };
        // All is read before the write.
        let says = self.says(known, value);
        let (holders, possible) = match value {
            Rvalue::Use(operand) | Rvalue::Narrow(operand) | Rvalue::Widen(operand) => {
                let (holders, possible) = self.operand_value(known, operand);
                // MIR does not state the type of a function constant. What is
                // written is of the type the destination declares.
                let stated = match operand {
                    Operand::Constant(constant) => {
                        constant_ty(self.types.lookup, constant).is_some()
                    }
                    Operand::Copy(_) | Operand::Move(_) => true,
                };
                (holders, stated.then_some(possible))
            }
            _ => (Places::new(), None),
        };
        let written = self.numbered.ids.get(&Place::Local(*destination)).copied();
        // A local copied onto itself keeps its value.
        if written.is_some_and(|written| holders.contains(&written)) {
            return;
        }
        known.write(&self.numbered, *destination);
        if let Some(written) = written {
            let live: Places = holders
                .into_iter()
                .filter(|holder| self.numbered.places[*holder].base_local() != Some(*destination))
                .collect();
            known.join(written, &live);
            if let Some(possible) = possible {
                known.possible.insert(written, possible);
            }
        }
        if let Some(says) = says {
            known.says.insert(*destination, says);
            // What it says of the value just written over is of no use.
            for (place, at) in self.numbered.places.iter().enumerate() {
                if at.base_local() == Some(*destination) {
                    known.says_nothing_of(place);
                }
            }
        }
    }

    /// Where each branch of `terminator` goes, and what holds there.
    fn edges(&self, mut known: Known, terminator: &Terminator) -> Vec<(BlockId, Known)> {
        match terminator {
            Terminator::Branch {
                condition,
                then_block,
                else_block,
            } => {
                let Some(Says::When([when_false, when_true])) = self.tested(&known, condition)
                else {
                    return vec![(*then_block, known.clone()), (*else_block, known)];
                };
                [(then_block, when_true), (else_block, when_false)]
                    .into_iter()
                    .filter_map(|(target, side)| {
                        let mut known = known.clone();
                        self.types.add_shown(&mut known.possible, &side?);
                        Some((*target, known))
                    })
                    .collect()
            }
            Terminator::NarrowBind {
                source,
                test,
                destination,
                then_block,
                else_block,
            } => {
                let (holders, possible) = self.operand_value(&known, source);
                let [failed, passed] = self.types.sides(&known.frame, &possible, test);
                let mut edges = Vec::new();
                if !failed.is_empty() {
                    edges.push((*else_block, Self::knowing(known.clone(), &holders, &failed)));
                }
                if !passed.is_empty() {
                    known = Self::knowing(known, &holders, &passed);
                    if read_local(source) != Some(*destination) {
                        known.write(&self.numbered, *destination);
                        if let Some(bound) = self.numbered.ids.get(&Place::Local(*destination)) {
                            known.possible.insert(*bound, passed);
                        }
                    }
                    edges.push((*then_block, known));
                }
                edges
            }
            Terminator::Switch {
                discriminant,
                arms,
                otherwise,
                ..
            } => self.switch(&known, discriminant, arms, *otherwise),
            _ => {
                if let Some(Place::Local(destination)) = terminator_destination(terminator) {
                    known.write(&self.numbered, *destination);
                }
                terminator
                    .successors()
                    .into_iter()
                    .map(|target| (target, known.clone()))
                    .collect()
            }
        }
    }
    fn switch(
        &self,
        known: &Known,
        discriminant: &Operand,
        arms: &[(SwitchKey, BlockId)],
        otherwise: BlockId,
    ) -> Vec<(BlockId, Known)> {
        let to_every_target = || {
            arms.iter()
                .map(|(_, target)| *target)
                .chain([otherwise])
                .map(|target| (target, known.clone()))
                .collect()
        };
        // A switch on a constant goes where it keys.
        if let Operand::Constant(Constant::Int(value)) = discriminant {
            let target = arms
                .iter()
                .find(|(key, _)| *key == SwitchKey::Int(*value))
                .map_or(otherwise, |(_, target)| *target);
            return vec![(target, known.clone())];
        }
        let says = read_local(discriminant).and_then(|local| known.says.get(&local));
        let (holders, on_kind) = match says {
            Some(Says::KindOf(holders)) => (holders.clone(), true),
            Some(Says::VariantOf(holders)) => (holders.clone(), false),
            _ => {
                // Direct integer value switch (`switch copy _1 { 92 => bb1, 34 => bb1, ... }`):
                // each arm proves the switched operand equals its singleton integer literal,
                // and `otherwise` excludes all matched integer literals. A constant that was
                // propagated into the switch has no holder, but reaches only its own arm.
                let (holders, possible) = self.operand_value(known, discriminant);
                if (holders.is_empty() && read(discriminant).is_some())
                    || !arms.iter().all(|(key, _)| matches!(key, SwitchKey::Int(_)))
                {
                    return to_every_target();
                }
                let mut edges = Vec::new();
                let mut rest = possible.clone();
                for (key, target) in arms {
                    let SwitchKey::Int(val) = *key else {
                        return to_every_target();
                    };
                    let lit = DeclRuntimeTy::Literal(Literal::Int(val), Freshness::Regular);
                    let passed = self.types.all_both(&possible, &self.types.members(&lit));
                    edges.push((*target, passed));
                    rest = rest
                        .iter()
                        .copied()
                        .filter(|member| !self.types.is_subtype(*member, &lit))
                        .collect();
                }
                edges.push((otherwise, rest));
                return edges
                    .into_iter()
                    .filter(|(_, possible)| !possible.is_empty())
                    .map(|(target, possible)| {
                        (target, Self::knowing(known.clone(), &holders, &possible))
                    })
                    .collect();
            }
        };
        // Nothing says what the switched value is.
        let Some(holder) = holders.first() else {
            return to_every_target();
        };
        let (_, possible) = self.value_of(known, self.numbered.places[*holder]);
        let side = |possible: &Possible, key: SwitchKey, passed: bool| {
            if on_kind {
                // No value's own tag is the one a panic test asks for.
                return match (key, passed) {
                    (SwitchKey::Int(typetag::PANIC), true) => Possible::new(),
                    (SwitchKey::Int(typetag::PANIC), false) => possible.clone(),
                    _ => self.types.of_kind(possible, key, passed),
                };
            }
            possible
                .iter()
                .copied()
                .filter(|member| {
                    self.is_variant(&self.types.get(*member), key)
                        .is_none_or(|is| is == passed)
                })
                .collect()
        };
        let mut edges = Vec::new();
        let mut rest = possible.clone();
        for (key, target) in arms {
            edges.push((*target, side(&possible, *key, true)));
            rest = side(&rest, *key, false);
        }
        edges.push((otherwise, rest));
        edges
            .into_iter()
            .filter(|(_, possible)| !possible.is_empty())
            .map(|(target, possible)| (target, Self::knowing(known.clone(), &holders, &possible)))
            .collect()
    }

    /// Whether `member` is the variant a switch on the variant index keys `key`.
    fn is_variant(&self, member: &Member, key: SwitchKey) -> Option<bool> {
        let (name, variant) = match member {
            Member::Is(DeclRuntimeTy::EnumVariant(name, variant)) => (name, variant),
            Member::All(parts) => {
                return parts
                    .iter()
                    .find_map(|part| self.is_variant(&self.types.get(*part), key));
            }
            _ => return None,
        };
        let SwitchKey::Int(index) = key else {
            return None;
        };
        let db = self.types.lookup.db();
        let at = layout::enum_variants(db, layout::enum_ref_of(db, name)?)
            .into_iter()
            .position(|own| own == *variant)?;
        Some(i64::try_from(at).ok() == Some(index))
    }
}

/// The type parameters the body binds (`let type T = ..`) that its locals
/// name, by index.
fn scoped_params(body: &MirFunctionBody) -> HashMap<u32, ParamTy> {
    let params = RefCell::new(HashMap::new());
    for local in &body.locals {
        baml_type::contains_ty_where(&Ty::from(&local.ty), &|ty| {
            if let Ty::TypeVar(param) = ty
                && param.is_scoped()
            {
                params.borrow_mut().insert(param.index(), param.clone());
            }
            false
        });
    }
    params.into_inner()
}

/// The `narrow`s of `body` that no test before them proves, and the
/// `narrow_bind`s whose test does not show the type they bind.
/// The places of `bound` whose value can reach a `narrow`: those a copy,
/// a binding or a tuple slot joins to a narrowed one. What a test shows of
/// any other place proves no `narrow`, and tracking it is what makes large
/// bodies slow: their state grows with every tested place, and every join
/// of paths merges all of it.
fn reaching_narrows<'p>(
    body: &'p MirFunctionBody,
    bound: &'p [Place],
) -> std::collections::HashSet<&'p Place> {
    fn find(parent: &mut [usize], mut at: usize) -> usize {
        while parent[at] != at {
            parent[at] = parent[parent[at]];
            at = parent[at];
        }
        at
    }
    fn id<'p>(
        place: &'p Place,
        ids: &mut HashMap<&'p Place, usize>,
        parent: &mut Vec<usize>,
    ) -> usize {
        *ids.entry(place).or_insert_with(|| {
            parent.push(parent.len());
            parent.len() - 1
        })
    }
    let mut ids: HashMap<&Place, usize> = HashMap::new();
    let mut parent: Vec<usize> = Vec::new();
    let union = |a: &'p Place,
                 b: &'p Place,
                 ids: &mut HashMap<&'p Place, usize>,
                 parent: &mut Vec<usize>| {
        let (a, b) = (id(a, ids, parent), id(b, ids, parent));
        let (a, b) = (find(parent, a), find(parent, b));
        parent[a] = b;
    };
    let mut narrowed: Vec<&Place> = Vec::new();
    for block in &body.blocks {
        for statement in &block.statements {
            let StatementKind::Assign { destination, value } = &statement.kind else {
                continue;
            };
            match value {
                Rvalue::Use(operand) | Rvalue::Narrow(operand) | Rvalue::Widen(operand) => {
                    if let Some(source) = read(operand) {
                        union(destination, source, &mut ids, &mut parent);
                        if matches!(value, Rvalue::Narrow(_)) {
                            narrowed.push(source);
                        }
                    }
                }
                // A length, tag or variant says what its place holds once
                // compared, and a comparison reads what the other side is.
                Rvalue::Len(place) | Rvalue::TypeTag(place) | Rvalue::Discriminant(place) => {
                    union(destination, place, &mut ids, &mut parent);
                }
                Rvalue::BinaryOp { left, right, .. } => {
                    if let (Some(left), Some(right)) = (read(left), read(right)) {
                        union(left, right, &mut ids, &mut parent);
                    }
                }
                _ => {}
            }
        }
        if let Some(Terminator::NarrowBind { source, .. }) = &block.terminator
            && let Some(source) = read(source)
        {
            narrowed.push(source);
        }
    }
    // A bound destination of a `NarrowBind` is a local the walk joins to its
    // source.
    for block in &body.blocks {
        if let Some(Terminator::NarrowBind {
            source,
            destination,
            ..
        }) = &block.terminator
            && let Some(source) = read(source)
        {
            let destination = bound
                .iter()
                .find(|place| **place == Place::Local(*destination));
            if let Some(destination) = destination {
                union(destination, source, &mut ids, &mut parent);
            }
        }
    }
    // A slot and the tuple it is in narrow each other.
    let mut pending: Vec<&Place> = bound.iter().chain(narrowed.iter().copied()).collect();
    while let Some(place) = pending.pop() {
        if let Place::Field { base, .. } = place {
            union(place, base, &mut ids, &mut parent);
            pending.push(base);
        }
    }
    let roots: std::collections::HashSet<usize> = narrowed
        .iter()
        .filter_map(|place| ids.get(place).copied())
        .map(|at| find(&mut parent, at))
        .collect();
    bound
        .iter()
        .filter(|place| {
            ids.get(place)
                .is_some_and(|&at| roots.contains(&find(&mut parent, at)))
        })
        .collect()
}

pub(super) fn unproven<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    facts: &Facts<'db>,
    params: &[ParamTy],
    scoped: &[u32],
    body: &MirFunctionBody,
) -> Vec<Unproven> {
    let narrows = body
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .any(|statement| {
            matches!(
                &statement.kind,
                StatementKind::Assign {
                    value: Rvalue::Narrow(_),
                    ..
                }
            )
        })
        || body
            .blocks
            .iter()
            .any(|block| matches!(block.terminator, Some(Terminator::NarrowBind { .. })));
    if !narrows {
        return Vec::new();
    }

    let types = Types {
        lookup,
        facts,
        params,
        scoped: scoped_params(body),
        all: RefCell::default(),
        ids: RefCell::default(),
        subtypes: RefCell::default(),
        disjoint: RefCell::default(),
    };
    let mut numbered = Numbered {
        ids: HashMap::new(),
        places: Vec::new(),
        declared: Vec::new(),
        carried: Vec::new(),
        carried_locals: BTreeSet::new(),
    };
    let mut bound = Vec::new();
    // The one block that names a place or a local, or `None` for several.
    let mut place_blocks: HashMap<Place, Option<BlockId>> = HashMap::new();
    let mut local_blocks: HashMap<Local, Option<BlockId>> = HashMap::new();
    for block in &body.blocks {
        let before = bound.len();
        for statement in &block.statements {
            let StatementKind::Assign { destination, value } = &statement.kind else {
                continue;
            };
            match value {
                Rvalue::Use(operand) | Rvalue::Narrow(operand) | Rvalue::Widen(operand) => {
                    bound.push(destination.clone());
                    bound.extend(read(operand).cloned());
                }
                Rvalue::IsType { operand, .. }
                | Rvalue::IsTypeTag { operand, .. }
                | Rvalue::UnaryOp { operand, .. } => bound.extend(read(operand).cloned()),
                Rvalue::BinaryOp {
                    op: BinOp::Eq | BinOp::Ne,
                    left,
                    right,
                    ..
                } => bound.extend([left, right].into_iter().filter_map(read).cloned()),
                Rvalue::TypeTag(place) | Rvalue::Discriminant(place) | Rvalue::Len(place) => {
                    bound.push(place.clone());
                }
                _ => {}
            }
        }
        if let Some(Terminator::NarrowBind {
            source,
            destination,
            ..
        }) = &block.terminator
        {
            bound.extend(read(source).cloned());
            bound.push(Place::Local(*destination));
        }
        // A branch or a switch on an untested value tests the value.
        if let Some(
            Terminator::Branch {
                condition: tested, ..
            }
            | Terminator::Switch {
                discriminant: tested,
                ..
            },
        ) = &block.terminator
        {
            bound.extend(read(tested).cloned());
        }
        // A condition or a switched value is read where no place above is.
        let conditions = match &block.terminator {
            Some(Terminator::Branch { condition, .. }) => read_local(condition),
            Some(Terminator::Switch { discriminant, .. }) => read_local(discriminant),
            _ => None,
        };
        let computed = block
            .statements
            .iter()
            .filter_map(|statement| match &statement.kind {
                StatementKind::Assign {
                    destination: Place::Local(local),
                    ..
                } => Some(*local),
                _ => None,
            });
        // A switch on a value tests it here, so what the test shows is
        // carried to the arms.
        let switched = match &block.terminator {
            Some(Terminator::Switch { discriminant, .. }) => read(discriminant),
            _ => None,
        };
        for place in bound[before..].iter().chain(switched) {
            place_blocks
                .entry(place.clone())
                .and_modify(|only| *only = only.filter(|only| *only == block.id))
                .or_insert(Some(block.id));
        }
        let named = bound[before..].iter().filter_map(|place| match place {
            Place::Local(local) => Some(*local),
            _ => None,
        });
        for local in named.chain(conditions).chain(computed) {
            local_blocks
                .entry(local)
                .and_modify(|only| *only = only.filter(|only| *only == block.id))
                .or_insert(Some(block.id));
        }
    }
    // A tuple copied out of another is narrowed by a later test of the outer
    // one's other slots, so what it is a slot of is kept.
    for statement in body.blocks.iter().flat_map(|block| &block.statements) {
        if let StatementKind::Assign {
            destination: Place::Local(inner),
            value: Rvalue::Use(operand) | Rvalue::Narrow(operand) | Rvalue::Widen(operand),
        } = &statement.kind
            && let Some(slot @ Place::Field { base, .. }) = read(operand)
            && types.may_be_tuple(&types.declared(body, &Place::Local(*inner)))
        {
            for place in [slot, &**base] {
                place_blocks.entry(place.clone()).insert_entry(None);
            }
        }
    }
    numbered.carried_locals = local_blocks
        .into_iter()
        .filter_map(|(local, only)| only.is_none().then_some(local))
        .collect();
    let reaching = reaching_narrows(body, &bound);
    for place in &bound {
        if !reaching.contains(place) {
            continue;
        }
        // Another task or a capturing closure can write any other place
        // (including a captured local's cell).
        let is_own = match place {
            Place::Local(local) => !body.local(*local).is_captured,
            Place::Field { base, .. } => matches!(
                &**base,
                Place::Local(base)
                    if !body.local(*base).is_captured
                        && matches!(body.local(*base).ty, crate::RuntimeTy::Tuple(..))
            ),
            _ => false,
        };
        if !is_own || numbered.ids.contains_key(place) {
            continue;
        }
        numbered.ids.insert(place, numbered.places.len());
        numbered.places.push(place);
        numbered.carried.push(place_blocks[place].is_none());
        numbered.declared.push(types.declared(body, place));
    }
    let walk = Walk {
        body,
        types,
        numbered,
    };

    let mut entries: Vec<Option<Known>> = vec![None; body.blocks.len()];
    entries[body.entry.0] = Some(Known {
        frame: (0..)
            .skip(params.len())
            .zip(scoped.iter().copied())
            .collect(),
        ..Known::default()
    });
    // In reverse postorder, so that a block waits for those before it.
    let successors: Vec<Vec<usize>> = body
        .blocks
        .iter()
        .map(|block| {
            let targets = block.terminator.iter().flat_map(Terminator::successors);
            targets.chain(block.unwind).map(|target| target.0).collect()
        })
        .collect();
    let mut order = vec![0; body.blocks.len()];
    for (at, block) in crate::reducible::reverse_postorder(body.entry.0, &successors)
        .into_iter()
        .enumerate()
    {
        order[block] = at;
    }
    let mut work = BTreeSet::from([(0, body.entry.0)]);
    while let Some((_, id)) = work.pop_first() {
        let id = BlockId(id);
        let block = body.block(id);
        let mut known = entries[id.0].clone().expect("a queued block was entered");
        // What holds wherever in the block a throw may leave it.
        let mut raised = known.clone();
        for statement in &block.statements {
            walk.step(&mut known, &statement.kind);
            if block.unwind.is_some() {
                raised = raised.meet(&known, &walk.types);
            }
        }
        let mut edges = block
            .terminator
            .as_ref()
            .map(|terminator| walk.edges(known, terminator))
            .unwrap_or_default();
        if let Some(handler) = block.unwind {
            edges.push((handler, raised));
        }
        for (target, mut arriving) in edges {
            // Entering a handler writes the error it was entered with.
            if let Some(landing) = body.block(target).landing {
                arriving.write(&walk.numbered, landing.error_local);
                arriving.write(&walk.numbered, landing.context_local);
            }
            walk.narrow_tuples(&mut arriving);
            walk.narrow_tuples_said(&mut arriving);
            arriving.leave(&walk.numbered);
            let entry = &mut entries[target.0];
            let joined = match entry {
                None => arriving,
                Some(before) => before.meet(&arriving, &walk.types),
            };
            if entry.as_ref() != Some(&joined) {
                *entry = Some(joined);
                work.insert((order[target.0], target.0));
            }
        }
    }

    let mut found = Vec::new();
    for block in &body.blocks {
        // Nothing enters an unreached block.
        let Some(mut known) = entries[block.id.0].clone() else {
            continue;
        };
        let mut report = |site, destination: &Place, source: &Operand, possible: Possible| {
            // A destination of no stated type is one no rule judges.
            let Some(to) = crate::dispatch::place_ty(lookup, body.declared(), destination) else {
                return;
            };
            let rest: Vec<DeclRuntimeTy> = possible
                .into_iter()
                .filter(|member| !walk.types.reads_at(*member, &to))
                .map(|member| walk.types.one_type_of(member))
                .collect();
            if !rest.is_empty() {
                found.push(Unproven {
                    site,
                    destination: destination.clone(),
                    source: source.clone(),
                    to,
                    rest,
                });
            }
        };
        for (index, statement) in block.statements.iter().enumerate() {
            if let StatementKind::Assign { destination, value } = &statement.kind
                && let Rvalue::Narrow(source) = value
            {
                let site = Site::Statement {
                    block: block.id,
                    index,
                };
                report(
                    site,
                    destination,
                    source,
                    walk.operand_value(&known, source).1,
                );
            }
            walk.step(&mut known, &statement.kind);
        }
        if let Some(Terminator::NarrowBind {
            source,
            test,
            destination,
            ..
        }) = &block.terminator
        {
            let [_, passed] =
                walk.types
                    .sides(&known.frame, &walk.operand_value(&known, source).1, test);
            let destination = Place::Local(*destination);
            report(Site::Terminator(block.id), &destination, source, passed);
        }
    }
    found
}

/// Whether `ty` holds the float whose bits are `bits`: `float`, or a float
/// literal type spelling that value, alone or in a union.
fn holds_float(ty: &DeclRuntimeTy, bits: u64) -> bool {
    match ty {
        DeclRuntimeTy::Float => true,
        DeclRuntimeTy::Literal(Literal::Float(text), _) => text
            .parse::<f64>()
            .is_ok_and(|value| value.to_bits() == bits),
        DeclRuntimeTy::Union(parts) => parts.iter().any(|part| holds_float(part, bits)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::super::contract::{
        Rule,
        tests::{as_function, judge_function},
    };

    /// How many `narrow`s the verifier finds unproven in the body of `blocks`,
    /// whose parameters are `_1` and `_2: int | string | null`, `_3: bool`,
    /// `_4`, a list of the first, `_5`, a tuple of the first and an `int`,
    /// `_6: unknown`, and `_7: (int, int) | (string, string)`.
    fn unproven(blocks: &str) -> usize {
        let source = format!(
            "fn f(a: int | string | null) -> int {{
                let _0: int
                let _1: int | string | null
                let _2: int | string | null
                let _3: bool
                let _4: (int | string | null)[]
                let _5: (int | string | null, int)
                let _6: unknown
                let _7: (int, int) | (string, string)
                let _8: bool
                let _9: bool
                let _10: int
                let _11: unknown[]
                let _12: (unknown, unknown)
                let _13: false
                let _14: (int, int)
                let _15: (int | string, int | string)
                let _16: (int | string, int | string)
                let _17: int
                let _18: reflect.Type
                {blocks}
            }}"
        );
        let body = crate::parse::parse_pretty_function(&source).expect("a well-formed body");
        let mut function = as_function(&body);
        function.arity = 7;
        let (sites, rejected) = judge_function(&function, Rule::UntestedNarrow);
        assert_eq!(sites > 0, rejected, "every site is a compiler error");
        sites
    }

    #[test]
    fn a_passed_test_proves_the_narrow() {
        for (why, blocks) in [
            (
                "the type itself is tested",
                "bb0: { _8 = is_type(copy _1, int); branch copy _8 -> [bb1, bb2]; }
                 bb1: { _17 = narrow copy _1; _0 = copy _17; return; }
                 bb2: { _0 = const 0_i64; return; }",
            ),
            (
                "every other type is ruled out",
                "bb0: { _8 = is_type(copy _1, string); branch copy _8 -> [bb3, bb1]; }
                 bb1: { _9 = is_type(copy _1, null); branch copy _9 -> [bb3, bb2]; }
                 bb2: { _17 = narrow copy _1; _0 = copy _17; return; }
                 bb3: { _0 = const 0_i64; return; }",
            ),
            (
                "truthy rules out null",
                "bb0: { _8 = is_type(copy _1, string); branch copy _8 -> [bb3, bb1]; }
                 bb1: { _9 = truthy copy _1; branch copy _9 -> [bb2, bb3]; }
                 bb2: { _17 = narrow copy _1; _0 = copy _17; return; }
                 bb3: { _0 = const 0_i64; return; }",
            ),
            (
                "the test is on a copy",
                "bb0: { _2 = copy _1; _8 = is_type(copy _2, int); branch copy _8 -> [bb1, bb2]; }
                 bb1: { _17 = narrow copy _1; _0 = copy _17; return; }
                 bb2: { _0 = const 0_i64; return; }",
            ),
            (
                "the test is one side of an `&&`",
                "bb0: { _8 = is_type(copy _1, int); branch copy _8 -> [bb1, bb2]; }
                 bb1: { _8 = copy _3; goto -> bb2; }
                 bb2: { branch copy _8 -> [bb3, bb4]; }
                 bb3: { _17 = narrow copy _1; _0 = copy _17; return; }
                 bb4: { _0 = const 0_i64; return; }",
            ),
            (
                "a tuple's slot never changes",
                "bb0: { _8 = is_type(copy _5.0, int); branch copy _8 -> [bb1, bb2]; }
                 bb1: { _17 = narrow copy _5.0; _0 = copy _17; return; }
                 bb2: { _0 = const 0_i64; return; }",
            ),
            (
                "any list is one of `unknown`s to what reads it",
                "bb0: { _8 = is_type_tag(copy _6, LIST); branch copy _8 -> [bb1, bb2]; }
                 bb1: { _11 = narrow copy _6; _0 = len(_11); return; }
                 bb2: { _0 = const 0_i64; return; }",
            ),
            (
                "a tuple of two slots has two slots",
                "bb0: { _8 = is_type_tag(copy _6, TUPLE); branch copy _8 -> [bb1, bb3]; }
                 bb1: { _17 = len(_6); _10 = const 2_i64; _9 = int_eq copy _17, copy _10; branch copy _9 -> [bb2, bb3]; }
                 bb2: { _12 = narrow copy _6; _0 = const 1_i64; return; }
                 bb3: { _0 = const 0_i64; return; }",
            ),
            (
                "a test of one slot decides the type of another",
                "bb0: { _16 = narrow copy _7; _8 = is_type(copy _16.0, int); branch copy _8 -> [bb1, bb2]; }
                 bb1: { _15 = narrow copy _7; _17 = narrow copy _15.1; _0 = copy _17; return; }
                 bb2: { _0 = const 0_i64; return; }",
            ),
            (
                "a test of one slot is branched on in a later block",
                "bb0: { _16 = narrow copy _7; _8 = is_type(copy _16.0, int); goto -> bb1; }
                 bb1: { branch copy _8 -> [bb2, bb3]; }
                 bb2: { _14 = narrow copy _7; _0 = copy _14.1; return; }
                 bb3: { _0 = const 0_i64; return; }",
            ),
            (
                "a loop whose condition is `true` ends at its `break`",
                "bb0: { _6 = widen copy _1; goto -> bb1; }
                 bb1: { branch const true -> [bb2, bb3]; }
                 bb2: { _6 = widen const 1_i64; goto -> bb3; }
                 bb3: { _17 = narrow copy _6; _0 = copy _17; return; }",
            ),
            (
                "a pattern reads the slots of any tuple as `unknown`",
                "bb0: { _12 = narrow copy _5; _0 = const 1_i64; return; }",
            ),
            (
                "binding a type variable changes nothing for an `int`",
                "bb0: { _8 = is_type(copy _1, int); branch copy _8 -> [bb1, bb2]; }
                 bb1: { _18 = load_type(int); bind_type(0 as 1, copy _18); _17 = narrow copy _1; _0 = copy _17; return; }
                 bb2: { _0 = const 0_i64; return; }",
            ),
            (
                "each of two tests made earlier rules out a type",
                "bb0: { _8 = is_type(copy _1, string); _9 = is_type(copy _1, null); branch copy _8 -> [bb3, bb1]; }
                 bb1: { branch copy _9 -> [bb3, bb2]; }
                 bb2: { _17 = narrow copy _1; _0 = copy _17; return; }
                 bb3: { _0 = const 0_i64; return; }",
            ),
            (
                "no constant is of a type it is not, so nothing follows the test",
                "bb0: { _8 = is_type(const 1_i64, string); branch copy _8 -> [bb1, bb2]; }
                 bb1: { _17 = narrow copy _1; _0 = copy _17; return; }
                 bb2: { _0 = const 0_i64; return; }",
            ),
        ] {
            assert_eq!(unproven(blocks), 0, "{why}");
        }
    }

    #[test]
    fn a_narrow_no_test_proves_is_rejected() {
        for (why, blocks) in [
            ("nothing is tested", "bb0: { _17 = narrow copy _1; _0 = copy _17; return; }"),
            (
                "a test of a slot of one tuple says nothing of another's",
                "bb0: { _16 = narrow copy _7; _8 = is_type(copy _5.0, int); branch copy _8 -> [bb1, bb2]; }
                 bb1: { _17 = narrow copy _16.1; _0 = copy _17; return; }
                 bb2: { _0 = const 0_i64; return; }",
            ),
            (
                "another type is tested",
                "bb0: { _8 = is_type(copy _1, string); branch copy _8 -> [bb1, bb2]; }
                 bb1: { _17 = narrow copy _1; _0 = copy _17; return; }
                 bb2: { _0 = const 0_i64; return; }",
            ),
            (
                "the test failed",
                "bb0: { _8 = is_type(copy _1, int); branch copy _8 -> [bb2, bb1]; }
                 bb1: { _17 = narrow copy _1; _0 = copy _17; return; }
                 bb2: { _0 = const 0_i64; return; }",
            ),
            (
                "one type of two is ruled out",
                "bb0: { _8 = is_type(copy _1, null); branch copy _8 -> [bb2, bb1]; }
                 bb1: { _17 = narrow copy _1; _0 = copy _17; return; }
                 bb2: { _0 = const 0_i64; return; }",
            ),
            (
                "one path skips the test",
                "bb0: { branch copy _3 -> [bb1, bb2]; }
                 bb1: { _8 = is_type(copy _1, int); branch copy _8 -> [bb2, bb3]; }
                 bb2: { _17 = narrow copy _1; _0 = copy _17; return; }
                 bb3: { _0 = const 0_i64; return; }",
            ),
            (
                "the variable is written after the test",
                "bb0: { _8 = is_type(copy _1, int); branch copy _8 -> [bb1, bb2]; }
                 bb1: { _1 = copy _2; _17 = narrow copy _1; _0 = copy _17; return; }
                 bb2: { _0 = const 0_i64; return; }",
            ),
            (
                "another task may write the element after the test",
                "bb0: { _0 = const 0_i64; _8 = is_type(copy _4[_0], int); branch copy _8 -> [bb1, bb2]; }
                 bb1: { _17 = narrow copy _4[_0]; return; }
                 bb2: { _0 = const 0_i64; return; }",
            ),
            (
                "a list that may hold anything may still be an `int[]`",
                "bb0: { _8 = is_type_tag(copy _6, LIST); branch copy _8 -> [bb1, bb3]; }
                 bb1: { _9 = is_type(copy _6, int[]); branch copy _9 -> [bb2, bb3]; }
                 bb2: { _17 = narrow copy _6; _0 = copy _17; return; }
                 bb3: { _0 = const 0_i64; return; }",
            ),
            (
                "a tuple may have fewer slots",
                "bb0: { _8 = is_type_tag(copy _6, TUPLE); branch copy _8 -> [bb1, bb2]; }
                 bb1: { _12 = narrow copy _6; _0 = const 1_i64; return; }
                 bb2: { _0 = const 0_i64; return; }",
            ),
            (
                "the test is for another type than it binds",
                "bb0: { _17 = narrow_bind copy _1 as string -> [bb1, bb2]; }
                 bb1: { _0 = copy _17; return; }
                 bb2: { _0 = const 0_i64; return; }",
            ),
            (
                "the test's own result is written over what it tested",
                "bb0: { _8 = copy _3; _8 = is_type(copy _8, false); branch copy _8 -> [bb1, bb2]; }
                 bb1: { _13 = narrow copy _8; _0 = const 1_i64; return; }
                 bb2: { _0 = const 0_i64; return; }",
            ),
            (
                "the test is for another type variable than the one bound since",
                "bb0: { _18 = load_type(int); bind_type(0 as 1, copy _18); _8 = is_type(copy _6, #0); branch copy _8 -> [bb1, bb2]; }
                 bb1: { bind_type(0 as 2, copy _18); _17 = narrow copy _6; _0 = copy _17; return; }
                 bb2: { _0 = const 0_i64; return; }",
            ),
            (
                "the handler holds another error than the one tested",
                "bb0: { _8 = is_type(copy _6, int); branch copy _8 -> [bb1, bb2]; }
                 bb1 [unwind bb3]: { throw copy _1; }
                 bb2: { _0 = const 0_i64; return; }
                 bb3 [landing _6, _2]: { _17 = narrow copy _6; _0 = copy _17; return; }",
            ),
            (
                "a list that is no `unknown[]` may still be any other list",
                "bb0: { _8 = is_type_tag(copy _6, LIST); branch copy _8 -> [bb1, bb3]; }
                 bb1: { _9 = is_type(copy _6, unknown[]); branch copy _9 -> [bb3, bb2]; }
                 bb2: { _17 = narrow copy _6; _0 = copy _17; return; }
                 bb3: { _0 = const 0_i64; return; }",
            ),
            (
                "the tuple's length is not tested where it is read",
                "bb0: { _17 = len(_6); _10 = const 2_i64; _9 = int_eq copy _17, copy _10; branch copy _9 -> [bb1, bb2]; }
                 bb1: { _12 = narrow copy _6; _0 = const 1_i64; return; }
                 bb2: { _0 = const 0_i64; return; }",
            ),
            (
                "a constant is bound as another type than it is",
                "bb0: { _10 = narrow_bind const \"a\" as string -> [bb1, bb2]; }
                 bb1: { _0 = copy _10; return; }
                 bb2: { _0 = const 0_i64; return; }",
            ),
        ] {
            assert_eq!(unproven(blocks), 1, "{why}");
        }
    }

    /// A body with many tests of values that never reach its one `narrow`,
    /// inside a loop, as generated code has: one dispatch loop over every
    /// block. Tracking those values made each join of paths cost the
    /// product of the tests and the places, which took minutes.
    #[test]
    fn tests_that_reach_no_narrow_stay_cheap() {
        use std::fmt::Write as _;

        const TESTS: usize = 300;
        let mut locals = String::new();
        let mut blocks = String::new();
        for i in 0..TESTS {
            let (copy, test) = (6 + 2 * i, 7 + 2 * i);
            writeln!(
                locals,
                "let _{copy}: int | string | null\nlet _{test}: bool"
            )
            .unwrap();
            // Each value is named in two blocks, so the walk carries it.
            let (copied, tested, next) = (2 * i + 1, 2 * i + 2, 2 * i + 3);
            write!(
                blocks,
                "bb{copied}: {{ _{copy} = copy _2; goto -> bb{tested}; }}\n\
                 bb{tested}: {{ _{test} = is_type(copy _{copy}, string); \
                 branch copy _{test} -> [bb{next}, bb{next}]; }}\n"
            )
            .unwrap();
        }
        let (back, test, narrow, other) =
            (2 * TESTS + 1, 2 * TESTS + 2, 2 * TESTS + 3, 2 * TESTS + 4);
        let source = format!(
            "fn f(a: int | string | null) -> int {{
                let _0: int
                let _1: int | string | null
                let _2: int | string | null
                let _3: bool
                let _4: bool
                let _5: int
                {locals}
                bb0: {{ goto -> bb1; }}
                {blocks}
                bb{back}: {{ branch copy _3 -> [bb1, bb{test}]; }}
                bb{test}: {{ _4 = is_type(copy _1, int); branch copy _4 -> [bb{narrow}, bb{other}]; }}
                bb{narrow}: {{ _5 = narrow copy _1; _0 = copy _5; return; }}
                bb{other}: {{ _0 = const 0_i64; return; }}
            }}"
        );
        let body = crate::parse::parse_pretty_function(&source).expect("a well-formed body");
        let mut function = as_function(&body);
        function.arity = 3;
        assert_eq!(judge_function(&function, Rule::UntestedNarrow), (0, false));
    }

    #[test]
    fn int_literal_switch_proves_or_pattern_narrow_and_rejects_unmatched_narrow() {
        // SEED-01: `match (b) { 92 | 34 | 10 => b, _ => 0 }` lowers to a direct
        // integer `switch` whose arms all target `bb1`, where `b` is narrowed
        // to `92 | 34 | 10`.
        let valid_source = "fn classify(b: int) -> int {
            let _0: int
            let _1: int
            let _2: 92 | 34 | 10
            bb0: {
                switch copy _1 [92: bb1, 34: bb1, 10: bb1, otherwise: bb2];
            }
            bb1: {
                _2 = narrow copy _1;
                _0 = widen copy _2;
                return;
            }
            bb2: {
                _0 = const 0_i64;
                return;
            }
        }";
        let valid_body =
            crate::parse::parse_pretty_function(valid_source).expect("a well-formed body");
        let mut valid_fn = as_function(&valid_body);
        valid_fn.arity = 1;
        assert_eq!(judge_function(&valid_fn, Rule::UntestedNarrow), (0, false));

        // Soundness check: narrowing to only `92 | 34` when `10` also targets `bb1`
        // must still be rejected as an untested narrow.
        let invalid_source = "fn classify_bad(b: int) -> int {
            let _0: int
            let _1: int
            let _2: 92 | 34
            bb0: {
                switch copy _1 [92: bb1, 34: bb1, 10: bb1, otherwise: bb2];
            }
            bb1: {
                _2 = narrow copy _1;
                _0 = widen copy _2;
                return;
            }
            bb2: {
                _0 = const 0_i64;
                return;
            }
        }";
        let invalid_body =
            crate::parse::parse_pretty_function(invalid_source).expect("a well-formed body");
        let mut invalid_fn = as_function(&invalid_body);
        invalid_fn.arity = 1;
        assert_eq!(judge_function(&invalid_fn, Rule::UntestedNarrow), (1, true));
    }

    #[test]
    fn captured_local_in_int_literal_switch_is_never_narrowed_without_rebind() {
        // Soundness check: if `b` is captured by a closure (`let updater = (x: int) -> { b = x }`),
        // MIR accesses `b` through its cell (`*_1`). Switching on `*_1` directly or
        // on a snapshot `_3 = copy *_1` and then narrowing `*_1` MUST be rejected as
        // `UntestedNarrow` because a closure call could mutate the cell between the
        // switch and the arm body. Narrowing the rebound snapshot `_3` IS sound.
        let cell_direct_bad = "fn classify_cell_direct_bad(b: int) -> int {
            let _0: int
            let _1: int
            let _2: 92 | 34 | 10
            bb0: {
                switch copy *_1 [92: bb1, 34: bb1, 10: bb1, otherwise: bb2];
            }
            bb1: {
                _2 = narrow copy *_1;
                _0 = widen copy _2;
                return;
            }
            bb2: {
                _0 = const 0_i64;
                return;
            }
        }";
        let mut cell_direct_body =
            crate::parse::parse_pretty_function(cell_direct_bad).expect("a well-formed body");
        cell_direct_body.locals[1].is_captured = true;
        let mut cell_direct_fn = as_function(&cell_direct_body);
        cell_direct_fn.arity = 1;
        assert_eq!(
            judge_function(&cell_direct_fn, Rule::UntestedNarrow),
            (1, true)
        );

        let cell_narrow_bad = "fn classify_cell_bad(b: int) -> int {
            let _0: int
            let _1: int
            let _2: 92 | 34 | 10
            let _3: int
            bb0: {
                _3 = copy *_1;
                switch copy _3 [92: bb1, 34: bb1, 10: bb1, otherwise: bb2];
            }
            bb1: {
                _2 = narrow copy *_1;
                _0 = widen copy _2;
                return;
            }
            bb2: {
                _0 = const 0_i64;
                return;
            }
        }";
        let mut cell_bad_body =
            crate::parse::parse_pretty_function(cell_narrow_bad).expect("a well-formed body");
        cell_bad_body.locals[1].is_captured = true;
        let mut cell_bad_fn = as_function(&cell_bad_body);
        cell_bad_fn.arity = 1;
        assert_eq!(
            judge_function(&cell_bad_fn, Rule::UntestedNarrow),
            (1, true)
        );

        let cell_rebind_ok = "fn classify_cell_rebind(b: int) -> int {
            let _0: int
            let _1: int
            let _2: 92 | 34 | 10
            let _3: int
            bb0: {
                _3 = copy *_1;
                switch copy _3 [92: bb1, 34: bb1, 10: bb1, otherwise: bb2];
            }
            bb1: {
                _2 = narrow copy _3;
                _0 = widen copy _2;
                return;
            }
            bb2: {
                _0 = const 0_i64;
                return;
            }
        }";
        let mut cell_ok_body =
            crate::parse::parse_pretty_function(cell_rebind_ok).expect("a well-formed body");
        cell_ok_body.locals[1].is_captured = true;
        let mut cell_ok_fn = as_function(&cell_ok_body);
        cell_ok_fn.arity = 1;
        assert_eq!(
            judge_function(&cell_ok_fn, Rule::UntestedNarrow),
            (0, false)
        );
    }
}
