//! Focused unit tests for the 4 ported intra-function O2 passes (`values`,
//! `redundancy`, `loops`, `scalar_replace`) plus full-pipeline determinism.

use baml_base::{LangPackage, MediaKind, Name};
use baml_bcu::{
    FuncId, FuncKey, LocalClassDecl, LocalFunc, LocalTypeDecl, TypeDefId,
    mir::{
        AggregateKind, BasicBlock, BinOp, BuiltinKind, Constant, Local, MirFunction,
        MirFunctionBody, MirFunctionKind, Operand, OptLevel, Place, RuntimeInterface, RuntimeTy,
        Rvalue, Statement, StatementKind, Terminator, TyTemplate, UnaryOp,
    },
};
use baml_type::{Freshness, Literal, WireName};

use crate::{PackageIdx, PackageKind, link, optimize, testing::*};

fn list(ty: RuntimeTy) -> RuntimeTy {
    RuntimeTy::List(Box::new(ty))
}

/// A class with `(name, ty, template)` fields, `generic_param_count` type
/// parameters and an optional `cleanup` finalizer.
fn class_with(
    fields: &[(&str, RuntimeTy, TyTemplate)],
    generic_param_count: u32,
    cleanup: Option<FuncId>,
) -> LocalTypeDecl {
    LocalTypeDecl::Class(LocalClassDecl {
        generic_param_count,
        cleanup,
        ..class_decl(class_fields(fields))
    })
}

/// `entry` followed by `while _i < len(_xs) { _i += 1 }; return _i`, with the
/// loop header in block 1 (`_len = Len(_xs); _cond = _i < _len`), the body in
/// block 2 and the exit in block 3.
fn len_loop(entry: BasicBlock, xs: usize, i: usize, len: usize, cond: usize) -> Vec<BasicBlock> {
    vec![
        entry,
        block(
            1,
            vec![
                assign(len, Rvalue::Len(local(xs))),
                assign(cond, bin(BinOp::Lt, copy(i), copy(len))),
            ],
            branch(cond, 2, 3),
        ),
        block(
            2,
            vec![assign(i, bin(BinOp::Add, copy(i), int(1)))],
            goto(1),
        ),
        block(3, vec![assign(0, Rvalue::Use(copy(i)))], Terminator::Return),
    ]
}

fn count_lens(body: &MirFunctionBody) -> usize {
    count_values(body, |v| matches!(v, Rvalue::Len(_)))
}

fn count_branches(body: &MirFunctionBody) -> usize {
    count_terminators(body, |t| matches!(t, Terminator::Branch { .. }))
}

fn has_class_agg(body: &MirFunctionBody, target: TypeDefId) -> bool {
    count_values(body, |v| {
        matches!(v, Rvalue::Aggregate {
            kind: AggregateKind::Class { class, .. },
            ..
        } if *class == target)
    }) > 0
}

fn not(operand: Operand) -> Rvalue {
    Rvalue::UnaryOp {
        op: UnaryOp::Not,
        operand,
    }
}

fn is_not(v: &Rvalue) -> bool {
    matches!(
        v,
        Rvalue::UnaryOp {
            op: UnaryOp::Not,
            ..
        }
    )
}

/// Adds each `(name, arity, body)` as a free function of `module`.
fn push_free_fns<const N: usize>(
    module: &mut baml_bcu::BcuModuleTables,
    fns: [(&str, usize, MirFunctionBody); N],
) {
    for (name, arity, body) in fns {
        module
            .funcs
            .push_local(func(free(name), bytecode(arity, body)));
    }
}

// ============================================================================
// 1. `values`: constant folding, branch/diamond simplification, dead stores,
//    and operand-prefix materialization
// ============================================================================

#[test]
fn values_folds_arithmetic_wrapping_concat_and_preserves_div_zero() {
    let meta = meta("pkg");
    let mut module = module(&meta, &["main.baml"]);

    // f0(): computes `(MAX + 1)` wrapping to MIN, `(6 * 7)` = 42, and returns 42.
    let f_wrap = body(
        vec![
            tmp(RuntimeTy::Int),
            named("w", RuntimeTy::Int),
            tmp(RuntimeTy::Bool),
            named("ans", RuntimeTy::Int),
        ],
        vec![
            block(
                0,
                vec![
                    assign(1, bin(BinOp::Add, int(baml_type::int::MAX), int(1))),
                    assign(2, bin(BinOp::Eq, copy(1), int(baml_type::int::MIN))),
                    assign(3, bin(BinOp::Mul, int(6), int(7))),
                ],
                branch(2, 1, 2),
            ),
            block(1, vec![assign(0, Rvalue::Use(copy(3)))], Terminator::Return),
            block(2, vec![assign(0, Rvalue::Use(int(-1)))], Terminator::Return),
        ],
    );

    // f1(s: string): ConcatStrings(["a", "b", s, "c", "d"]) -> ConcatStrings(["ab", s, "cd"])
    // and ConcatStrings(["x", "y"]) -> Constant::String("xy").
    let f_concat = body(
        vec![
            tmp(RuntimeTy::String),
            named("s", RuntimeTy::String),
            tmp(RuntimeTy::String),
        ],
        vec![block(
            0,
            vec![
                assign(2, Rvalue::ConcatStrings(vec![string("x"), string("y")])),
                assign(
                    0,
                    Rvalue::ConcatStrings(vec![
                        copy(2),
                        string("_"),
                        copy(1),
                        string("!"),
                        string("!"),
                    ]),
                ),
            ],
            Terminator::Return,
        )],
    );

    // f2(): `1 / 0` must NOT fold and must NOT be eliminated as a dead store.
    let f_div_zero = body(
        vec![tmp(RuntimeTy::Int), tmp(RuntimeTy::Int)],
        vec![block(
            0,
            vec![
                assign(1, bin(BinOp::Div, int(1), int(0))),
                assign(0, Rvalue::Use(int(0))),
            ],
            Terminator::Return,
        )],
    );

    // f3(c: bool): boolean diamond `if c { _2 = false } else { _2 = true }; return _2` -> `!c`.
    let f_diamond = body(
        vec![
            tmp(RuntimeTy::Bool),
            named("c", RuntimeTy::Bool),
            tmp(RuntimeTy::Bool),
        ],
        vec![
            block(0, vec![], branch(1, 1, 2)),
            block(1, vec![assign(2, Rvalue::Use(boolean(false)))], goto(3)),
            block(2, vec![assign(2, Rvalue::Use(boolean(true)))], goto(3)),
            block(3, vec![assign(0, Rvalue::Use(copy(2)))], Terminator::Return),
        ],
    );

    push_free_fns(
        &mut module,
        [
            ("f_wrap", 0, f_wrap),
            ("f_concat", 1, f_concat),
            ("f_div_zero", 0, f_div_zero),
            ("f_diamond", 1, f_diamond),
        ],
    );
    let module = module.finish().unwrap();
    let program = link_and_optimize(&meta, &module, OptLevel::Two);

    // f_wrap folds all the way to single block returning 42!
    let b0 = func_body(&program, 0);
    assert_eq!(b0.blocks.len(), 1);
    assert_eq!(b0.blocks[0].statements.len(), 1);
    assert!(matches!(
        &b0.blocks[0].statements[0].kind,
        StatementKind::Assign {
            destination: Place::Local(Local(0)),
            value: Rvalue::Use(Operand::Constant(Constant::Int(42))),
        }
    ));

    // f_concat merges adjacent constant parts into ["xy_", s, "!!"].
    let b1 = func_body(&program, 1);
    assert!(matches!(
        &b1.blocks[0].statements[0].kind,
        StatementKind::Assign {
            destination: Place::Local(Local(0)),
            value: Rvalue::ConcatStrings(parts),
        } if parts.len() == 3
            && matches!(&parts[0], Operand::Constant(Constant::String(s)) if s == "xy_")
            && matches!(&parts[2], Operand::Constant(Constant::String(s)) if s == "!!")
    ));

    // f_div_zero keeps the trapping division (pinned by a Drop).
    let b2 = func_body(&program, 2);
    assert!(b2.blocks[0].statements.iter().any(|s| matches!(
        &s.kind,
        StatementKind::Assign {
            value: Rvalue::BinaryOp { op: BinOp::Div, .. },
            ..
        }
    )));

    // f_diamond collapses the 4-block diamond into 1 block with UnaryOp::Not.
    let b3 = func_body(&program, 3);
    assert_eq!(b3.blocks.len(), 1);
    assert!(count_values(b3, is_not) > 0);
}

