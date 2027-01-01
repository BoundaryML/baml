//! Calls: what each argument is lent or given for, and what the result
//! borrows from.

use baml_base::{Hold, Name};
use baml_compiler2_ast::{CallArg, Expr, ExprId};
use baml_compiler2_hir_ty::{
    callable::takes_a_place,
    infer::{MemberResolution, ParamBinding, Receiver},
};
use baml_type::{CallKind, FunctionParamTy, Lends, Ty};
use baml_words::{MUT, OWN};

use crate::{
    LentTo,
    check::{At, Checker, Source, Use, Value, Want},
    error::Problem,
    place::Place,
    state::{Borrower, Loan, Loss, Taker},
};

/// Something a call passes on.
struct Passed {
    hold: Hold,
    /// Its position in the function's type.
    param: Option<usize>,
    what: What,
    /// What is called on something needs no word in front of it.
    receiver: bool,
}

impl Passed {
    fn expr(&self) -> ExprId {
        match self.what {
            What::Expr(expr) | What::Path(expr, _) => expr,
        }
    }
}

enum What {
    Expr(ExprId),
    /// The part of the callee's path in front of the method's name.
    Path(ExprId, Place),
}

/// What a parameter stands for, to work out what the result borrows from.
enum Argument {
    Place(Place),
    Value { sources: Vec<Source>, unnamed: bool },
}

/// The function type of a callee.
struct Callee {
    call: CallKind,
    params: Box<[FunctionParamTy]>,
    lends: Option<Box<Lends<u32>>>,
}

