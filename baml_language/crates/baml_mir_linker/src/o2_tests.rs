//! Focused unit tests for the 4 ported intra-function O2 passes (`values`,
//! `redundancy`, `loops`, `scalar_replace`) plus full-pipeline determinism.

use baml_base::{ClaimedIdentity, LangPackage, MediaKind, Name};
use baml_bcu::{
    BcuFileId, BcuMeta, BcuModule, COMPILER_VERSION, FuncId, FuncKey, LocalClassDecl,
    LocalClassField, LocalFunc, LocalTypeDecl, LocalTypeDef, PackageInterface, SymbolTable,
    TypeDefId,
    mir::{
        AggregateKind, BasicBlock, BinOp, BlockId, BuiltinKind, CallLayout, Constant,
        FunctionOrigin, Local, LocalDecl, MirFunction, MirFunctionBody, MirFunctionKind, Operand,
        OperandKind, OptLevel, Place, RuntimeTy, Rvalue, Statement, StatementKind, Terminator,
        TyTemplate, UnaryOp,
    },
};
use baml_type::{
    ClassCrossing, Freshness, Literal, WireName,
    wire::{DepSlot, Locator},
};

use crate::{LinkedMirProgram, MirPackageInput, PackageIdx, PackageKind, link, optimize};

fn make_meta(name: &str) -> BcuMeta {
    BcuMeta {
        claimed: ClaimedIdentity {
            registry: None,
            organization: None,
            name: Some(name.to_owned()),
            version: Some("0.1.0".to_owned()),
        },
        compiler_version: COMPILER_VERSION.to_owned(),
        dependencies: Vec::new(),
        rows: PackageInterface::default(),
    }
}

fn empty_module(meta: &BcuMeta) -> BcuModule {
    BcuModule {
        meta_digest: meta.payload_digest(),
        compiler_version: COMPILER_VERSION.to_owned(),
        dependencies: Vec::new(),
        files: vec!["main.baml".to_owned()],
        file_line_starts: vec![vec![0]],
        foreign_file_owners: Vec::new(),
        type_defs: SymbolTable::new(),
        globals: SymbolTable::new(),
        funcs: SymbolTable::new(),
        impl_rules: Vec::new(),
        global_init_order: Vec::new(),
        init_func: None,
        test_init: None,
        well_known_types: Vec::new(),
    }
}

fn local_decl(name: Option<&str>, ty: RuntimeTy) -> LocalDecl {
    LocalDecl {
        name: name.map(Name::new),
        ty,
        span: None,
        scope_span: None,
        is_captured: false,
        maybe_omitted: false,
        checked_unknown: false,
    }
}

fn block(id: usize, stmts: Vec<Statement>, term: Terminator) -> BasicBlock {
    let mut b = BasicBlock::new(BlockId(id));
    b.statements = stmts;
    b.terminator = Some(term);
    b
}

fn stmt(kind: StatementKind) -> Statement {
    Statement { kind, span: None }
}

fn assign(local: usize, value: Rvalue) -> Statement {
    stmt(StatementKind::Assign {
        destination: Place::Local(Local(local)),
        value,
    })
}

fn mir_func(arity: usize, body: MirFunctionBody) -> MirFunction {
    MirFunction {
        arity,
        span: None,
        kind: MirFunctionKind::Bytecode(body),
        lambdas: Vec::new(),
        synthetic: None,
        scoped_type_params: Vec::new(),
        layout: CallLayout::positional(arity),
        signature: None,
        origin: FunctionOrigin::UserDefined,
        body_meta: None,
        trace_passthrough: false,
        has_trace_hook: false,
        inline_scopes: Vec::new(),
    }
}

fn make_class_decl(
    fields: Vec<(&str, RuntimeTy, TyTemplate)>,
    generic_param_count: u32,
    cleanup: Option<FuncId>,
) -> LocalTypeDecl {
    LocalTypeDecl::Class(LocalClassDecl {
        fields: fields
            .into_iter()
            .map(|(n, ty, template)| LocalClassField {
                name: Name::new(n),
                ty,
                template,
                description: None,
                alias: None,
                docstring: None,
                skip: false,
                stream_done: false,
                must_exist: false,
                json_rename: None,
                json_flatten: false,
                json_fallback: false,
                json_omit_null: false,
                redact: false,
            })
            .collect(),
        description: None,
        alias: None,
        docstring: None,
        stream_done: false,
        redact: false,
        is_panic: false,
        declared_crossing: ClassCrossing::Fields,
        media: None,
        rust_type__vm_only: None,
        rust: None,
        generic_param_count,
        methods: Vec::new(),
        cleanup,
    })
}

fn link_single(meta: &BcuMeta, module: &BcuModule) -> LinkedMirProgram {
    let inputs = [MirPackageInput {
        display_name: Name::new("pkg"),
        kind: PackageKind::Ordinary,
        edges: vec![],
        meta,
        module,
    }];
    link(&inputs, PackageIdx(0)).expect("link succeeds")
}

fn func_body(program: &LinkedMirProgram, idx: u32) -> &MirFunctionBody {
    let MirFunctionKind::Bytecode(body) = &program.func(FuncId::new(idx)).1.body.kind else {
        panic!("expected bytecode body");
    };
    body
}

// ============================================================================
// 1. `values`: constant folding, branch/diamond simplification, dead stores,
//    and operand-prefix materialization
// ============================================================================

#[test]
fn values_folds_arithmetic_wrapping_concat_and_preserves_div_zero() {
    let meta = make_meta("pkg");
    let mut module = empty_module(&meta);

    // f0(): computes `(MAX + 1)` wrapping to MIN, `(6 * 7)` = 42, and returns 42.
    let f_wrap = MirFunctionBody {
        blocks: vec![
            block(
                0,
                vec![
                    assign(
                        1,
                        Rvalue::BinaryOp {
                            op: BinOp::Add,
                            kind: OperandKind::Int,
                            left: Operand::Constant(Constant::Int(baml_type::int::MAX)),
                            right: Operand::Constant(Constant::Int(1)),
                        },
                    ),
                    assign(
                        2,
                        Rvalue::BinaryOp {
                            op: BinOp::Eq,
                            kind: OperandKind::Int,
                            left: Operand::copy_local(Local(1)),
                            right: Operand::Constant(Constant::Int(baml_type::int::MIN)),
                        },
                    ),
                    assign(
                        3,
                        Rvalue::BinaryOp {
                            op: BinOp::Mul,
                            kind: OperandKind::Int,
                            left: Operand::Constant(Constant::Int(6)),
                            right: Operand::Constant(Constant::Int(7)),
                        },
                    ),
                ],
                Terminator::Branch {
                    condition: Operand::copy_local(Local(2)),
                    then_block: BlockId(1),
                    else_block: BlockId(2),
                },
            ),
            block(
                1,
                vec![assign(0, Rvalue::Use(Operand::copy_local(Local(3))))],
                Terminator::Return,
            ),
            block(
                2,
                vec![assign(0, Rvalue::Use(Operand::Constant(Constant::Int(-1))))],
                Terminator::Return,
            ),
        ],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("w"), RuntimeTy::Int),
            local_decl(None, RuntimeTy::Bool),
            local_decl(Some("ans"), RuntimeTy::Int),
        ],
        captures: Vec::new(),
    };

    // f1(s: string): ConcatStrings(["a", "b", s, "c", "d"]) -> ConcatStrings(["ab", s, "cd"])
    // and ConcatStrings(["x", "y"]) -> Constant::String("xy").
    let f_concat = MirFunctionBody {
        blocks: vec![block(
            0,
            vec![
                assign(
                    2,
                    Rvalue::ConcatStrings(vec![
                        Operand::Constant(Constant::String("x".into())),
                        Operand::Constant(Constant::String("y".into())),
                    ]),
                ),
                assign(
                    0,
                    Rvalue::ConcatStrings(vec![
                        Operand::copy_local(Local(2)),
                        Operand::Constant(Constant::String("_".into())),
                        Operand::copy_local(Local(1)),
                        Operand::Constant(Constant::String("!".into())),
                        Operand::Constant(Constant::String("!".into())),
                    ]),
                ),
            ],
            Terminator::Return,
        )],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::String),
            local_decl(Some("s"), RuntimeTy::String),
            local_decl(None, RuntimeTy::String),
        ],
        captures: Vec::new(),
    };

    // f2(): `1 / 0` must NOT fold and must NOT be eliminated as a dead store.
    let f_div_zero = MirFunctionBody {
        blocks: vec![block(
            0,
            vec![
                assign(
                    1,
                    Rvalue::BinaryOp {
                        op: BinOp::Div,
                        kind: OperandKind::Int,
                        left: Operand::Constant(Constant::Int(1)),
                        right: Operand::Constant(Constant::Int(0)),
                    },
                ),
                assign(0, Rvalue::Use(Operand::Constant(Constant::Int(0)))),
            ],
            Terminator::Return,
        )],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(None, RuntimeTy::Int),
        ],
        captures: Vec::new(),
    };

    // f3(c: bool): boolean diamond `if c { _2 = false } else { _2 = true }; return _2` -> `!c`.
    let f_diamond = MirFunctionBody {
        blocks: vec![
            block(
                0,
                vec![],
                Terminator::Branch {
                    condition: Operand::copy_local(Local(1)),
                    then_block: BlockId(1),
                    else_block: BlockId(2),
                },
            ),
            block(
                1,
                vec![assign(
                    2,
                    Rvalue::Use(Operand::Constant(Constant::Bool(false))),
                )],
                Terminator::Goto { target: BlockId(3) },
            ),
            block(
                2,
                vec![assign(
                    2,
                    Rvalue::Use(Operand::Constant(Constant::Bool(true))),
                )],
                Terminator::Goto { target: BlockId(3) },
            ),
            block(
                3,
                vec![assign(0, Rvalue::Use(Operand::copy_local(Local(2))))],
                Terminator::Return,
            ),
        ],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Bool),
            local_decl(Some("c"), RuntimeTy::Bool),
            local_decl(None, RuntimeTy::Bool),
        ],
        captures: Vec::new(),
    };

    for (name, arity, body) in [
        ("f_wrap", 0, f_wrap),
        ("f_concat", 1, f_concat),
        ("f_div_zero", 0, f_div_zero),
        ("f_diamond", 1, f_diamond),
    ] {
        module.funcs.push_local(LocalFunc {
            key: FuncKey::Free(WireName::own(vec![], Name::new(name))),
            file: Some(BcuFileId(0)),
            body: mir_func(arity, body),
        });
    }

    let mut program = link_single(&meta, &module);
    optimize(&mut program, OptLevel::Two);
    program.validate().expect("validated");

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
    assert!(b3.blocks[0].statements.iter().any(|s| matches!(
        &s.kind,
        StatementKind::Assign {
            value: Rvalue::UnaryOp {
                op: UnaryOp::Not,
                ..
            },
            ..
        }
    )));
}

