//! Pattern exhaustiveness, reachability and the witnesses of missing cases.
//!
//! A reduced form of rustc's `rustc_pattern_analysis`. A match is a matrix:
//! one row per arm, one column per value being tested. [`check_match`] splits
//! the first column by constructor ([`Ctor`]), keeps for each the rows that
//! accept it, replaces the column with one column per field, and recurses.
//! With no column left, a matrix with a row is covered by its first one and a
//! matrix without a row is a missing case.
//!
//! Types come from [`PatCtx`]. An answer it cannot prove only ever costs
//! precision in the safe direction: a pattern is not counted as covering, and
//! an arm is not reported as unreachable.

use baml_type::{
    DeclName, Freshness, Literal, Name,
    interned::{ClosedTy, InferTy, Ty},
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::render::{Spell, Viewpoint};

/// What the analysis asks of the type system. Every `bool` is a proof:
/// `false` means "not provable", so a type that carries an error or an
/// inference variable proves nothing.
pub trait PatCtx {
    /// The distinct members of `ty` as a union, none of them a union or an alias; the
    /// type itself, unfolded, when it is not one.
    fn members(&self, ty: &Ty) -> Vec<Ty>;
    fn enum_variants(&self, name: &DeclName) -> Vec<Name>;
    /// A class or interface type's fields at its arguments, as declared.
    fn fields(&self, ty: &Ty) -> Vec<(Name, Ty)>;
    /// Where `class` implements `interface`: the index of the class field
    /// that supplies each interface field.
    fn implemented_fields(&self, interface: &Ty, class: &Ty) -> Option<Vec<usize>>;
    fn is_subtype(&self, sub: &Ty, sup: &Ty) -> bool;
    /// Whether no value is of both types.
    fn is_disjoint(&self, a: &Ty, b: &Ty) -> bool;
}

/// The outermost shape of a value, or of a pattern that tests one.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Ctor {
    /// Every value of a type: a single value (`1`, `null`, `Color.Red`) or a
    /// type whose values cannot be listed (`int`, a type parameter).
    Type(Ty),
    /// An instance of a class, by field.
    Class(Ty),
    /// A value of an interface type, by field.
    Interface(Ty),
    Tuple(usize),
    Slice(SliceShape),
    /// The values of one member of a union. Its only field is the value
    /// itself, now known to be of the member type.
    Member(Ty),
}

impl Ctor {
    /// The type its values are known to have; a shape says nothing about it.
    fn ty(&self) -> Option<&Ty> {
        match self {
            Ctor::Type(ty) | Ctor::Class(ty) | Ctor::Interface(ty) | Ctor::Member(ty) => Some(ty),
            Ctor::Tuple(_) | Ctor::Slice(_) => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SliceShape {
    /// `[a, b]`: exactly this many elements.
    Fixed(usize),
    /// `[a, .., z]`: at least `prefix + suffix` elements.
    Variable { prefix: usize, suffix: usize },
}

impl SliceShape {
    pub fn arity(self) -> usize {
        match self {
            SliceShape::Fixed(n) => n,
            SliceShape::Variable { prefix, suffix } => prefix + suffix,
        }
    }

    /// Whether every list of shape `other` has this shape.
    fn covers(self, other: SliceShape) -> bool {
        match (self, other) {
            (SliceShape::Fixed(n), SliceShape::Fixed(m)) => n == m,
            (SliceShape::Fixed(_), SliceShape::Variable { .. }) => false,
            (SliceShape::Variable { .. }, SliceShape::Fixed(m)) => self.arity() <= m,
            (
                SliceShape::Variable { prefix, suffix },
                SliceShape::Variable {
                    prefix: other_prefix,
                    suffix: other_suffix,
                },
            ) => prefix <= other_prefix && suffix <= other_suffix,
        }
    }
}

/// A pattern as the analysis reads it.
#[derive(Debug, Clone)]
pub enum DPat {
    Wildcard,
    Or(Vec<DPat>),
    /// A constructor with a pattern for each field. Fields left out at the
    /// end are wildcards.
    Ctor(Ctor, Vec<DPat>),
}

impl DPat {
    pub fn ctor(ctor: Ctor) -> DPat {
        DPat::Ctor(ctor, Vec::new())
    }
}

/// A value no arm matches, as a pattern.
#[derive(Debug, Clone)]
pub struct Witness {
    /// `None` is `_`: any value, or one that has no better spelling.
    ctor: Option<Ctor>,
    fields: Vec<Witness>,
}

impl Witness {
    const ANY: Witness = Witness {
        ctor: None,
        fields: Vec::new(),
    };

    /// The witness as source, with types spelled from `vp`.
    pub fn render(&self, cx: &dyn PatCtx, vp: &Viewpoint<'_>) -> String {
        let Some(ctor) = &self.ctor else {
            return "_".to_string();
        };
        let mut fields: Vec<String> = self.fields.iter().map(|f| f.render(cx, vp)).collect();
        match ctor {
            Ctor::Member(member) if self.fields[0].ctor.is_none() => match member.kind() {
                InferTy::Class(name, _) => name.spell(vp),
                InferTy::List(_)
                | InferTy::Tuple(_)
                | InferTy::Map { .. }
                | InferTy::Function { .. }
                | InferTy::Future(..)
                | InferTy::TypeVar(_)
                | InferTy::AssociatedTypeProjection { .. }
                | InferTy::TypeAlias(_)
                | InferTy::Unknown
                | InferTy::Type => "_".to_string(),
                _ => spell(member, vp),
            },
            Ctor::Member(_) => fields.remove(0),
            Ctor::Type(ty) => spell(ty, vp),
            Ctor::Class(ty) | Ctor::Interface(ty) if fields.is_empty() => {
                format!("{} {{}}", spell(ty, vp))
            }
            Ctor::Class(ty) | Ctor::Interface(ty) => {
                let fields: Vec<String> = cx
                    .fields(ty)
                    .iter()
                    .zip(fields)
                    .map(|((name, _), field)| format!("{name}: {field}"))
                    .collect();
                format!("{} {{ {} }}", spell(ty, vp), fields.join(", "))
            }
            Ctor::Tuple(_) => baml_type::render_tuple(&fields),
            Ctor::Slice(shape) => {
                if let SliceShape::Variable { prefix, .. } = shape {
                    fields.insert(*prefix, "..".to_string());
                }
                format!("[{}]", fields.join(", "))
            }
        }
    }
}

fn spell(ty: &Ty, vp: &Viewpoint<'_>) -> String {
    ClosedTy::try_from(ty).map_or_else(|_| "_".to_string(), |ty| ty.to_plain().spell(vp))
}

/// What [`check_match`] finds.
#[derive(Debug, Clone)]
pub struct MatchReport {
    /// The missing cases; none means the match is exhaustive.
    pub missing: Vec<Witness>,
    /// The arms that match no value an earlier arm leaves.
    pub unreachable: Vec<usize>,
}

/// Judges the unguarded arms of a match on a value of type `scrutinee`.
pub fn check_match(cx: &dyn PatCtx, arms: &[DPat], scrutinee: &Ty) -> MatchReport {
    let mut run = Run {
        useful: vec![false; arms.len()],
        checked: FxHashMap::default(),
    };
    let mut missing = Vec::new();
    // With no value to match, nothing is missing and no arm is reached.
    if is_inhabited(cx, scrutinee) {
        let mut rows = Vec::new();
        for (arm, pat) in arms.iter().enumerate() {
            let mut slot = Slot::new();
            constrain(&mut slot, pat);
            let pats = vec![slot];
            Row { arm, pats }.push_to(&mut rows);
        }
        missing = check_matrix(cx, std::slice::from_ref(scrutinee), rows, &mut run)
            .into_iter()
            .flatten()
            .collect();
    }
    MatchReport {
        missing,
        unreachable: (0..arms.len()).filter(|&arm| !run.useful[arm]).collect(),
    }
}

/// Whether `ty` may have a value.
fn is_inhabited(cx: &dyn PatCtx, ty: &Ty) -> bool {
    Inhabited {
        cx,
        assumed: Vec::new(),
        open: Vec::new(),
    }
    .check(ty)
}

/// The search of [`is_inhabited`] through the fields of a type.
struct Inhabited<'a> {
    cx: &'a dyn PatCtx,
    /// Types found to have a value, or being checked: a type met again inside
    /// itself is taken to have one.
    assumed: Vec<Ty>,
    /// The classes being checked. One that holds itself at ever new arguments
    /// has no end, so it is not followed far.
    open: Vec<DeclName>,
}

impl Inhabited<'_> {
    fn check(&mut self, ty: &Ty) -> bool {
        match ty.kind() {
            InferTy::Never => false,
            InferTy::Class(name, _) => {
                if self.open.iter().filter(|open| *open == name).count() > 3 {
                    return true;
                }
                self.open.push(name.clone());
                let fields = self.cx.fields(ty);
                let inhabited = self.check_all(ty, fields.iter().map(|(_, field)| field));
                self.open.pop();
                inhabited
            }
            InferTy::Tuple(elements) => self.check_all(ty, elements.iter()),
            InferTy::Union(_) | InferTy::TypeAlias(_) => {
                let members = self.cx.members(ty);
                // An alias that does not unfold is its own member.
                members
                    .iter()
                    .any(|member| member == ty || self.check(member))
            }
            _ => true,
        }
    }

    /// Whether every one of `parts`, which make up a value of `ty`, has one.
    fn check_all<'t>(&mut self, ty: &Ty, mut parts: impl Iterator<Item = &'t Ty>) -> bool {
        if self.assumed.contains(ty) {
            return true;
        }
        let start = self.assumed.len();
        self.assumed.push(ty.clone());
        let inhabited = parts.all(|part| self.check(part));
        if !inhabited {
            // What was found since may rest on the assumption.
            self.assumed.truncate(start);
        }
        inhabited
    }
}

/// What a row asks of one column: a value must match every pattern here. None
/// is a wildcard, so an empty slot takes anything. There is more than one when
/// an interface pattern names several fields that a class links to the same
/// field of its own.
type Slot<'p> = Vec<&'p DPat>;

