//! Class tests whose answer the tested local's declared type already gives.
//!
//! `while let node: Node<K, V> = cursor` with `cursor: Node<K, V>?` lowers to
//! a full runtime test of `cursor` against `Node<K, V>`: the frame's `K` and
//! `V` substituted into the template, then the instance's class and type
//! arguments compared against it. Every value `cursor` can hold is `null` or a
//! `Node<K, V>`, so the test answers "not `null`", which is one tag compare.
//!
//! The rule, for a test of local `x` (declared `S`) against class `C<A>`:
//! if every member of `S` is `null` or `C<A'>` with `A'` the same types as `A`
//! in this frame, the test is `x` is not `null`.
//!
//! Why it is exact:
//! - A non-`null` value of `x` is of a member of `S`, so it is an instance of
//!   `C` whose type arguments are `A'`. The runtime test (`is_type`) checks
//!   the instance's class, then its type arguments against `A` up to
//!   equivalence; `A'` and `A` are the same types, so it answers yes.
//! - `null` is no instance, so the runtime test answers no, and so does the
//!   null test. That holds even where `x` holds a `null` its type does not
//!   admit (a `null` written to a `match` arm's place, which the verifier
//!   counts as a retyping copy): the null test is decided by the value, not
//!   by `S`.
//! - `A'` is compared to `A` structurally. A type variable `T` in `A'` and a
//!   `TypeArgRef(i)` in `A` are the same type only when `i` is `T`'s slot in
//!   this frame: the slot of the one frame parameter named like `T`, which
//!   must also be `T`'s own index. A frame with two parameters of that name,
//!   or a block-scoped `let type T`, decides nothing. A member that is a type
//!   variable (`x: T?` tested against `T`, where `T` may be instantiated to a
//!   type that admits `null`), an interface, `unknown`, an alias or any other
//!   kind of type decides nothing either.
//! - Only a local that no closure captures and that is not a defaulted
//!   parameter is tested: nothing else writes it between the test and the
//!   bind, so the null test and the bind read the same value.
//!
//! Where a declared type is wrong at run time, the rule's premise fails. The
//! verifier asserts that every `narrow` is shown by a test before it; what it
//! counts but does not assert (`retyping-copy`) is a copy between a literal
//! type and its base (no class member), a `null` written where the type does
//! not admit it (decided by the null test, above), a `narrow` or `narrow_bind`
//! that is not to a subtype (still guarded by its test or, for a type
//! parameter, by a `TypeArgRef` this rule does not match), and a widened
//! function. None puts a non-`null` value of another class into a local
//! declared a class.

use baml_bcu::mir::{
    BasicBlock, BlockId, Local, LocalDecl, MirFunctionBody, Operand, Place, RuntimeTy, Rvalue,
    Statement, StatementKind, Terminator, TyTemplate, TypeTest, UnaryOp,
};
use baml_type::ParamTy;

/// Rewrite every class test the tested local's declared type decides into a
/// null test, and strip provably-redundant generic type arguments from class
/// tests over closed unions so lowering can emit a direct nominal tag compare.
/// `frame` names the frame's type-argument slots, in slot order.
/// Returns whether anything changed.
pub(crate) fn decide_by_declared_type(body: &mut MirFunctionBody, frame: &[String]) -> bool {
    let mut changed = false;
    for index in 0..body.blocks.len() {
        if let Some(Terminator::NarrowBind {
            source: Operand::Copy(Place::Local(source)) | Operand::Move(Place::Local(source)),
            test,
            destination,
            then_block,
            else_block,
        }) = &body.blocks[index].terminator
        {
            let source = *source;
            if is_not_null(body, source, test, frame) {
                let (destination, then_block, else_block) =
                    (*destination, *then_block, *else_block);
                split_narrow_bind(body, index, source, destination, then_block, else_block);
                changed = true;
            } else if class_args_implied(body, source, test, frame) {
                if let Some(Terminator::NarrowBind {
                    test: TypeTest::Class { args, .. },
                    ..
                }) = &mut body.blocks[index].terminator
                {
                    args.clear();
                    changed = true;
                }
            }
        }
        let mut statement = 0;
        while statement < body.blocks[index].statements.len() {
            let action = if let StatementKind::Assign {
                value:
                    Rvalue::IsType {
                        operand:
                            Operand::Copy(Place::Local(source)) | Operand::Move(Place::Local(source)),
                        test,
                    },
                ..
            } = &body.blocks[index].statements[statement].kind
            {
                let source = *source;
                if is_not_null(body, source, test, frame) {
                    Some((source, true))
                } else if class_args_implied(body, source, test, frame) {
                    Some((source, false))
                } else {
                    None
                }
            } else {
                None
            };
            match action {
                Some((source, true)) => {
                    negate_null_test(body, index, statement, source);
                    changed = true;
                    // Past the inserted null test.
                    statement += 1;
                }
                Some((_, false)) => {
                    if let StatementKind::Assign {
                        value:
                            Rvalue::IsType {
                                test: TypeTest::Class { args, .. },
                                ..
                            },
                        ..
                    } = &mut body.blocks[index].statements[statement].kind
                    {
                        args.clear();
                        changed = true;
                    }
                }
                None => {}
            }
            statement += 1;
        }
    }
    changed
}