#[test]
fn values_dead_store_elimination_and_operand_prefix_materialization() {
    let meta = make_meta("pkg");
    let mut module = empty_module(&meta);

    // Callee 0: opaque (large enough not to inline) -> returns int.
    let mut big_stmts = Vec::new();
    for _ in 0..30 {
        big_stmts.push(assign(
            2,
            Rvalue::BinaryOp {
                op: BinOp::Add,
                kind: OperandKind::Int,
                left: Operand::copy_local(Local(2)),
                right: Operand::copy_local(Local(1)),
            },
        ));
    }
    big_stmts.push(assign(0, Rvalue::Use(Operand::copy_local(Local(2)))));
    let callee_body = MirFunctionBody {
        blocks: vec![block(0, big_stmts, Terminator::Return)],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("x"), RuntimeTy::Int),
            local_decl(Some("acc"), RuntimeTy::Int),
        ],
        captures: Vec::new(),
    };

    // Caller 1:
    //   dead overwritten store `_2 = _1 + 1; _2 = _1 + 2` (only second survives!)
    //   calls callee -> `_3`, then returns `10 + _3` (constant `10` precedes call result `_3`,
    //   so `materialize_operand_prefixes` hoists `10` into bb0 before the call!).
    let caller_body = MirFunctionBody {
        blocks: vec![
            block(
                0,
                vec![
                    assign(
                        2,
                        Rvalue::BinaryOp {
                            op: BinOp::BitXor,
                            kind: OperandKind::Int,
                            left: Operand::copy_local(Local(1)),
                            right: Operand::Constant(Constant::Int(1)),
                        },
                    ),
                    assign(
                        2,
                        Rvalue::BinaryOp {
                            op: BinOp::BitXor,
                            kind: OperandKind::Int,
                            left: Operand::copy_local(Local(1)),
                            right: Operand::Constant(Constant::Int(2)),
                        },
                    ),
                ],
                Terminator::Call {
                    has_trace: false,
                    callee: Operand::Constant(Constant::Function(FuncId::new(0))),
                    args: vec![Operand::copy_local(Local(2))],
                    ntypeargs: 0,
                    destination: Place::Local(Local(3)),
                    target: BlockId(1),
                    unwind: None,
                },
            ),
            block(
                1,
                vec![assign(
                    0,
                    Rvalue::BinaryOp {
                        op: BinOp::Add,
                        kind: OperandKind::Int,
                        left: Operand::Constant(Constant::Int(10)),
                        right: Operand::copy_local(Local(3)),
                    },
                )],
                Terminator::Return,
            ),
        ],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("x"), RuntimeTy::Int),
            local_decl(Some("v"), RuntimeTy::Int),
            local_decl(None, RuntimeTy::Int),
        ],
        captures: Vec::new(),
    };

    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("big"))),
        file: Some(BcuFileId(0)),
        body: mir_func(1, callee_body),
    });
    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("caller"))),
        file: Some(BcuFileId(0)),
        body: mir_func(1, caller_body),
    });

    let mut program = link_single(&meta, &module);
    optimize(&mut program, OptLevel::Two);
    program.validate().expect("validated");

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
    let meta = make_meta("pkg");
    let mut module = empty_module(&meta);

    // f0(a: int, b: int): computes `t1 = a + b; t2 = a + b; t3 = t1 * t2; t4 = a + b; return t3 + t4`.
    // Two reuses of `a + b` exceed HOLDER_IN_SLOT_COST and get replaced by copies of `t1`!
    let f_cse = MirFunctionBody {
        blocks: vec![block(
            0,
            vec![
                assign(
                    3,
                    Rvalue::BinaryOp {
                        op: BinOp::Add,
                        kind: OperandKind::Int,
                        left: Operand::copy_local(Local(1)),
                        right: Operand::copy_local(Local(2)),
                    },
                ),
                assign(
                    4,
                    Rvalue::BinaryOp {
                        op: BinOp::Add,
                        kind: OperandKind::Int,
                        left: Operand::copy_local(Local(1)),
                        right: Operand::copy_local(Local(2)),
                    },
                ),
                assign(
                    5,
                    Rvalue::BinaryOp {
                        op: BinOp::Mul,
                        kind: OperandKind::Int,
                        left: Operand::copy_local(Local(3)),
                        right: Operand::copy_local(Local(4)),
                    },
                ),
                assign(
                    6,
                    Rvalue::BinaryOp {
                        op: BinOp::Add,
                        kind: OperandKind::Int,
                        left: Operand::copy_local(Local(1)),
                        right: Operand::copy_local(Local(2)),
                    },
                ),
                assign(
                    0,
                    Rvalue::BinaryOp {
                        op: BinOp::Add,
                        kind: OperandKind::Int,
                        left: Operand::copy_local(Local(5)),
                        right: Operand::copy_local(Local(6)),
                    },
                ),
            ],
            Terminator::Return,
        )],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("a"), RuntimeTy::Int),
            local_decl(Some("b"), RuntimeTy::Int),
            local_decl(None, RuntimeTy::Int),
            local_decl(None, RuntimeTy::Int),
            local_decl(None, RuntimeTy::Int),
            local_decl(None, RuntimeTy::Int),
        ],
        captures: Vec::new(),
    };

    // f1(c: bool): `_2 = !c; branch _2 -> [bb1, bb2]`, bb1: `_0 = 10; goto bb3`,
    // bb2: `_0 = 20; goto bb3`, bb3: `return`.
    // Negated branch folds (`branch c -> [bb2, bb1]`, `!` gone) AND both gotos
    // to `bb3` thread directly into `Terminator::Return`!
    let f_branch_ret = MirFunctionBody {
        blocks: vec![
            block(
                0,
                vec![assign(
                    2,
                    Rvalue::UnaryOp {
                        op: UnaryOp::Not,
                        operand: Operand::copy_local(Local(1)),
                    },
                )],
                Terminator::Branch {
                    condition: Operand::copy_local(Local(2)),
                    then_block: BlockId(1),
                    else_block: BlockId(2),
                },
            ),
            block(
                1,
                vec![assign(0, Rvalue::Use(Operand::Constant(Constant::Int(10))))],
                Terminator::Goto { target: BlockId(3) },
            ),
            block(
                2,
                vec![assign(0, Rvalue::Use(Operand::Constant(Constant::Int(20))))],
                Terminator::Goto { target: BlockId(3) },
            ),
            block(3, vec![], Terminator::Return),
        ],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("c"), RuntimeTy::Bool),
            local_decl(None, RuntimeTy::Bool),
        ],
        captures: Vec::new(),
    };

    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("f_cse"))),
        file: Some(BcuFileId(0)),
        body: mir_func(2, f_cse),
    });
    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("f_branch_ret"))),
        file: Some(BcuFileId(0)),
        body: mir_func(1, f_branch_ret),
    });

    let mut program = link_single(&meta, &module);
    optimize(&mut program, OptLevel::Two);
    program.validate().expect("validated");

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
    assert!(!b_br.blocks.iter().any(|b| b.statements.iter().any(|s| {
        matches!(
            s.kind,
            StatementKind::Assign {
                value: Rvalue::UnaryOp {
                    op: UnaryOp::Not,
                    ..
                },
                ..
            }
        )
    })));
    assert_eq!(b_br.blocks.len(), 3, "bare return block must be eliminated");
    let return_count = b_br
        .blocks
        .iter()
        .filter(|b| matches!(b.terminator, Some(Terminator::Return)))
        .count();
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
    assert!(matches!(
        &b_br.blocks[then_block.0].statements[0].kind,
        StatementKind::Assign {
            value: Rvalue::Use(Operand::Constant(Constant::Int(20))),
            ..
        }
    ));
    assert!(matches!(
        &b_br.blocks[else_block.0].statements[0].kind,
        StatementKind::Assign {
            value: Rvalue::Use(Operand::Constant(Constant::Int(10))),
            ..
        }
    ));
}