fn constrain<'p>(slot: &mut Slot<'p>, pat: &'p DPat) {
    if !matches!(pat, DPat::Wildcard) {
        slot.push(pat);
    }
}

/// One alternative of an arm: a slot per column. No head holds an or-pattern.
#[derive(Clone)]
struct Row<'p> {
    arm: usize,
    pats: Vec<Slot<'p>>,
}

impl<'p> Row<'p> {
    /// Adds the row, or one for each alternative of an or-pattern at its
    /// head.
    fn push_to(self, rows: &mut Vec<Row<'p>>) {
        let alternatives = self.pats.first().and_then(|head| {
            head.iter().enumerate().find_map(|(at, pat)| match pat {
                DPat::Or(alternatives) => Some((at, alternatives)),
                _ => None,
            })
        });
        let Some((at, alternatives)) = alternatives else {
            rows.push(self);
            return;
        };
        for alternative in alternatives {
            let mut row = self.clone();
            row.pats[0].remove(at);
            constrain(&mut row.pats[0], alternative);
            row.push_to(rows);
        }
    }

    /// The row's patterns by address.
    fn identity(&self) -> Vec<Vec<*const DPat>> {
        let address = |slot: &Slot<'p>| slot.iter().map(|pat| &raw const **pat).collect();
        self.pats.iter().map(address).collect()
    }