/// Whether testing `source` against `test` answers exactly "`source` is not
/// `null`".
fn is_not_null(body: &MirFunctionBody, source: Local, test: &TypeTest, frame: &[String]) -> bool {
    let TypeTest::Class { class, args } = test else {
        return false;
    };
    let decl = body.local(source);
    if decl.is_captured || decl.maybe_omitted {
        return false;
    }
    let members = match &decl.ty {
        RuntimeTy::Union(members) => members.as_ref(),
        ty => std::slice::from_ref(ty),
    };
    members.iter().all(|member| match member {
        RuntimeTy::Null => true,
        RuntimeTy::Class(head, member_args) if head == class => {
            args.is_empty()
                || (member_args.len() == args.len()
                    && member_args
                        .iter()
                        .zip(args.iter())
                        .all(|(declared, tested)| same_type(declared, tested, frame)))
        }
        _ => false,
    })
}

/// Whether `source`'s declared type statically proves that any value of class
/// `class` held by `source` MUST have type arguments equal to `args`.
///
/// When true (and `!args.is_empty()`), checking `class`'s nominal tag alone
/// (`args.clear()`) is sound and equivalent to the full generic class test —
/// e.g. `TyKind<H, T> = TyClass<H, T> | TyList<T> | ...` tested against
/// `TyClass<H, T>`.
///
/// Fails closed on every opaque member (`Unknown`, `Interface`, `TypeVar`,
/// `TypeAlias`, `AssociatedTypeProjection`) and whenever the union admits
/// multiple different instantiations of `class` (e.g. `Box<int> | Box<string>`).
fn class_args_implied(
    body: &MirFunctionBody,
    source: Local,
    test: &TypeTest,
    frame: &[String],
) -> bool {
    let TypeTest::Class { class, args } = test else {
        return false;
    };
    if args.is_empty() {
        return false;
    }
    let decl = body.local(source);
    if decl.is_captured || decl.maybe_omitted {
        return false;
    }
    member_implies_class_args(&decl.ty, *class, args, frame)
}

fn member_implies_class_args(
    member: &RuntimeTy,
    class: baml_bcu::TypeDefId,
    args: &[TyTemplate],
    frame: &[String],
) -> bool {
    match member {
        RuntimeTy::Union(members) => members
            .iter()
            .all(|sub| member_implies_class_args(sub, class, args, frame)),
        RuntimeTy::Class(head, member_args) => {
            if *head == class {
                member_args.len() == args.len()
                    && member_args
                        .iter()
                        .zip(args.iter())
                        .all(|(declared, tested)| same_type(declared, tested, frame))
            } else {
                true
            }
        }
        RuntimeTy::Int
        | RuntimeTy::Bigint
        | RuntimeTy::Float
        | RuntimeTy::String
        | RuntimeTy::Bool
        | RuntimeTy::Null
        | RuntimeTy::Uint8Array
        | RuntimeTy::Literal(..)
        | RuntimeTy::Enum(_)
        | RuntimeTy::EnumVariant(..)
        | RuntimeTy::List(_)
        | RuntimeTy::Map { .. }
        | RuntimeTy::Tuple(_)
        | RuntimeTy::Function { .. }
        | RuntimeTy::Future(..)
        | RuntimeTy::Type
        | RuntimeTy::Resource
        | RuntimeTy::PromptAst
        | RuntimeTy::Never => true,
        RuntimeTy::Interface(..)
        | RuntimeTy::TypeAlias(_)
        | RuntimeTy::TypeVar(_)
        | RuntimeTy::AssociatedTypeProjection { .. }
        | RuntimeTy::Unknown => false,
    }
}