// ============================================================================
// 3. `loops`: invariant hoisting (allowed vs refused) + loop rotation
// ============================================================================

#[test]
fn loops_hoist_thread_local_refuse_escaping_and_rotate() {
    let meta = make_meta("pkg");
    let mut module = empty_module(&meta);

    // f0(): thread-local array `xs = [1, 2, 3]`; `i = 0; while i < len(xs) { i = i + 1 }; return i`.
    // `len(xs)` MUST be hoisted out of the loop AND the loop MUST rotate (2 Branch terminators)!
    let f_hoist_ok = MirFunctionBody {
        blocks: vec![
            block(
                0,
                vec![
                    assign(
                        1,
                        Rvalue::Array(
                            TyTemplate::Int,
                            vec![
                                Operand::Constant(Constant::Int(1)),
                                Operand::Constant(Constant::Int(2)),
                                Operand::Constant(Constant::Int(3)),
                            ],
                        ),
                    ),
                    assign(2, Rvalue::Use(Operand::Constant(Constant::Int(0)))),
                ],
                Terminator::Goto { target: BlockId(1) },
            ),
            block(
                1,
                vec![
                    assign(3, Rvalue::Len(Place::Local(Local(1)))),
                    assign(
                        4,
                        Rvalue::BinaryOp {
                            op: BinOp::Lt,
                            kind: OperandKind::Int,
                            left: Operand::copy_local(Local(2)),
                            right: Operand::copy_local(Local(3)),
                        },
                    ),
                ],
                Terminator::Branch {
                    condition: Operand::copy_local(Local(4)),
                    then_block: BlockId(2),
                    else_block: BlockId(3),
                },
            ),
            block(
                2,
                vec![assign(
                    2,
                    Rvalue::BinaryOp {
                        op: BinOp::Add,
                        kind: OperandKind::Int,
                        left: Operand::copy_local(Local(2)),
                        right: Operand::Constant(Constant::Int(1)),
                    },
                )],
                Terminator::Goto { target: BlockId(1) },
            ),
            block(
                3,
                vec![assign(0, Rvalue::Use(Operand::copy_local(Local(2))))],
                Terminator::Return,
            ),
        ],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("xs"), RuntimeTy::List(Box::new(RuntimeTy::Int))),
            local_decl(Some("i"), RuntimeTy::Int),
            local_decl(None, RuntimeTy::Int),
            local_decl(None, RuntimeTy::Bool),
        ],
        captures: Vec::new(),
    };

    // f1(xs: int[]): parameter `xs` is NOT thread-local, so `len(xs)` MUST NOT be hoisted!
    // Loop still rotates (so `Rvalue::Len` appears in BOTH the entry test and the rotated bottom test!).
    let f_hoist_refused = MirFunctionBody {
        blocks: vec![
            block(
                0,
                vec![assign(2, Rvalue::Use(Operand::Constant(Constant::Int(0))))],
                Terminator::Goto { target: BlockId(1) },
            ),
            block(
                1,
                vec![
                    assign(3, Rvalue::Len(Place::Local(Local(1)))),
                    assign(
                        4,
                        Rvalue::BinaryOp {
                            op: BinOp::Lt,
                            kind: OperandKind::Int,
                            left: Operand::copy_local(Local(2)),
                            right: Operand::copy_local(Local(3)),
                        },
                    ),
                ],
                Terminator::Branch {
                    condition: Operand::copy_local(Local(4)),
                    then_block: BlockId(2),
                    else_block: BlockId(3),
                },
            ),
            block(
                2,
                vec![assign(
                    2,
                    Rvalue::BinaryOp {
                        op: BinOp::Add,
                        kind: OperandKind::Int,
                        left: Operand::copy_local(Local(2)),
                        right: Operand::Constant(Constant::Int(1)),
                    },
                )],
                Terminator::Goto { target: BlockId(1) },
            ),
            block(
                3,
                vec![assign(0, Rvalue::Use(Operand::copy_local(Local(2))))],
                Terminator::Return,
            ),
        ],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("xs"), RuntimeTy::List(Box::new(RuntimeTy::Int))),
            local_decl(Some("i"), RuntimeTy::Int),
            local_decl(None, RuntimeTy::Int),
            local_decl(None, RuntimeTy::Bool),
        ],
        captures: Vec::new(),
    };

    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("hoist_ok"))),
        file: Some(BcuFileId(0)),
        body: mir_func(0, f_hoist_ok),
    });
    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("hoist_refused"))),
        file: Some(BcuFileId(0)),
        body: mir_func(1, f_hoist_refused),
    });

    let mut program = link_single(&meta, &module);
    optimize(&mut program, OptLevel::Two);
    program.validate().expect("validated");

    // In `hoist_ok`: `Len` was hoisted to the preheader before rotation, so it appears ONCE,
    // while the rotated loop has 2 `Branch` terminators!
    let b_ok = func_body(&program, 0);
    let len_ok = b_ok
        .blocks
        .iter()
        .flat_map(|b| &b.statements)
        .filter(|s| {
            matches!(
                s.kind,
                StatementKind::Assign {
                    value: Rvalue::Len(_),
                    ..
                }
            )
        })
        .count();
    let branch_ok = b_ok
        .blocks
        .iter()
        .filter(|b| matches!(b.terminator, Some(Terminator::Branch { .. })))
        .count();
    assert_eq!(
        len_ok, 1,
        "thread-local Len must be hoisted once before rotation"
    );
    assert_eq!(
        branch_ok, 2,
        "loop must be rotated into header + bottom branch"
    );

    // In `hoist_refused`: `xs` is a parameter (escaping/shared), so `Len` stayed in the header
    // and got duplicated by rotation (appears TWICE!).
    let b_refused = func_body(&program, 1);
    let len_refused = b_refused
        .blocks
        .iter()
        .flat_map(|b| &b.statements)
        .filter(|s| {
            matches!(
                s.kind,
                StatementKind::Assign {
                    value: Rvalue::Len(_),
                    ..
                }
            )
        })
        .count();
    let branch_refused = b_refused
        .blocks
        .iter()
        .filter(|b| matches!(b.terminator, Some(Terminator::Branch { .. })))
        .count();
    assert_eq!(
        len_refused, 2,
        "parameter array Len must NOT be hoisted (stays in header & rotated bottom)"
    );
    assert_eq!(branch_refused, 2);
}

// ============================================================================
// 4. `scalar_replace`: nested, generic, escaping, and cleanup finalizer guards
// ============================================================================