    /// The row with its head replaced by `fields`.
    fn with_head(&self, mut fields: Vec<Slot<'p>>) -> Row<'p> {
        fields.extend_from_slice(&self.pats[1..]);
        Row {
            arm: self.arm,
            pats: fields,
        }
    }
}

/// The state of one match's check.
struct Run {
    /// The arms found to match some value first.
    useful: Vec<bool>,
    /// What each matrix checked so far misses. Heads that rows do not tell
    /// apart leave the same matrix, and checking it once for each would
    /// double the work at every column.
    checked: FxHashMap<Matrix, Vec<Vec<Witness>>>,
}

/// A matrix by identity: its columns, and each row's arm and patterns.
type Matrix = (Vec<Ty>, Vec<(usize, Vec<Vec<*const DPat>>)>);

/// How many missing cases a match reports. A match on several fields misses
/// a product of their cases, which nobody reads to the end:
/// a list this long is cut there.
pub(crate) const MAX_MISSING: usize = 100;

/// The values of `cols` that no row matches, each as one witness per column
/// in REVERSE column order. Marks the arm of every row that is the first to
/// match some value.
fn check_matrix(
    cx: &dyn PatCtx,
    cols: &[Ty],
    rows: Vec<Row<'_>>,
    run: &mut Run,
) -> Vec<Vec<Witness>> {
    let Some((col, later_cols)) = cols.split_first() else {
        return match rows.first() {
            Some(row) => {
                run.useful[row.arm] = true;
                Vec::new()
            }
            None => vec![Vec::new()],
        };
    };
    if let Some(first) = rows.first()
        && first.pats.iter().all(Vec::is_empty)
        && cols.iter().all(|col| is_inhabited(cx, col))
    {
        // It takes everything, and leaves nothing for the rows after it.
        run.useful[first.arm] = true;
        return Vec::new();
    }
    let matrix = (
        cols.to_vec(),
        rows.iter().map(|row| (row.arm, row.identity())).collect(),
    );
    if let Some(missing) = run.checked.get(&matrix) {
        return missing.clone();
    }
    let members = cx.members(col);
    // A list, a class and so on is split by what it holds, a union by member.
    let col = match &members[..] {
        [only] => only,
        _ => col,
    };
    let mut simplified = Vec::with_capacity(rows.len());
    for mut row in rows {
        let mut head = Slot::new();
        for pat in std::mem::take(&mut row.pats[0]) {
            match pat {
                DPat::Ctor(Ctor::Type(_) | Ctor::Interface(_), _) if matches_all(cx, pat, col) => {}
                // Written against a union that turns out to be this one member.
                DPat::Ctor(Ctor::Member(member), fields) if same_type(cx, member, col) => {
                    constrain(&mut head, &fields[0]);
                }
                _ => constrain(&mut head, pat),
            }
        }
        row.pats[0] = head;
        row.push_to(&mut simplified);
    }
    let rows = simplified;
    let split = split_column(cx, col, &members, &rows);

    // Two patterns on one value can overlap without either covering the other
    // (tests for two interfaces), and then no case stands for the values both
    // match. Such a row covers nothing, and its arm is never called
    // unreachable: that is an error, and nothing here proves it.
    for row in &rows {
        let head = &row.pats[0];
        let mut cases = (split.alphabet.iter()).chain(split.undecided.iter().map(|(case, _)| case));
        if head.len() > 1 && !cases.any(|case| specialize_all(cx, head, case, None).is_some()) {
            run.useful[row.arm] = true;
        }
    }

    let mut missing = Vec::new();
    for case in &split.alphabet {
        missing.extend(check_case(cx, case, None, later_cols, &rows, run));
    }
    for (case, places) in &split.undecided {
        for place in places {
            let within = place.map(|index| &split.alphabet[index]);
            // What is missing here is missing from the alphabet too.
            check_case(cx, case, within, later_cols, &rows, run);
        }
    }
    if !split.rest.is_empty() {
        let mut sub_rows = Vec::new();
        for row in &rows {
            if row.pats[0].is_empty() {
                row.with_head(Vec::new()).push_to(&mut sub_rows);
            }
        }
        let sub_missing = check_matrix(cx, later_cols, sub_rows, run);
        for head in &split.rest {
            missing.extend(sub_missing.iter().map(|witness| {
                let mut witness = witness.clone();
                witness.push(head.clone());
                witness
            }));
        }
    }
    missing.truncate(MAX_MISSING);
    run.checked.insert(matrix, missing.clone());
    missing
}

/// [`check_matrix`] for the values of `case` in the first column, of those
/// that are `within` another case if that is given.
fn check_case(
    cx: &dyn PatCtx,
    case: &Case,
    within: Option<&Case>,
    later_cols: &[Ty],
    rows: &[Row<'_>],
    run: &mut Run,
) -> Vec<Vec<Witness>> {
    let arity = case.fields.len();
    let cols = [&case.fields, later_cols].concat();
    let mut sub_rows = Vec::new();
    for row in rows {
        if let Some(fields) = specialize_all(cx, &row.pats[0], case, within) {
            row.with_head(fields).push_to(&mut sub_rows);
        }
    }
    let mut missing = check_matrix(cx, &cols, sub_rows, run);
    for witness in &mut missing {
        let fields = witness.split_off(witness.len() - arity);
        witness.push(Witness {
            ctor: Some(case.ctor.clone()),
            fields: fields.into_iter().rev().collect(),
        });
    }
    missing
}

/// A constructor in a column, with the types of its fields there.
struct Case {
    ctor: Ctor,
    fields: Vec<Ty>,
}

impl Case {
    fn new(cx: &dyn PatCtx, ctor: Ctor, col: &Ty) -> Case {
        let fields = ctor_fields(cx, &ctor, col);
        Case { ctor, fields }
    }
}

/// The cases a column is split into.
#[derive(Default)]
struct Split {
    /// With `rest`, these cover every value of the column.
    alphabet: Vec<Case>,
    /// The values of the column that no constructor in it names, as
    /// witnesses: only a wildcard matches them. Empty when there are none.
    rest: Vec<Witness>,
    /// Constructors in the column that may match values of one in `alphabet`,
    /// or of `rest`, without provably covering them (`let t: T` on an `int`).
    /// They are examined so that their arms count as reachable where the
    /// rows before them leave a value of both. Each comes with the indices of
    /// those cases in `alphabet`, `None` being `rest`.
    undecided: Vec<(Case, Vec<Option<usize>>)>,
}

fn split_column(cx: &dyn PatCtx, col: &Ty, members: &[Ty], rows: &[Row<'_>]) -> Split {
    let mut present: Vec<&Ctor> = Vec::new();
    let mut seen = FxHashSet::default();
    for row in rows {
        for pat in &row.pats[0] {
            if let DPat::Ctor(ctor, _) = pat
                && seen.insert(ctor)
            {
                present.push(ctor);
            }
        }
    }
    if matches!(col.kind(), InferTy::List(_)) && !rows.is_empty() {
        return with_undecided(cx, col, &present, split_list(cx, col, &present));
    }
    if present.is_empty() && !rows.is_empty() && !matches!(col.kind(), InferTy::Never) {
        // No pattern tests this column.
        return Split {
            rest: vec![Witness::ANY],
            ..Split::default()
        };
    }
    // An interface that every value of the column implements splits it by the
    // fields of that interface.
    let implemented = present
        .iter()
        .find(|ctor| matches!(ctor, Ctor::Interface(i) if covers(cx, i, col)));
    let cases = |ctors: Vec<Ctor>| {
        let ctors = ctors.into_iter();
        ctors.map(|ctor| Case::new(cx, ctor, col)).collect()
    };
    let split = match alphabet(cx, members).or_else(|| implemented.map(|&i| vec![i.clone()])) {
        // Split no further than the heads: a recursive type has no end.
        Some(ctors) if rows.is_empty() => Split {
            rest: ctors
                .into_iter()
                .filter_map(|ctor| witness_of(cx, ctor, col))
                .collect(),
            ..Split::default()
        },
        Some(ctors) => Split {
            alphabet: cases(ctors),
            ..Split::default()
        },
        None if matches!(col.kind(), InferTy::Interface(..)) => Split {
            rest: witness_of(cx, Ctor::Interface(col.clone()), col)
                .into_iter()
                .collect(),
            ..Split::default()
        },
        None => Split {
            alphabet: cases(distinct_tests(cx, &present, &seen)),
            rest: vec![Witness::ANY],
            ..Split::default()
        },
    };
    with_undecided(cx, col, &present, split)
}

/// `split`, with each constructor `present` in the column that it does not
/// place.
fn with_undecided(cx: &dyn PatCtx, col: &Ty, present: &[&Ctor], mut split: Split) -> Split {
    for &ctor in present {
        let pat = DPat::ctor(ctor.clone());
        let mut placed = false;
        let mut places = Vec::new();
        for (index, case) in split.alphabet.iter().enumerate() {
            if specialize(cx, &pat, case).is_some() {
                placed = true;
            } else if let Some(tested) = ctor.ty()
                && !is_disjoint(cx, tested, case.ctor.ty().unwrap_or(col))
                && case.fields.iter().all(|field| is_inhabited(cx, field))
            {
                places.push(Some(index));
            }
        }
        // One that matches nothing here is reported where it is lowered, not
        // as an arm that earlier ones made unreachable.
        if !placed && (places.is_empty() || !split.rest.is_empty()) {
            places.push(None);
        }
        if !places.is_empty() {
            let case = Case::new(cx, by_fields(ctor), col);
            split.undecided.push((case, places));
        }
    }
    split
}

/// The constructors `present` in a column whose values cannot be listed.
/// `int` and an alias of it are one, and `bool` is its two values where a
/// pattern tests for one of them.
fn distinct_tests(cx: &dyn PatCtx, present: &[&Ctor], seen: &FxHashSet<&Ctor>) -> Vec<Ctor> {
    let mut distinct: Vec<Ctor> = Vec::new();
    for &ctor in present {
        let mut tests = vec![by_fields(ctor)];
        if let Ctor::Type(ty) = ctor
            && matches!(ty.kind(), InferTy::Bool | InferTy::Enum(_))
        {
            let values: Vec<Ctor> = type_values(cx, ty).into_iter().map(Ctor::Type).collect();
            if values.iter().any(|value| seen.contains(value)) {
                tests = values;
            }
        }
        for test in tests {
            let known = |earlier: &Ctor| match (earlier, &test) {
                (Ctor::Type(a), Ctor::Type(b)) => same_type(cx, a, b),
                _ => false,
            };
            if !distinct.iter().any(known) {
                distinct.push(test);
            }
        }
    }
    distinct
}

/// Splits a list column by length: every length the slices in it tell apart,
/// then all the longer ones together.
fn split_list(cx: &dyn PatCtx, col: &Ty, present: &[&Ctor]) -> Split {
    let shapes: Vec<SliceShape> = present
        .iter()
        .filter_map(|ctor| match ctor {
            Ctor::Slice(shape) => Some(*shape),
            _ => None,
        })
        .collect();
    let (mut prefix, mut suffix, mut longest) = (0, 0, 0);
    for shape in &shapes {
        match *shape {
            SliceShape::Fixed(n) => longest = longest.max(n),
            SliceShape::Variable {
                prefix: p,
                suffix: s,
            } => {
                prefix = prefix.max(p);
                suffix = suffix.max(s);
            }
        }
    }
    prefix = prefix.max((longest + 1).saturating_sub(suffix));

    let mut split = Split::default();
    let longer = SliceShape::Variable { prefix, suffix };
    let lengths = (0..prefix + suffix).map(SliceShape::Fixed);
    for length in lengths.chain([longer]) {
        let ctor = Ctor::Slice(length);
        if shapes.iter().any(|shape| shape.covers(length)) {
            split.alphabet.push(Case::new(cx, ctor, col));
        } else {
            split.rest.extend(witness_of(cx, ctor, col));
        }
    }
    split
}

/// The constructors that together hold every value of a type with these
/// `members`; `None` when its values cannot be listed. A list is one case, which
/// [`split_list`] splits by the slices in a column.
fn alphabet(cx: &dyn PatCtx, members: &[Ty]) -> Option<Vec<Ctor>> {
    let [col] = members else {
        return Some(members.iter().cloned().map(Ctor::Member).collect());
    };
    Some(match col.kind() {
        InferTy::Never => Vec::new(),
        InferTy::Null
        | InferTy::Literal(..)
        | InferTy::EnumVariant(..)
        | InferTy::FreshEnumVariant(..) => {
            vec![Ctor::Type(col.with_freshness(Freshness::Regular))]
        }
        InferTy::Bool | InferTy::Enum(_) => {
            type_values(cx, col).into_iter().map(Ctor::Type).collect()
        }
        InferTy::Class(..) => vec![Ctor::Class(col.clone())],
        InferTy::Tuple(elements) => vec![Ctor::Tuple(elements.len())],
        InferTy::List(_) => vec![Ctor::Slice(SliceShape::Variable {
            prefix: 0,
            suffix: 0,
        })],
        _ => return None,
    })
}

/// The values of `bool` or of an enum, each as a type; any other type alone.
pub(crate) fn type_values(cx: &dyn PatCtx, ty: &Ty) -> Vec<Ty> {
    match ty.kind() {
        InferTy::Bool => [true, false]
            .map(|value| Ty::intern(InferTy::Literal(Literal::Bool(value), Freshness::Regular)))
            .to_vec(),
        InferTy::Enum(name) => cx
            .enum_variants(name)
            .into_iter()
            .map(|variant| Ty::intern(InferTy::EnumVariant(name.clone(), variant)))
            .collect(),
        _ => vec![ty.clone()],
    }
}

/// The column types that `ctor` replaces a column of type `col` with.
fn ctor_fields(cx: &dyn PatCtx, ctor: &Ctor, col: &Ty) -> Vec<Ty> {
    match ctor {
        Ctor::Type(_) => Vec::new(),
        Ctor::Class(ty) | Ctor::Interface(ty) => {
            cx.fields(ty).into_iter().map(|(_, field)| field).collect()
        }
        Ctor::Member(member) => vec![member.clone()],
        // On a type that may hold any tuple or list, a shape says nothing
        // about the types of the elements.
        Ctor::Tuple(arity) => match col.kind() {
            InferTy::Tuple(elements) if elements.len() == *arity => elements.to_vec(),
            _ => vec![Ty::intern(InferTy::Unknown); *arity],
        },
        Ctor::Slice(shape) => {
            let element = match col.kind() {
                InferTy::List(element) => element.clone(),
                _ => Ty::intern(InferTy::Unknown),
            };
            vec![element; shape.arity()]
        }
    }
}

/// `ctor` with every field `_`, if it has a value.
fn witness_of(cx: &dyn PatCtx, ctor: Ctor, col: &Ty) -> Option<Witness> {
    let fields = ctor_fields(cx, &ctor, col);
    fields
        .iter()
        .all(|field| is_inhabited(cx, field))
        .then(|| Witness {
            ctor: Some(ctor),
            fields: vec![Witness::ANY; fields.len()],
        })
}

/// What the patterns of `head` together put on the fields of `case`; `None`
/// when one of them does not provably match some value of it, nor take all of
/// the case it is `within`.
fn specialize_all<'p>(
    cx: &dyn PatCtx,
    head: &Slot<'p>,
    case: &Case,
    within: Option<&Case>,
) -> Option<Vec<Slot<'p>>> {
    let mut slots = vec![Slot::new(); case.fields.len()];
    for pat in head {
        match specialize(cx, pat, case) {
            Some(fields) => {
                for (slot, field) in slots.iter_mut().zip(fields) {
                    slot.extend(field);
                }
            }
            None if within.is_some_and(|within| takes_all(cx, pat, within)) => {}
            None => return None,
        }
    }
    Some(slots)
}

/// What `head` puts on the fields of `case`; `None` when `head` does not
/// provably match some value of it.
fn specialize<'p>(cx: &dyn PatCtx, head: &'p DPat, case: &Case) -> Option<Vec<Slot<'p>>> {
    let arity = case.fields.len();
    let mut pats = vec![Slot::new(); arity];
    let DPat::Ctor(tested, fields) = head else {
        return Some(pats);
    };
    match (tested, &case.ctor) {
        (Ctor::Class(a), Ctor::Class(b))
        | (Ctor::Interface(a), Ctor::Interface(b))
        | (Ctor::Member(a), Ctor::Member(b))
            if same_type(cx, a, b) =>
        {
            place(&mut pats, fields, 0);
        }
        (
            Ctor::Type(tested),
            Ctor::Type(ty) | Ctor::Class(ty) | Ctor::Interface(ty) | Ctor::Member(ty),
        ) if covers(cx, tested, ty) => {}
        // The test applies to the value that the member holds.
        (Ctor::Type(ty) | Ctor::Class(ty), Ctor::Member(member)) if covers(cx, member, ty) => {
            constrain(&mut pats[0], head);
        }
        (Ctor::Interface(interface), Ctor::Member(member))
            if covers(cx, interface, member)
                || cx.implemented_fields(interface, member).is_some() =>
        {
            constrain(&mut pats[0], head);
        }
        (Ctor::Interface(interface), Ctor::Class(class)) => {
            for (index, field) in cx
                .implemented_fields(interface, class)?
                .into_iter()
                .zip(fields)
            {
                constrain(&mut pats[index], field);
            }
        }
        (Ctor::Tuple(a), Ctor::Tuple(b)) if a == b => place(&mut pats, fields, 0),
        (Ctor::Slice(a), Ctor::Slice(b)) if a.covers(*b) => {
            let prefix = match a {
                SliceShape::Fixed(_) => fields.len(),
                SliceShape::Variable { prefix, .. } => fields.len().min(*prefix),
            };
            let (front, back) = fields.split_at(prefix);
            place(&mut pats, front, 0);
            // The suffix keeps its distance to the end of the longer list.
            place(&mut pats, back, arity - back.len());
        }
        _ => return None,
    }
    Some(pats)
}

fn place<'p>(pats: &mut [Slot<'p>], fields: &'p [DPat], at: usize) {
    for (slot, field) in pats[at..].iter_mut().zip(fields) {
        constrain(slot, field);
    }
}

/// `ctor`, or for a test of a class type, the class with its fields, which
/// other patterns in the column may look at.
fn by_fields(ctor: &Ctor) -> Ctor {
    match ctor {
        Ctor::Type(ty) if matches!(ty.kind(), InferTy::Class(..)) => Ctor::Class(ty.clone()),
        _ => ctor.clone(),
    }
}