/// Whether `declared` (a local's type) and `tested` (a test's template) are
/// the same type in a frame whose slots are named `frame`. `false` when that
/// cannot be told from their spelling.
fn same_type(declared: &RuntimeTy, tested: &TyTemplate, frame: &[String]) -> bool {
    let all = |declared: &[RuntimeTy], tested: &[TyTemplate]| {
        declared.len() == tested.len()
            && declared
                .iter()
                .zip(tested)
                .all(|(declared, tested)| same_type(declared, tested, frame))
    };
    match (declared, tested) {
        (RuntimeTy::TypeVar(param), TyTemplate::TypeArgRef(slot)) => {
            frame_slot(param, frame) == Some(*slot)
        }
        (RuntimeTy::Class(a, a_args), TyTemplate::Class(b, b_args)) => {
            a == b && all(a_args, b_args)
        }
        (RuntimeTy::List(a), TyTemplate::List(b)) => same_type(a, b, frame),
        (
            RuntimeTy::Map { key, value },
            TyTemplate::Map {
                key: tested_key,
                value: tested_value,
            },
        ) => same_type(key, tested_key, frame) && same_type(value, tested_value, frame),
        (RuntimeTy::Union(a), TyTemplate::Union(b))
        | (RuntimeTy::Tuple(a), TyTemplate::Tuple(b)) => all(a, b),
        (RuntimeTy::Enum(a), TyTemplate::Enum(b))
        | (RuntimeTy::TypeAlias(a), TyTemplate::TypeAlias(b)) => a == b,
        (RuntimeTy::EnumVariant(a, av), TyTemplate::EnumVariant(b, bv)) => a == b && av == bv,
        (RuntimeTy::Future(av, ae), TyTemplate::Future(bv, be)) => {
            same_type(av, bv, frame) && same_type(ae, be, frame)
        }
        (RuntimeTy::Literal(a, _), TyTemplate::Literal(b, _)) => a == b,
        (RuntimeTy::Int, TyTemplate::Int)
        | (RuntimeTy::Bigint, TyTemplate::Bigint)
        | (RuntimeTy::Float, TyTemplate::Float)
        | (RuntimeTy::String, TyTemplate::String)
        | (RuntimeTy::Bool, TyTemplate::Bool)
        | (RuntimeTy::Null, TyTemplate::Null)
        | (RuntimeTy::Uint8Array, TyTemplate::Uint8Array)
        | (RuntimeTy::Type, TyTemplate::Type)
        | (RuntimeTy::Unknown, TyTemplate::Unknown)
        | (RuntimeTy::Never, TyTemplate::Never) => true,
        _ => false,
    }
}

/// The frame slot that holds `param`: the one slot named like it, which must
/// also be its index. `None` for a block-scoped parameter or a name two slots
/// share.
fn frame_slot(param: &ParamTy, frame: &[String]) -> Option<u32> {
    if param.is_scoped() {
        return None;
    }
    let mut named = frame
        .iter()
        .enumerate()
        .filter(|(_, name)| name.as_str() == param.as_str());
    let (slot, _) = named.next()?;
    if named.next().is_some() || u32::try_from(slot).ok()? != param.index() {
        return None;
    }
    Some(param.index())
}

fn bool_temp(body: &mut MirFunctionBody) -> Local {
    let local = Local(body.locals.len());
    body.locals.push(LocalDecl {
        name: None,
        ty: RuntimeTy::Bool,
        span: None,
        scope_span: None,
        is_captured: false,
        maybe_omitted: false,
        checked_unknown: false,
    });
    local
}

fn null_test(source: Local) -> Rvalue {
    Rvalue::IsType {
        operand: Operand::Copy(Place::Local(source)),
        test: TypeTest::Template(TyTemplate::Null),
    }
}