#[test]
fn scalar_replace_nested_generic_escaping_and_cleanup_guards() {
    let meta = make_meta("pkg");
    let mut module = empty_module(&meta);

    // TypeDef 0: `Inner { v: int }`
    let inner_id = module.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("Inner"),
        decl: make_class_decl(vec![("v", RuntimeTy::Int, TyTemplate::Int)], 0, None),
    });
    // TypeDef 1: `Outer { inner: Inner, bonus: int }`
    let outer_id = module.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("Outer"),
        decl: make_class_decl(
            vec![
                (
                    "inner",
                    RuntimeTy::Class(inner_id, Box::new([])),
                    TyTemplate::Class(inner_id, Box::new([])),
                ),
                ("bonus", RuntimeTy::Int, TyTemplate::Int),
            ],
            0,
            None,
        ),
    });
    // TypeDef 2: `Box<T> { value: T }`
    let box_id = module.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("Box"),
        decl: make_class_decl(
            vec![("value", RuntimeTy::Unknown, TyTemplate::TypeArgRef(0))],
            1,
            None,
        ),
    });
    // TypeDef 3: `Finalized { v: int }` with `cleanup = Some(FuncId(0))`
    let finalized_id = module.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("Finalized"),
        decl: make_class_decl(
            vec![("v", RuntimeTy::Int, TyTemplate::Int)],
            0,
            Some(FuncId::new(0)),
        ),
    });

    // Func 0: cleanup method for Finalized
    module.funcs.push_local(LocalFunc {
        key: FuncKey::Method {
            class: finalized_id,
            name: Name::new("cleanup"),
        },
        file: Some(BcuFileId(0)),
        body: mir_func(
            1,
            MirFunctionBody {
                blocks: vec![block(0, vec![], Terminator::Return)],
                entry: BlockId(0),
                locals: vec![
                    local_decl(None, RuntimeTy::Null),
                    local_decl(Some("self"), RuntimeTy::Class(finalized_id, Box::new([]))),
                ],
                captures: Vec::new(),
            },
        ),
    });

    // Func 1: nested non-escaping `Outer { inner: Inner { v: x }, bonus: 5 }` -> returns `o.inner.v + o.bonus`.
    let f_nested = MirFunctionBody {
        blocks: vec![block(
            0,
            vec![
                assign(
                    2,
                    Rvalue::Aggregate {
                        kind: AggregateKind::Class {
                            class: inner_id,
                            type_arg_templates: vec![],
                            finalizable: false,
                        },
                        fields: vec![Operand::copy_local(Local(1))],
                    },
                ),
                assign(
                    3,
                    Rvalue::Aggregate {
                        kind: AggregateKind::Class {
                            class: outer_id,
                            type_arg_templates: vec![],
                            finalizable: false,
                        },
                        fields: vec![
                            Operand::copy_local(Local(2)),
                            Operand::Constant(Constant::Int(5)),
                        ],
                    },
                ),
                assign(
                    4,
                    Rvalue::Use(Operand::Copy(Place::Field {
                        base: Box::new(Place::Field {
                            base: Box::new(Place::Local(Local(3))),
                            field: 0,
                        }),
                        field: 0,
                    })),
                ),
                assign(
                    5,
                    Rvalue::Use(Operand::Copy(Place::Field {
                        base: Box::new(Place::Local(Local(3))),
                        field: 1,
                    })),
                ),
                assign(
                    0,
                    Rvalue::BinaryOp {
                        op: BinOp::Add,
                        kind: OperandKind::Int,
                        left: Operand::copy_local(Local(4)),
                        right: Operand::copy_local(Local(5)),
                    },
                ),
            ],
            Terminator::Return,
        )],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("x"), RuntimeTy::Int),
            local_decl(Some("i"), RuntimeTy::Class(inner_id, Box::new([]))),
            local_decl(Some("o"), RuntimeTy::Class(outer_id, Box::new([]))),
            local_decl(None, RuntimeTy::Int),
            local_decl(None, RuntimeTy::Int),
        ],
        captures: Vec::new(),
    };

    // Func 2: generic `Box<int>` constructed, mutated (`b.value = y`), then read -> scalar replaced!
    let f_generic = MirFunctionBody {
        blocks: vec![block(
            0,
            vec![
                assign(
                    3,
                    Rvalue::Aggregate {
                        kind: AggregateKind::Class {
                            class: box_id,
                            type_arg_templates: vec![TyTemplate::Int],
                            finalizable: false,
                        },
                        fields: vec![Operand::copy_local(Local(1))],
                    },
                ),
                stmt(StatementKind::Assign {
                    destination: Place::Field {
                        base: Box::new(Place::Local(Local(3))),
                        field: 0,
                    },
                    value: Rvalue::Use(Operand::copy_local(Local(2))),
                }),
                assign(
                    0,
                    Rvalue::Use(Operand::Copy(Place::Field {
                        base: Box::new(Place::Local(Local(3))),
                        field: 0,
                    })),
                ),
            ],
            Terminator::Return,
        )],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("x"), RuntimeTy::Int),
            local_decl(Some("y"), RuntimeTy::Int),
            local_decl(
                Some("b"),
                RuntimeTy::Class(box_id, Box::new([RuntimeTy::Int])),
            ),
        ],
        captures: Vec::new(),
    };

    // Func 3: escaping `Inner` returned directly -> MUST stay allocated!
    let f_escaping = MirFunctionBody {
        blocks: vec![block(
            0,
            vec![
                assign(
                    2,
                    Rvalue::Aggregate {
                        kind: AggregateKind::Class {
                            class: inner_id,
                            type_arg_templates: vec![],
                            finalizable: false,
                        },
                        fields: vec![Operand::copy_local(Local(1))],
                    },
                ),
                assign(0, Rvalue::Use(Operand::copy_local(Local(2)))),
            ],
            Terminator::Return,
        )],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Class(inner_id, Box::new([]))),
            local_decl(Some("x"), RuntimeTy::Int),
            local_decl(Some("i"), RuntimeTy::Class(inner_id, Box::new([]))),
        ],
        captures: Vec::new(),
    };

    // Func 4: `Finalized` with `cleanup` -> MUST stay allocated even though it does not escape!
    let f_finalized = MirFunctionBody {
        blocks: vec![block(
            0,
            vec![
                assign(
                    2,
                    Rvalue::Aggregate {
                        kind: AggregateKind::Class {
                            class: finalized_id,
                            type_arg_templates: vec![],
                            finalizable: true,
                        },
                        fields: vec![Operand::copy_local(Local(1))],
                    },
                ),
                assign(
                    0,
                    Rvalue::Use(Operand::Copy(Place::Field {
                        base: Box::new(Place::Local(Local(2))),
                        field: 0,
                    })),
                ),
            ],
            Terminator::Return,
        )],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("x"), RuntimeTy::Int),
            local_decl(Some("f"), RuntimeTy::Class(finalized_id, Box::new([]))),
        ],
        captures: Vec::new(),
    };

    for (name, arity, body) in [
        ("f_nested", 1, f_nested),
        ("f_generic", 2, f_generic),
        ("f_escaping", 1, f_escaping),
        ("f_finalized", 1, f_finalized),
    ] {
        module.funcs.push_local(LocalFunc {
            key: FuncKey::Free(WireName::own(vec![], Name::new(name))),
            file: Some(BcuFileId(0)),
            body: mir_func(arity, body),
        });
    }

    let has_class_agg = |body: &MirFunctionBody, target: TypeDefId| {
        body.blocks.iter().flat_map(|b| &b.statements).any(|s| {
            matches!(
                s.kind,
                StatementKind::Assign {
                    value: Rvalue::Aggregate {
                        kind: AggregateKind::Class { class, .. },
                        ..
                    },
                    ..
                } if class == target
            )
        })
    };

    let mut prog1 = link_single(&meta, &module);
    optimize(&mut prog1, OptLevel::Two);
    prog1.validate().expect("validated");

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
        b_generic
            .blocks
            .iter()
            .flat_map(|b| &b.statements)
            .any(|s| {
                matches!(
                    s.kind,
                    StatementKind::Assign {
                        destination: Place::Local(Local(0)),
                        ..
                    }
                )
            }),
        "scalar-replaced generic function must preserve return assignment to _0"
    );

    // 3. Escaping Inner kept!
    let b_escaping = func_body(&prog1, 3);
    assert!(
        has_class_agg(b_escaping, inner_id),
        "escaping Inner must NOT be scalar-replaced"
    );

    // 4. Finalized class with `cleanup` kept!
    let b_finalized = func_body(&prog1, 4);
    assert!(
        has_class_agg(b_finalized, finalized_id),
        "class with cleanup finalizer must NOT be scalar-replaced"
    );

    // 5. Determinism check: running O2 a second time produces a bit-for-bit identical program.
    let mut prog2 = link_single(&meta, &module);
    optimize(&mut prog2, OptLevel::Two);
    assert_eq!(
        prog1, prog2,
        "parallel O2 optimization must be 100% deterministic"
    );
}