#[test]
fn values_dead_store_elimination_and_operand_prefix_materialization() {
    let meta = meta("pkg");
    let mut module = module(&meta, &["main.baml"]);

    // Callee 0: opaque (large enough not to inline) -> returns int.
    let mut big_stmts = vec![assign(2, bin(BinOp::Add, copy(2), copy(1))); 30];
    big_stmts.push(assign(0, Rvalue::Use(copy(2))));
    let callee_body = body(
        vec![
            tmp(RuntimeTy::Int),
            named("x", RuntimeTy::Int),
            named("acc", RuntimeTy::Int),
        ],
        vec![block(0, big_stmts, Terminator::Return)],
    );

    // Caller 1:
    //   dead overwritten store `_2 = _1 + 1; _2 = _1 + 2` (only second survives!)
    //   calls callee -> `_3`, then returns `10 + _3` (constant `10` precedes call result `_3`,
    //   so `materialize_operand_prefixes` hoists `10` into bb0 before the call!).
    let caller_body = body(
        vec![
            tmp(RuntimeTy::Int),
            named("x", RuntimeTy::Int),
            named("v", RuntimeTy::Int),
            tmp(RuntimeTy::Int),
        ],
        vec![
            block(
                0,
                vec![
                    assign(2, bin(BinOp::BitXor, copy(1), int(1))),
                    assign(2, bin(BinOp::BitXor, copy(1), int(2))),
                ],
                call(FuncId::new(0), vec![copy(2)], 3, 1),
            ),
            block(
                1,
                vec![assign(0, bin(BinOp::Add, int(10), copy(3)))],
                Terminator::Return,
            ),
        ],
    );

    push_free_fns(
        &mut module,
        [("big", 1, callee_body), ("caller", 1, caller_body)],
    );
    let module = module.finish().unwrap();
    let program = link_and_optimize(&meta, &module, OptLevel::Two);

    let caller = func_body(&program, 1);
    // Dead store `_2 = _1 + 1` was removed; only `_1 + 2` remains.
    let add_ones = caller.blocks[0]
        .statements
        .iter()
        .filter(|s| {
            matches!(
                &s.kind,
                StatementKind::Assign {
                    value: Rvalue::BinaryOp {
                        right: Operand::Constant(Constant::Int(1)),
                        ..
                    },
                    ..
                }
            )
        })
        .count();
    assert_eq!(add_ones, 0, "overwritten pure store must be eliminated");

    // Constant `10` materialized into bb0 ahead of the call producing `_3`.
    assert!(
        caller.blocks[0].statements.iter().any(|s| matches!(
            &s.kind,
            StatementKind::Assign {
                value: Rvalue::Use(Operand::Constant(Constant::Int(10))),
                ..
            }
        )),
        "constant prefix `10` must be materialized into the call's block"
    );
}

// ============================================================================
// 2. `redundancy`: CSE, negated branch folding, return threading
// ============================================================================

#[test]
fn redundancy_cse_negated_branch_and_return_threading() {
    let meta = meta("pkg");
    let mut module = module(&meta, &["main.baml"]);

    // f0(a: int, b: int): computes `t1 = a + b; t2 = a + b; t3 = t1 * t2; t4 = a + b; return t3 + t4`.
    // Two reuses of `a + b` exceed HOLDER_IN_SLOT_COST and get replaced by copies of `t1`!
    let a_plus_b = || bin(BinOp::Add, copy(1), copy(2));
    let mut cse_locals = vec![
        tmp(RuntimeTy::Int),
        named("a", RuntimeTy::Int),
        named("b", RuntimeTy::Int),
    ];
    cse_locals.extend(vec![tmp(RuntimeTy::Int); 4]);
    let f_cse = body(
        cse_locals,
        vec![block(
            0,
            vec![
                assign(3, a_plus_b()),
                assign(4, a_plus_b()),
                assign(5, bin(BinOp::Mul, copy(3), copy(4))),
                assign(6, a_plus_b()),
                assign(0, bin(BinOp::Add, copy(5), copy(6))),
            ],
            Terminator::Return,
        )],
    );

    // f1(c: bool): `_2 = !c; branch _2 -> [bb1, bb2]`, bb1: `_0 = 10; goto bb3`,
    // bb2: `_0 = 20; goto bb3`, bb3: `return`.
    // Negated branch folds (`branch c -> [bb2, bb1]`, `!` gone) AND both gotos
    // to `bb3` thread directly into `Terminator::Return`!
    let f_branch_ret = body(
        vec![
            tmp(RuntimeTy::Int),
            named("c", RuntimeTy::Bool),
            tmp(RuntimeTy::Bool),
        ],
        vec![
            block(0, vec![assign(2, not(copy(1)))], branch(2, 1, 2)),
            block(1, vec![assign(0, Rvalue::Use(int(10)))], goto(3)),
            block(2, vec![assign(0, Rvalue::Use(int(20)))], goto(3)),
            ret(3),
        ],
    );

    push_free_fns(
        &mut module,
        [("f_cse", 2, f_cse), ("f_branch_ret", 1, f_branch_ret)],
    );
    let module = module.finish().unwrap();
    let program = link_and_optimize(&meta, &module, OptLevel::Two);

    // CSE: only ONE `a + b` addition remains (plus the final `t3 + t4`).
    let b_cse = func_body(&program, 0);
    let a_plus_b_count = b_cse.blocks[0]
        .statements
        .iter()
        .filter(|s| {
            matches!(
                &s.kind,
                StatementKind::Assign {
                    value: Rvalue::BinaryOp {
                        op: BinOp::Add,
                        left: Operand::Copy(Place::Local(Local(1))),
                        right: Operand::Copy(Place::Local(Local(2))),
                        ..
                    },
                    ..
                }
            )
        })
        .count();
    assert_eq!(a_plus_b_count, 1, "CSE must compute `a + b` only once");

    // Negated branch folded + return threaded: no UnaryOp::Not, no Goto, 2 Return blocks.
    let b_br = func_body(&program, 1);
    assert_eq!(count_values(b_br, is_not), 0);
    assert_eq!(b_br.blocks.len(), 3, "bare return block must be eliminated");
    let return_count = count_terminators(b_br, |t| matches!(t, Terminator::Return));
    assert_eq!(return_count, 2, "both arms must thread directly to Return");
    let Some(Terminator::Branch {
        condition: Operand::Copy(Place::Local(Local(1))),
        then_block,
        else_block,
    }) = b_br.blocks[0].terminator
    else {
        panic!("expected flipped branch on param _1");
    };
    // When c is true, originally `!c` was false -> went to 20!
    for (target, expected) in [(then_block, 20), (else_block, 10)] {
        assert!(matches!(
            &b_br.blocks[target.0].statements[0].kind,
            StatementKind::Assign {
                value: Rvalue::Use(Operand::Constant(Constant::Int(v))),
                ..
            } if *v == expected
        ));
    }
}

// ============================================================================
// 3. `loops`: invariant hoisting (allowed vs refused) + loop rotation
// ============================================================================