impl Checker<'_> {
    pub(crate) fn call(
        &mut self,
        call: ExprId,
        callee: ExprId,
        args: &[CallArg],
        want: &Want,
    ) -> Value {
        let function = self.callee_type(callee);
        let named = self.written_callee(callee);
        let receiver = self.receiver(callee, &function);
        let bound = usize::from(
            receiver
                .as_ref()
                .is_some_and(|passed| passed.param.is_some()),
        );
        let mut passed: Vec<Passed> = receiver.into_iter().collect();
        let mut lent_for_change = Vec::new();
        let plan = self.types.call_plans.get(&call);
        for arg in args {
            let param = plan
                .into_iter()
                .flat_map(|plan| &plan.bindings)
                .find_map(|binding| match binding {
                    ParamBinding::Provided {
                        param_index,
                        arg: given,
                    } if *given == arg.expr => Some(*param_index + bound),
                    _ => None,
                });
            let param_ty = param.and_then(|param| function.params.get(param));
            if let Some(index) = param
                && let Some(param) = param_ty
                && takes_a_place(param.hold, param.name.as_ref())
            {
                lent_for_change.push((index, arg.expr));
                self.is_somewhere(arg.expr);
                let place = self.place(arg.expr);
                if let Some(place) = &place {
                    self.lends_place(place, arg.expr);
                }
                self.result
                    .lent_for_change
                    .insert(arg.expr, param.ty.clone());
            }
            passed.push(Passed {
                hold: param_ty.map_or(Hold::Look, |param| param.hold),
                param,
                what: What::Expr(arg.expr),
                receiver: false,
            });
        }
        let arguments = self.pass_all(passed, &named);
        self.may_throw();
        let Some(lends) = &function.lends else {
            return self.wanted(Value::new(), want, call);
        };
        self.result
            .still_lent
            .extend(lent_for_change.into_iter().filter_map(|(param, expr)| {
                // A part that stays lent is in the value that went back already.
                let stays = lends.places.iter().any(|lent| {
                    lent.mutable
                        && lent.fields.is_empty()
                        && usize::try_from(lent.root).is_ok_and(|root| root == param)
                });
                stays.then_some(LentTo::Argument(expr))
            }));
        let may_wait = self.is_baml_code(callee);
        if may_wait {
            self.result.ends.loans.insert(call);
        }
        if want.copies && self.copies(&self.type_of(call)) {
            if may_wait {
                self.result.ends.copied.insert(call);
                self.may_throw();
            }
            return Value::new();
        }
        let mut value = self.wanted(lent_value(lends, &arguments), want, call);
        if may_wait {
            value.made = vec![call];
            self.keep(&value.made);
        }
        value
    }

    /// Whether what `callee` names may leave something to do for the end of a
    /// loan. What the runtime does and inline MIR never do.
    fn is_baml_code(&self, callee: ExprId) -> bool {
        self.types
            .callee_resolution(callee)
            .and_then(|resolution| resolution.callable(self.db))
            .is_none_or(|function| {
                let signature =
                    baml_compiler2_hir_ty::callable::callable_signature(self.db, function);
                signature.builtin_kind.is_none() && !signature.is_inline_mir
            })
    }

    /// Values first, then what is given away, then what is lent: so
    /// `xs.push(xs.length())` is fine.
    fn pass_all(&mut self, passed: Vec<Passed>, function: &str) -> Vec<(Option<usize>, Argument)> {
        let holder = self.holder();
        let mut arguments = Vec::new();
        let mut places = Vec::new();
        let mut closures = Vec::new();
        let exprs: Vec<ExprId> = passed.iter().map(Passed::expr).collect();
        for (index, item) in passed.into_iter().enumerate() {
            if item.receiver && item.param.is_none() && item.hold == Hold::Own {
                // What the call leaves in the closure ends with the statement.
                self.keep(&exprs[index..=index]);
            } else if item.hold == Hold::Own {
                self.keep_part_during(exprs[index], &exprs[index + 1..]);
            }
            let (expr, place) = match &item.what {
                What::Expr(expr) => (*expr, self.place(*expr)),
                What::Path(expr, place) => (*expr, Some(place.clone())),
            };
            if let Some(place) = &place
                && !item.receiver
            {
                self.word_fits(expr, place, item.hold, function);
            }
            match place {
                Some(place) => {
                    if matches!(item.what, What::Expr(_)) {
                        self.indexes(expr);
                    }
                    if item.hold == Hold::Own {
                        let taker = Taker::Written(function.to_string());
                        self.use_place(&place, &Want::own(taker), expr);
                        arguments.push((
                            item.param,
                            Argument::Value {
                                sources: Vec::new(),
                                unnamed: true,
                            },
                        ));
                    } else {
                        places.push((item, expr, place));
                    }
                }
                None if item.hold != Hold::Own
                    && matches!(self.body.exprs[expr], Expr::Lambda(_)) =>
                {
                    closures.push((item, expr));
                }
                None => {
                    let argument = self.pass_value(&item, expr, function, holder);
                    arguments.push((item.param, argument));
                }
            }
        }
        for (item, expr, place) in places {
            let mutable = item.hold == Hold::Mut;
            let does = if mutable { Use::Change } else { Use::Look };
            self.access(&place, does, expr);
            self.state.loans.push(Loan {
                path: place.path.clone(),
                mutable,
                holder,
                to: Borrower::Call,
            });
            arguments.push((item.param, Argument::Place(place)));
        }
        for (item, expr) in closures {
            let argument = self.pass_value(&item, expr, function, holder);
            arguments.push((item.param, argument));
        }
        self.state.end_loans_of(holder);
        arguments
    }

    /// Passes something that has no name.
    fn pass_value(
        &mut self,
        item: &Passed,
        expr: ExprId,
        function: &str,
        holder: crate::state::Holder,
    ) -> Argument {
        let want = match item.hold {
            Hold::Own => Want::own(Taker::Written(function.to_string())),
            hold => Want::part(hold == Hold::Mut),
        };
        let value = self.eval(expr, &want);
        self.lend_all(
            value.sources.clone(),
            holder,
            &Borrower::Call,
            At::Expr(expr),
        );
        Argument::Value {
            sources: value.sources,
            unnamed: !self.copies(&self.type_of(expr)),
        }
    }

    /// Both sides show it: the word at the call is the one in the signature.
    fn word_fits(&mut self, expr: ExprId, place: &Place, hold: Hold, function: &str) {
        let written = self.body.marks.get(&expr).copied();
        let function = function.to_string();
        let shown = place.written.clone();
        // Giving away a copy takes nothing away.
        let copied = self.copies(&place.ty);
        let problem = match (hold, written) {
            (Hold::Own, None | Some(Hold::Look | Hold::Mut)) if !copied && self.may_give(place) => {
                Problem::WriteOwn {
                    function,
                    place: shown,
                }
            }
            (Hold::Mut, None | Some(Hold::Look | Hold::Own)) => Problem::WriteMut {
                function,
                place: shown,
            },
            (Hold::Look, Some(Hold::Own)) => Problem::NeedlessWord {
                function,
                word: OWN,
                place: shown,
            },
            (Hold::Look, Some(Hold::Mut)) => Problem::NeedlessWord {
                function,
                word: MUT,
                place: shown,
            },
            _ => return,
        };
        self.report(expr, problem);
    }

    /// Whether the place is something its name could give away.
    fn may_give(&self, place: &Place) -> bool {
        self.var(place.path.root).hold == Hold::Own && place.path.is_whole()
    }

    fn callee_type(&self, callee: ExprId) -> Callee {
        let ty = self.unfold(&self.type_of(callee));
        // `f?.()` calls what is there when there is something.
        let members = match ty {
            Ty::Union(members) => members.into_vec(),
            ty => vec![ty],
        };
        members
            .into_iter()
            .find_map(|ty| match self.unfold(&ty) {
                Ty::Function {
                    call,
                    mut params,
                    lends,
                    ..
                } => {
                    // Only a method that is named knows its `self` apart.
                    if !self.names_function(callee) {
                        for param in &mut params {
                            param.name = None;
                        }
                    }
                    Some(Callee {
                        call,
                        params,
                        lends,
                    })
                }
                _ => None,
            })
            // An error the type checker reported.
            .unwrap_or(Callee {
                call: CallKind::Shared,
                params: Box::new([]),
                lends: None,
            })
    }

    fn names_function(&self, callee: ExprId) -> bool {
        let named = match self.body.exprs[callee] {
            Expr::GenericApply { base, .. } => base,
            _ => callee,
        };
        self.types.callee_resolution(named).is_some()
    }

    /// What a function is called on: the object of a method, or a closure
    /// itself.
    fn receiver(&mut self, callee: ExprId, function: &Callee) -> Option<Passed> {
        let body = self.body;
        if let Some(resolution) = self.types.callee_resolution(callee) {
            let MemberResolution::Method {
                receiver: Receiver::Bound,
                ..
            } = resolution
            else {
                return None;
            };
            let what = match &body.exprs[callee] {
                Expr::MemberAccess { base, .. } | Expr::OptionalMemberAccess { base, .. } => {
                    What::Expr(*base)
                }
                Expr::Path(segments) => What::Path(callee, self.receiver_place(callee, segments)?),
                _ => return None,
            };
            return Some(Passed {
                hold: function
                    .params
                    .first()
                    .map_or(Hold::Look, |param| param.hold),
                param: Some(0),
                what,
                receiver: true,
            });
        }
        if matches!(body.exprs[callee], Expr::Path(_)) && self.place(callee).is_none() {
            return None;
        }
        Some(Passed {
            hold: match function.call {
                CallKind::Shared => Hold::Look,
                CallKind::Mut => Hold::Mut,
                CallKind::Once => Hold::Own,
            },
            param: None,
            what: What::Expr(callee),
            receiver: true,
        })
    }

    /// What a path that ends in a method is called on.
    pub(crate) fn receiver_place(&mut self, path: ExprId, segments: &[Name]) -> Option<Place> {
        let members = self.types.path_resolutions.get(&path)?.members.len();
        self.path_place(path, segments, members.checked_sub(1)?)
    }

    /// The function as messages write it: `Cart.new`, or `add` for a method
    /// called on an object.
    fn written_callee(&self, callee: ExprId) -> String {
        let bound = matches!(
            self.types.callee_resolution(callee),
            Some(MemberResolution::Method {
                receiver: Receiver::Bound,
                ..
            })
        );
        let last = match &self.body.exprs[callee] {
            Expr::Path(segments) => segments.last(),
            Expr::MemberAccess { member, .. } | Expr::OptionalMemberAccess { member, .. } => {
                Some(member)
            }
            _ => None,
        };
        match last {
            Some(last) if bound => last.to_string(),
            _ => self.body.display_expr(callee),
        }
    }

    /// A path that is no place: a function, a variant, or a method of a
    /// value, which borrows the value.
    pub(crate) fn method_value(&mut self, expr: ExprId, segments: &[Name], want: &Want) -> Value {
        let Some(MemberResolution::Method {
            callee,
            receiver: Receiver::Bound,
        }) = self.types.callee_resolution(expr)
        else {
            return Value::new();
        };
        let hold = callee
            .callable(self.db)
            .and_then(|function| {
                let signature =
                    baml_compiler2_hir_ty::callable::callable_signature(self.db, function);
                signature.params.first().map(|param| param.hold)
            })
            .unwrap_or(Hold::Look);
        let Some(place) = self.receiver_place(expr, segments) else {
            return Value::new();
        };
        match hold {
            Hold::Own => {
                self.give(&place, Loss::Given(Taker::Closure), expr);
                let object = self.var(place.path.root);
                if let Some(declared) = object.declared
                    && self.may_have_drop(&object.ty)
                {
                    let key = crate::check::NameKey::Local(declared);
                    self.note_captured(expr, key, crate::Captured::Owned);
                }
                Value::new()
            }
            Hold::Look | Hold::Mut => {
                let mutable = hold == Hold::Mut;
                self.access(&place, if mutable { Use::Change } else { Use::Look }, expr);
                let value = Value {
                    sources: vec![Source {
                        path: place.path,
                        mutable,
                    }],
                    ..Value::new()
                };
                self.closure_wanted(value, want, expr)
            }
        }
    }
}

/// What a function with a `lends` clause hands back.
fn lent_value(lends: &Lends<u32>, arguments: &[(Option<usize>, Argument)]) -> Value {
    let mut value = Value {
        mutable: lends.mutable,
        lent: true,
        ..Value::default()
    };
    for lent in &lends.places {
        let argument = arguments
            .iter()
            .find(|(param, _)| *param == usize::try_from(lent.root).ok())
            .map(|(_, argument)| argument);
        match argument {
            Some(Argument::Place(place)) => {
                let mut path = place.path.clone();
                for field in &lent.fields {
                    path.enter_field(field.clone());
                }
                value.sources.push(Source {
                    path,
                    mutable: lent.mutable,
                });
            }
            Some(Argument::Value { sources, unnamed }) => {
                value.sources.extend(sources.iter().map(|source| Source {
                    path: source.path.clone(),
                    mutable: source.mutable || lent.mutable,
                }));
                value.piece |= unnamed;
            }
            // Its default, which has no name either.
            None => value.piece = true,
        }
    }
    value
}