/// `destination = narrow_bind source as C<A> -> [then, else]` becomes
/// `t = is_type(source, null); branch t -> [else, bind]` and
/// `bind: destination = narrow source; goto then`.
fn split_narrow_bind(
    body: &mut MirFunctionBody,
    index: usize,
    source: Local,
    destination: Local,
    then_block: BlockId,
    else_block: BlockId,
) {
    let is_null = bool_temp(body);
    let bind = BlockId(body.blocks.len());
    let block = &mut body.blocks[index];
    let span = block.terminator_span;
    block.statements.push(Statement {
        kind: StatementKind::Assign {
            destination: Place::Local(is_null),
            value: null_test(source),
        },
        span,
    });
    block.terminator = Some(Terminator::Branch {
        condition: Operand::Copy(Place::Local(is_null)),
        then_block: else_block,
        else_block: bind,
    });
    let mut bind_block = BasicBlock::new(bind);
    bind_block.span = block.span;
    bind_block.terminator_span = span;
    bind_block.unwind = block.unwind;
    bind_block.handling = block.handling;
    bind_block.shielded = block.shielded;
    bind_block.inline = block.inline;
    let read = Operand::Copy(Place::Local(source));
    let value = if body.local(source).ty == body.local(destination).ty {
        Rvalue::Use(read)
    } else {
        Rvalue::Narrow(read)
    };
    bind_block.statements.push(Statement {
        kind: StatementKind::Assign {
            destination: Place::Local(destination),
            value,
        },
        span,
    });
    bind_block.terminator = Some(Terminator::Goto { target: then_block });
    body.blocks.push(bind_block);
}

/// `d = is_type(source, C<A>)` becomes `t = is_type(source, null); d = !t`.
fn negate_null_test(body: &mut MirFunctionBody, index: usize, statement: usize, source: Local) {
    let is_null = bool_temp(body);
    let statements = &mut body.blocks[index].statements;
    let span = statements[statement].span;
    if let StatementKind::Assign { value, .. } = &mut statements[statement].kind {
        *value = Rvalue::UnaryOp {
            op: UnaryOp::Not,
            operand: Operand::Copy(Place::Local(is_null)),
        };
    }
    statements.insert(
        statement,
        Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(is_null),
                value: null_test(source),
            },
            span,
        },
    );
}

#[cfg(test)]
mod tests {
    use baml_base::Name;
    use baml_bcu::{
        TypeDefId,
        mir::{BasicBlock, BlockId, Local, LocalDecl, MirFunctionBody, Operand, Place, RuntimeTy},
    };
    use baml_type::ParamTy;

    use super::*;

    const BOX: TypeDefId = TypeDefId::new(0);

    fn decl(ty: RuntimeTy) -> LocalDecl {
        LocalDecl {
            name: None,
            ty,
            span: None,
            scope_span: None,
            is_captured: false,
            maybe_omitted: false,
            checked_unknown: false,
        }
    }

    fn type_var(index: u32, name: &str) -> RuntimeTy {
        RuntimeTy::TypeVar(ParamTy::new(index, Name::new(name)))
    }

    /// `_2 = narrow_bind _1 as Box<TypeArgRef(slot)>` with `_1: source`.
    fn narrow_bind(source: RuntimeTy, slot: u32) -> MirFunctionBody {
        let boxed = RuntimeTy::Class(BOX, Box::new([type_var(0, "T")]));
        let mut entry = BasicBlock::new(BlockId(0));
        entry.terminator = Some(Terminator::NarrowBind {
            source: Operand::Copy(Place::Local(Local(1))),
            test: TypeTest::Class {
                class: BOX,
                args: vec![TyTemplate::TypeArgRef(slot)],
            },
            destination: Local(2),
            then_block: BlockId(1),
            else_block: BlockId(1),
        });
        let mut exit = BasicBlock::new(BlockId(1));
        exit.terminator = Some(Terminator::Return);
        MirFunctionBody {
            blocks: vec![entry, exit],
            entry: BlockId(0),
            locals: vec![decl(RuntimeTy::Null), decl(source), decl(boxed)],
            captures: Vec::new(),
        }
    }

    #[test]
    fn decides_only_what_the_declared_type_gives() {
        let frame = ["T".to_owned(), "U".to_owned()];
        let optional_box = RuntimeTy::Union(Box::new([
            RuntimeTy::Null,
            RuntimeTy::Class(BOX, Box::new([type_var(0, "T")])),
        ]));

        // `x: Box<T>?` tested against `Box<T>`: a null test.
        let mut body = narrow_bind(optional_box.clone(), 0);
        assert!(decide_by_declared_type(&mut body, &frame));
        assert!(matches!(
            body.blocks[0].terminator,
            Some(Terminator::Branch { .. })
        ));

        // `x: Box<T>?` tested against `Box<U>`: `T` may differ from `U`.
        let mut body = narrow_bind(optional_box, 1);
        assert!(!decide_by_declared_type(&mut body, &frame));

        // `x: T?` tested against `Box<T>`: `T` may be any type.
        let mut body = narrow_bind(
            RuntimeTy::Union(Box::new([RuntimeTy::Null, type_var(0, "T")])),
            0,
        );
        assert!(!decide_by_declared_type(&mut body, &frame));
    }