#[test]
fn loops_hoist_thread_local_refuse_escaping_and_rotate() {
    let meta = meta("pkg");
    let mut module = module(&meta, &["main.baml"]);
    let locals = || {
        vec![
            tmp(RuntimeTy::Int),
            named("xs", list(RuntimeTy::Int)),
            named("i", RuntimeTy::Int),
            tmp(RuntimeTy::Int),
            tmp(RuntimeTy::Bool),
        ]
    };

    // f0(): thread-local array `xs = [1, 2, 3]`; `i = 0; while i < len(xs) { i = i + 1 }; return i`.
    // `len(xs)` MUST be hoisted out of the loop AND the loop MUST rotate (2 Branch terminators)!
    let xs_123 = Rvalue::Array(TyTemplate::Int, vec![int(1), int(2), int(3)]);
    let ok_entry = block(
        0,
        vec![assign(1, xs_123), assign(2, Rvalue::Use(int(0)))],
        goto(1),
    );
    let f_hoist_ok = body(locals(), len_loop(ok_entry, 1, 2, 3, 4));

    // f1(xs: int[]): parameter `xs` is NOT thread-local, so `len(xs)` MUST NOT be hoisted!
    // Loop still rotates (so `Rvalue::Len` appears in BOTH the entry test and the rotated bottom test!).
    let refused_entry = block(0, vec![assign(2, Rvalue::Use(int(0)))], goto(1));
    let f_hoist_refused = body(locals(), len_loop(refused_entry, 1, 2, 3, 4));

    push_free_fns(
        &mut module,
        [
            ("hoist_ok", 0, f_hoist_ok),
            ("hoist_refused", 1, f_hoist_refused),
        ],
    );
    let module = module.finish().unwrap();
    let program = link_and_optimize(&meta, &module, OptLevel::Two);

    // In `hoist_ok`: `Len` was hoisted to the preheader before rotation, so it appears ONCE,
    // while the rotated loop has 2 `Branch` terminators!
    let b_ok = func_body(&program, 0);
    assert_eq!(
        count_lens(b_ok),
        1,
        "thread-local Len must be hoisted once before rotation"
    );
    assert_eq!(
        count_branches(b_ok),
        2,
        "loop must be rotated into header + bottom branch"
    );

    // In `hoist_refused`: `xs` is a parameter (escaping/shared), so `Len` stayed in the header
    // and got duplicated by rotation (appears TWICE!).
    let b_refused = func_body(&program, 1);
    assert_eq!(
        count_lens(b_refused),
        2,
        "parameter array Len must NOT be hoisted (stays in header & rotated bottom)"
    );
    assert_eq!(count_branches(b_refused), 2);
}

/// A body the inliner changed goes through the whole cleanup again, and a
/// copied callee has been through it once already.
#[test]
fn cleaning_up_a_cleaned_up_body_adds_nothing() {
    let meta = meta("pkg");
    let mut module = module(&meta, &["main.baml"]);
    // `i = 0; while (i < n) { i = i + 1 }; i`
    let locals = vec![
        tmp(RuntimeTy::Int),
        named("n", RuntimeTy::Int),
        named("i", RuntimeTy::Int),
        tmp(RuntimeTy::Bool),
    ];
    let counting_loop = body(
        locals,
        vec![
            block(0, vec![assign(2, Rvalue::Use(int(0)))], goto(1)),
            block(
                1,
                vec![assign(3, bin(BinOp::Lt, copy(2), copy(1)))],
                branch(3, 2, 3),
            ),
            block(
                2,
                vec![assign(2, bin(BinOp::Add, copy(2), int(1)))],
                goto(1),
            ),
            block(3, vec![assign(0, Rvalue::Use(copy(2)))], Terminator::Return),
        ],
    );
    push_free_fns(&mut module, [("count", 1, counting_loop)]);
    let module = module.finish().unwrap();

    let mut program = link_and_optimize(&meta, &module, OptLevel::Two);
    // Blocks may still be joined: rotation leaves some in a line. The loop is
    // not rotated again, and no code is added.
    let size = |program: &crate::LinkedMirProgram| {
        let body = func_body(program, 0);
        let statements: usize = body.blocks.iter().map(|b| b.statements.len()).sum();
        (count_branches(body), statements, body.locals.len())
    };
    let once = size(&program);
    assert_eq!(once.0, 2, "the loop is rotated");
    optimize(&mut program, OptLevel::Two);
    assert_eq!(size(&program), once);
    let twice = format!("{:?}", func_body(&program, 0));
    optimize(&mut program, OptLevel::Two);
    assert_eq!(twice, format!("{:?}", func_body(&program, 0)));
}

// ============================================================================
// 4. `scalar_replace`: nested, generic, escaping, and cleanup finalizer guards
// ============================================================================

#[test]
fn scalar_replace_nested_generic_escaping_and_cleanup_guards() {
    let meta = meta("pkg");
    let mut module = module(&meta, &["main.baml"]);
    let int_field = |name| (name, RuntimeTy::Int, TyTemplate::Int);

    // TypeDef 0: `Inner { v: int }`
    let inner_id = module
        .type_defs
        .push_local(type_def("Inner", class(&[int_field("v")])));
    // TypeDef 1: `Outer { inner: Inner, bonus: int }`
    let outer_id = module.type_defs.push_local(type_def(
        "Outer",
        class(&[
            ("inner", class_rt(inner_id), class_ty(inner_id)),
            int_field("bonus"),
        ]),
    ));
    // TypeDef 2: `Box<T> { value: T }`
    let box_id = module.type_defs.push_local(type_def(
        "Box",
        class_with(
            &[("value", RuntimeTy::Unknown, TyTemplate::TypeArgRef(0))],
            1,
            None,
        ),
    ));
    // TypeDef 3: `Finalized { v: int }` with `cleanup = Some(FuncId(0))`
    let finalized_id = module.type_defs.push_local(type_def(
        "Finalized",
        class_with(&[int_field("v")], 0, Some(FuncId::new(0))),
    ));

    // Func 0: cleanup method for Finalized
    module.funcs.push_local(func(
        FuncKey::Method {
            class: finalized_id,
            name: Name::new("cleanup"),
        },
        bytecode(
            1,
            body(
                vec![tmp(RuntimeTy::Null), named("self", class_rt(finalized_id))],
                vec![ret(0)],
            ),
        ),
    ));

    // Func 1: nested non-escaping `Outer { inner: Inner { v: x }, bonus: 5 }` -> returns `o.inner.v + o.bonus`.
    let f_nested = body(
        vec![
            tmp(RuntimeTy::Int),
            named("x", RuntimeTy::Int),
            named("i", class_rt(inner_id)),
            named("o", class_rt(outer_id)),
            tmp(RuntimeTy::Int),
            tmp(RuntimeTy::Int),
        ],
        vec![block(
            0,
            vec![
                assign(2, new_class(inner_id, vec![copy(1)])),
                assign(3, new_class(outer_id, vec![copy(2), int(5)])),
                assign(4, Rvalue::Use(Operand::Copy(field(field(local(3), 0), 0)))),
                assign(5, Rvalue::Use(Operand::Copy(field(local(3), 1)))),
                assign(0, bin(BinOp::Add, copy(4), copy(5))),
            ],
            Terminator::Return,
        )],
    );

    // Func 2: generic `Box<int>` constructed, mutated (`b.value = y`), then read -> scalar replaced!
    let f_generic = body(
        vec![
            tmp(RuntimeTy::Int),
            named("x", RuntimeTy::Int),
            named("y", RuntimeTy::Int),
            named("b", RuntimeTy::Class(box_id, Box::new([RuntimeTy::Int]))),
        ],
        vec![block(
            0,
            vec![
                assign(
                    3,
                    class_agg(box_id, vec![TyTemplate::Int], false, vec![copy(1)]),
                ),
                assign_to(field(local(3), 0), Rvalue::Use(copy(2))),
                assign(0, Rvalue::Use(Operand::Copy(field(local(3), 0)))),
            ],
            Terminator::Return,
        )],
    );

    // Func 3: escaping `Inner` returned directly -> MUST stay allocated!
    let f_escaping = body(
        vec![
            tmp(class_rt(inner_id)),
            named("x", RuntimeTy::Int),
            named("i", class_rt(inner_id)),
        ],
        vec![block(
            0,
            vec![
                assign(2, new_class(inner_id, vec![copy(1)])),
                assign(0, Rvalue::Use(copy(2))),
            ],
            Terminator::Return,
        )],
    );

    // Func 4: `Finalized` with `cleanup` -> MUST stay allocated even though it does not escape!
    let f_finalized = body(
        vec![
            tmp(RuntimeTy::Int),
            named("x", RuntimeTy::Int),
            named("f", class_rt(finalized_id)),
        ],
        vec![block(
            0,
            vec![
                assign(2, class_agg(finalized_id, vec![], true, vec![copy(1)])),
                assign(0, Rvalue::Use(Operand::Copy(field(local(2), 0)))),
            ],
            Terminator::Return,
        )],
    );

    push_free_fns(
        &mut module,
        [
            ("f_nested", 1, f_nested),
            ("f_generic", 2, f_generic),
            ("f_escaping", 1, f_escaping),
            ("f_finalized", 1, f_finalized),
        ],
    );
    let module = module.finish().unwrap();
    let prog1 = link_and_optimize(&meta, &module, OptLevel::Two);

    // 1. Nested non-escaping Outer & Inner both eliminated!
    let b_nested = func_body(&prog1, 1);
    assert!(
        !has_class_agg(b_nested, outer_id),
        "Outer must be scalar-replaced"
    );
    assert!(
        !has_class_agg(b_nested, inner_id),
        "Inner must be scalar-replaced"
    );

    // 2. Generic Box<int> eliminated AND return assignment `_0 = copy _1` preserved (P0-1)!
    let b_generic = func_body(&prog1, 2);
    assert!(
        !has_class_agg(b_generic, box_id),
        "generic Box<int> must be scalar-replaced"
    );
    assert!(
        assignments(b_generic).any(|(d, _)| matches!(d, Place::Local(Local(0)))),
        "scalar-replaced generic function must preserve return assignment to _0"
    );

    // 3. Escaping Inner kept!
    assert!(
        has_class_agg(func_body(&prog1, 3), inner_id),
        "escaping Inner must NOT be scalar-replaced"
    );

    // 4. Finalized class with `cleanup` kept!
    assert!(
        has_class_agg(func_body(&prog1, 4), finalized_id),
        "class with cleanup finalizer must NOT be scalar-replaced"
    );

    // 5. Determinism check: running O2 a second time produces a bit-for-bit identical program.
    let prog2 = link_and_optimize(&meta, &module, OptLevel::Two);
    assert_eq!(
        prog1, prog2,
        "parallel O2 optimization must be 100% deterministic"
    );
}