/// Whether `head` matches every value of `case`.
fn takes_all(cx: &dyn PatCtx, head: &DPat, case: &Case) -> bool {
    specialize(cx, head, case).is_some_and(|pats| {
        let mut pairs = pats.iter().zip(&case.fields);
        pairs.all(|(slot, ty)| slot.iter().all(|pat| matches_all(cx, pat, ty)))
    })
}

/// Whether `pat` matches every value of `ty`. This looks at no two patterns
/// together, so it may miss that alternatives do.
fn matches_all(cx: &dyn PatCtx, pat: &DPat, ty: &Ty) -> bool {
    let all = |pats: &[DPat], types: &[Ty]| {
        let mut pairs = pats.iter().zip(types);
        pairs.all(|(pat, ty)| matches_all(cx, pat, ty))
    };
    match pat {
        DPat::Wildcard => true,
        DPat::Or(alternatives) => alternatives.iter().any(|pat| matches_all(cx, pat, ty)),
        DPat::Ctor(Ctor::Type(tested), _) => covers(cx, tested, ty),
        DPat::Ctor(ctor @ (Ctor::Class(tested) | Ctor::Interface(tested)), fields) => {
            covers(cx, tested, ty) && all(fields, &ctor_fields(cx, ctor, ty))
        }
        DPat::Ctor(Ctor::Member(member), fields) => {
            same_type(cx, member, ty) && all(fields, std::slice::from_ref(ty))
        }
        DPat::Ctor(Ctor::Tuple(arity), fields) => {
            matches!(ty.kind(), InferTy::Tuple(slots) if slots.len() == *arity && all(fields, slots))
        }
        DPat::Ctor(Ctor::Slice(shape), _) => {
            matches!(ty.kind(), InferTy::List(_))
                && shape.arity() == 0
                && *shape != SliceShape::Fixed(0)
        }
    }
}

/// Whether a test for `tested` passes for every value of `ty`.
fn covers(cx: &dyn PatCtx, tested: &Ty, ty: &Ty) -> bool {
    tested == ty || same_value(tested, ty).unwrap_or_else(|| cx.is_subtype(ty, tested))
}

fn same_type(cx: &dyn PatCtx, a: &Ty, b: &Ty) -> bool {
    a == b || same_value(a, b).unwrap_or_else(|| cx.is_subtype(a, b) && cx.is_subtype(b, a))
}

fn is_disjoint(cx: &dyn PatCtx, a: &Ty, b: &Ty) -> bool {
    same_value(a, b).map_or_else(|| cx.is_disjoint(a, b), |same| !same)
}