    #[test]
    fn strips_implied_class_args_on_closed_unions_and_fails_closed_otherwise() {
        const OTHER: TypeDefId = TypeDefId::new(1);
        const IFACE: TypeDefId = TypeDefId::new(2);
        const ALIAS: TypeDefId = TypeDefId::new(3);
        let frame = ["T".to_owned(), "U".to_owned()];

        // Closed union `Box<T> | Other<U> | int` tested against `Box<T>`:
        // not a null test, but any `Box` instance must be `Box<T>`, so `args` clears.
        let closed = RuntimeTy::Union(Box::new([
            RuntimeTy::Class(BOX, Box::new([type_var(0, "T")])),
            RuntimeTy::Class(OTHER, Box::new([type_var(1, "U")])),
            RuntimeTy::Int,
        ]));
        let mut body = narrow_bind(closed.clone(), 0);
        assert!(decide_by_declared_type(&mut body, &frame));
        assert!(matches!(
            &body.blocks[0].terminator,
            Some(Terminator::NarrowBind {
                test: TypeTest::Class { class, args },
                ..
            }) if *class == BOX && args.is_empty()
        ));
        // Idempotent once args are empty.
        assert!(!decide_by_declared_type(&mut body, &frame));

        // Same stripping on `Rvalue::IsType`.
        let mut is_type_body = MirFunctionBody {
            blocks: vec![BasicBlock {
                statements: vec![Statement {
                    kind: StatementKind::Assign {
                        destination: Place::Local(Local(2)),
                        value: Rvalue::IsType {
                            operand: Operand::Copy(Place::Local(Local(1))),
                            test: TypeTest::Class {
                                class: BOX,
                                args: vec![TyTemplate::TypeArgRef(0)],
                            },
                        },
                    },
                    span: None,
                }],
                terminator: Some(Terminator::Return),
                ..BasicBlock::new(BlockId(0))
            }],
            entry: BlockId(0),
            locals: vec![decl(RuntimeTy::Null), decl(closed), decl(RuntimeTy::Bool)],
            captures: Vec::new(),
        };
        assert!(decide_by_declared_type(&mut is_type_body, &frame));
        assert!(matches!(
            &is_type_body.blocks[0].statements[0].kind,
            StatementKind::Assign {
                value: Rvalue::IsType {
                    test: TypeTest::Class { class, args },
                    ..
                },
                ..
            } if *class == BOX && args.is_empty()
        ));

        // Soundness rejections:
        // 1. Multiple instantiations of `Box`: `Box<T> | Box<U>`
        let multi = RuntimeTy::Union(Box::new([
            RuntimeTy::Class(BOX, Box::new([type_var(0, "T")])),
            RuntimeTy::Class(BOX, Box::new([type_var(1, "U")])),
        ]));
        let mut body = narrow_bind(multi, 0);
        assert!(!decide_by_declared_type(&mut body, &frame));

        // 2. Opaque members (`Unknown`, `Interface`, `TypeVar`, `TypeAlias`)
        for opaque in [
            RuntimeTy::Unknown,
            RuntimeTy::Interface(IFACE, Box::new([]), Box::new([])),
            type_var(1, "U"),
            RuntimeTy::TypeAlias(ALIAS),
        ] {
            let ty = RuntimeTy::Union(Box::new([
                RuntimeTy::Class(BOX, Box::new([type_var(0, "T")])),
                opaque,
            ]));
            let mut body = narrow_bind(ty, 0);
            assert!(!decide_by_declared_type(&mut body, &frame));
        }

        // 3. Mismatched type arg slot: `Box<T> | Other<U>` tested against `Box<U>`.
        let closed_mismatch = RuntimeTy::Union(Box::new([
            RuntimeTy::Class(BOX, Box::new([type_var(0, "T")])),
            RuntimeTy::Class(OTHER, Box::new([type_var(1, "U")])),
        ]));
        let mut body = narrow_bind(closed_mismatch, 1);
        assert!(!decide_by_declared_type(&mut body, &frame));
    }
}