#[test]
fn loops_refuses_hoist_when_clobbered_or_trapping_after_barrier() {
    let meta = meta("pkg");
    let mut module = module(&meta, &["main.baml"]);

    // TypeDef 0: `Counter { limit: int }`
    module.type_defs.push_local(type_def(
        "Counter",
        class(&[("limit", RuntimeTy::Int, TyTemplate::Int)]),
    ));

    // f0(n: int, d: int):
    //   header: `_3 = i < n; _4 = 100 / d; _5 = _3; branch`
    //   Wait: `i < n` isn't a barrier, so put a trapping `1 / n` BEFORE `100 / d` in the header!
    //   Because `1 / n` stays behind (depends on loop-variant `i` if `1 / i`), `100 / d` CANNOT
    //   be hoisted past the trapping `1 / i` barrier!
    let f_trap_barrier = body(
        vec![
            tmp(RuntimeTy::Int),
            named("n", RuntimeTy::Int),
            named("d", RuntimeTy::Int),
            named("i", RuntimeTy::Int),
            tmp(RuntimeTy::Int),
            tmp(RuntimeTy::Int),
            tmp(RuntimeTy::Bool),
            named("sum", RuntimeTy::Int),
        ],
        vec![
            block(0, vec![assign(3, Rvalue::Use(int(1)))], goto(1)),
            block(
                1,
                vec![
                    // Loop-variant trapping statement -> sets barrier = true.
                    assign(4, bin(BinOp::Div, int(10), copy(3))),
                    // Loop-invariant BUT trapping statement after barrier -> MUST NOT hoist!
                    assign(5, bin(BinOp::Div, int(100), copy(2))),
                    assign(6, bin(BinOp::Lt, copy(3), copy(1))),
                ],
                branch(6, 2, 3),
            ),
            block(
                2,
                vec![
                    assign(3, bin(BinOp::Add, copy(3), int(1))),
                    assign(7, bin(BinOp::Add, copy(4), copy(5))),
                ],
                goto(1),
            ),
            block(3, vec![assign(0, Rvalue::Use(copy(7)))], Terminator::Return),
        ],
    );

    // f1(): generic `BadBox<T>` with unresolved `TypeArgRef(0)` and `Unknown` local type
    // -> scalar_replace MUST refuse cleanly (no panic, Aggregate preserved).
    let bad_box_id = module.type_defs.push_local(type_def(
        "BadBox",
        class_with(
            &[("val", RuntimeTy::Unknown, TyTemplate::TypeArgRef(0))],
            1,
            None,
        ),
    ));
    // Unresolved TypeArgRef(0) with non-Class local type -> must refuse!
    let bad_box = class_agg(
        bad_box_id,
        vec![TyTemplate::TypeArgRef(0)],
        false,
        vec![copy(1)],
    );
    let f_unresolved_generic = body(
        vec![
            tmp(RuntimeTy::Int),
            named("x", RuntimeTy::Unknown),
            named("b", RuntimeTy::Unknown),
        ],
        vec![block(
            0,
            vec![
                assign(2, bad_box),
                assign_to(field(local(2), 0), Rvalue::Use(int(9))),
                assign(0, Rvalue::Use(Operand::Copy(field(local(2), 0)))),
            ],
            Terminator::Return,
        )],
    );

    push_free_fns(
        &mut module,
        [
            ("f_trap_barrier", 2, f_trap_barrier),
            ("f_unresolved_generic", 1, f_unresolved_generic),
        ],
    );
    let module = module.finish().unwrap();
    let program = link_and_optimize(&meta, &module, OptLevel::Two);

    // In `f_trap_barrier`, `100 / d` stayed in the header (duplicated by rotation, NOT hoisted).
    let div_100_count = count_values(func_body(&program, 0), |v| {
        matches!(
            v,
            Rvalue::BinaryOp {
                op: BinOp::Div,
                left: Operand::Constant(Constant::Int(100)),
                ..
            }
        )
    });
    assert_eq!(
        div_100_count, 2,
        "trapping invariant `100 / d` after a trapping barrier must NOT be hoisted"
    );

    // In `f_unresolved_generic`, the Aggregate must survive untouched.
    assert!(
        has_class_agg(func_body(&program, 1), bad_box_id),
        "unresolved generic field template must cleanly refuse scalar replacement"
    );
}

// ============================================================================
// 5. Regression tests for P0/P1/P2 adversarial review findings
// ============================================================================