#[test]
fn loops_refuses_hoist_when_clobbered_or_trapping_after_barrier() {
    let meta = make_meta("pkg");
    let mut module = empty_module(&meta);

    // TypeDef 0: `Counter { limit: int }`
    let counter_id = module.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("Counter"),
        decl: make_class_decl(vec![("limit", RuntimeTy::Int, TyTemplate::Int)], 0, None),
    });

    // f0(n: int, d: int):
    //   header: `_3 = i < n; _4 = 100 / d; _5 = _3; branch`
    //   Wait: `i < n` isn't a barrier, so put a trapping `1 / n` BEFORE `100 / d` in the header!
    //   Because `1 / n` stays behind (depends on loop-variant `i` if `1 / i`), `100 / d` CANNOT
    //   be hoisted past the trapping `1 / i` barrier!
    let f_trap_barrier = MirFunctionBody {
        blocks: vec![
            block(
                0,
                vec![assign(3, Rvalue::Use(Operand::Constant(Constant::Int(1))))],
                Terminator::Goto { target: BlockId(1) },
            ),
            block(
                1,
                vec![
                    // Loop-variant trapping statement -> sets barrier = true.
                    assign(
                        4,
                        Rvalue::BinaryOp {
                            op: BinOp::Div,
                            kind: OperandKind::Int,
                            left: Operand::Constant(Constant::Int(10)),
                            right: Operand::copy_local(Local(3)),
                        },
                    ),
                    // Loop-invariant BUT trapping statement after barrier -> MUST NOT hoist!
                    assign(
                        5,
                        Rvalue::BinaryOp {
                            op: BinOp::Div,
                            kind: OperandKind::Int,
                            left: Operand::Constant(Constant::Int(100)),
                            right: Operand::copy_local(Local(2)),
                        },
                    ),
                    assign(
                        6,
                        Rvalue::BinaryOp {
                            op: BinOp::Lt,
                            kind: OperandKind::Int,
                            left: Operand::copy_local(Local(3)),
                            right: Operand::copy_local(Local(1)),
                        },
                    ),
                ],
                Terminator::Branch {
                    condition: Operand::copy_local(Local(6)),
                    then_block: BlockId(2),
                    else_block: BlockId(3),
                },
            ),
            block(
                2,
                vec![
                    assign(
                        3,
                        Rvalue::BinaryOp {
                            op: BinOp::Add,
                            kind: OperandKind::Int,
                            left: Operand::copy_local(Local(3)),
                            right: Operand::Constant(Constant::Int(1)),
                        },
                    ),
                    assign(
                        7,
                        Rvalue::BinaryOp {
                            op: BinOp::Add,
                            kind: OperandKind::Int,
                            left: Operand::copy_local(Local(4)),
                            right: Operand::copy_local(Local(5)),
                        },
                    ),
                ],
                Terminator::Goto { target: BlockId(1) },
            ),
            block(
                3,
                vec![assign(0, Rvalue::Use(Operand::copy_local(Local(7))))],
                Terminator::Return,
            ),
        ],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("n"), RuntimeTy::Int),
            local_decl(Some("d"), RuntimeTy::Int),
            local_decl(Some("i"), RuntimeTy::Int),
            local_decl(None, RuntimeTy::Int),
            local_decl(None, RuntimeTy::Int),
            local_decl(None, RuntimeTy::Bool),
            local_decl(Some("sum"), RuntimeTy::Int),
        ],
        captures: Vec::new(),
    };

    // f1(): generic `BadBox<T>` with unresolved `TypeArgRef(0)` and `Unknown` local type
    // -> scalar_replace MUST refuse cleanly (no panic, Aggregate preserved).
    let bad_box_id = module.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("BadBox"),
        decl: make_class_decl(
            vec![("val", RuntimeTy::Unknown, TyTemplate::TypeArgRef(0))],
            1,
            None,
        ),
    });
    let f_unresolved_generic = MirFunctionBody {
        blocks: vec![block(
            0,
            vec![
                assign(
                    2,
                    Rvalue::Aggregate {
                        kind: AggregateKind::Class {
                            class: bad_box_id,
                            // Unresolved TypeArgRef(0) with non-Class local type -> must refuse!
                            type_arg_templates: vec![TyTemplate::TypeArgRef(0)],
                            finalizable: false,
                        },
                        fields: vec![Operand::copy_local(Local(1))],
                    },
                ),
                stmt(StatementKind::Assign {
                    destination: Place::Field {
                        base: Box::new(Place::Local(Local(2))),
                        field: 0,
                    },
                    value: Rvalue::Use(Operand::Constant(Constant::Int(9))),
                }),
                assign(
                    0,
                    Rvalue::Use(Operand::Copy(Place::Field {
                        base: Box::new(Place::Local(Local(2))),
                        field: 0,
                    })),
                ),
            ],
            Terminator::Return,
        )],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("x"), RuntimeTy::Unknown),
            local_decl(Some("b"), RuntimeTy::Unknown),
        ],
        captures: Vec::new(),
    };
    let _ = counter_id;

    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("f_trap_barrier"))),
        file: Some(BcuFileId(0)),
        body: mir_func(2, f_trap_barrier),
    });
    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("f_unresolved_generic"))),
        file: Some(BcuFileId(0)),
        body: mir_func(1, f_unresolved_generic),
    });

    let mut program = link_single(&meta, &module);
    optimize(&mut program, OptLevel::Two);
    program.validate().expect("validated");

    // In `f_trap_barrier`, `100 / d` stayed in the header (duplicated by rotation, NOT hoisted).
    let b_trap = func_body(&program, 0);
    let div_100_count = b_trap
        .blocks
        .iter()
        .flat_map(|b| &b.statements)
        .filter(|s| {
            matches!(
                &s.kind,
                StatementKind::Assign {
                    value: Rvalue::BinaryOp {
                        op: BinOp::Div,
                        left: Operand::Constant(Constant::Int(100)),
                        ..
                    },
                    ..
                }
            )
        })
        .count();
    assert_eq!(
        div_100_count, 2,
        "trapping invariant `100 / d` after a trapping barrier must NOT be hoisted"
    );

    // In `f_unresolved_generic`, the Aggregate must survive untouched.
    let b_unres = func_body(&program, 1);
    assert!(
        b_unres.blocks.iter().flat_map(|b| &b.statements).any(|s| {
            matches!(
                s.kind,
                StatementKind::Assign {
                    value: Rvalue::Aggregate {
                        kind: AggregateKind::Class { class, .. },
                        ..
                    },
                    ..
                } if class == bad_box_id
            )
        }),
        "unresolved generic field template must cleanly refuse scalar replacement"
    );
}

// ============================================================================
// 5. Regression tests for P0/P1/P2 adversarial review findings
// ============================================================================

