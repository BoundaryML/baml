//! Objects, lists, tuples and maps written out. One that is owned takes what
//! is put in it. One that is only borrowed may borrow it.

use baml_base::{Hold, Name};
use baml_compiler2_ast::{
    ArrayExprElement, Expr, ExprId, MapExprMember, ObjectExprField, ObjectExprMember,
};
use baml_compiler2_hir_ty::{extern_loc::ClassRef, layout};
use baml_type::Ty;

use crate::{
    check::{At, Checker, Source, Use, Value, Want, instantiate},
    error::Problem,
    place::Place,
    state::{Borrower, Holder, Loss, Taker},
};

/// A literal while its parts are walked.
struct Literal<'a, 'db> {
    want: &'a Want,
    /// `None` for a list, a tuple or a map.
    class: Option<ClassRef<'db>>,
    taker: Taker,
    to: Borrower,
    holder: Holder,
    value: Value,
    /// The expressions of its parts that weren't walked yet.
    rest: Vec<ExprId>,
    /// What it owns, each with the position of the field it is in.
    owned: Vec<(usize, Vec<ExprId>)>,
}

/// A piece that `...x` puts in a literal.
struct Piece {
    /// `None` for the elements of a list.
    field: Option<Name>,
    copies: bool,
}

impl<'db> Checker<'db> {
    pub(crate) fn object(
        &mut self,
        expr: ExprId,
        members: &[ObjectExprMember],
        want: &Want,
    ) -> Value {
        let (class, name) = match self.unfold(&self.type_of(expr)) {
            Ty::Class(head, _) => (
                layout::class_ref_of(self.db, &head),
                head.name().to_string(),
            ),
            _ => (None, String::new()),
        };
        let mut literal = Literal {
            want,
            class,
            taker: Taker::Written(name),
            to: Borrower::Object,
            holder: self.holder(),
            value: Value::new(),
            rest: members
                .iter()
                .map(|member| match member {
                    ObjectExprMember::Field(field) => field.value,
                    ObjectExprMember::Spread(from) => *from,
                })
                .collect(),
            owned: Vec::new(),
        };
        for (position, member) in members.iter().enumerate() {
            // A later member wins, and `...x` has every field.
            let later = &members[position + 1..];
            let replaced = later
                .iter()
                .any(|member| matches!(member, ObjectExprMember::Spread(_)));
            match member {
                ObjectExprMember::Field(field) => {
                    if replaced && want.is_own() && self.may_have_drop(&self.type_of(field.value)) {
                        self.result.ends.overwritten.insert(field.value);
                    }
                    self.part(&mut literal, Some(&field.name), field.value);
                }
                ObjectExprMember::Spread(from) => {
                    let mut pieces = self.pieces(*from);
                    pieces.retain(|piece| {
                        let written =
                            |field: &ObjectExprField| Some(&field.name) == piece.field.as_ref();
                        !replaced && !ObjectExprMember::fields(later).any(written)
                    });
                    self.spread(&mut literal, pieces, *from);
                }
            }
        }
        self.finish(literal)
    }

    pub(crate) fn array(&mut self, elements: &[ArrayExprElement], want: &Want) -> Value {
        let parts = elements.iter().map(|element| match *element {
            ArrayExprElement::Item(part) | ArrayExprElement::Spread(part) => part,
        });
        let mut literal = self.list(want, parts.collect());
        for element in elements {
            match *element {
                ArrayExprElement::Item(item) => self.part(&mut literal, None, item),
                ArrayExprElement::Spread(from) => {
                    let pieces = self.pieces(from);
                    self.spread(&mut literal, pieces, from);
                }
            }
        }
        self.finish(literal)
    }

    pub(crate) fn tuple(&mut self, elements: &[ExprId], want: &Want) -> Value {
        let mut literal = self.list(want, elements.to_vec());
        for &element in elements {
            self.part(&mut literal, None, element);
        }
        self.finish(literal)
    }