#[test]
fn p0_unnamed_return_and_params_preserved_in_copy_prop_and_branch_fold() {
    let meta = meta("pkg");
    let mut module = module(&meta, &["main.baml"]);
    let two = |ty: RuntimeTy| vec![tmp(ty.clone()), tmp(ty)];

    // f0(_1: int) -> int: unnamed `_0 = copy _1; return`
    // Must NOT delete `_0 = copy _1`!
    let f_copy_ret = returns(two(RuntimeTy::Int), Rvalue::Use(copy(1)));

    // f1(_1: int) -> int: unnamed `_0 = copy _1; _1 = 42; return`
    // `propagate_block_param_copies` must NOT treat `_0` as an alias of `_1`!
    let f_block_param_copy = body(
        two(RuntimeTy::Int),
        vec![block(
            0,
            vec![
                assign(0, Rvalue::Use(copy(1))),
                assign(1, Rvalue::Use(int(42))),
            ],
            Terminator::Return,
        )],
    );

    // f2(_1: bool) -> bool: unnamed `_0 = !_1; branch _0 -> [bb1, bb2]`, both return `_0`!
    // `fold_negated_branches` must NOT delete `_0 = !_1`!
    let f_neg_branch_ret = body(
        two(RuntimeTy::Bool),
        vec![
            block(0, vec![assign(0, not(copy(1)))], branch(0, 1, 2)),
            ret(1),
            ret(2),
        ],
    );

    push_free_fns(
        &mut module,
        [
            ("f_copy_ret", 1, f_copy_ret),
            ("f_block_param_copy", 1, f_block_param_copy),
            ("f_neg_branch_ret", 1, f_neg_branch_ret),
        ],
    );
    let module = module.finish().unwrap();
    let program = link_and_optimize(&meta, &module, OptLevel::Two);

    // f0: `_0 = copy _1` survives.
    let b0 = func_body(&program, 0);
    assert!(
        matches!(
            b0.blocks[0].statements.as_slice(),
            [Statement {
                kind: StatementKind::Assign {
                    destination: Place::Local(Local(0)),
                    value: Rvalue::Use(Operand::Copy(Place::Local(Local(1)))),
                },
                ..
            }]
        ),
        "unnamed _0 = copy _1 must survive copy propagation, got: {:?}",
        b0.blocks[0].statements
    );

    // f1: `_0 = copy _1` survives before `_1 = 42`.
    let b1 = func_body(&program, 1);
    assert!(
        b1.blocks[0].statements.iter().any(|s| matches!(
            s.kind,
            StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::Use(Operand::Copy(Place::Local(Local(1)))),
            }
        )),
        "unnamed _0 = copy _1 must survive block param copy propagation"
    );

    // f2: `_0 = !_1` survives `fold_negated_branches`.
    let b2 = func_body(&program, 2);
    assert!(
        b2.blocks[0].statements.iter().any(|s| matches!(
            s.kind,
            StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::UnaryOp {
                    op: UnaryOp::Not,
                    ..
                },
            }
        )),
        "unnamed _0 = !_1 must NOT be deleted by fold_negated_branches"
    );
}

#[test]
fn p0_narrow_move_and_settle_mismatched_constant_stay_narrow() {
    let meta = meta("pkg");
    let mut module = module(&meta, &["main.baml"]);

    // f0(cond: bool) -> unknown:
    //   _2: int = 42
    //   branch cond -> [bb1, bb2]
    //   bb1 (ruled-out arm):
    //     _3: string = Narrow(Move(_2))          // fold_constants MUST NOT substitute 42!
    //     _4: string = Narrow(Constant(Int(42))) // settle_type_changes MUST keep Narrow!
    //     _5: Literal(Int(99)) = Narrow(Constant(Int(42))) // settle MUST keep Narrow!
    //     _6: int | string = Narrow(Constant(Int(42))) // valid subtype -> Widen(42)!
    //     _0 = Array([_3, _4, _5, _6])
    let union_int_str = RuntimeTy::Union(Box::new([RuntimeTy::Int, RuntimeTy::String]));
    let lit_99 = RuntimeTy::Literal(Literal::Int(99), Freshness::Regular);
    let f_narrow = body(
        vec![
            tmp(RuntimeTy::Unknown),
            named("cond", RuntimeTy::Bool),
            named("x", RuntimeTy::Int),
            named("s_move", RuntimeTy::String),
            named("s_const", RuntimeTy::String),
            named("lit99", lit_99),
            named("u_ok", union_int_str),
        ],
        vec![
            block(0, vec![assign(2, Rvalue::Use(int(42)))], branch(1, 1, 2)),
            block(
                1,
                vec![
                    assign(3, Rvalue::Narrow(Operand::Move(local(2)))),
                    assign(4, Rvalue::Narrow(int(42))),
                    assign(5, Rvalue::Narrow(int(42))),
                    assign(6, Rvalue::Narrow(int(42))),
                    assign(
                        0,
                        Rvalue::Array(
                            TyTemplate::Unknown,
                            vec![copy(3), copy(4), copy(5), copy(6)],
                        ),
                    ),
                ],
                Terminator::Return,
            ),
            block(
                2,
                vec![assign(0, Rvalue::Use(Operand::Constant(Constant::Null)))],
                Terminator::Return,
            ),
        ],
    );

    push_free_fns(&mut module, [("f_narrow", 1, f_narrow)]);
    let module = module.finish().unwrap();
    let program = link_and_optimize(&meta, &module, OptLevel::Two);

    let b = func_body(&program, 0);
    let find_assign = |name: &str| -> Rvalue {
        let idx = b
            .locals
            .iter()
            .position(|l| l.name.as_ref().is_some_and(|n| n.as_str() == name))
            .unwrap_or_else(|| panic!("missing local {name}"));
        assignments(b)
            .find_map(|(d, v)| matches!(d, Place::Local(l) if l.0 == idx).then(|| v.clone()))
            .unwrap_or_else(|| panic!("missing assign to {name}"))
    };

    // 1. `s_move` must still be `Narrow(Move(_))` — NOT substituted with `Constant(Int(42))`!
    assert!(
        matches!(find_assign("s_move"), Rvalue::Narrow(Operand::Move(_))),
        "Narrow(Move(x)) must not be substituted with mismatched constant, got: {:?}",
        find_assign("s_move")
    );
    // 2. `s_const` (string <- 42) must stay `Narrow`, NEVER `Widen` or `Use`!
    assert!(
        matches!(
            find_assign("s_const"),
            Rvalue::Narrow(Operand::Constant(Constant::Int(42)))
        ),
        "mismatched Narrow(Constant(42)) to string must stay Narrow, got: {:?}",
        find_assign("s_const")
    );
    // 3. `lit99` (Literal(99) <- 42) must stay `Narrow`, NEVER `Use`!
    assert!(
        matches!(
            find_assign("lit99"),
            Rvalue::Narrow(Operand::Constant(Constant::Int(42)))
        ),
        "mismatched Narrow(Constant(42)) to literal 99 must stay Narrow, got: {:?}",
        find_assign("lit99")
    );
    // 4. `u_ok` (int | string <- 42) IS a valid subtype -> rewritten to `Widen`!
    assert!(
        matches!(
            find_assign("u_ok"),
            Rvalue::Widen(Operand::Constant(Constant::Int(42)))
        ),
        "valid Narrow(Constant(42)) to int | string must settle to Widen, got: {:?}",
        find_assign("u_ok")
    );
}

#[test]
fn p1_rvalue_can_trap_index_in_len_and_binop_blocks_hoist() {
    let meta = meta("pkg");
    let mut module = module(&meta, &["main.baml"]);

    // Loop header has:
    //   _3 = 10 / i               (loop-variant trapping barrier)
    //   _4 = Len(mat[0])          (Place::Index inside Rvalue::Len -> CAN TRAP!)
    //   _5 = xs[0] + 1            (Place::Index inside Rvalue::BinaryOp -> CAN TRAP!)
    // Neither `_4` nor `_5` may be hoisted past the trapping barrier `_3`!
    let int_list = TyTemplate::List(Box::new(TyTemplate::Int));
    let f_index_trap = body(
        vec![
            tmp(RuntimeTy::Int),
            named("n", RuntimeTy::Int),
            named("xs", list(RuntimeTy::Int)),
            named("mat", list(list(RuntimeTy::Int))),
            named("i", RuntimeTy::Int),
            named("idx0", RuntimeTy::Int),
            tmp(RuntimeTy::Int),
            tmp(RuntimeTy::Int),
            tmp(RuntimeTy::Int),
            named("acc", RuntimeTy::Int),
            tmp(RuntimeTy::Bool),
            tmp(RuntimeTy::Int),
        ],
        vec![
            block(
                0,
                vec![
                    assign(2, Rvalue::Array(TyTemplate::Int, vec![int(7)])),
                    assign(3, Rvalue::Array(int_list, vec![copy(2)])),
                    assign(4, Rvalue::Use(int(1))),
                    assign(5, Rvalue::Use(int(0))),
                    assign(9, Rvalue::Use(int(0))),
                ],
                goto(1),
            ),
            block(
                1,
                vec![
                    // Trapping barrier (loop-variant divisor `i`).
                    assign(6, bin(BinOp::Div, int(10), copy(4))),
                    // Loop-invariant `Len(mat[idx0])` — traps if out of bounds!
                    assign(7, Rvalue::Len(index(local(3), 5))),
                    // Loop-invariant `xs[idx0] + 1` — traps if out of bounds!
                    assign(
                        8,
                        bin(BinOp::Add, Operand::Copy(index(local(2), 5)), int(1)),
                    ),
                    assign(10, bin(BinOp::Lt, copy(4), copy(1))),
                ],
                branch(10, 2, 3),
            ),
            block(
                2,
                vec![
                    assign(4, bin(BinOp::Add, copy(4), int(1))),
                    assign(11, bin(BinOp::Add, copy(7), copy(8))),
                    assign(9, bin(BinOp::Add, copy(11), copy(6))),
                ],
                goto(1),
            ),
            block(3, vec![assign(0, Rvalue::Use(copy(9)))], Terminator::Return),
        ],
    );

    push_free_fns(&mut module, [("f_index_trap", 1, f_index_trap)]);
    let module = module.finish().unwrap();
    let program = link_and_optimize(&meta, &module, OptLevel::Two);

    let b = func_body(&program, 0);
    // Both `Len(mat[idx0])` and `xs[idx0] + 1` must NOT be hoisted past the barrier;
    // loop rotation duplicates the header, so each appears TWICE!
    let len_index_count = count_values(b, |v| matches!(v, Rvalue::Len(Place::Index { .. })));
    let add_index_count = count_values(b, |v| {
        matches!(
            v,
            Rvalue::BinaryOp {
                left: Operand::Copy(Place::Index { .. }),
                ..
            }
        )
    });
    assert_eq!(
        len_index_count, 2,
        "Len(mat[idx0]) can trap and must not hoist past barrier"
    );
    assert_eq!(
        add_index_count, 2,
        "xs[idx0] + 1 can trap and must not hoist past barrier"
    );
}