#[test]
fn p0_unnamed_return_and_params_preserved_in_copy_prop_and_branch_fold() {
    let meta = make_meta("pkg");
    let mut module = empty_module(&meta);

    // f0(_1: int) -> int: unnamed `_0 = copy _1; return`
    // Must NOT delete `_0 = copy _1`!
    let f_copy_ret = MirFunctionBody {
        blocks: vec![block(
            0,
            vec![assign(0, Rvalue::Use(Operand::copy_local(Local(1))))],
            Terminator::Return,
        )],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(None, RuntimeTy::Int),
        ],
        captures: Vec::new(),
    };

    // f1(_1: int) -> int: unnamed `_0 = copy _1; _1 = 42; return`
    // `propagate_block_param_copies` must NOT treat `_0` as an alias of `_1`!
    let f_block_param_copy = MirFunctionBody {
        blocks: vec![block(
            0,
            vec![
                assign(0, Rvalue::Use(Operand::copy_local(Local(1)))),
                assign(1, Rvalue::Use(Operand::Constant(Constant::Int(42)))),
            ],
            Terminator::Return,
        )],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(None, RuntimeTy::Int),
        ],
        captures: Vec::new(),
    };

    // f2(_1: bool) -> bool: unnamed `_0 = !_1; branch _0 -> [bb1, bb2]`, both return `_0`!
    // `fold_negated_branches` must NOT delete `_0 = !_1`!
    let f_neg_branch_ret = MirFunctionBody {
        blocks: vec![
            block(
                0,
                vec![assign(
                    0,
                    Rvalue::UnaryOp {
                        op: UnaryOp::Not,
                        operand: Operand::copy_local(Local(1)),
                    },
                )],
                Terminator::Branch {
                    condition: Operand::copy_local(Local(0)),
                    then_block: BlockId(1),
                    else_block: BlockId(2),
                },
            ),
            block(1, vec![], Terminator::Return),
            block(2, vec![], Terminator::Return),
        ],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Bool),
            local_decl(None, RuntimeTy::Bool),
        ],
        captures: Vec::new(),
    };

    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("f_copy_ret"))),
        file: Some(BcuFileId(0)),
        body: mir_func(1, f_copy_ret),
    });
    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("f_block_param_copy"))),
        file: Some(BcuFileId(0)),
        body: mir_func(1, f_block_param_copy),
    });
    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("f_neg_branch_ret"))),
        file: Some(BcuFileId(0)),
        body: mir_func(1, f_neg_branch_ret),
    });

    let mut program = link_single(&meta, &module);
    optimize(&mut program, OptLevel::Two);
    program.validate().expect("validated");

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
    let meta = make_meta("pkg");
    let mut module = empty_module(&meta);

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
    let f_narrow = MirFunctionBody {
        blocks: vec![
            block(
                0,
                vec![assign(2, Rvalue::Use(Operand::Constant(Constant::Int(42))))],
                Terminator::Branch {
                    condition: Operand::copy_local(Local(1)),
                    then_block: BlockId(1),
                    else_block: BlockId(2),
                },
            ),
            block(
                1,
                vec![
                    assign(3, Rvalue::Narrow(Operand::Move(Place::Local(Local(2))))),
                    assign(4, Rvalue::Narrow(Operand::Constant(Constant::Int(42)))),
                    assign(5, Rvalue::Narrow(Operand::Constant(Constant::Int(42)))),
                    assign(6, Rvalue::Narrow(Operand::Constant(Constant::Int(42)))),
                    assign(
                        0,
                        Rvalue::Array(
                            TyTemplate::Unknown,
                            vec![
                                Operand::copy_local(Local(3)),
                                Operand::copy_local(Local(4)),
                                Operand::copy_local(Local(5)),
                                Operand::copy_local(Local(6)),
                            ],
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
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Unknown),
            local_decl(Some("cond"), RuntimeTy::Bool),
            local_decl(Some("x"), RuntimeTy::Int),
            local_decl(Some("s_move"), RuntimeTy::String),
            local_decl(Some("s_const"), RuntimeTy::String),
            local_decl(Some("lit99"), lit_99),
            local_decl(Some("u_ok"), union_int_str),
        ],
        captures: Vec::new(),
    };

    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("f_narrow"))),
        file: Some(BcuFileId(0)),
        body: mir_func(1, f_narrow),
    });

    let mut program = link_single(&meta, &module);
    optimize(&mut program, OptLevel::Two);
    program.validate().expect("validated");

    let b = func_body(&program, 0);
    let find_assign = |name: &str| -> Rvalue {
        let idx = b
            .locals
            .iter()
            .position(|l| l.name.as_ref().is_some_and(|n| n.as_str() == name))
            .unwrap_or_else(|| panic!("missing local {name}"));
        for blk in &b.blocks {
            for s in &blk.statements {
                if let StatementKind::Assign {
                    destination: Place::Local(l),
                    value,
                } = &s.kind
                    && l.0 == idx
                {
                    return value.clone();
                }
            }
        }
        panic!("missing assign to {name}");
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
    let meta = make_meta("pkg");
    let mut module = empty_module(&meta);

    // Loop header has:
    //   _3 = 10 / i               (loop-variant trapping barrier)
    //   _4 = Len(mat[0])          (Place::Index inside Rvalue::Len -> CAN TRAP!)
    //   _5 = xs[0] + 1            (Place::Index inside Rvalue::BinaryOp -> CAN TRAP!)
    // Neither `_4` nor `_5` may be hoisted past the trapping barrier `_3`!
    let f_index_trap = MirFunctionBody {
        blocks: vec![
            block(
                0,
                vec![
                    assign(
                        2,
                        Rvalue::Array(TyTemplate::Int, vec![Operand::Constant(Constant::Int(7))]),
                    ),
                    assign(
                        3,
                        Rvalue::Array(
                            TyTemplate::List(Box::new(TyTemplate::Int)),
                            vec![Operand::copy_local(Local(2))],
                        ),
                    ),
                    assign(4, Rvalue::Use(Operand::Constant(Constant::Int(1)))),
                    assign(5, Rvalue::Use(Operand::Constant(Constant::Int(0)))),
                    assign(9, Rvalue::Use(Operand::Constant(Constant::Int(0)))),
                ],
                Terminator::Goto { target: BlockId(1) },
            ),
            block(
                1,
                vec![
                    // Trapping barrier (loop-variant divisor `i`).
                    assign(
                        6,
                        Rvalue::BinaryOp {
                            op: BinOp::Div,
                            kind: OperandKind::Int,
                            left: Operand::Constant(Constant::Int(10)),
                            right: Operand::copy_local(Local(4)),
                        },
                    ),
                    // Loop-invariant `Len(mat[idx0])` — traps if out of bounds!
                    assign(
                        7,
                        Rvalue::Len(Place::Index {
                            base: Box::new(Place::Local(Local(3))),
                            index: Local(5),
                            kind: baml_bcu::mir::IndexKind::Array,
                        }),
                    ),
                    // Loop-invariant `xs[idx0] + 1` — traps if out of bounds!
                    assign(
                        8,
                        Rvalue::BinaryOp {
                            op: BinOp::Add,
                            kind: OperandKind::Int,
                            left: Operand::Copy(Place::Index {
                                base: Box::new(Place::Local(Local(2))),
                                index: Local(5),
                                kind: baml_bcu::mir::IndexKind::Array,
                            }),
                            right: Operand::Constant(Constant::Int(1)),
                        },
                    ),
                    assign(
                        10,
                        Rvalue::BinaryOp {
                            op: BinOp::Lt,
                            kind: OperandKind::Int,
                            left: Operand::copy_local(Local(4)),
                            right: Operand::copy_local(Local(1)),
                        },
                    ),
                ],
                Terminator::Branch {
                    condition: Operand::copy_local(Local(10)),
                    then_block: BlockId(2),
                    else_block: BlockId(3),
                },
            ),
            block(
                2,
                vec![
                    assign(
                        4,
                        Rvalue::BinaryOp {
                            op: BinOp::Add,
                            kind: OperandKind::Int,
                            left: Operand::copy_local(Local(4)),
                            right: Operand::Constant(Constant::Int(1)),
                        },
                    ),
                    assign(
                        11,
                        Rvalue::BinaryOp {
                            op: BinOp::Add,
                            kind: OperandKind::Int,
                            left: Operand::copy_local(Local(7)),
                            right: Operand::copy_local(Local(8)),
                        },
                    ),
                    assign(
                        9,
                        Rvalue::BinaryOp {
                            op: BinOp::Add,
                            kind: OperandKind::Int,
                            left: Operand::copy_local(Local(11)),
                            right: Operand::copy_local(Local(6)),
                        },
                    ),
                ],
                Terminator::Goto { target: BlockId(1) },
            ),
            block(
                3,
                vec![assign(0, Rvalue::Use(Operand::copy_local(Local(9))))],
                Terminator::Return,
            ),
        ],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("n"), RuntimeTy::Int),
            local_decl(Some("xs"), RuntimeTy::List(Box::new(RuntimeTy::Int))),
            local_decl(
                Some("mat"),
                RuntimeTy::List(Box::new(RuntimeTy::List(Box::new(RuntimeTy::Int)))),
            ),
            local_decl(Some("i"), RuntimeTy::Int),
            local_decl(Some("idx0"), RuntimeTy::Int),
            local_decl(None, RuntimeTy::Int),
            local_decl(None, RuntimeTy::Int),
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("acc"), RuntimeTy::Int),
            local_decl(None, RuntimeTy::Bool),
            local_decl(None, RuntimeTy::Int),
        ],
        captures: Vec::new(),
    };

    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("f_index_trap"))),
        file: Some(BcuFileId(0)),
        body: mir_func(1, f_index_trap),
    });

    let mut program = link_single(&meta, &module);
    optimize(&mut program, OptLevel::Two);
    program.validate().expect("validated");

    let b = func_body(&program, 0);
    // Both `Len(mat[idx0])` and `xs[idx0] + 1` must NOT be hoisted past the barrier;
    // loop rotation duplicates the header, so each appears TWICE!
    let len_index_count = b
        .blocks
        .iter()
        .flat_map(|blk| &blk.statements)
        .filter(|s| {
            matches!(
                s.kind,
                StatementKind::Assign {
                    value: Rvalue::Len(Place::Index { .. }),
                    ..
                }
            )
        })
        .count();
    let add_index_count = b
        .blocks
        .iter()
        .flat_map(|blk| &blk.statements)
        .filter(|s| {
            matches!(
                s.kind,
                StatementKind::Assign {
                    value: Rvalue::BinaryOp {
                        left: Operand::Copy(Place::Index { .. }),
                        ..
                    },
                    ..
                }
            )
        })
        .count();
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
    let meta = make_meta("pkg");
    let mut module = empty_module(&meta);

    let point_id = module.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("Point"),
        decl: make_class_decl(
            vec![
                ("x", RuntimeTy::Int, TyTemplate::Int),
                ("y", RuntimeTy::Int, TyTemplate::Int),
            ],
            0,
            None,
        ),
    });
    let image_id = module.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("Img"),
        decl: LocalTypeDecl::Class(LocalClassDecl {
            fields: vec![LocalClassField {
                name: Name::new("url"),
                ty: RuntimeTy::String,
                template: TyTemplate::String,
                description: None,
                alias: None,
                docstring: None,
                skip: false,
                stream_done: false,
                must_exist: false,
                json_rename: None,
                json_flatten: false,
                json_fallback: false,
                json_omit_null: false,
                redact: false,
            }],
            description: None,
            alias: None,
            docstring: None,
            stream_done: false,
            redact: false,
            is_panic: false,
            declared_crossing: ClassCrossing::Fields,
            media: Some(MediaKind::Image),
            rust_type__vm_only: None,
            rust: None,
            generic_param_count: 0,
            methods: Vec::new(),
            cleanup: None,
        }),
    });

    // f0(a: int, b: int) -> int:
    //   p = Point { x: a, y: b }
    //   p = Point { x: p.y, y: p.x }   // self-referential reconstruction!
    //   return p.x - p.y               // must be `b - a`, not `b - b`!
    let f_swap = MirFunctionBody {
        blocks: vec![block(
            0,
            vec![
                assign(
                    3,
                    Rvalue::Aggregate {
                        kind: AggregateKind::Class {
                            class: point_id,
                            type_arg_templates: vec![],
                            finalizable: false,
                        },
                        fields: vec![Operand::copy_local(Local(1)), Operand::copy_local(Local(2))],
                    },
                ),
                assign(
                    3,
                    Rvalue::Aggregate {
                        kind: AggregateKind::Class {
                            class: point_id,
                            type_arg_templates: vec![],
                            finalizable: false,
                        },
                        fields: vec![
                            Operand::Copy(Place::Field {
                                base: Box::new(Place::Local(Local(3))),
                                field: 1,
                            }),
                            Operand::Copy(Place::Field {
                                base: Box::new(Place::Local(Local(3))),
                                field: 0,
                            }),
                        ],
                    },
                ),
                assign(
                    4,
                    Rvalue::Use(Operand::Copy(Place::Field {
                        base: Box::new(Place::Local(Local(3))),
                        field: 0,
                    })),
                ),
                assign(
                    5,
                    Rvalue::Use(Operand::Copy(Place::Field {
                        base: Box::new(Place::Local(Local(3))),
                        field: 1,
                    })),
                ),
                assign(
                    0,
                    Rvalue::BinaryOp {
                        op: BinOp::Sub,
                        kind: OperandKind::Int,
                        left: Operand::copy_local(Local(4)),
                        right: Operand::copy_local(Local(5)),
                    },
                ),
            ],
            Terminator::Return,
        )],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("a"), RuntimeTy::Int),
            local_decl(Some("b"), RuntimeTy::Int),
            local_decl(Some("p"), RuntimeTy::Class(point_id, Box::new([]))),
            local_decl(None, RuntimeTy::Int),
            local_decl(None, RuntimeTy::Int),
        ],
        captures: Vec::new(),
    };

    // f1(u: string) -> string: constructs non-escaping media class `Img`, reads `img.url`.
    // Media class MUST NOT be scalar-replaced!
    let f_media = MirFunctionBody {
        blocks: vec![block(
            0,
            vec![
                assign(
                    2,
                    Rvalue::Aggregate {
                        kind: AggregateKind::Class {
                            class: image_id,
                            type_arg_templates: vec![],
                            finalizable: false,
                        },
                        fields: vec![Operand::copy_local(Local(1))],
                    },
                ),
                assign(
                    0,
                    Rvalue::Use(Operand::Copy(Place::Field {
                        base: Box::new(Place::Local(Local(2))),
                        field: 0,
                    })),
                ),
            ],
            Terminator::Return,
        )],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::String),
            local_decl(Some("u"), RuntimeTy::String),
            local_decl(Some("img"), RuntimeTy::Class(image_id, Box::new([]))),
        ],
        captures: Vec::new(),
    };

    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("f_swap"))),
        file: Some(BcuFileId(0)),
        body: mir_func(2, f_swap),
    });
    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("f_media"))),
        file: Some(BcuFileId(0)),
        body: mir_func(1, f_media),
    });

    let mut program = link_single(&meta, &module);
    optimize(&mut program, OptLevel::Two);
    program.validate().expect("validated");

    // 1. `f_swap`: Point eliminated AND `_0 = _2 - _1` (swapped, NOT `_2 - _2`)!
    let b_swap = func_body(&program, 0);
    assert!(
        !b_swap
            .blocks
            .iter()
            .flat_map(|b| &b.statements)
            .any(|s| matches!(
                s.kind,
                StatementKind::Assign {
                    value: Rvalue::Aggregate { .. },
                    ..
                }
            )),
        "self-referential Point must be scalar-replaced"
    );
    // Find the subtraction producing `_0`: its left and right operands must NOT be equal!
    let sub = b_swap
        .blocks
        .iter()
        .flat_map(|b| &b.statements)
        .find_map(|s| match &s.kind {
            StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value:
                    Rvalue::BinaryOp {
                        op: BinOp::Sub,
                        left,
                        right,
                        ..
                    },
            } => Some((left.clone(), right.clone())),
            _ => None,
        })
        .expect("expected final subtraction into _0");
    assert_ne!(
        sub.0, sub.1,
        "self-referential Point swap must preserve distinct x/y values, got: {sub:?}"
    );

    // 2. `f_media`: Img Aggregate MUST remain.
    let b_media = func_body(&program, 1);
    assert!(
        b_media
            .blocks
            .iter()
            .flat_map(|b| &b.statements)
            .any(|s| matches!(
                s.kind,
                StatementKind::Assign {
                    value: Rvalue::Aggregate {
                        kind: AggregateKind::Class { class, .. },
                        ..
                    },
                    ..
                } if class == image_id
            )),
        "media class must NOT be scalar-replaced"
    );
}