/// Whether two types of one value each are the same, `None` for any others.
/// A match may compare every pair of hundreds of literals, so this answers
/// without the subtype relation. `float` literals have several spellings.
fn same_value(a: &Ty, b: &Ty) -> Option<bool> {
    match (a.kind(), b.kind()) {
        (InferTy::Literal(Literal::Float(_), _), _)
        | (_, InferTy::Literal(Literal::Float(_), _)) => None,
        (InferTy::Literal(a, _), InferTy::Literal(b, _)) => Some(a == b),
        (
            InferTy::EnumVariant(a, a_variant) | InferTy::FreshEnumVariant(a, a_variant),
            InferTy::EnumVariant(b, b_variant) | InferTy::FreshEnumVariant(b, b_variant),
        ) => Some(a_variant == b_variant && a == b),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use super::*;

    // ── Types ───────────────────────────────────────────────────────────

    fn bool_ty() -> Ty {
        Ty::bool()
    }
    fn int_ty() -> Ty {
        Ty::intern(InferTy::Int)
    }
    fn string_ty() -> Ty {
        Ty::intern(InferTy::String)
    }
    fn null_ty() -> Ty {
        Ty::intern(InferTy::Null)
    }
    fn never_ty() -> Ty {
        Ty::never()
    }
    fn unknown_ty() -> Ty {
        Ty::intern(InferTy::Unknown)
    }
    fn bool_lit(v: bool) -> Ty {
        Ty::intern(InferTy::Literal(Literal::Bool(v), Freshness::Regular))
    }
    fn int_lit(v: i64) -> Ty {
        Ty::intern(InferTy::Literal(Literal::Int(v), Freshness::Regular))
    }
    fn list_of(elem: &Ty) -> Ty {
        Ty::list(elem.clone())
    }
    /// `ty | null`, as one union.
    fn opt_of(ty: &Ty) -> Ty {
        let mut members = match ty.kind() {
            InferTy::Union(members) => members.to_vec(),
            _ => vec![ty.clone()],
        };
        if !members.contains(&null_ty()) {
            members.push(null_ty());
        }
        union_of(members)
    }
    fn union_of(members: impl IntoIterator<Item = Ty>) -> Ty {
        Ty::intern(InferTy::Union(members.into_iter().collect()))
    }
    fn type_var(name: &str) -> Ty {
        Ty::from_plain(&baml_type::Ty::type_var(name))
    }
    fn decl(name: &str) -> DeclName {
        crate::test_heads::local(Name::new(name))
    }
    /// A non-generic class by name, for fields declared before their class.
    fn class_ty(name: &str) -> Ty {
        Ty::intern(InferTy::Class(decl(name), Box::new([])))
    }

    // ── Patterns ────────────────────────────────────────────────────────

    /// `_`
    fn any() -> DPat {
        DPat::Wildcard
    }
    /// `n` wildcards.
    fn wilds(n: usize) -> Vec<DPat> {
        vec![any(); n]
    }
    /// A type test for `ty`.
    fn test(ty: Ty) -> DPat {
        DPat::ctor(Ctor::Type(ty))
    }
    /// The literal `v`.
    fn is(v: bool) -> DPat {
        test(bool_lit(v))
    }
    /// `width` bool literals spelling `bits`, lowest bit first.
    fn bits(bits: usize, width: usize) -> impl Iterator<Item = DPat> {
        (0..width).map(move |i| is((bits >> i) & 1 != 0))
    }
    fn or(alts: impl IntoIterator<Item = DPat>) -> DPat {
        DPat::Or(alts.into_iter().collect())
    }
    fn tuple(slots: impl IntoIterator<Item = DPat>) -> DPat {
        let slots: Vec<DPat> = slots.into_iter().collect();
        DPat::Ctor(Ctor::Tuple(slots.len()), slots)
    }
    /// `[a, b]`
    fn slice(elems: impl IntoIterator<Item = DPat>) -> DPat {
        let elems: Vec<DPat> = elems.into_iter().collect();
        DPat::Ctor(Ctor::Slice(SliceShape::Fixed(elems.len())), elems)
    }
    /// `[a, ..rest, z]`
    fn var_slice(
        prefix: impl IntoIterator<Item = DPat>,
        suffix: impl IntoIterator<Item = DPat>,
    ) -> DPat {
        let mut elems: Vec<DPat> = prefix.into_iter().collect();
        let prefix = elems.len();
        elems.extend(suffix);
        let suffix = elems.len() - prefix;
        DPat::Ctor(Ctor::Slice(SliceShape::Variable { prefix, suffix }), elems)
    }
    /// `[..rest]`
    fn any_slice() -> DPat {
        var_slice([], [])
    }
    /// `inner` against the member `member` of a union.
    fn in_member(member: &Ty, inner: DPat) -> DPat {
        DPat::Ctor(Ctor::Member(member.clone()), vec![inner])
    }

    /// A class registered with a [`TestCx`], at some type arguments.
    struct Class {
        name: DeclName,
        ty: Ty,
    }
    impl Class {
        fn new(name: DeclName, args: Box<[Ty]>) -> Self {
            Self {
                ty: Ty::intern(InferTy::Class(name.clone(), args)),
                name,
            }
        }
        /// The same class at type arguments `args`.
        fn at(&self, args: impl IntoIterator<Item = Ty>) -> Self {
            Self::new(self.name.clone(), args.into_iter().collect())
        }
        /// `Class { fields }`
        fn pat(&self, fields: impl IntoIterator<Item = DPat>) -> DPat {
            DPat::Ctor(Ctor::Class(self.ty.clone()), fields.into_iter().collect())
        }
    }

    // ── Context and verdicts ────────────────────────────────────────────

    /// The type system the tests run against: a registry of classes, whose
    /// fields are named `a`, `b`, .., and of aliases. Subtyping knows
    /// identity and literals.
    #[derive(Default)]
    struct TestCx {
        classes: HashMap<DeclName, Vec<Ty>>,
        aliases: HashMap<DeclName, Ty>,
    }
    impl TestCx {
        fn new() -> Self {
            Self::default()
        }
        /// Register `class name { fields }`.
        fn class(&mut self, name: &str, fields: impl IntoIterator<Item = Ty>) -> Class {
            self.classes
                .insert(decl(name), fields.into_iter().collect());
            Class::new(decl(name), Box::new([]))
        }
        /// Register `type name = target`.
        fn alias(&mut self, name: &str, target: Ty) -> Ty {
            self.aliases.insert(decl(name), target);
            Ty::intern(InferTy::TypeAlias(decl(name)))
        }
        /// Judge `arms` over a scrutinee of type `scrut`.
        fn check(&self, scrut: &Ty, arms: &[DPat]) -> Verdict {
            let report = check_match(self, arms, scrut);
            Verdict {
                missing: report.missing.iter().map(|w| self.render(w)).collect(),
                unreachable: report.unreachable,
            }
        }
        fn render(&self, witness: &Witness) -> String {
            witness.render(self, &crate::test_heads::viewpoint())
        }
    }
    impl PatCtx for TestCx {
        fn members(&self, ty: &Ty) -> Vec<Ty> {
            let mut members = match ty.kind() {
                InferTy::TypeAlias(name) => self.members(&self.aliases[name]),
                InferTy::Union(members) => members.iter().flat_map(|m| self.members(m)).collect(),
                _ => vec![ty.clone()],
            };
            let mut seen = HashSet::new();
            members.retain(|member| seen.insert(member.clone()));
            members
        }
        fn enum_variants(&self, name: &DeclName) -> Vec<Name> {
            panic!("no enum is registered: {name:?}")
        }
        fn fields(&self, ty: &Ty) -> Vec<(Name, Ty)> {
            let InferTy::Class(name, _) = ty.kind() else {
                panic!("the fields of {ty:?}");
            };
            ('a'..)
                .map(|name| Name::new(name.to_string()))
                .zip(self.classes[name].clone())
                .collect()
        }
        fn implemented_fields(&self, _interface: &Ty, _class: &Ty) -> Option<Vec<usize>> {
            None
        }
        fn is_disjoint(&self, a: &Ty, b: &Ty) -> bool {
            !a.has_typevar() && !b.has_typevar()
        }
        fn is_subtype(&self, sub: &Ty, sup: &Ty) -> bool {
            let holds = |sub: &Ty| {
                self.members(sup)
                    .iter()
                    .any(|sup| sub == sup || sub.widen_literal() == *sup)
            };
            self.members(sub).iter().all(holds)
        }
    }

    /// The rendering of a `[_, ..rest, _]` witness built by hand.
    fn render_var_slice_witness(prefix: usize, suffix: usize) -> String {
        TestCx::new().render(&Witness {
            ctor: Some(Ctor::Slice(SliceShape::Variable { prefix, suffix })),
            fields: vec![Witness::ANY; prefix + suffix],
        })
    }

    /// The outcome of a match: rendered witnesses, in the order reported, and
    /// the indices of the dead arms.
    struct Verdict {
        missing: Vec<String>,
        unreachable: Vec<usize>,
    }
    impl Verdict {
        /// Exactly these cases are missing.
        #[track_caller]
        fn missing(self, expected: &[&str]) -> Self {
            assert_eq!(self.missing, expected, "missing cases");
            self
        }
        #[track_caller]
        fn exhaustive(self) -> Self {
            self.missing(&[])
        }
        /// Exactly these arms are unreachable.
        #[track_caller]
        fn unreachable(self, expected: &[usize]) -> Self {
            assert_eq!(self.unreachable, expected, "unreachable arms");
            self
        }
        #[track_caller]
        fn all_reachable(self) -> Self {
            self.unreachable(&[])
        }
    }

    /// `class name { a: bool, b: bool }`
    fn bool_pair(name: &str) -> (TestCx, Class) {
        let mut cx = TestCx::new();
        let pair = cx.class(name, [bool_ty(), bool_ty()]);
        (cx, pair)
    }

    // ── Scalars, unions and aliases ─────────────────────────────────────

    #[test]
    fn open_tuple_shapes_compare_slot_patterns_without_consuming_other_values() {
        let cx = TestCx::new();
        let col = unknown_ty();
        let shape = |first| tuple([test(bool_lit(first)), any()]);
        let mut arms = vec![shape(true), shape(true), shape(false)];
        // Non-tuples still need coverage.
        cx.check(&col, &arms)
            .missing(&["(_, _)", "_"])
            .unreachable(&[1]);

        arms.push(any());
        cx.check(&col, &arms).exhaustive().unreachable(&[1]);
    }

    #[test]
    fn bool_exhaustive_with_both_arms() {
        TestCx::new()
            .check(&bool_ty(), &[is(true), is(false)])
            .exhaustive()
            .all_reachable();
    }

    #[test]
    fn bool_non_exhaustive_missing_false() {
        TestCx::new()
            .check(&bool_ty(), &[is(true)])
            .missing(&["false"]);
    }

    #[test]
    fn bool_wildcard_makes_exhaustive() {
        TestCx::new()
            .check(&bool_ty(), &[is(true), any()])
            .exhaustive();
    }

    #[test]
    fn int_requires_wildcard() {
        let int = int_ty();
        TestCx::new()
            .check(&int, &[test(int_lit(1))])
            .missing(&["_"]);
    }

    #[test]
    fn int_with_wildcard_is_exhaustive() {
        let int = int_ty();
        TestCx::new()
            .check(&int, &[test(int_lit(1)), any()])
            .exhaustive();
    }

    #[test]
    fn unreachable_after_wildcard() {
        TestCx::new()
            .check(&bool_ty(), &[any(), is(true)])
            .exhaustive()
            .unreachable(&[1]);
    }

    #[test]
    fn typevar_requires_wildcard() {
        let t = type_var("T");
        TestCx::new().check(&t, &[any()]).exhaustive();
    }

    #[test]
    fn never_is_vacuously_exhaustive() {
        TestCx::new().check(&never_ty(), &[]).exhaustive();
    }

    /// `null` in the outer and in the inner optional are one case, so three
    /// arms cover `bool??` and a second `null` arm is dead.
    #[test]
    fn testing_6_double_optional() {
        let cx = TestCx::new();
        let scrut = opt_of(&opt_of(&bool_ty()));
        let null = || test(null_ty());
        let truth = |v| test(bool_lit(v));

        cx.check(&scrut, &[null(), truth(true), truth(false)])
            .exhaustive();
        cx.check(&scrut, &[null(), null(), truth(true), truth(false)])
            .unreachable(&[1]);
    }

    /// A ctor enumerated once per union layer is one missing case, not two.
    #[test]
    fn testing_43_duplicate_ctors_deduped_in_missing() {
        let cx = TestCx::new();
        let flat = opt_of(&opt_of(&bool_ty()));
        // `opt_of` flattens; only a nested union enumerates `null` twice.
        let nested = union_of([opt_of(&bool_ty()), null_ty()]);
        for scrut in [flat, nested] {
            let truth = |v| test(bool_lit(v));
            cx.check(&scrut, &[truth(true), truth(false)])
                .missing(&["null"]);
        }
    }

    /// Arms `1`, `2`, `2`, `3` over `1 | 2 | 3`: the repeated `2` is dead.
    #[test]
    fn testing_7_or_pattern_unreachable() {
        let scrut = union_of([1, 2, 3].map(int_lit));
        let arms = [1, 2, 2, 3].map(|v| test(int_lit(v)));
        TestCx::new()
            .check(&scrut, &arms)
            .exhaustive()
            .unreachable(&[2]);
    }

    /// `1 | 2 => a; 2 => b`: the dead arm is reported by its source index,
    /// not by its row after the or-pattern is expanded.
    #[test]
    fn testing_40_or_pattern_source_arm_ids() {
        let scrut = union_of([1, 2].map(int_lit));
        let one_or_two = or([1, 2].map(|v| test(int_lit(v))));
        TestCx::new()
            .check(&scrut, &[one_or_two, test(int_lit(2))])
            .unreachable(&[1]);
    }

    /// `type Foo = bool`. Expanding the alias is the context's job; the
    /// column keeps the alias as its type.
    #[test]
    fn testing_45_type_alias_expansion() {
        let mut cx = TestCx::new();
        let foo = cx.alias("Foo", bool_ty());
        let truth = |v| test(bool_lit(v));

        cx.check(&foo, &[truth(true), truth(false)]).exhaustive();
        cx.check(&foo, &[truth(true)]).missing(&["false"]);
    }

    /// `type Tri = 1 | 2 | 3`
    #[test]
    fn testing_45b_alias_to_literal_union() {
        let mut cx = TestCx::new();
        let tri = cx.alias("Tri", union_of([1, 2, 3].map(int_lit)));
        let arms = [1, 2, 3].map(|v| test(int_lit(v)));
        cx.check(&tri, &arms).exhaustive();
    }

    /// `type Tree = Node?; class Node { val: bool, next: Node? }`
    #[test]
    fn testing_45c_alias_with_recursion_terminates() {
        let mut cx = TestCx::new();
        let opt_node = opt_of(&class_ty("Node"));
        let node = cx.class("Node", [bool_ty(), opt_node.clone()]);
        let tree = cx.alias("Tree", opt_node);

        let any_node = node.pat([any(), any()]);
        cx.check(&tree, &[test(null_ty()), any_node]).exhaustive();
    }

    // ── Ports from rustc_pattern_analysis ───────────────────────────────

    /// Port of `test_nested`: `enum E { A(bool), B(bool) }` matched as
    /// `(E, E)`. Here `type E = A | B; class NestedPair { left: E, right: E }`.
    #[test]
    fn rustc_port_nested_type_union_pair() {
        let mut cx = TestCx::new();
        let a = cx.class("A", [bool_ty()]);
        let b = cx.class("B", [bool_ty()]);
        let e = union_of([a.ty.clone(), b.ty.clone()]);
        let pair = cx.class("NestedPair", [e.clone(), e]);

        let any_a = || a.pat([any()]);
        let any_b = || b.pat([any()]);
        let left_a = || pair.pat([any_a(), any()]);
        let left_b = || pair.pat([any_b(), any()]);
        let right_a = || pair.pat([any(), any_a()]);

        cx.check(&pair.ty, &[left_a()]).missing(&[
            "NestedPair { a: B { a: _ }, b: A }",
            "NestedPair { a: B { a: _ }, b: B }",
        ]);
        cx.check(&pair.ty, &[left_a(), left_b()]).exhaustive();
        cx.check(&pair.ty, &[left_a(), right_a()])
            .missing(&["NestedPair { a: B, b: B { a: _ } }"]);
        cx.check(
            &pair.ty,
            &[left_a(), right_a(), pair.pat([any_b(), any_b()])],
        )
        .exhaustive();
    }

    /// Port of `test_witnesses`, over `(Option<bool>, Option<bool>)`. BAML
    /// optionals flatten, so each field ranges over `true | false | null`.
    #[test]
    fn rustc_port_optional_pair_witnesses() {
        let mut cx = TestCx::new();
        let opt_bool = opt_of(&bool_ty());
        let pair = cx.class("OptionalPair", [opt_bool.clone(), opt_bool]);
        let is_false = || test(bool_lit(false));

        cx.check(&pair.ty, &[])
            .missing(&["OptionalPair { a: _, b: _ }"]);
        cx.check(&pair.ty, &[pair.pat([is_false(), is_false()])])
            .missing(&[
                "OptionalPair { a: true, b: bool }",
                "OptionalPair { a: true, b: null }",
                "OptionalPair { a: false, b: true }",
                "OptionalPair { a: false, b: null }",
                "OptionalPair { a: null, b: bool }",
                "OptionalPair { a: null, b: null }",
            ]);
        cx.check(&pair.ty, &[pair.pat([any(), is_false()])])
            .missing(&[
                "OptionalPair { a: _, b: true }",
                "OptionalPair { a: _, b: null }",
            ]);
    }

    /// A half-written match on many fields misses exponentially many cases.
    /// The check stays linear in the fields, and the report is cut.
    #[test]
    fn many_optional_fields_report_a_bounded_list() {
        const FIELDS: usize = 40;
        let mut cx = TestCx::new();
        let wide = cx.class("Wide", vec![opt_of(&bool_ty()); FIELDS]);
        let arms: Vec<DPat> = (0..FIELDS)
            .map(|named| {
                wide.pat((0..FIELDS).map(|field| {
                    if field == named {
                        test(bool_lit(true))
                    } else {
                        any()
                    }
                }))
            })
            .collect();
        let verdict = cx.check(&wide.ty, &arms);
        assert_eq!(verdict.missing.len(), MAX_MISSING);
        assert!(verdict.unreachable.is_empty());
    }

    /// Port of `test_empty`, over `Result<bool, !>`: a variant with a `never`
    /// payload has no values and needs no arm.
    #[test]
    fn rustc_port_empty_variant_payloads_are_ignored() {
        let mut cx = TestCx::new();
        let ok = cx.class("NeverOk", [bool_ty()]);
        let err = cx.class("NeverErr", [never_ty()]);
        let result = union_of([ok.ty.clone(), err.ty]);
        let pair = cx.class("NeverPair", [bool_ty(), result.clone()]);

        let any_ok = || ok.pat([any()]);
        cx.check(&result, &[any_ok()]).exhaustive();
        cx.check(
            &pair.ty,
            &[
                pair.pat([is(true), any_ok()]),
                pair.pat([is(false), any_ok()]),
            ],
        )
        .exhaustive();
    }

    #[test]
    fn rustc_port_bool_empty_match_witnesses() {
        TestCx::new()
            .check(&bool_ty(), &[])
            .missing(&["true", "false"]);
    }

    /// Port of the "large enum" complexity shape: a wildcard after every
    /// variant is dead.
    #[test]
    fn rustc_port_large_enum_type_union_with_trailing_wildcard() {
        let mut cx = TestCx::new();
        let variants: Vec<Class> = (0..20)
            .map(|i| cx.class(&format!("V{i:02}"), [bool_ty()]))
            .collect();
        let scrut = union_of(variants.iter().map(|variant| variant.ty.clone()));
        let mut arms: Vec<DPat> = variants
            .iter()
            .map(|variant| variant.pat([any()]))
            .collect();
        arms.push(any());
        cx.check(&scrut, &arms).exhaustive().unreachable(&[20]);
    }

    /// `[_, ..]` misses `[]`, so a following `_` arm is still useful.
    #[test]
    fn rustc_port_slice_prefix_then_wildcard_keeps_short_length_reachable() {
        let bools = list_of(&bool_ty());
        TestCx::new()
            .check(&bools, &[var_slice([any()], []), any()])
            .exhaustive()
            .all_reachable();
    }

    // ── Classes ─────────────────────────────────────────────────────────

    #[test]
    fn testing_1_cartesian_quad_all_combos() {
        let mut cx = TestCx::new();
        let quad = cx.class("Quad", vec![bool_ty(); 4]);
        let combo = |i| quad.pat(bits(i, 4));

        let all: Vec<DPat> = (0..16).map(combo).collect();
        cx.check(&quad.ty, &all).exhaustive();

        let all_but_one: Vec<DPat> = (0..16).filter(|i| *i != 0b0101).map(combo).collect();
        cx.check(&quad.ty, &all_but_one)
            .missing(&["Quad { a: true, b: false, c: true, d: false }"]);
    }

    #[test]
    fn testing_1b_wildcard_in_class_field() {
        let (cx, pair) = bool_pair("Pair");
        cx.check(
            &pair.ty,
            &[pair.pat([is(true), any()]), pair.pat([is(false), any()])],
        )
        .exhaustive();
    }

    #[test]
    fn class_pair_missing_one_combo() {
        let (cx, pair) = bool_pair("Pair");
        cx.check(
            &pair.ty,
            &[pair.pat([is(true), any()]), pair.pat([is(false), is(true)])],
        )
        .missing(&["Pair { a: false, b: false }"]);
    }

    /// `Ok { true }`, `Ok { false }`, `Err { _ }` over `Ok | Err`.
    #[test]
    fn testing_8_discriminated_union() {
        let mut cx = TestCx::new();
        let ok = cx.class("Ok", [bool_ty()]);
        let err = cx.class("Err", [int_ty()]);
        let scrut = union_of([ok.ty.clone(), err.ty.clone()]);
        let any_err = || err.pat([any()]);

        cx.check(
            &scrut,
            &[ok.pat([is(true)]), ok.pat([is(false)]), any_err()],
        )
        .exhaustive();
        cx.check(&scrut, &[ok.pat([is(true)]), any_err()])
            .missing(&["Ok { a: false }"]);
    }

    /// `class Wrapper<T> { inner: T }` at `int` and at `bool`. The context
    /// does not substitute type arguments, so each is its own class.
    #[test]
    fn testing_9_generic_substitution() {
        let mut cx = TestCx::new();
        let of_int = cx.class("WrapperInt", [int_ty()]);
        let of_bool = cx.class("WrapperBool", [bool_ty()]);

        cx.check(&of_int.ty, &[of_int.pat([any()])]).exhaustive();
        cx.check(
            &of_bool.ty,
            &[of_bool.pat([is(true)]), of_bool.pat([is(false)])],
        )
        .exhaustive();
    }

    #[test]
    fn testing_10_witness_exact_rendering() {
        let (cx, pair) = bool_pair("Pair");
        cx.check(&pair.ty, &[pair.pat([is(true), is(true)])])
            .missing(&[
                "Pair { a: true, b: false }",
                "Pair { a: false, b: true }",
                "Pair { a: false, b: false }",
            ]);
    }

    /// `class A { b: B }; class B { c: C[] }; class C { v: bool }`
    #[test]
    fn testing_11_deep_nesting() {
        let mut cx = TestCx::new();
        let c = cx.class("C", [bool_ty()]);
        let cs = list_of(&c.ty);
        let b = cx.class("B", [cs]);
        let a = cx.class("A", [b.ty.clone()]);

        cx.check(&a.ty, &[a.pat([b.pat([slice([])])])])
            .missing(&["A { a: B { a: [_, ..] } }"]);
    }

    #[test]
    fn testing_22_empty_class() {
        let mut cx = TestCx::new();
        let empty = cx.class("Empty", []);
        cx.check(&empty.ty, &[empty.pat([])]).exhaustive();
    }

    #[test]
    fn testing_24_wildcard_makes_structural_unreachable() {
        let (cx, pair) = bool_pair("Pair");
        cx.check(&pair.ty, &[any(), pair.pat([is(true), is(false)])])
            .exhaustive()
            .unreachable(&[1]);
    }

    /// All 256 combinations of eight bools, then all but one.
    #[test]
    fn testing_27_8bit_cartesian() {
        let mut cx = TestCx::new();
        let octet = cx.class("Octet", vec![bool_ty(); 8]);
        let combo = |i| octet.pat(bits(i, 8));

        let all: Vec<DPat> = (0..256).map(combo).collect();
        cx.check(&octet.ty, &all).exhaustive().all_reachable();

        let all_but_one: Vec<DPat> = (0..256).filter(|i| *i != 0b1011_0100).map(combo).collect();
        cx.check(&octet.ty, &all_but_one).missing(&[
            "Octet { a: false, b: false, c: true, d: false, e: true, f: true, g: false, h: true }",
        ]);
    }

    /// `class Node { val: bool, next: Node? }`
    #[test]
    fn testing_28_linked_list_recursion() {
        let mut cx = TestCx::new();
        let scrut = opt_of(&class_ty("Node"));
        let node = cx.class("Node", [bool_ty(), scrut.clone()]);
        let null = || test(null_ty());

        cx.check(&scrut, &[null(), node.pat([any(), any()])])
            .exhaustive();
        cx.check(&scrut, &[null()])
            .missing(&["Node { a: _, b: _ }"]);
    }

    #[test]
    fn testing_29_5level_deep_nesting() {
        let mut cx = TestCx::new();
        let mut field = bool_ty();
        let inside_out = ["E", "D", "C", "B", "A"].map(|name| {
            let class = cx.class(name, [field.clone()]);
            field = class.ty.clone();
            class
        });
        let scrut = field;
        let leaf = |v| {
            inside_out
                .iter()
                .fold(is(v), |inner, class| class.pat([inner]))
        };

        cx.check(&scrut, &[leaf(true), leaf(false)]).exhaustive();
        cx.check(&scrut, &[leaf(true)])
            .missing(&["A { a: B { a: C { a: D { a: E { a: false } } } } }"]);
    }

    /// `{ true, _ }` and `{ _, false }` leave only `{ false, true }`.
    #[test]
    fn testing_31_subsumption_redundancy() {
        let (cx, pair) = bool_pair("Pair");
        let a_true = || pair.pat([is(true), any()]);
        let b_false = || pair.pat([any(), is(false)]);
        let both = |a, b| pair.pat([is(a), is(b)]);

        cx.check(&pair.ty, &[a_true(), b_false()])
            .missing(&["Pair { a: false, b: true }"]);
        cx.check(&pair.ty, &[a_true(), b_false(), both(true, false)])
            .unreachable(&[2]);
        cx.check(&pair.ty, &[a_true(), b_false(), both(false, true)])
            .exhaustive();
    }

    /// A union of 15 field-less classes, all covered, then all but `G`.
    #[test]
    fn testing_32_alphabet_union() {
        let mut cx = TestCx::new();
        let classes: Vec<(char, Class)> = ('A'..='O')
            .map(|name| (name, cx.class(&name.to_string(), [])))
            .collect();
        let scrut = union_of(classes.iter().map(|(_, class)| class.ty.clone()));

        let all: Vec<DPat> = classes.iter().map(|(_, class)| class.pat([])).collect();
        cx.check(&scrut, &all).exhaustive();

        let all_but_g: Vec<DPat> = classes
            .iter()
            .filter(|(name, _)| *name != 'G')
            .map(|(_, class)| class.pat([]))
            .collect();
        cx.check(&scrut, &all_but_g).missing(&["G {}"]);
    }

    /// Eight combinations covered by four arms of two, no top-level wildcard.
    #[test]
    fn testing_35_partial_wildcard_cartesian() {
        let mut cx = TestCx::new();
        let triple = cx.class("Triple", vec![bool_ty(); 3]);
        let arm = |a, b| triple.pat([is(a), is(b), any()]);
        cx.check(
            &triple.ty,
            &[
                arm(true, true),
                arm(true, false),
                arm(false, true),
                arm(false, false),
            ],
        )
        .exhaustive();
    }

    #[test]
    fn testing_36_64_arm_scale() {
        let mut cx = TestCx::new();
        let sextet = cx.class("Sextet", vec![bool_ty(); 6]);
        let arms: Vec<DPat> = (0..64).map(|i| sextet.pat(bits(i, 6))).collect();
        cx.check(&sextet.ty, &arms).exhaustive().all_reachable();
    }

    /// One missing combination is one witness, whatever path finds it.
    #[test]
    fn testing_37_witness_uniqueness() {
        let (cx, pair) = bool_pair("P");
        let both = |a, b| pair.pat([is(a), is(b)]);
        cx.check(
            &pair.ty,
            &[both(true, true), both(true, false), both(false, true)],
        )
        .missing(&["P { a: false, b: false }"]);
    }

    /// `class A { x: B, y: B, z: B }; class B { p: bool, q: bool }`, one arm
    /// for each of the 4³ combinations.
    #[test]
    fn testing_38_mixed_deep_wide() {
        let mut cx = TestCx::new();
        let b = cx.class("B", [bool_ty(), bool_ty()]);
        let a = cx.class("A", vec![b.ty.clone(); 3]);
        let combo = |i: usize| a.pat([0, 2, 4].map(|shift| b.pat(bits(i >> shift, 2))));
        let arms: Vec<DPat> = (0..64).map(combo).collect();
        cx.check(&a.ty, &arms).exhaustive().all_reachable();
    }

    /// 258 nested one-field classes: a missing leaf that deep must surface
    /// rather than be cut off by a recursion limit.
    #[test]
    fn testing_41_deep_chain_missing_leaf() {
        let mut cx = TestCx::new();
        let mut ty = bool_ty();
        let mut arm = is(true);
        let mut missing = "false".to_string();
        for i in (0..258).rev() {
            let name = format!("C{i}");
            let class = cx.class(&name, [ty]);
            arm = class.pat([arm]);
            missing = format!("{name} {{ a: {missing} }}");
            ty = class.ty;
        }
        cx.check(&ty, &[arm]).missing(&[&missing]);
    }

    // ── Uninhabited types ───────────────────────────────────────────────

    /// `never[]` has one value, `[]`: no longer list can be filled.
    #[test]
    fn testing_42_list_of_never_empty_arm_is_exhaustive() {
        let nevers = list_of(&never_ty());
        TestCx::new().check(&nevers, &[slice([])]).exhaustive();
    }

    /// `class Outer { f: Inner }; class Inner { f: never }`
    #[test]
    fn testing_46_nested_uninhabited_class_empty_match_exhaustive() {
        let mut cx = TestCx::new();
        let inner = cx.class("Inner", [never_ty()]);
        let outer = cx.class("Outer", [inner.ty]);
        cx.check(&outer.ty, &[]).exhaustive();
    }

    /// `class A { x: A }` has no finite value, but a cycle alone never proves
    /// a type uninhabited (as in rustc): the check terminates and reports it.
    #[test]
    fn testing_46b_self_recursive_class_treated_as_inhabited() {
        let mut cx = TestCx::new();
        let a = cx.class("A", [class_ty("A")]);
        cx.check(&a.ty, &[]).missing(&["A { a: _ }"]);
    }

    #[test]
    fn testing_46c_wildcard_over_uninhabited_class_unreachable() {
        let mut cx = TestCx::new();
        let empty = cx.class("Empty", [never_ty()]);
        cx.check(&empty.ty, &[any()]).exhaustive().unreachable(&[0]);
    }

    /// Arms that cover a class by its fields leave nothing for a test of the
    /// class, also where the scrutinee may be anything else.
    #[test]
    fn class_covered_by_fields_in_unknown_makes_its_test_unreachable() {
        let (cx, pair) = bool_pair("Pair");
        let half = |a| pair.pat([is(a), any()]);
        cx.check(
            &Ty::intern(InferTy::Unknown),
            &[half(true), half(false), test(pair.ty.clone()), any()],
        )
        .exhaustive()
        .unreachable(&[2]);
    }

    /// No value is an `Empty`, whether or not `T` stands for that class.
    #[test]
    fn uninhabited_class_beside_type_parameter_unreachable() {
        let mut cx = TestCx::new();
        let empty = cx.class("Empty", [never_ty()]);
        let t = type_var("T");
        cx.check(
            &union_of([empty.ty.clone(), t.clone()]),
            &[empty.pat([any()]), test(t)],
        )
        .exhaustive()
        .unreachable(&[0]);
    }

    // ── Lists ───────────────────────────────────────────────────────────

    #[test]
    fn array_pair_missing_diagonal() {
        let bools = list_of(&bool_ty());
        TestCx::new()
            .check(
                &bools,
                &[slice([is(true), any()]), slice([is(false), is(true)])],
            )
            .missing(&["[false, false]", "[]", "[_]", "[_, _, _, ..]"]);
    }

    #[test]
    fn array_rest_covers_all_lengths() {
        let bools = list_of(&bool_ty());
        TestCx::new()
            .check(
                &bools,
                &[slice([]), slice([any()]), var_slice([any(), any()], [])],
            )
            .exhaustive();
    }

    #[test]
    fn testing_2_variable_prefix_suffix() {
        let bools = list_of(&bool_ty());
        TestCx::new()
            .check(&bools, &[var_slice([is(true)], [is(false)]), any_slice()])
            .exhaustive()
            .all_reachable();
    }

    #[test]
    fn testing_3_mixed_lengths() {
        let cx = TestCx::new();
        let int = int_ty();
        let ints = list_of(&int);
        let len = |n| slice(wilds(n));
        let three_up = || var_slice(wilds(3), []);

        cx.check(&ints, &[len(0), len(1), len(2), three_up()])
            .exhaustive();
        cx.check(&ints, &[len(0), len(1), three_up()])
            .missing(&["[_, _]"]);

        let one_two = slice([1, 2].map(|v| test(int_lit(v))));
        cx.check(&ints, &[len(0), len(1), len(2), one_two, three_up()])
            .unreachable(&[3]);
    }

    /// `class Result { ok: bool, val: bool }`, matched as `Result[]`.
    #[test]
    fn testing_4_array_of_classes() {
        let (cx, result) = bool_pair("Result");
        let list = list_of(&result.ty);
        let empty = || slice([]);
        let one = |ok| slice([result.pat([is(ok), any()])]);
        let two_up = || var_slice(wilds(2), []);

        cx.check(&list, &[empty(), one(true), one(false), two_up()])
            .exhaustive();
        cx.check(&list, &[empty(), one(true), two_up()]).missing(&[
            "[Result { a: false, b: true }]",
            "[Result { a: false, b: false }]",
        ]);
    }

    /// `class Container { tag: bool, items: bool[] }`
    #[test]
    fn testing_5_class_with_array_field() {
        let mut cx = TestCx::new();
        let bools = list_of(&bool_ty());
        let container = cx.class("Container", [bool_ty(), bools]);
        let true_empty = || container.pat([is(true), slice([])]);
        let true_nonempty = || container.pat([is(true), var_slice([any()], [])]);
        let any_false = || container.pat([is(false), any()]);

        cx.check(&container.ty, &[true_empty(), true_nonempty(), any_false()])
            .exhaustive();
        cx.check(&container.ty, &[true_nonempty(), any_false()])
            .missing(&["Container { a: true, b: [] }"]);
    }

    #[test]
    fn testing_12a_empty_only_arm_for_list() {
        let ints = list_of(&int_ty());
        TestCx::new()
            .check(&ints, &[slice([])])
            .missing(&["[_, ..]"]);
    }

    #[test]
    fn testing_13_var_covers_fixed_unreachable() {
        let bools = list_of(&bool_ty());
        TestCx::new()
            .check(&bools, &[any_slice(), slice([is(true)])])
            .exhaustive()
            .unreachable(&[1]);
    }

    /// `[_, ..]` and `[.., _]` both match exactly the non-empty lists, so the
    /// second is dead and `[]` is missing.
    #[test]
    fn testing_14_two_vars_redundant_coverage() {
        let bools = list_of(&bool_ty());
        TestCx::new()
            .check(&bools, &[var_slice([any()], []), var_slice([], [any()])])
            .missing(&["[]"])
            .unreachable(&[1]);
    }

    #[test]
    fn testing_15_prefix_only_var_misses_zero() {
        let bools = list_of(&bool_ty());
        TestCx::new()
            .check(&bools, &[var_slice([any()], [])])
            .missing(&["[]"]);
    }

    #[test]
    fn testing_16_arity2_var_misses_short_lengths() {
        let bools = list_of(&bool_ty());
        TestCx::new()
            .check(&bools, &[var_slice(wilds(2), [])])
            .missing(&["[]", "[_]"]);
    }

    #[test]
    fn testing_17_var_covers_long_fixed() {
        let ints = list_of(&int_ty());
        TestCx::new()
            .check(&ints, &[any_slice(), slice(wilds(2))])
            .exhaustive()
            .unreachable(&[1]);
    }

    #[test]
    fn testing_18_asymmetric_var() {
        let cx = TestCx::new();
        let bools = list_of(&bool_ty());
        let three_and_one = || var_slice(wilds(3), [any()]);

        cx.check(&bools, &[three_and_one()])
            .missing(&["[]", "[_]", "[_, _]", "[_, _, _]"]);
        cx.check(&bools, &[three_and_one(), any_slice()])
            .exhaustive();
    }

    /// `[[true, _]]`, `[[false, true]]`, `[..]` over `bool[][]`.
    #[test]
    fn testing_19_slice_of_slices() {
        let bools = list_of(&bool_ty());
        let lists = list_of(&bools);
        TestCx::new()
            .check(
                &lists,
                &[
                    slice([slice([is(true), any()])]),
                    slice([slice([is(false), is(true)])]),
                    any_slice(),
                ],
            )
            .exhaustive()
            .all_reachable();
    }

    #[test]
    fn testing_21_class_with_var_slice_field() {
        let mut cx = TestCx::new();
        let bools = list_of(&bool_ty());
        let holder = cx.class("Holder", [bools]);
        cx.check(&holder.ty, &[holder.pat([any_slice()])])
            .exhaustive();
    }

    /// `class Outer { rows: Inner[] }; class Inner { val: bool }`
    #[test]
    fn testing_23_class_slice_class_nesting() {
        let mut cx = TestCx::new();
        let inner = cx.class("Inner", [bool_ty()]);
        let rows = list_of(&inner.ty);
        let outer = cx.class("Outer", [rows]);

        let one_true = outer.pat([slice([inner.pat([is(true)])])]);
        cx.check(&outer.ty, &[one_true]).missing(&[
            "Outer { a: [Inner { a: false }] }",
            "Outer { a: [] }",
            "Outer { a: [_, _, ..] }",
        ]);
    }

    #[test]
    fn testing_26_or_pattern_simulated_rows() {
        let int = int_ty();
        let ints = list_of(&int);
        let starts_with = |v| slice([test(int_lit(v)), any()]);
        TestCx::new()
            .check(
                &ints,
                &[starts_with(1), starts_with(2), starts_with(3), any()],
            )
            .exhaustive()
            .all_reachable();
    }

    /// `[[[true]]]` over `bool[][][]`, with and without `[..]`.
    #[test]
    fn testing_30_3d_slice() {
        let cx = TestCx::new();
        let one_d = list_of(&bool_ty());
        let two_d = list_of(&one_d);
        let three_d = list_of(&two_d);
        let deep = || slice([slice([slice([is(true)])])]);

        cx.check(&three_d, &[deep(), any_slice()])
            .exhaustive()
            .all_reachable();
        cx.check(&three_d, &[deep()]).missing(&[
            "[[[false]]]",
            "[[[]]]",
            "[[[_, _, ..]]]",
            "[[]]",
            "[[_, _, ..]]",
            "[]",
            "[_, _, ..]",
        ]);
    }

    /// `class O { rows: M[] }; class M { items: I[] }; class I { v: bool }`
    #[test]
    fn testing_33_alternating_structural() {
        let mut cx = TestCx::new();
        let i = cx.class("I", [bool_ty()]);
        let items = list_of(&i.ty);
        let m = cx.class("M", [items]);
        let rows = list_of(&m.ty);
        let o = cx.class("O", [rows]);

        let deep = o.pat([slice([m.pat([slice([i.pat([is(true)])])])])]);
        cx.check(&o.ty, &[deep]).missing(&[
            "O { a: [M { a: [I { a: false }] }] }",
            "O { a: [M { a: [] }] }",
            "O { a: [M { a: [_, _, ..] }] }",
            "O { a: [] }",
            "O { a: [_, _, ..] }",
        ]);
    }

    #[test]
    fn testing_34_wide_variable_slice() {
        let bool = bool_ty();
        let bools = list_of(&bool);
        let five_and_three = var_slice(wilds(5), wilds(3));
        TestCx::new()
            .check(&bools, &[five_and_three, any_slice()])
            .exhaustive();
    }

    /// `[.., true]` does not cover `[true, false]`: suffix fields line up with
    /// the end of a longer list, not with its start.
    #[test]
    fn testing_39_suffix_slice_does_not_cover_wrong_fixed_tail() {
        let bools = list_of(&bool_ty());
        TestCx::new()
            .check(
                &bools,
                &[var_slice([], [is(true)]), slice([is(true), is(false)])],
            )
            .all_reachable();
    }

    #[test]
    fn testing_44_prefix_only_var_witness_comma_before_rest() {
        assert_eq!(render_var_slice_witness(2, 0), "[_, _, ..]");
    }

    // ── Tagged unions ───────────────────────────────────────────────────

    /// `Cls | int[]` in a context that tags union members. Lists of a union
    /// split by length only once the column is projected to the list member.
    struct ClsOrInts {
        cx: TestCx,
        cls: Class,
        ints: Ty,
        scrut: Ty,
    }
    impl ClsOrInts {
        fn new() -> Self {
            let mut cx = TestCx::new();
            let cls = cx.class("Cls", []);
            let ints = list_of(&int_ty());
            let scrut = union_of([cls.ty.clone(), ints.clone()]);
            Self {
                cx,
                cls,
                ints,
                scrut,
            }
        }
        /// Check a `Cls {}` arm followed by `slices` over the list member.
        fn check_cls_then(&self, slices: impl IntoIterator<Item = DPat>) -> Verdict {
            let mut arms = vec![in_member(&self.cls.ty, self.cls.pat([]))];
            arms.extend(slices.into_iter().map(|slice| in_member(&self.ints, slice)));
            self.cx.check(&self.scrut, &arms)
        }
    }

    #[test]
    fn testing_47_union_member_slice_wildcard_exhaustive() {
        let t = ClsOrInts::new();
        t.check_cls_then([any_slice()]).exhaustive();
    }

    #[test]
    fn testing_48_union_member_partial_slice_non_exhaustive() {
        let t = ClsOrInts::new();
        t.check_cls_then([slice([any()])])
            .missing(&["[]", "[_, _, ..]"]);
    }

    #[test]
    fn testing_49_union_member_combined_slices_exhaustive() {
        let t = ClsOrInts::new();
        t.check_cls_then([slice([]), var_slice([any()], [])])
            .exhaustive();
    }

    #[test]
    fn testing_50_union_member_missing_branch() {
        ClsOrInts::new().check_cls_then([]).missing(&["[..]"]);
    }

    #[test]
    fn testing_51_union_member_wildcard_covers_all() {
        let t = ClsOrInts::new();
        t.cx.check(&t.scrut, &[any()]).exhaustive();
    }

    // ── Rigid (type variable, projection) rows: possible, never covering ──

    /// `let t: T` in a `bool` column is outside the column's alphabet: it
    /// covers nothing, yet needs a branch of its own to not look dead.
    #[test]
    fn rigid_single_row_in_finite_column_is_possible_not_covering() {
        let cx = TestCx::new();
        let bool = bool_ty();
        let rigid = || test(type_var("T"));

        cx.check(&bool, &[rigid(), any()])
            .exhaustive()
            .all_reachable();
        cx.check(&bool, &[rigid()])
            .missing(&["true", "false"])
            .all_reachable();
    }

    #[test]
    fn rigid_single_row_among_full_concrete_cover_is_not_unreachable() {
        let bool = bool_ty();
        TestCx::new()
            .check(&bool, &[test(type_var("T")), is(true), is(false)])
            .exhaustive()
            .all_reachable();
    }

    /// `let t: T[]` in a `string[]` column covers no length class.
    #[test]
    fn rigid_single_row_in_list_column_is_possible_not_covering() {
        let cx = TestCx::new();
        let strings = list_of(&string_ty());
        let rigid = || test(list_of(&type_var("T")));

        cx.check(&strings, &[rigid(), any()])
            .exhaustive()
            .all_reachable();
        cx.check(&strings, &[rigid()])
            .missing(&["[]", "[_, ..]"])
            .all_reachable();
    }

    /// Generics are invariant: `Box<T>` is a possible, non-covering row in a
    /// `Box<int>` column, and a cover in a `Box<T>` column.
    #[test]
    fn class_ctor_args_are_identity_relevant() {
        let mut cx = TestCx::new();
        let boxed = cx.class("Box", [int_ty()]);
        let of_int = boxed.at([int_ty()]);
        let of_t = boxed.at([type_var("T")]);
        let rigid = || of_t.pat([any()]);

        cx.check(&of_int.ty, &[rigid(), any()])
            .exhaustive()
            .all_reachable();
        cx.check(&of_int.ty, &[rigid()])
            .missing(&["Box<int> { a: _ }"])
            .all_reachable();
        cx.check(&of_t.ty, &[of_t.pat([any()])])
            .exhaustive()
            .all_reachable();
    }

    /// `Box<T> { 1 }`, `Box<int> { _ }` over `Box<int>`. The second arm covers
    /// everything, also where the first may match, so neither is missing nor
    /// unreachable.
    #[test]
    fn rigid_class_branch_does_not_manufacture_witnesses() {
        let mut cx = TestCx::new();
        let boxed = cx.class("Box", [int_ty()]);
        let of_int = boxed.at([int_ty()]);
        let of_t = boxed.at([type_var("T")]);
        let rigid_one = || of_t.pat([test(int_lit(1))]);

        cx.check(&of_int.ty, &[rigid_one(), of_int.pat([any()])])
            .exhaustive()
            .all_reachable();
        // Alone the rigid arm is not exhaustive, and its branch does not
        // report the missing case a second time.
        cx.check(&of_int.ty, &[rigid_one()])
            .missing(&["Box<int> { a: _ }"])
            .all_reachable();
    }

    /// `Holder { let t: T[], 1 }`, `Holder { [..], _ }` with a `string[]`
    /// first field. The refutable `1` leaves cases where the rigid row may match,
    /// which the second row covers.
    #[test]
    fn rigid_single_head_in_list_column_does_not_manufacture_witnesses() {
        let mut cx = TestCx::new();
        let int = int_ty();
        let strings = list_of(&string_ty());
        let holder = cx.class("Holder", [strings, int]);

        let rigid_list = test(list_of(&type_var("T")));
        let rigid = holder.pat([rigid_list, test(int_lit(1))]);
        let cover = holder.pat([any_slice(), any()]);
        cx.check(&holder.ty, &[rigid, cover])
            .exhaustive()
            .all_reachable();
    }
}