#[test]
fn p2_scalar_replace_self_referential_reconstruct_and_media_refusal() {
    let meta = meta("pkg");
    let mut module = module(&meta, &["main.baml"]);

    let point_id = module.type_defs.push_local(type_def(
        "Point",
        class(&[
            ("x", RuntimeTy::Int, TyTemplate::Int),
            ("y", RuntimeTy::Int, TyTemplate::Int),
        ]),
    ));
    let image_id = module.type_defs.push_local(type_def(
        "Img",
        LocalTypeDecl::Class(LocalClassDecl {
            media: Some(MediaKind::Image),
            ..class_decl(class_fields(&[(
                "url",
                RuntimeTy::String,
                TyTemplate::String,
            )]))
        }),
    ));

    // f0(a: int, b: int) -> int:
    //   p = Point { x: a, y: b }
    //   p = Point { x: p.y, y: p.x }   // self-referential reconstruction!
    //   return p.x - p.y               // must be `b - a`, not `b - b`!
    let p_field = |i| Operand::Copy(field(local(3), i));
    let f_swap = body(
        vec![
            tmp(RuntimeTy::Int),
            named("a", RuntimeTy::Int),
            named("b", RuntimeTy::Int),
            named("p", class_rt(point_id)),
            tmp(RuntimeTy::Int),
            tmp(RuntimeTy::Int),
        ],
        vec![block(
            0,
            vec![
                assign(3, new_class(point_id, vec![copy(1), copy(2)])),
                assign(3, new_class(point_id, vec![p_field(1), p_field(0)])),
                assign(4, Rvalue::Use(p_field(0))),
                assign(5, Rvalue::Use(p_field(1))),
                assign(0, bin(BinOp::Sub, copy(4), copy(5))),
            ],
            Terminator::Return,
        )],
    );

    // f1(u: string) -> string: constructs non-escaping media class `Img`, reads `img.url`.
    // Media class MUST NOT be scalar-replaced!
    let f_media = body(
        vec![
            tmp(RuntimeTy::String),
            named("u", RuntimeTy::String),
            named("img", class_rt(image_id)),
        ],
        vec![block(
            0,
            vec![
                assign(2, new_class(image_id, vec![copy(1)])),
                assign(0, Rvalue::Use(Operand::Copy(field(local(2), 0)))),
            ],
            Terminator::Return,
        )],
    );

    push_free_fns(
        &mut module,
        [("f_swap", 2, f_swap), ("f_media", 1, f_media)],
    );
    let module = module.finish().unwrap();
    let program = link_and_optimize(&meta, &module, OptLevel::Two);

    // 1. `f_swap`: Point eliminated AND `_0 = _2 - _1` (swapped, NOT `_2 - _2`)!
    let b_swap = func_body(&program, 0);
    assert_eq!(
        count_values(b_swap, |v| matches!(v, Rvalue::Aggregate { .. })),
        0,
        "self-referential Point must be scalar-replaced"
    );
    // Find the subtraction producing `_0`: its left and right operands must NOT be equal!
    let sub = assignments(b_swap)
        .find_map(|(d, v)| match (d, v) {
            (
                Place::Local(Local(0)),
                Rvalue::BinaryOp {
                    op: BinOp::Sub,
                    left,
                    right,
                    ..
                },
            ) => Some((left.clone(), right.clone())),
            _ => None,
        })
        .expect("expected final subtraction into _0");
    assert_ne!(
        sub.0, sub.1,
        "self-referential Point swap must preserve distinct x/y values, got: {sub:?}"
    );

    // 2. `f_media`: Img Aggregate MUST remain.
    assert!(
        has_class_agg(func_body(&program, 1), image_id),
        "media class must NOT be scalar-replaced"
    );
}

#[test]
fn p2_effects_bounds_proof_and_package_init_skipped() {
    let meta = meta("pkg");
    let mut module = module(&meta, &["main.baml"]);

    // f0(): `xs = [10, 20]; idx0 = 0; idx5 = 5; Drop(xs[idx0]); Drop(xs[idx5]); return 1`
    // In-bounds `Drop(xs[0])` is trivial and removed; out-of-bounds `Drop(xs[5])` can trap and stays!
    let f_bounds = body(
        vec![
            tmp(RuntimeTy::Int),
            named("xs", list(RuntimeTy::Int)),
            named("i0", RuntimeTy::Int),
            named("i5", RuntimeTy::Int),
        ],
        vec![block(
            0,
            vec![
                assign(1, Rvalue::Array(TyTemplate::Int, vec![int(10), int(20)])),
                assign(2, Rvalue::Use(int(0))),
                assign(3, Rvalue::Use(int(5))),
                stmt(StatementKind::Drop(index(local(1), 2))),
                stmt(StatementKind::Drop(index(local(1), 3))),
                assign(0, Rvalue::Use(int(1))),
            ],
            Terminator::Return,
        )],
    );

    // f1: `FuncKey::PackageInit` with foldable `1 + 2` — must be completely skipped by `optimize`!
    let f_init = returns(vec![tmp(RuntimeTy::Int)], bin(BinOp::Add, int(1), int(2)));

    push_free_fns(&mut module, [("f_bounds", 0, f_bounds)]);
    let init_id = module.funcs.push_local(LocalFunc {
        key: FuncKey::PackageInit,
        file: None,
        body: bytecode(0, f_init.clone()),
        tags: Vec::new(),
    });
    module.init_func = Some(init_id);

    let module = module.finish().unwrap();
    let program = link_and_optimize(&meta, &module, OptLevel::Two);

    // Bounds proof: only ONE `Drop(Place::Index { .. })` survives (the out-of-bounds `xs[5]`).
    let drops: Vec<&Place> = func_body(&program, 0)
        .blocks
        .iter()
        .flat_map(|blk| &blk.statements)
        .filter_map(|s| match &s.kind {
            StatementKind::Drop(p) => Some(p),
            _ => None,
        })
        .collect();
    assert_eq!(
        drops.len(),
        1,
        "in-bounds Drop(xs[0]) must be removed while out-of-bounds Drop(xs[5]) stays: {drops:?}"
    );

    // PackageInit skipped verbatim!
    assert_eq!(
        func_body(&program, 1),
        &f_init,
        "FuncKey::PackageInit must not be modified by optimize"
    );
}