#[test]
fn p2_effects_bounds_proof_and_package_init_skipped() {
    let meta = make_meta("pkg");
    let mut module = empty_module(&meta);

    // f0(): `xs = [10, 20]; idx0 = 0; idx5 = 5; Drop(xs[idx0]); Drop(xs[idx5]); return 1`
    // In-bounds `Drop(xs[0])` is trivial and removed; out-of-bounds `Drop(xs[5])` can trap and stays!
    let f_bounds = MirFunctionBody {
        blocks: vec![block(
            0,
            vec![
                assign(
                    1,
                    Rvalue::Array(
                        TyTemplate::Int,
                        vec![
                            Operand::Constant(Constant::Int(10)),
                            Operand::Constant(Constant::Int(20)),
                        ],
                    ),
                ),
                assign(2, Rvalue::Use(Operand::Constant(Constant::Int(0)))),
                assign(3, Rvalue::Use(Operand::Constant(Constant::Int(5)))),
                stmt(StatementKind::Drop(Place::Index {
                    base: Box::new(Place::Local(Local(1))),
                    index: Local(2),
                    kind: baml_bcu::mir::IndexKind::Array,
                })),
                stmt(StatementKind::Drop(Place::Index {
                    base: Box::new(Place::Local(Local(1))),
                    index: Local(3),
                    kind: baml_bcu::mir::IndexKind::Array,
                })),
                assign(0, Rvalue::Use(Operand::Constant(Constant::Int(1)))),
            ],
            Terminator::Return,
        )],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("xs"), RuntimeTy::List(Box::new(RuntimeTy::Int))),
            local_decl(Some("i0"), RuntimeTy::Int),
            local_decl(Some("i5"), RuntimeTy::Int),
        ],
        captures: Vec::new(),
    };

    // f1: `FuncKey::PackageInit` with foldable `1 + 2` — must be completely skipped by `optimize`!
    let f_init = MirFunctionBody {
        blocks: vec![block(
            0,
            vec![assign(
                0,
                Rvalue::BinaryOp {
                    op: BinOp::Add,
                    kind: OperandKind::Int,
                    left: Operand::Constant(Constant::Int(1)),
                    right: Operand::Constant(Constant::Int(2)),
                },
            )],
            Terminator::Return,
        )],
        entry: BlockId(0),
        locals: vec![local_decl(None, RuntimeTy::Int)],
        captures: Vec::new(),
    };

    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("f_bounds"))),
        file: Some(BcuFileId(0)),
        body: mir_func(0, f_bounds),
    });
    let init_id = module.funcs.push_local(LocalFunc {
        key: FuncKey::PackageInit,
        file: None,
        body: mir_func(0, f_init.clone()),
    });
    module.init_func = Some(init_id);

    let mut program = link_single(&meta, &module);
    optimize(&mut program, OptLevel::Two);
    program.validate().expect("validated");

    // Bounds proof: only ONE `Drop(Place::Index { .. })` survives (the out-of-bounds `xs[5]`).
    let b_bounds = func_body(&program, 0);
    let drops: Vec<&Place> = b_bounds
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
    let b_init = func_body(&program, 1);
    assert_eq!(
        b_init, &f_init,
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
    let baml_meta = make_meta("baml");
    let mut baml_mod = empty_module(&baml_meta);

    let builtin_fn = |arity: usize, native_key: Option<&str>| MirFunction {
        arity,
        kind: MirFunctionKind::Builtin {
            kind: BuiltinKind::Vm,
            native_key__vm_only: native_key.map(str::to_owned),
            rust: None,
        },
        span: None,
        signature: None,
        layout: CallLayout::positional(arity),
        inline_scopes: Vec::new(),
        lambdas: Vec::new(),
        synthetic: None,
        scoped_type_params: Vec::new(),
        body_meta: None,
        trace_passthrough: false,
        has_trace_hook: false,
        origin: FunctionOrigin::UserDefined,
    };

    let eq_id = baml_mod.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(
            vec![Name::new("ops")],
            Name::new("equals_equals"),
        )),
        file: None,
        body: builtin_fn(2, None),
    });
    let push_id = baml_mod.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![Name::new("Array")], Name::new("push"))),
        file: None,
        body: builtin_fn(2, Some("baml.Array.push")),
    });

    let pkg_meta = make_meta("pkg");
    let mut pkg_mod = empty_module(&pkg_meta);
    pkg_mod
        .dependencies
        .push(Locator::Prelude(LangPackage::Baml));
    let _ = (eq_id, push_id);

    // Local funcs first in SymbolTable (0: holder_cleanup, 1: f_eq, 2: f_fin, 3: f_push),
    // then imports (4: baml.ops.equals_equals, 5: baml.Array.push).
    let imp_eq = FuncId::new(4);
    let imp_push = FuncId::new(5);

    // Dummy cleanup function + finalizable class Holder { arr: int[] }
    let cleanup_id = pkg_mod.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("holder_cleanup"))),
        file: Some(BcuFileId(0)),
        body: mir_func(
            1,
            MirFunctionBody {
                blocks: vec![block(
                    0,
                    vec![assign(0, Rvalue::Use(Operand::Constant(Constant::Null)))],
                    Terminator::Return,
                )],
                entry: BlockId(0),
                locals: vec![
                    local_decl(None, RuntimeTy::Null),
                    local_decl(Some("self"), RuntimeTy::Unknown),
                ],
                captures: Vec::new(),
            },
        ),
    });
    let holder_id = pkg_mod.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("Holder"),
        decl: make_class_decl(
            vec![(
                "arr",
                RuntimeTy::List(Box::new(RuntimeTy::Int)),
                TyTemplate::List(Box::new(TyTemplate::Int)),
            )],
            0,
            Some(cleanup_id),
        ),
    });

    // f_eq(other: int) -> int: calls `equals_equals(xs, other)` (immutable RHS!) before loop,
    // then `while i < len(xs) { i += 1 }`. `xs` stays thread-local -> `Len(xs)` IS hoisted!
    let f_eq = MirFunctionBody {
        blocks: vec![
            block(
                0,
                vec![
                    assign(
                        2,
                        Rvalue::Array(TyTemplate::Int, vec![Operand::Constant(Constant::Int(1))]),
                    ),
                    assign(3, Rvalue::Use(Operand::Constant(Constant::Int(0)))),
                ],
                Terminator::Call {
                    has_trace: false,
                    callee: Operand::Constant(Constant::Function(imp_eq)),
                    args: vec![Operand::copy_local(Local(2)), Operand::copy_local(Local(1))],
                    ntypeargs: 0,
                    destination: Place::Local(Local(4)),
                    target: BlockId(1),
                    unwind: None,
                },
            ),
            block(
                1,
                vec![
                    assign(5, Rvalue::Len(Place::Local(Local(2)))),
                    assign(
                        6,
                        Rvalue::BinaryOp {
                            op: BinOp::Lt,
                            kind: OperandKind::Int,
                            left: Operand::copy_local(Local(3)),
                            right: Operand::copy_local(Local(5)),
                        },
                    ),
                ],
                Terminator::Branch {
                    condition: Operand::copy_local(Local(6)),
                    then_block: BlockId(2),
                    else_block: BlockId(3),
                },
            ),
            block(
                2,
                vec![assign(
                    3,
                    Rvalue::BinaryOp {
                        op: BinOp::Add,
                        kind: OperandKind::Int,
                        left: Operand::copy_local(Local(3)),
                        right: Operand::Constant(Constant::Int(1)),
                    },
                )],
                Terminator::Goto { target: BlockId(1) },
            ),
            block(
                3,
                vec![assign(0, Rvalue::Use(Operand::copy_local(Local(3))))],
                Terminator::Return,
            ),
        ],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("other"), RuntimeTy::Int),
            local_decl(Some("xs"), RuntimeTy::List(Box::new(RuntimeTy::Int))),
            local_decl(Some("i"), RuntimeTy::Int),
            local_decl(None, RuntimeTy::Bool),
            local_decl(None, RuntimeTy::Int),
            local_decl(None, RuntimeTy::Bool),
        ],
        captures: Vec::new(),
    };

    // f_fin() -> int: stores `xs` inside finalizable `Holder { arr: xs }`, then loops on `len(xs)`!
    let f_fin = MirFunctionBody {
        blocks: vec![
            block(
                0,
                vec![
                    assign(
                        1,
                        Rvalue::Array(TyTemplate::Int, vec![Operand::Constant(Constant::Int(1))]),
                    ),
                    assign(
                        2,
                        Rvalue::Aggregate {
                            kind: AggregateKind::Class {
                                class: holder_id,
                                type_arg_templates: vec![],
                                finalizable: true,
                            },
                            fields: vec![Operand::copy_local(Local(1))],
                        },
                    ),
                    assign(3, Rvalue::Use(Operand::Constant(Constant::Int(0)))),
                ],
                Terminator::Goto { target: BlockId(1) },
            ),
            block(
                1,
                vec![
                    assign(4, Rvalue::Len(Place::Local(Local(1)))),
                    assign(
                        5,
                        Rvalue::BinaryOp {
                            op: BinOp::Lt,
                            kind: OperandKind::Int,
                            left: Operand::copy_local(Local(3)),
                            right: Operand::copy_local(Local(4)),
                        },
                    ),
                ],
                Terminator::Branch {
                    condition: Operand::copy_local(Local(5)),
                    then_block: BlockId(2),
                    else_block: BlockId(3),
                },
            ),
            block(
                2,
                vec![assign(
                    3,
                    Rvalue::BinaryOp {
                        op: BinOp::Add,
                        kind: OperandKind::Int,
                        left: Operand::copy_local(Local(3)),
                        right: Operand::Constant(Constant::Int(1)),
                    },
                )],
                Terminator::Goto { target: BlockId(1) },
            ),
            block(
                3,
                vec![assign(0, Rvalue::Use(Operand::copy_local(Local(3))))],
                Terminator::Return,
            ),
        ],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("xs"), RuntimeTy::List(Box::new(RuntimeTy::Int))),
            local_decl(Some("h"), RuntimeTy::Class(holder_id, Box::new([]))),
            local_decl(Some("i"), RuntimeTy::Int),
            local_decl(None, RuntimeTy::Int),
            local_decl(None, RuntimeTy::Bool),
        ],
        captures: Vec::new(),
    };

    // f_push() -> int: calls `baml.Array.push(xs, 1)` BEFORE the loop -> modeled builtin
    // keeps `xs` thread-local (NOT leaked like an opaque call!), so `Len(xs)` IS hoisted!
    let f_push = MirFunctionBody {
        blocks: vec![
            block(
                0,
                vec![
                    assign(
                        1,
                        Rvalue::Array(TyTemplate::Int, vec![Operand::Constant(Constant::Int(1))]),
                    ),
                    assign(2, Rvalue::Use(Operand::Constant(Constant::Int(0)))),
                ],
                Terminator::Call {
                    has_trace: false,
                    callee: Operand::Constant(Constant::Function(imp_push)),
                    args: vec![
                        Operand::copy_local(Local(1)),
                        Operand::Constant(Constant::Int(1)),
                    ],
                    ntypeargs: 0,
                    destination: Place::Local(Local(5)),
                    target: BlockId(1),
                    unwind: None,
                },
            ),
            block(
                1,
                vec![
                    assign(3, Rvalue::Len(Place::Local(Local(1)))),
                    assign(
                        4,
                        Rvalue::BinaryOp {
                            op: BinOp::Lt,
                            kind: OperandKind::Int,
                            left: Operand::copy_local(Local(2)),
                            right: Operand::copy_local(Local(3)),
                        },
                    ),
                ],
                Terminator::Branch {
                    condition: Operand::copy_local(Local(4)),
                    then_block: BlockId(2),
                    else_block: BlockId(3),
                },
            ),
            block(
                2,
                vec![assign(
                    2,
                    Rvalue::BinaryOp {
                        op: BinOp::Add,
                        kind: OperandKind::Int,
                        left: Operand::copy_local(Local(2)),
                        right: Operand::Constant(Constant::Int(1)),
                    },
                )],
                Terminator::Goto { target: BlockId(1) },
            ),
            block(
                3,
                vec![assign(0, Rvalue::Use(Operand::copy_local(Local(2))))],
                Terminator::Return,
            ),
        ],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("xs"), RuntimeTy::List(Box::new(RuntimeTy::Int))),
            local_decl(Some("i"), RuntimeTy::Int),
            local_decl(None, RuntimeTy::Int),
            local_decl(None, RuntimeTy::Bool),
            local_decl(None, RuntimeTy::Null),
        ],
        captures: Vec::new(),
    };

    pkg_mod.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("f_eq"))),
        file: Some(BcuFileId(0)),
        body: mir_func(1, f_eq),
    });
    pkg_mod.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("f_fin"))),
        file: Some(BcuFileId(0)),
        body: mir_func(0, f_fin),
    });
    pkg_mod.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("f_push"))),
        file: Some(BcuFileId(0)),
        body: mir_func(0, f_push),
    });
    assert_eq!(
        pkg_mod.funcs.push_import(FuncKey::Free(WireName::qualified(
            DepSlot(1),
            vec![Name::new("ops")],
            Name::new("equals_equals"),
        ))),
        imp_eq
    );
    assert_eq!(
        pkg_mod.funcs.push_import(FuncKey::Free(WireName::qualified(
            DepSlot(1),
            vec![Name::new("Array")],
            Name::new("push"),
        ))),
        imp_push
    );

    let inputs = vec![
        MirPackageInput {
            display_name: Name::new("baml"),
            kind: PackageKind::Language(LangPackage::Baml),
            edges: Vec::new(),
            meta: &baml_meta,
            module: &baml_mod,
        },
        MirPackageInput {
            display_name: Name::new("pkg"),
            kind: PackageKind::Ordinary,
            edges: Vec::new(),
            meta: &pkg_meta,
            module: &pkg_mod,
        },
    ];
    let mut program = link(&inputs, PackageIdx::new(1)).expect("link");
    optimize(&mut program, OptLevel::Two);
    program.validate().expect("validated");

    let count_lens = |name: &str| -> usize {
        let (_, lf) = program
            .funcs
            .iter()
            .find(|(_, f)| matches!(&f.key, FuncKey::Free(w) if w.name().as_str() == name))
            .unwrap_or_else(|| panic!("missing {name}"));
        let MirFunctionKind::Bytecode(body) = &lf.body.kind else {
            panic!("expected bytecode");
        };
        body.blocks
            .iter()
            .flat_map(|b| &b.statements)
            .filter(|s| {
                matches!(
                    s.kind,
                    StatementKind::Assign {
                        value: Rvalue::Len(_),
                        ..
                    }
                )
            })
            .count()
    };

    // 1. `equals_equals` does not escape `xs` -> `Len(xs)` hoisted once before rotation!
    assert_eq!(
        count_lens("f_eq"),
        1,
        "baml.ops.equals_equals must NOT mark local array as escaping"
    );
    // 2. Finalizable class `Holder` marks its contents shared -> `Len(xs)` NOT hoisted (duplicated by rotation)!
    assert_eq!(
        count_lens("f_fin"),
        2,
        "storing array in finalizable class must prevent thread-local hoisting"
    );
    // 3. `baml.Array.push` before loop is a modeled VM builtin that keeps `xs` thread-local -> `Len(xs)` IS hoisted!
    assert_eq!(
        count_lens("f_push"),
        1,
        "baml.Array.push before loop must keep local array thread-local via EFFECTS table"
    );
}