    pub(crate) fn map(&mut self, expr: ExprId, members: &[MapExprMember], want: &Want) -> Value {
        if members.len() > 1 && want.is_own() && self.may_have_drop(&self.type_of(expr)) {
            self.result.ends.overwritten.insert(expr);
        }
        let parts = members.iter().flat_map(|member| match member {
            MapExprMember::Entry(entry) => vec![entry.key, entry.value],
            MapExprMember::Spread(from) => vec![*from],
        });
        let mut literal = self.list(want, parts.collect());
        for member in members {
            match member {
                MapExprMember::Entry(entry) => {
                    self.part(&mut literal, None, entry.key);
                    self.part(&mut literal, None, entry.value);
                }
                MapExprMember::Spread(from) => {
                    let pieces = self.pieces(*from);
                    self.spread(&mut literal, pieces, *from);
                }
            }
        }
        self.finish(literal)
    }

    fn list<'a>(&mut self, want: &'a Want, parts: Vec<ExprId>) -> Literal<'a, 'db> {
        Literal {
            want,
            class: None,
            taker: Taker::List,
            to: Borrower::List,
            holder: self.holder(),
            value: Value::new(),
            rest: parts,
            owned: Vec::new(),
        }
    }

    fn finish(&mut self, literal: Literal<'_, 'db>) -> Value {
        self.state.end_loans_of(literal.holder);
        let mut value = literal.value;
        // One that borrows a part can't end as a whole.
        if value.is_borrow() {
            let mut owned = literal.owned;
            owned.sort_by_key(|(position, _)| *position);
            value.made = owned.into_iter().flat_map(|(_, made)| made).collect();
            self.keep(&value.made);
        }
        // A name for this may change it only when it asked to.
        value.mutable = literal.want.hold != Hold::Look || !value.is_borrow();
        value
    }

    /// Whether what `want` makes of the literal may change this part of it.
    fn part_can_change(&self, literal: &Literal<'_, 'db>, field: Option<&Name>) -> bool {
        literal.want.hold == Hold::Mut
            && field.is_none_or(|field| {
                literal
                    .class
                    .is_some_and(|class| layout::class_field_is_mutable(self.db, class, field))
            })
    }

    /// Puts `expr` in a literal.
    fn part(&mut self, literal: &mut Literal<'_, 'db>, field: Option<&Name>, expr: ExprId) {
        literal.rest.remove(0);
        let mark = self.body.marks.get(&expr).copied();
        if literal.want.is_own() {
            if mark == Some(Hold::Mut) {
                let taker = literal.taker.clone();
                self.report(expr, Problem::KeepsABorrow { taker });
            }
            self.keep_part_during(expr, &literal.rest);
            self.eval(expr, &Want::own(literal.taker.clone()));
            return;
        }
        if mark == Some(Hold::Mut) {
            self.is_somewhere(expr);
        }
        let position = field.zip(literal.class).and_then(|(field, class)| {
            let fields = layout::class_fields(self.db, class);
            fields.iter().position(|(name, _)| name == field)
        });
        let position = position.unwrap_or(literal.owned.len());
        let can_change = self.part_can_change(literal, field);
        let copies = self.copies(&self.type_of(expr));
        let nested = matches!(
            self.body.exprs[expr],
            Expr::Object { .. } | Expr::Array { .. } | Expr::Tuple { .. } | Expr::Map { .. }
        );
        let want = if mark == Some(Hold::Own) || copies && mark.is_none() {
            Want::own(literal.taker.clone())
        } else {
            Want {
                leaves: literal.want.leaves,
                ..Want::part(mark == Some(Hold::Mut) || nested && can_change)
            }
        };
        let place = self.place(expr).map(|place| place.written);
        if want.is_own() {
            self.keep_part_during(expr, &literal.rest);
        }
        let part = self.eval(expr, &want);
        if want.is_own() || !part.is_borrow() {
            if !copies {
                literal.owned.push((position, vec![expr]));
            }
            return;
        }
        literal.owned.push((position, part.made.clone()));
        if part.lent || part.piece {
            // Cleanup would have to wait for something without a name.
            self.report(expr, Problem::NeedsAName);
        }
        match field {
            None if can_change => self.report(expr, Problem::ListOfBorrowsCanChange),
            Some(field) if can_change && !part.mutable => {
                let field = field.clone();
                self.report(expr, Problem::FieldNeedsMut { field, place });
            }
            _ => {}
        }
        self.keep_part(literal, field, part, expr);
    }

    /// Lets the literal hold what `part` borrows.
    fn keep_part(
        &mut self,
        literal: &mut Literal<'_, 'db>,
        field: Option<&Name>,
        part: Value,
        expr: ExprId,
    ) {
        if let (Some(class), Some(field)) = (literal.class, field)
            && self.has_drop(class)
        {
            let Taker::Written(class) = literal.taker.clone() else {
                unreachable!("an object is taken by its class")
            };
            let part = field.to_string();
            self.report(expr, Problem::DropNeedsAllParts { class, part });
        }
        self.lend_all(
            part.sources.clone(),
            literal.holder,
            &literal.to,
            At::Expr(expr),
        );
        let value = std::mem::take(&mut literal.value);
        literal.value = value.join(part);
    }

    /// `...x` is `pieces` of `x` written out.
    fn spread(&mut self, literal: &mut Literal<'_, 'db>, pieces: Vec<Piece>, from: ExprId) {
        literal.rest.remove(0);
        let all_copied = pieces.iter().all(|piece| piece.copies);
        if literal.want.is_own() && !all_copied {
            self.keep_part_during(from, &literal.rest);
        }
        let Some(place) = self.place(from) else {
            let want = if literal.want.is_own() && !all_copied {
                Want::own(literal.taker.clone())
            } else {
                Want::look()
            };
            let value = self.eval(from, &want);
            if !all_copied {
                self.spreads_apart(literal, from);
                literal.owned.push((literal.owned.len(), vec![from]));
                if value.is_borrow() {
                    self.report(from, Problem::NeedsAName);
                }
            }
            return;
        };
        self.indexes(from);
        if all_copied {
            return self.access(&place, Use::Look, from);
        }
        if literal.want.is_own() {
            self.spreads_apart(literal, from);
            return self.give(&place, Loss::Given(literal.taker.clone()), from);
        }
        for piece in pieces {
            let mut part: Place = place.clone();
            match &piece.field {
                Some(field) => part.enter_field(field, true, Ty::Error),
                None => part.enter_element(Ty::Error),
            }
            self.access(&part, Use::Look, from);
            if piece.copies {
                continue;
            }
            if self.part_can_change(literal, piece.field.as_ref()) {
                let problem = match &piece.field {
                    Some(field) => Problem::FieldNeedsMut {
                        field: field.clone(),
                        place: None,
                    },
                    None => Problem::ListOfBorrowsCanChange,
                };
                self.report(from, problem);
            }
            let value = Value {
                sources: vec![Source {
                    path: part.path,
                    mutable: false,
                }],
                ..Value::default()
            };
            self.keep_part(literal, piece.field.as_ref(), value, from);
        }
    }

    /// The pieces of the value `from`.
    fn pieces(&self, from: ExprId) -> Vec<Piece> {
        match self.unfold(&self.type_of(from)) {
            Ty::Class(head, args) => {
                let Some(class) = layout::class_ref_of(self.db, &head) else {
                    return Vec::new();
                };
                layout::class_fields(self.db, class)
                    .into_iter()
                    .map(|(name, ty)| Piece {
                        field: Some(name),
                        copies: self.copies(&instantiate(&ty, &args)),
                    })
                    .collect()
            }
            Ty::List(element) => vec![Piece {
                field: None,
                copies: self.copies(&element),
            }],
            Ty::Map { key, value } => vec![Piece {
                field: None,
                copies: self.copies(&key) && self.copies(&value),
            }],
            other => vec![Piece {
                field: None,
                copies: self.copies(&other),
            }],
        }
    }

    /// Spreading an object takes it apart.
    fn spreads_apart(&mut self, literal: &Literal<'_, 'db>, from: ExprId) {
        let is_owned = literal.want.is_own() && literal.class.is_some();
        if is_owned && self.may_have_drop(&self.type_of(from)) {
            self.result.ends.spreads.insert(from);
        }
        if let Ty::Class(head, _) = self.unfold(&self.type_of(from))
            && let Some(class) = layout::class_ref_of(self.db, &head)
            && self.has_drop(class)
        {
            let class = head.name().to_string();
            self.report(from, Problem::TakesApartADrop { class });
        }
    }
}