#[test]
fn p2_escape_local_equals_equals_finalizable_and_array_push() {
    // Build a two-package program: `baml` language package with `baml.ops.equals_equals`
    // and `baml.Array.push`, plus `pkg` containing:
    // - f_eq: calls `baml.ops.equals_equals(local_arr, param)` before loop -> `local_arr` does NOT escape -> `Len(local_arr)` IS hoisted!
    // - f_fin: puts `local_arr` into a finalizable class -> `local_arr` escapes to finalizer -> `Len(local_arr)` is NOT hoisted!
    // - f_push: calls `baml.Array.push(local_arr, 1)` inside loop -> clobbers `local_arr` -> `Len(local_arr)` is NOT hoisted!
    let baml_meta = meta("baml");
    let mut baml_mod = module(&baml_meta, &["main.baml"]);

    let builtin_fn = |arity: usize, native_key: Option<&str>| MirFunction {
        kind: MirFunctionKind::Builtin {
            kind: BuiltinKind::Vm,
            native_key__vm_only: native_key.map(str::to_owned),
            rust: None,
        },
        ..bytecode(arity, body(vec![], vec![]))
    };
    let ops_equals_equals =
        |pkg| WireName::qualified(pkg, vec![Name::new("ops")], Name::new("equals_equals"));
    let array_push = |pkg| WireName::qualified(pkg, vec![Name::new("Array")], Name::new("push"));
    let own = baml_type::wire::DepSlot::SELF;
    let dep = baml_type::wire::DepSlot(1);
    for (name, native_key) in [
        (ops_equals_equals(own), None),
        (array_push(own), Some("baml.Array.push")),
    ] {
        baml_mod.funcs.push_local(LocalFunc {
            key: FuncKey::Free(name),
            file: None,
            body: builtin_fn(2, native_key),
            tags: Vec::new(),
        });
    }

    let pkg_meta = meta("pkg");
    let mut pkg_mod = module(&pkg_meta, &["main.baml"]);
    pkg_mod.dependencies.add_language(LangPackage::Baml);

    // Local funcs first in SymbolTable (0: holder_cleanup, 1: f_eq, 2: f_fin, 3: f_push),
    // then imports (4: baml.ops.equals_equals, 5: baml.Array.push).
    let imp_eq = FuncId::new(4);
    let imp_push = FuncId::new(5);

    // Dummy cleanup function + finalizable class Holder { arr: int[] }
    let cleanup_id = pkg_mod.funcs.push_local(func(
        free("holder_cleanup"),
        bytecode(
            1,
            returns(
                vec![tmp(RuntimeTy::Null), named("self", RuntimeTy::Unknown)],
                Rvalue::Use(Operand::Constant(Constant::Null)),
            ),
        ),
    ));
    let holder_id = pkg_mod.type_defs.push_local(type_def(
        "Holder",
        class_with(
            &[(
                "arr",
                list(RuntimeTy::Int),
                TyTemplate::List(Box::new(TyTemplate::Int)),
            )],
            0,
            Some(cleanup_id),
        ),
    ));
    let xs_1 = || Rvalue::Array(TyTemplate::Int, vec![int(1)]);

    // f_eq(other: int) -> int: calls `equals_equals(xs, other)` (immutable RHS!) before loop,
    // then `while i < len(xs) { i += 1 }`. `xs` stays thread-local -> `Len(xs)` IS hoisted!
    let eq_entry = block(
        0,
        vec![assign(2, xs_1()), assign(3, Rvalue::Use(int(0)))],
        call(imp_eq, vec![copy(2), copy(1)], 4, 1),
    );
    let f_eq = body(
        vec![
            tmp(RuntimeTy::Int),
            named("other", RuntimeTy::Int),
            named("xs", list(RuntimeTy::Int)),
            named("i", RuntimeTy::Int),
            tmp(RuntimeTy::Bool),
            tmp(RuntimeTy::Int),
            tmp(RuntimeTy::Bool),
        ],
        len_loop(eq_entry, 2, 3, 5, 6),
    );

    // f_fin() -> int: stores `xs` inside finalizable `Holder { arr: xs }`, then loops on `len(xs)`!
    let fin_entry = block(
        0,
        vec![
            assign(1, xs_1()),
            assign(2, class_agg(holder_id, vec![], true, vec![copy(1)])),
            assign(3, Rvalue::Use(int(0))),
        ],
        goto(1),
    );
    let f_fin = body(
        vec![
            tmp(RuntimeTy::Int),
            named("xs", list(RuntimeTy::Int)),
            named("h", class_rt(holder_id)),
            named("i", RuntimeTy::Int),
            tmp(RuntimeTy::Int),
            tmp(RuntimeTy::Bool),
        ],
        len_loop(fin_entry, 1, 3, 4, 5),
    );

    // f_push() -> int: calls `baml.Array.push(xs, 1)` BEFORE the loop -> modeled builtin
    // keeps `xs` thread-local (NOT leaked like an opaque call!), so `Len(xs)` IS hoisted!
    let push_entry = block(
        0,
        vec![assign(1, xs_1()), assign(2, Rvalue::Use(int(0)))],
        call(imp_push, vec![copy(1), int(1)], 5, 1),
    );
    let f_push = body(
        vec![
            tmp(RuntimeTy::Int),
            named("xs", list(RuntimeTy::Int)),
            named("i", RuntimeTy::Int),
            tmp(RuntimeTy::Int),
            tmp(RuntimeTy::Bool),
            tmp(RuntimeTy::Null),
        ],
        len_loop(push_entry, 1, 2, 3, 4),
    );

    push_free_fns(
        &mut pkg_mod,
        [
            ("f_eq", 1, f_eq),
            ("f_fin", 0, f_fin),
            ("f_push", 0, f_push),
        ],
    );
    for (import, expected) in [
        (ops_equals_equals(dep), imp_eq),
        (array_push(dep), imp_push),
    ] {
        assert_eq!(pkg_mod.funcs.push_import(FuncKey::Free(import)), expected);
    }

    let baml_mod = baml_mod.finish().unwrap();
    let pkg_mod = pkg_mod.finish().unwrap();
    let inputs = [
        package(
            "baml",
            PackageKind::Language(LangPackage::Baml),
            &[],
            &baml_meta,
            &baml_mod,
        ),
        ordinary("pkg", &[], &pkg_meta, &pkg_mod),
    ];
    let mut program = link(&inputs, PackageIdx::new(1)).expect("link");
    optimize(&mut program, OptLevel::Two);
    program.validate().expect("validated");

    let lens_in = |name: &str| -> usize {
        let (_, lf) = program
            .funcs
            .iter()
            .find(|(_, f)| matches!(&f.key, FuncKey::Free(w) if w.name().as_str() == name))
            .unwrap_or_else(|| panic!("missing {name}"));
        count_lens(bytecode_body(&lf.body))
    };

    // 1. `equals_equals` does not escape `xs` -> `Len(xs)` hoisted once before rotation!
    assert_eq!(
        lens_in("f_eq"),
        1,
        "baml.ops.equals_equals must NOT mark local array as escaping"
    );
    // 2. Finalizable class `Holder` marks its contents shared -> `Len(xs)` NOT hoisted (duplicated by rotation)!
    assert_eq!(
        lens_in("f_fin"),
        2,
        "storing array in finalizable class must prevent thread-local hoisting"
    );
    // 3. `baml.Array.push` before loop is a modeled VM builtin that keeps `xs` thread-local -> `Len(xs)` IS hoisted!
    assert_eq!(
        lens_in("f_push"),
        1,
        "baml.Array.push before loop must keep local array thread-local via EFFECTS table"
    );
}

#[test]
fn prune_inactive_function_bodies_and_optimize_with_active() {
    let meta = meta("pkg");
    let mut m = module(&meta, &["main.baml"]);

    // f0: active leaf helper `() -> int { 21 }`
    let f_helper = body(
        vec![tmp(RuntimeTy::Int)],
        vec![block(
            0,
            vec![assign(0, Rvalue::Use(int(21)))],
            Terminator::Return,
        )],
    );
    // f1: active caller `() -> int { helper() + helper() }` -> inlines helper and folds to 42.
    let f_main = body(
        vec![
            tmp(RuntimeTy::Int),
            tmp(RuntimeTy::Int),
            tmp(RuntimeTy::Int),
        ],
        vec![
            block(0, vec![], call(FuncId::new(0), Vec::new(), 1, 1)),
            block(1, vec![], call(FuncId::new(0), Vec::new(), 2, 2)),
            block(
                2,
                vec![assign(0, bin(BinOp::Add, copy(1), copy(2)))],
                Terminator::Return,
            ),
        ],
    );
    // f2: unreachable dead function `() -> int { 1 + 2 }`
    let f_dead = body(
        vec![tmp(RuntimeTy::Int)],
        vec![block(
            0,
            vec![assign(0, bin(BinOp::Add, int(1), int(2)))],
            Terminator::Return,
        )],
    );

    push_free_fns(
        &mut m,
        [
            ("helper", 0, f_helper),
            ("main", 0, f_main),
            ("dead", 0, f_dead),
        ],
    );
    let m = m.finish().unwrap();
    let inputs = [ordinary("pkg", &[], &meta, &m)];
    let mut program = link(&inputs, PackageIdx::new(0)).expect("link");

    let active = [true, true, false];
    let pruned = crate::prune_inactive_function_bodies(&mut program, &active);
    assert_eq!(pruned, 1, "exactly the dead function body should be pruned");
    assert!(
        func_body(&program, 2).blocks.is_empty() && func_body(&program, 2).locals.is_empty(),
        "dead function blocks/locals must be cleared"
    );
    assert_eq!(
        program.funcs.len(),
        3,
        "FuncId table indices must stay intact"
    );

    crate::optimize_with_active(&mut program, OptLevel::Two, false, Some(&active));
    program.validate().expect("validated after active-only O2");

    // `main` must still inline `helper` and constant-fold `21 + 21` to `42`.
    let main_body = func_body(&program, 1);
    assert!(
        main_body
            .blocks
            .iter()
            .all(|b| !matches!(b.terminator, Some(Terminator::Call { .. }))),
        "active caller must inline active callee"
    );
    assert!(
        main_body.blocks[0].statements.iter().any(|s| matches!(
            s.kind,
            StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::Use(Operand::Constant(Constant::Int(42))),
            }
        )),
        "active caller must fold 21 + 21 to 42, got: {:?}",
        main_body.blocks
    );
    assert!(
        func_body(&program, 2).blocks.is_empty(),
        "pruned function remains empty after optimize_with_active"
    );
}

#[test]
fn dead_store_bitset_liveness_across_word_boundaries_and_unwind() {
    let meta = meta("pkg");
    let mut m = module(&meta, &["main.baml"]);

    // 132 locals: spans 3 64-bit bitset words (word 0: 0..63, word 1: 64..127, word 2: 128..131).
    let mut locals = vec![tmp(RuntimeTy::Int), named("p", RuntimeTy::Int)];
    for i in 2..132 {
        locals.push(named(&format!("v{i}"), RuntimeTy::Int));
    }

    // bb0 (unwind -> bb2):
    //   _63  = 111   // DEAD overwrite (overwritten by _63 = p + 1)
    //   _63  = p + 1 // LIVE (read in bb1)
    //   _64  = 222   // DEAD overwrite across word boundary 0 -> 1
    //   _64  = p + 2 // LIVE (read in bb1)
    //   _127 = 333   // DEAD (never read)
    //   _128 = 444   // LIVE ONLY via unwind handler bb2! Must NOT be killed even though overwritten below.
    //   _128 = p / 0 // potentially trapping, overwrites _128 on normal path
    //   goto bb1
    // bb1:
    //   _0 = _63 + _64
    //   return
    // bb2 (unwind handler):
    //   _0 = _128
    //   return
    let mut bb0 = block(
        0,
        vec![
            assign(63, Rvalue::Use(int(111))),
            assign(63, bin(BinOp::Add, copy(1), int(1))),
            assign(64, Rvalue::Use(int(222))),
            assign(64, bin(BinOp::Add, copy(1), int(2))),
            assign(127, Rvalue::Use(int(333))),
            assign(128, Rvalue::Use(int(444))),
            assign(128, bin(BinOp::Div, copy(1), int(0))),
        ],
        goto(1),
    );
    bb0.unwind = Some(baml_bcu::mir::BlockId(2));

    let bb1 = block(
        1,
        vec![assign(0, bin(BinOp::Add, copy(63), copy(64)))],
        Terminator::Return,
    );
    let bb2 = block(
        2,
        vec![assign(0, Rvalue::Use(copy(128)))],
        Terminator::Return,
    );

    let f = body(locals, vec![bb0, bb1, bb2]);
    push_free_fns(&mut m, [("f", 1, f)]);
    let m = m.finish().unwrap();
    let program = link_and_optimize(&meta, &m, OptLevel::Two);
    let b = func_body(&program, 0);

    let has_const = |k: i64| {
        b.blocks.iter().any(|blk| {
            blk.statements.iter().any(|s| {
                matches!(
                    &s.kind,
                    StatementKind::Assign {
                        value: Rvalue::Use(Operand::Constant(Constant::Int(v))),
                        ..
                    } if *v == k
                )
            })
        })
    };

    assert!(!has_const(111), "dead overwrite at bit 63 must be removed");
    assert!(!has_const(222), "dead overwrite at bit 64 must be removed");
    assert!(!has_const(333), "dead store at bit 127 must be removed");
    assert!(
        has_const(444),
        "store at bit 128 live along unwind edge must be preserved"
    );
}

#[test]
fn field_types_reduce_projections_inside_type_arguments() {
    let meta = meta("pkg");
    let mut module = module(&meta, &["main.baml"]);
    let has_item = module
        .type_defs
        .push_local(type_def("HasItem", interface(vec![], vec![])));
    let [bag, empty] =
        ["Bag", "Empty"].map(|n| module.type_defs.push_local(type_def(n, class(&[]))));
    // `Holder<T> { value: T[] }`
    let holder = module.type_defs.push_local(type_def(
        "Holder",
        class_with(
            &[(
                "value",
                RuntimeTy::Unknown,
                TyTemplate::List(Box::new(TyTemplate::TypeArgRef(0))),
            )],
            1,
            None,
        ),
    ));

    // `implements HasItem for Bag { type Item = string }`
    let mut item_rule = impl_rule(has_item, class_ty(bag), vec![], &[]);
    item_rule.interface_assoc = vec![(Name::new("Item"), TyTemplate::String)];
    module.impl_rules.push(item_rule);

    // Narrows the field of a `Holder<(base as HasItem).Item[]>` to `string[][]`.
    let build = |base: TypeDefId| {
        let argument = list(RuntimeTy::AssociatedTypeProjection {
            base: Box::new(class_rt(base)),
            interface: Box::new(RuntimeInterface::new(has_item, Box::new([]), Box::new([]))),
            member: Name::new("Item"),
        });
        body(
            vec![
                tmp(RuntimeTy::Int),
                named("h", RuntimeTy::Class(holder, Box::new([argument]))),
                named("xs", list(list(RuntimeTy::String))),
            ],
            vec![block(
                0,
                vec![
                    assign(2, Rvalue::Narrow(Operand::Copy(field(local(1), 0)))),
                    assign(0, Rvalue::Len(local(2))),
                ],
                Terminator::Return,
            )],
        )
    };
    push_free_fns(
        &mut module,
        [("of_bag", 1, build(bag)), ("of_empty", 1, build(empty))],
    );
    let module = module.finish().unwrap();
    let program = link_and_optimize(&meta, &module, OptLevel::Two);

    let narrows = |id| count_values(func_body(&program, id), |v| matches!(v, Rvalue::Narrow(_)));
    assert_eq!(
        narrows(0),
        0,
        "`(Bag as HasItem).Item` is `string`, so the field already has the type"
    );
    assert_eq!(
        narrows(1),
        1,
        "`Empty` binds no `Item`, so the type of the field is not known"
    );
}
