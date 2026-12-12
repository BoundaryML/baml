//! Comprehensive unit tests for `baml_mir_linker`:
//! 1. Multi-package link (Direct, Transitive, Prelude, prelude cycle, `$init` ordering,
//!    cross-package types/methods/interfaces/impls/globals).
//! 2. Negative error cases.
//! 3. Post-link O2 passes (cross-package inlining, higher-order closure inlining,
//!    cross-package concrete-class devirtualization + open-world safety).
//! 4. Parallel determinism verification.

use baml_base::{ClaimedIdentity, LangPackage, Name};
use baml_bcu::{
    BcuFileId, BcuMeta, BcuModule, BcuSpan, COMPILER_VERSION, FuncId, FuncKey, GlobalRef,
    LocalClassDecl, LocalClassField, LocalEnumDecl, LocalEnumVariant, LocalFunc, LocalGlobal,
    LocalInterfaceDecl, LocalInterfaceField, LocalInterfaceMethod, LocalTypeDecl, LocalTypeDef,
    PackageInterface, SymbolTable, TypeDefRef,
    mir::{
        AggregateKind, BasicBlock, BinOp, BlockId, BuiltinTraceHook, CallLayout, CellId, Constant,
        FunctionOrigin, ImplKey, ImplRule, InlineCallee, IntrinsicOp, Landing, Local, LocalDecl,
        MirFunction, MirFunctionBody, MirFunctionKind, Operand, OperandKind, OptLevel, Place,
        RuntimeInterface, RuntimeInterfaceBound, RuntimeSignature, RuntimeTy, Rvalue, Statement,
        StatementKind, SyntheticKind, Terminator, TyTemplate, TyTemplateInterface,
    },
};
use baml_type::{
    ClassCrossing, ParamTy, SCOPED_PARAM_BIT, WireName,
    wire::{DepSlot, Locator},
};

use crate::{MirLinkError, MirPackageInput, PackageEdge, PackageIdx, PackageKind, link, optimize};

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
        files: Vec::new(),
        file_line_starts: Vec::new(),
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

fn simple_block(id: usize, stmts: Vec<Statement>, term: Terminator) -> BasicBlock {
    let mut b = BasicBlock::new(BlockId(id));
    b.statements = stmts;
    b.terminator = Some(term);
    b
}

fn stmt(kind: StatementKind) -> Statement {
    Statement { kind, span: None }
}

fn stmt_spanned(kind: StatementKind, span: BcuSpan) -> Statement {
    Statement {
        kind,
        span: Some(span),
    }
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

fn empty_init_func() -> LocalFunc {
    let body = MirFunctionBody {
        blocks: vec![simple_block(0, vec![], Terminator::Return)],
        entry: BlockId(0),
        locals: vec![local_decl(None, RuntimeTy::Null)],
        captures: Vec::new(),
    };
    LocalFunc {
        key: FuncKey::PackageInit,
        file: None,
        body: mir_func(0, body),
    }
}

fn class_decl(
    fields: Vec<(&str, RuntimeTy, TyTemplate)>,
    methods: Vec<(&str, FuncId)>,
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
        generic_param_count: 0,
        methods: methods
            .into_iter()
            .map(|(n, id)| (Name::new(n), id))
            .collect(),
        cleanup: None,
    })
}

fn interface_decl(
    fields: Vec<(&str, RuntimeTy)>,
    methods: Vec<(&str, Vec<RuntimeTy>, RuntimeTy, Option<FuncId>)>,
) -> LocalTypeDecl {
    LocalTypeDecl::Interface(LocalInterfaceDecl {
        args: Vec::new(),
        requires: Vec::new(),
        assoc: Vec::new(),
        in_class_only: false,
        fields: fields
            .into_iter()
            .map(|(n, ty)| LocalInterfaceField {
                name: Name::new(n),
                ty,
                docstring: None,
            })
            .collect(),
        methods: methods
            .into_iter()
            .map(|(n, args, returns, default)| LocalInterfaceMethod {
                name: Name::new(n),
                args,
                kwargs: Vec::new(),
                returns,
                errors: RuntimeTy::Never,
                default,
            })
            .collect(),
        structural_default: None,
    })
}

// ============================================================================
// 1. Multi-package link test
// ============================================================================

#[test]
fn multi_package_link_with_prelude_cycle_locators_and_init_order() {
    // Packages:
    //   0: baml (Language(Baml), no $init, edge -> reflect)
    //   1: reflect (Language(Reflect), no $init, edge -> baml) -- prelude cycle!
    //   2: app (Ordinary, has $init, edge "lib" -> 3) -- placed BEFORE its deps to test init_order
    //   3: lib (Ordinary, has $init, edge "core" -> 4)
    //   4: core (Ordinary, has $init)
    let baml_meta = make_meta("baml");
    let reflect_meta = make_meta("reflect");
    let core_meta = make_meta("core");
    let lib_meta = make_meta("lib");
    let app_meta = make_meta("app");

    // ── baml prelude ────────────────────────────────────────────────────────
    let mut baml_mod = empty_module(&baml_meta);
    baml_mod.files.push("baml/prelude.baml".to_owned());
    baml_mod.file_line_starts.push(vec![0]);
    let baml_helper_body = MirFunctionBody {
        blocks: vec![simple_block(
            0,
            vec![stmt(StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::Use(Operand::Constant(Constant::Int(42))),
            })],
            Terminator::Return,
        )],
        entry: BlockId(0),
        locals: vec![local_decl(None, RuntimeTy::Int)],
        captures: Vec::new(),
    };
    baml_mod.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("answer"))),
        file: Some(BcuFileId(0)),
        body: mir_func(0, baml_helper_body),
    });

    // ── reflect prelude ─────────────────────────────────────────────────────
    let mut reflect_mod = empty_module(&reflect_meta);
    reflect_mod.files.push("reflect/reflect.baml".to_owned());
    reflect_mod.file_line_starts.push(vec![0]);

    // ── core package ────────────────────────────────────────────────────────
    // Declares: Enum Color, Interface Show (with default method `fmt`), Global ANSWER + GlobalInit, $init
    let mut core_mod = empty_module(&core_meta);
    core_mod.files.push("core/types.baml".to_owned());
    core_mod.file_line_starts.push(vec![0]);
    let color_id = core_mod.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("Color"),
        decl: LocalTypeDecl::Enum(LocalEnumDecl {
            variants: vec![LocalEnumVariant {
                name: Name::new("Red"),
                description: None,
                alias: None,
                docstring: None,
                skip: false,
                json_rename: None,
            }],
            description: None,
            alias: None,
            docstring: None,
        }),
    });
    let show_id = core_mod.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("Show"),
        decl: interface_decl(
            vec![("tag", RuntimeTy::Int)],
            vec![(
                "fmt",
                vec![RuntimeTy::Unknown],
                RuntimeTy::Int,
                Some(FuncId::new(0)),
            )],
        ),
    });
    let core_global_id = core_mod.globals.push_local(LocalGlobal {
        namespace: vec![],
        name: Name::new("SEED"),
        ty: RuntimeTy::Int,
        span: Some(BcuSpan::new(BcuFileId(0), 0, 10)),
    });
    let show_default_fn = core_mod.funcs.push_local(LocalFunc {
        key: FuncKey::InterfaceDefault {
            interface: show_id,
            name: Name::new("fmt"),
        },
        file: Some(BcuFileId(0)),
        body: mir_func(
            1,
            MirFunctionBody {
                blocks: vec![simple_block(
                    0,
                    vec![stmt(StatementKind::Assign {
                        destination: Place::Local(Local(0)),
                        value: Rvalue::Use(Operand::Constant(Constant::Int(1))),
                    })],
                    Terminator::Return,
                )],
                entry: BlockId(0),
                locals: vec![
                    local_decl(None, RuntimeTy::Int),
                    local_decl(Some("self"), RuntimeTy::Unknown),
                ],
                captures: Vec::new(),
            },
        ),
    });
    assert_eq!(show_default_fn, FuncId::new(0));
    let seed_init_fn = core_mod.funcs.push_local(LocalFunc {
        key: FuncKey::GlobalInit(core_global_id),
        file: Some(BcuFileId(0)),
        body: mir_func(
            0,
            MirFunctionBody {
                blocks: vec![simple_block(
                    0,
                    vec![stmt(StatementKind::Assign {
                        destination: Place::Local(Local(0)),
                        value: Rvalue::Use(Operand::Constant(Constant::Int(7))),
                    })],
                    Terminator::Return,
                )],
                entry: BlockId(0),
                locals: vec![local_decl(None, RuntimeTy::Int)],
                captures: Vec::new(),
            },
        ),
    });
    let core_init_fn = core_mod.funcs.push_local(empty_init_func());
    core_mod
        .global_init_order
        .push((seed_init_fn, core_global_id));
    core_mod.init_func = Some(core_init_fn);
    let _ = color_id;

    // ── lib package ─────────────────────────────────────────────────────────
    // Depends directly on core. Declares Class Boxed + inherent method `get` + implements Show for Boxed.
    let mut lib_mod = empty_module(&lib_meta);
    lib_mod.files.push("lib/boxed.baml".to_owned());
    lib_mod.file_line_starts.push(vec![0]);
    lib_mod.dependencies.push(Locator::Direct {
        edge: Name::new("core"),
        digest: core_meta.payload_digest(),
    });
    // Local class Boxed at TypeDefId(0); imported core.Show at TypeDefId(1).
    let boxed_id = lib_mod.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("Boxed"),
        decl: class_decl(
            vec![("val", RuntimeTy::Int, TyTemplate::Int)],
            vec![("get", FuncId::new(0))],
        ),
    });
    let imp_show_id = lib_mod
        .type_defs
        .push_import(TypeDefRef::new(WireName::qualified(
            DepSlot(1),
            vec![],
            Name::new("Show"),
        )));
    let boxed_get_fn = lib_mod.funcs.push_local(LocalFunc {
        key: FuncKey::Method {
            class: boxed_id,
            name: Name::new("get"),
        },
        file: Some(BcuFileId(0)),
        body: mir_func(
            1,
            MirFunctionBody {
                blocks: vec![simple_block(
                    0,
                    vec![stmt(StatementKind::Assign {
                        destination: Place::Local(Local(0)),
                        value: Rvalue::Use(Operand::Copy(Place::Field {
                            base: Box::new(Place::Local(Local(1))),
                            field: 0,
                        })),
                    })],
                    Terminator::Return,
                )],
                entry: BlockId(0),
                locals: vec![
                    local_decl(None, RuntimeTy::Int),
                    local_decl(Some("self"), RuntimeTy::Class(boxed_id, Box::new([]))),
                ],
                captures: Vec::new(),
            },
        ),
    });
    assert_eq!(boxed_get_fn, FuncId::new(0));
    let impl_key = ImplKey {
        interface: imp_show_id,
        for_ty_pattern: TyTemplate::Class(boxed_id, Box::new([])),
        interface_args: vec![],
        generic_param_bounds: vec![],
    };
    let boxed_show_fmt = lib_mod.funcs.push_local(LocalFunc {
        key: FuncKey::ImplMethod {
            slot: DepSlot::SELF,
            impl_key: Box::new(impl_key),
            name: Name::new("fmt"),
        },
        file: Some(BcuFileId(0)),
        body: mir_func(
            1,
            MirFunctionBody {
                blocks: vec![simple_block(
                    0,
                    vec![stmt(StatementKind::Assign {
                        destination: Place::Local(Local(0)),
                        value: Rvalue::Use(Operand::Constant(Constant::Int(99))),
                    })],
                    Terminator::Return,
                )],
                entry: BlockId(0),
                locals: vec![
                    local_decl(None, RuntimeTy::Int),
                    local_decl(Some("self"), RuntimeTy::Class(boxed_id, Box::new([]))),
                ],
                captures: Vec::new(),
            },
        ),
    });
    lib_mod.impl_rules.push(ImplRule {
        interface: imp_show_id,
        for_ty_pattern: TyTemplate::Class(boxed_id, Box::new([])),
        generic_param_bounds: vec![],
        interface_args: vec![],
        interface_assoc: vec![],
        generic_arity: 0,
        methods: vec![(Name::new("fmt"), boxed_show_fmt)],
        field_links: Box::new([0]),
    });
    let lib_init_fn = lib_mod.funcs.push_local(empty_init_func());
    lib_mod.init_func = Some(lib_init_fn);

    // ── app package ─────────────────────────────────────────────────────────
    // Dependencies:
    //   DepSlot(1): Prelude(Baml)
    //   DepSlot(2): Direct { edge: "lib", digest: lib_meta }
    //   DepSlot(3): Transitive { digest: core_meta }
    let mut app_mod = empty_module(&app_meta);
    app_mod.files.push("app/main.baml".to_owned());
    app_mod.file_line_starts.push(vec![0]);
    app_mod
        .dependencies
        .push(Locator::Prelude(LangPackage::Baml));
    app_mod.dependencies.push(Locator::Direct {
        edge: Name::new("lib"),
        digest: lib_meta.payload_digest(),
    });
    app_mod.dependencies.push(Locator::Transitive {
        digest: core_meta.payload_digest(),
    });

    // Imports: lib.Boxed, core.Color, core.Show, core.SEED, baml.answer, Boxed.get, Impl(Show for Boxed).fmt
    let app_boxed = app_mod
        .type_defs
        .push_import(TypeDefRef::new(WireName::qualified(
            DepSlot(2),
            vec![],
            Name::new("Boxed"),
        )));
    let app_color = app_mod
        .type_defs
        .push_import(TypeDefRef::new(WireName::qualified(
            DepSlot(3),
            vec![],
            Name::new("Color"),
        )));
    let app_show = app_mod
        .type_defs
        .push_import(TypeDefRef::new(WireName::qualified(
            DepSlot(3),
            vec![],
            Name::new("Show"),
        )));
    let app_seed = app_mod
        .globals
        .push_import(GlobalRef::new(WireName::qualified(
            DepSlot(3),
            vec![],
            Name::new("SEED"),
        )));

    // Local funcs first!
    let app_main_idx = FuncId::new(0);
    let app_init_idx = FuncId::new(1);
    let imp_baml_answer = FuncId::new(2);
    let imp_boxed_get = FuncId::new(3);
    let imp_impl_fmt = FuncId::new(4);

    let main_body = MirFunctionBody {
        blocks: vec![
            simple_block(
                0,
                vec![
                    stmt(StatementKind::Assign {
                        destination: Place::Local(Local(1)),
                        value: Rvalue::Use(Operand::Constant(Constant::GlobalItem(app_seed))),
                    }),
                    stmt(StatementKind::Assign {
                        destination: Place::Local(Local(2)),
                        value: Rvalue::Aggregate {
                            kind: AggregateKind::Class {
                                class: app_boxed,
                                type_arg_templates: vec![],
                                finalizable: false,
                            },
                            fields: vec![Operand::Copy(Place::Local(Local(1)))],
                        },
                    }),
                    stmt(StatementKind::Assign {
                        destination: Place::Local(Local(3)),
                        value: Rvalue::Use(Operand::Constant(Constant::EnumVariant {
                            enum_ref: app_color,
                            index: 0,
                        })),
                    }),
                ],
                Terminator::Call {
                    has_trace: false,
                    callee: Operand::Constant(Constant::Function(imp_baml_answer)),
                    args: vec![],
                    ntypeargs: 0,
                    destination: Place::Local(Local(4)),
                    target: BlockId(1),
                    unwind: None,
                },
            ),
            simple_block(
                1,
                vec![],
                Terminator::Call {
                    has_trace: false,
                    callee: Operand::Constant(Constant::Function(imp_boxed_get)),
                    args: vec![Operand::Copy(Place::Local(Local(2)))],
                    ntypeargs: 0,
                    destination: Place::Local(Local(5)),
                    target: BlockId(2),
                    unwind: None,
                },
            ),
            simple_block(
                2,
                vec![],
                Terminator::Call {
                    has_trace: false,
                    callee: Operand::Constant(Constant::Function(imp_impl_fmt)),
                    args: vec![Operand::Copy(Place::Local(Local(2)))],
                    ntypeargs: 0,
                    destination: Place::Local(Local(0)),
                    target: BlockId(3),
                    unwind: None,
                },
            ),
            simple_block(3, vec![], Terminator::Return),
        ],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("seed"), RuntimeTy::Int),
            local_decl(Some("b"), RuntimeTy::Class(app_boxed, Box::new([]))),
            local_decl(Some("c"), RuntimeTy::Enum(app_color)),
            local_decl(Some("ans"), RuntimeTy::Int),
            local_decl(Some("g"), RuntimeTy::Int),
        ],
        captures: Vec::new(),
    };
    let pushed_main = app_mod.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("main"))),
        file: Some(BcuFileId(0)),
        body: mir_func(0, main_body),
    });
    assert_eq!(pushed_main, app_main_idx);
    let pushed_init = app_mod.funcs.push_local(empty_init_func());
    assert_eq!(pushed_init, app_init_idx);
    app_mod.init_func = Some(pushed_init);

    assert_eq!(
        app_mod.funcs.push_import(FuncKey::Free(WireName::qualified(
            DepSlot(1),
            vec![],
            Name::new("answer"),
        ))),
        imp_baml_answer
    );
    assert_eq!(
        app_mod.funcs.push_import(FuncKey::Method {
            class: app_boxed,
            name: Name::new("get"),
        }),
        imp_boxed_get
    );
    assert_eq!(
        app_mod.funcs.push_import(FuncKey::ImplMethod {
            slot: DepSlot(2),
            impl_key: Box::new(ImplKey {
                interface: app_show,
                for_ty_pattern: TyTemplate::Class(app_boxed, Box::new([])),
                interface_args: vec![],
                generic_param_bounds: vec![],
            }),
            name: Name::new("fmt"),
        }),
        imp_impl_fmt
    );

    let inputs = vec![
        MirPackageInput {
            display_name: Name::new("baml"),
            kind: PackageKind::Language(LangPackage::Baml),
            edges: vec![PackageEdge {
                name: Name::new("reflect"),
                target: PackageIdx(1),
            }],
            meta: &baml_meta,
            module: &baml_mod,
        },
        MirPackageInput {
            display_name: Name::new("reflect"),
            kind: PackageKind::Language(LangPackage::Reflect),
            edges: vec![PackageEdge {
                name: Name::new("baml"),
                target: PackageIdx(0),
            }],
            meta: &reflect_meta,
            module: &reflect_mod,
        },
        MirPackageInput {
            display_name: Name::new("app"),
            kind: PackageKind::Ordinary,
            edges: vec![PackageEdge {
                name: Name::new("lib"),
                target: PackageIdx(3),
            }],
            meta: &app_meta,
            module: &app_mod,
        },
        MirPackageInput {
            display_name: Name::new("lib"),
            kind: PackageKind::Ordinary,
            edges: vec![PackageEdge {
                name: Name::new("core"),
                target: PackageIdx(4),
            }],
            meta: &lib_meta,
            module: &lib_mod,
        },
        MirPackageInput {
            display_name: Name::new("core"),
            kind: PackageKind::Ordinary,
            edges: vec![],
            meta: &core_meta,
            module: &core_mod,
        },
    ];

    let program = link(&inputs, PackageIdx(2)).expect("multi-package link succeeds");
    program.validate().expect("linked MIR program validates");

    // Verify init_order: core (4) -> lib (3) -> app (2); prelude cycle (0 <-> 1) allowed!
    assert_eq!(
        program.init_order,
        vec![PackageIdx(4), PackageIdx(3), PackageIdx(2)]
    );
    assert_eq!(program.root_package, PackageIdx(2));
    assert_eq!(program.files.len(), 5);
    assert_eq!(program.type_defs.len(), 3); // Boxed (lib), Color (core), Show (core)
    assert_eq!(program.globals.len(), 1); // SEED (core)
    assert_eq!(program.impl_rules.len(), 1);

    // Check accessors and relocated cross-package call targets inside `app::main`.
    let app_pkg = program.package(PackageIdx(2));
    let main_id = FuncId::new(app_pkg.func_range.start);
    let (owner, main_func) = program.func(main_id);
    assert_eq!(*owner, PackageIdx(2));
    assert_eq!(
        program.file(main_func.file.expect("file")).path,
        "app/main.baml"
    );

    let MirFunctionKind::Bytecode(body) = &main_func.body.kind else {
        panic!("expected bytecode body");
    };
    let Terminator::Call {
        callee: Operand::Constant(Constant::Function(target_answer)),
        ..
    } = body.blocks[0].terminator.as_ref().expect("term")
    else {
        panic!("expected call to baml.answer");
    };
    assert_eq!(program.func(*target_answer).0, PackageIdx(0));

    let Terminator::Call {
        callee: Operand::Constant(Constant::Function(target_get)),
        ..
    } = body.blocks[1].terminator.as_ref().expect("term")
    else {
        panic!("expected call to Boxed.get");
    };
    assert_eq!(program.func(*target_get).0, PackageIdx(3));

    let Terminator::Call {
        callee: Operand::Constant(Constant::Function(target_fmt)),
        ..
    } = body.blocks[2].terminator.as_ref().expect("term")
    else {
        panic!("expected call to ImplMethod fmt");
    };
    assert_eq!(program.func(*target_fmt).0, PackageIdx(3));
}

// ============================================================================
// 2. Negative tests
// ============================================================================

#[test]
fn negative_meta_digest_mismatch() {
    let meta = make_meta("app");
    let mut module = empty_module(&meta);
    module.meta_digest = [0xAA; 32];

    let inputs = [MirPackageInput {
        display_name: Name::new("app"),
        kind: PackageKind::Ordinary,
        edges: vec![],
        meta: &meta,
        module: &module,
    }];

    let err = link(&inputs, PackageIdx(0)).unwrap_err();
    assert!(matches!(err, MirLinkError::MetaDigestMismatch { .. }));
}

#[test]
fn negative_dependency_digest_mismatch() {
    let dep_meta = make_meta("dep");
    let dep_mod = empty_module(&dep_meta);

    let app_meta = make_meta("app");
    let mut app_mod = empty_module(&app_meta);
    app_mod.dependencies.push(Locator::Direct {
        edge: Name::new("dep"),
        digest: [0xBB; 32],
    });

    let inputs = [
        MirPackageInput {
            display_name: Name::new("app"),
            kind: PackageKind::Ordinary,
            edges: vec![PackageEdge {
                name: Name::new("dep"),
                target: PackageIdx(1),
            }],
            meta: &app_meta,
            module: &app_mod,
        },
        MirPackageInput {
            display_name: Name::new("dep"),
            kind: PackageKind::Ordinary,
            edges: vec![],
            meta: &dep_meta,
            module: &dep_mod,
        },
    ];

    let err = link(&inputs, PackageIdx(0)).unwrap_err();
    assert!(matches!(err, MirLinkError::DependencyDigestMismatch { .. }));
}

#[test]
fn negative_unknown_dependency() {
    let app_meta = make_meta("app");
    let mut app_mod = empty_module(&app_meta);
    app_mod.dependencies.push(Locator::Direct {
        edge: Name::new("missing_dep"),
        digest: [0u8; 32],
    });

    let inputs = [MirPackageInput {
        display_name: Name::new("app"),
        kind: PackageKind::Ordinary,
        edges: vec![],
        meta: &app_meta,
        module: &app_mod,
    }];

    let err = link(&inputs, PackageIdx(0)).unwrap_err();
    assert!(matches!(err, MirLinkError::UnknownDependency { .. }));
}

#[test]
fn negative_missing_language_package() {
    let app_meta = make_meta("app");
    let mut app_mod = empty_module(&app_meta);
    app_mod
        .dependencies
        .push(Locator::Prelude(LangPackage::Baml));

    let inputs = [MirPackageInput {
        display_name: Name::new("app"),
        kind: PackageKind::Ordinary,
        edges: vec![],
        meta: &app_meta,
        module: &app_mod,
    }];

    let err = link(&inputs, PackageIdx(0)).unwrap_err();
    assert!(matches!(
        err,
        MirLinkError::MissingLanguagePackage {
            language: LangPackage::Baml,
            ..
        }
    ));
}

#[test]
fn negative_init_cycle_through_initless_intermediary() {
    // pkg A (has $init) -> pkg M (no $init) -> pkg B (has $init) -> pkg A
    let a_meta = make_meta("a");
    let m_meta = make_meta("m");
    let b_meta = make_meta("b");

    let mut a_mod = empty_module(&a_meta);
    let a_init = a_mod.funcs.push_local(empty_init_func());
    a_mod.init_func = Some(a_init);

    let m_mod = empty_module(&m_meta);

    let mut b_mod = empty_module(&b_meta);
    let b_init = b_mod.funcs.push_local(empty_init_func());
    b_mod.init_func = Some(b_init);

    let inputs = [
        MirPackageInput {
            display_name: Name::new("a"),
            kind: PackageKind::Ordinary,
            edges: vec![PackageEdge {
                name: Name::new("m"),
                target: PackageIdx(1),
            }],
            meta: &a_meta,
            module: &a_mod,
        },
        MirPackageInput {
            display_name: Name::new("m"),
            kind: PackageKind::Ordinary,
            edges: vec![PackageEdge {
                name: Name::new("b"),
                target: PackageIdx(2),
            }],
            meta: &m_meta,
            module: &m_mod,
        },
        MirPackageInput {
            display_name: Name::new("b"),
            kind: PackageKind::Ordinary,
            edges: vec![PackageEdge {
                name: Name::new("a"),
                target: PackageIdx(0),
            }],
            meta: &b_meta,
            module: &b_mod,
        },
    ];

    let err = link(&inputs, PackageIdx(0)).unwrap_err();
    assert!(matches!(err, MirLinkError::InitCycle { ref packages } if packages.len() == 2));
}

#[test]
fn negative_unresolved_func_import() {
    let dep_meta = make_meta("dep");
    let dep_mod = empty_module(&dep_meta);

    let app_meta = make_meta("app");
    let mut app_mod = empty_module(&app_meta);
    app_mod.dependencies.push(Locator::Direct {
        edge: Name::new("dep"),
        digest: dep_meta.payload_digest(),
    });
    app_mod.funcs.push_import(FuncKey::Free(WireName::qualified(
        DepSlot(1),
        vec![],
        Name::new("nonexistent"),
    )));

    let inputs = [
        MirPackageInput {
            display_name: Name::new("app"),
            kind: PackageKind::Ordinary,
            edges: vec![PackageEdge {
                name: Name::new("dep"),
                target: PackageIdx(1),
            }],
            meta: &app_meta,
            module: &app_mod,
        },
        MirPackageInput {
            display_name: Name::new("dep"),
            kind: PackageKind::Ordinary,
            edges: vec![],
            meta: &dep_meta,
            module: &dep_mod,
        },
    ];

    let err = link(&inputs, PackageIdx(0)).unwrap_err();
    assert!(matches!(err, MirLinkError::UnresolvedFuncImport { .. }));
}

#[test]
fn negative_invalid_root_package() {
    let meta = make_meta("app");
    let module = empty_module(&meta);
    let inputs = [MirPackageInput {
        display_name: Name::new("app"),
        kind: PackageKind::Ordinary,
        edges: vec![],
        meta: &meta,
        module: &module,
    }];

    let err = link(&inputs, PackageIdx(5)).unwrap_err();
    assert!(matches!(
        err,
        MirLinkError::InvalidRootPackage { index: 5, count: 1 }
    ));
}

// ============================================================================
// 3. Post-link O2 tests: cross-package inlining, higher-order closure inlining, devirtualization
// ============================================================================

#[test]
fn post_link_o2_cross_package_inlining_preserves_callee_span_and_scope() {
    // Package B defines `add_one(x: int) -> int { x + 1 }` in file `pkg_b/math.baml`
    let b_meta = make_meta("pkg_b");
    let mut b_mod = empty_module(&b_meta);
    b_mod.files.push("pkg_b/math.baml".to_owned());
    b_mod.file_line_starts.push(vec![0]);
    let b_stmt_span = BcuSpan::new(BcuFileId(0), 10, 20);
    let add_one_body = MirFunctionBody {
        blocks: vec![simple_block(
            0,
            vec![stmt_spanned(
                StatementKind::Assign {
                    destination: Place::Local(Local(0)),
                    value: Rvalue::BinaryOp {
                        op: BinOp::Add,
                        kind: OperandKind::Int,
                        left: Operand::Copy(Place::Local(Local(1))),
                        right: Operand::Constant(Constant::Int(1)),
                    },
                },
                b_stmt_span,
            )],
            Terminator::Return,
        )],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("x"), RuntimeTy::Int),
        ],
        captures: Vec::new(),
    };
    b_mod.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("add_one"))),
        file: Some(BcuFileId(0)),
        body: mir_func(1, add_one_body),
    });

    // Package A defines `caller(n: int) -> int { pkg_b.add_one(n) }` in `pkg_a/main.baml`
    let a_meta = make_meta("pkg_a");
    let mut a_mod = empty_module(&a_meta);
    a_mod.files.push("pkg_a/main.baml".to_owned());
    a_mod.file_line_starts.push(vec![0]);
    a_mod.dependencies.push(Locator::Direct {
        edge: Name::new("pkg_b"),
        digest: b_meta.payload_digest(),
    });
    let call_span = BcuSpan::new(BcuFileId(0), 50, 65);
    let mut entry_block = simple_block(
        0,
        vec![],
        Terminator::Call {
            has_trace: false,
            callee: Operand::Constant(Constant::Function(FuncId::new(1))),
            args: vec![Operand::Copy(Place::Local(Local(1)))],
            ntypeargs: 0,
            destination: Place::Local(Local(0)),
            target: BlockId(1),
            unwind: None,
        },
    );
    entry_block.terminator_span = Some(call_span);
    let caller_body = MirFunctionBody {
        blocks: vec![entry_block, simple_block(1, vec![], Terminator::Return)],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("n"), RuntimeTy::Int),
        ],
        captures: Vec::new(),
    };
    a_mod.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("caller"))),
        file: Some(BcuFileId(0)),
        body: mir_func(1, caller_body),
    });
    a_mod.funcs.push_import(FuncKey::Free(WireName::qualified(
        DepSlot(1),
        vec![],
        Name::new("add_one"),
    )));

    let inputs = [
        MirPackageInput {
            display_name: Name::new("pkg_a"),
            kind: PackageKind::Ordinary,
            edges: vec![PackageEdge {
                name: Name::new("pkg_b"),
                target: PackageIdx(1),
            }],
            meta: &a_meta,
            module: &a_mod,
        },
        MirPackageInput {
            display_name: Name::new("pkg_b"),
            kind: PackageKind::Ordinary,
            edges: vec![],
            meta: &b_meta,
            module: &b_mod,
        },
    ];

    let mut program = link(&inputs, PackageIdx(0)).expect("link");
    let before = program.clone();
    optimize(&mut program, OptLevel::Zero);
    assert_eq!(program, before, "OptLevel::Zero must be a no-op");

    optimize(&mut program, OptLevel::Two);
    program.validate().expect("validated after O2");

    let caller_id = FuncId::new(program.package(PackageIdx(0)).func_range.start);
    let add_one_id = FuncId::new(program.package(PackageIdx(1)).func_range.start);
    let b_file_id = BcuFileId::new(program.package(PackageIdx(1)).file_range.start);
    let a_file_id = BcuFileId::new(program.package(PackageIdx(0)).file_range.start);

    let caller = &program.func(caller_id).1.body;
    assert_eq!(caller.inline_scopes.len(), 1);
    assert_eq!(
        caller.inline_scopes[0].callee,
        InlineCallee::Func(add_one_id)
    );
    assert_eq!(
        caller.inline_scopes[0].call_span,
        Some(BcuSpan::new(a_file_id, 50, 65))
    );

    let MirFunctionKind::Bytecode(body) = &caller.kind else {
        panic!("expected bytecode");
    };
    // No `Call` terminators remain in `caller`.
    assert!(
        body.blocks
            .iter()
            .all(|b| !matches!(b.terminator, Some(Terminator::Call { .. }))),
        "call to pkg_b::add_one must be inlined"
    );
    // Spliced block contains pkg_b's BinaryOp statement with pkg_b's global BcuSpan!
    let spliced_has_b_span = body.blocks.iter().any(|b| {
        b.inline.is_some()
            && b.statements.iter().any(|s| {
                matches!(
                    s.kind,
                    StatementKind::Assign {
                        value: Rvalue::BinaryOp { op: BinOp::Add, .. },
                        ..
                    }
                ) && s.span == Some(BcuSpan::new(b_file_id, 10, 20))
            })
    });
    assert!(spliced_has_b_span, "expected spliced stmt with pkg_b span");
}

#[test]
fn post_link_o2_stdlib_higher_order_and_closure_inlining() {
    // Stdlib `baml` package:
    //   func 0: `apply_map(x: int, f: fn) -> int` — BAML higher-order function calling `f(x)` via `CallValue`
    let stdlib_meta = make_meta("baml");
    let mut stdlib_mod = empty_module(&stdlib_meta);
    stdlib_mod.files.push("baml/array.baml".to_owned());
    stdlib_mod.file_line_starts.push(vec![0]);

    let apply_map_body = MirFunctionBody {
        blocks: vec![
            simple_block(
                0,
                vec![],
                Terminator::CallValue {
                    has_trace: false,
                    layout: CallLayout::positional(1),
                    callee: Operand::Copy(Place::Local(Local(2))),
                    args: vec![Operand::Copy(Place::Local(Local(1)))],
                    destination: Place::Local(Local(0)),
                    target: BlockId(1),
                    unwind: None,
                },
            ),
            simple_block(1, vec![], Terminator::Return),
        ],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("x"), RuntimeTy::Int),
            local_decl(Some("f"), RuntimeTy::Unknown),
        ],
        captures: Vec::new(),
    };
    let mut apply_map = mir_func(2, apply_map_body);
    apply_map.span = Some(BcuSpan::new(BcuFileId(0), 0, 5));

    stdlib_mod.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("apply_map"))),
        file: Some(BcuFileId(0)),
        body: apply_map,
    });

    // App package:
    //   calls `baml.apply_map(x, |v| v + captured_k)` -> `apply_map` inlined,
    //   then the closure is inlined too, and `captured_k` cell is released!
    let app_meta = make_meta("app");
    let mut app_mod = empty_module(&app_meta);
    app_mod.files.push("app/main.baml".to_owned());
    app_mod.file_line_starts.push(vec![0]);
    app_mod
        .dependencies
        .push(Locator::Prelude(LangPackage::Baml));

    // Lambda 0: `|v| v + *capture[0]`
    let lambda_body = MirFunctionBody {
        blocks: vec![simple_block(
            0,
            vec![stmt(StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::BinaryOp {
                    op: BinOp::Add,
                    kind: OperandKind::Int,
                    left: Operand::Copy(Place::Local(Local(1))),
                    right: Operand::Copy(Place::Deref(CellId::Capture(0))),
                },
            })],
            Terminator::Return,
        )],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("v"), RuntimeTy::Int),
        ],
        captures: vec![Some(RuntimeTy::Int)],
    };
    let mut lambda_fn = mir_func(1, lambda_body);
    lambda_fn.synthetic = Some((SyntheticKind::Lambda, 0));

    let mut captured_k_decl = local_decl(Some("k"), RuntimeTy::Int);
    captured_k_decl.is_captured = true;

    let app_body = MirFunctionBody {
        blocks: vec![
            simple_block(
                0,
                vec![
                    stmt(StatementKind::FreshCell {
                        local: Local(2),
                        carry_value: false,
                    }),
                    stmt(StatementKind::Assign {
                        destination: Place::Deref(CellId::Local(Local(2))),
                        value: Rvalue::Use(Operand::Constant(Constant::Int(10))),
                    }),
                    stmt(StatementKind::Assign {
                        destination: Place::Local(Local(3)),
                        value: Rvalue::MakeClosure {
                            lambda_idx: 0,
                            captures: vec![Operand::Copy(Place::Local(Local(2)))],
                            type_arg_templates: vec![],
                        },
                    }),
                ],
                Terminator::Call {
                    has_trace: false,
                    callee: Operand::Constant(Constant::Function(FuncId::new(1))),
                    args: vec![
                        Operand::Copy(Place::Local(Local(1))),
                        Operand::Copy(Place::Local(Local(3))),
                    ],
                    ntypeargs: 0,
                    destination: Place::Local(Local(0)),
                    target: BlockId(1),
                    unwind: None,
                },
            ),
            simple_block(1, vec![], Terminator::Return),
        ],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("x"), RuntimeTy::Int),
            captured_k_decl,
            local_decl(None, RuntimeTy::Unknown),
        ],
        captures: Vec::new(),
    };
    let mut app_fn = mir_func(1, app_body);
    app_fn.lambdas.push(lambda_fn);

    app_mod.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("run"))),
        file: Some(BcuFileId(0)),
        body: app_fn,
    });
    app_mod.funcs.push_import(FuncKey::Free(WireName::qualified(
        DepSlot(1),
        vec![],
        Name::new("apply_map"),
    )));

    let inputs = [
        MirPackageInput {
            display_name: Name::new("baml"),
            kind: PackageKind::Language(LangPackage::Baml),
            edges: vec![],
            meta: &stdlib_meta,
            module: &stdlib_mod,
        },
        MirPackageInput {
            display_name: Name::new("app"),
            kind: PackageKind::Ordinary,
            edges: vec![],
            meta: &app_meta,
            module: &app_mod,
        },
    ];

    let mut program = link(&inputs, PackageIdx(1)).expect("link");
    optimize(&mut program, OptLevel::Two);
    program
        .validate()
        .expect("validated after higher-order + closure O2");

    let apply_map_id = FuncId::new(program.package(PackageIdx(0)).func_range.start);
    let run_id = FuncId::new(program.package(PackageIdx(1)).func_range.start);
    let run_fn = &program.func(run_id).1.body;

    // Scope 0 must point at `baml.apply_map`.
    assert!(
        run_fn.inline_scopes.len() >= 2,
        "expected apply_map scope + nested closure scope, got {:?}",
        run_fn.inline_scopes
    );
    assert_eq!(
        run_fn.inline_scopes[0].callee,
        InlineCallee::Func(apply_map_id)
    );
    // Scope 1 must be the inlined lambda whose parent is scope 0.
    assert!(matches!(
        run_fn.inline_scopes[1].callee,
        InlineCallee::Synthetic {
            kind: SyntheticKind::Lambda,
            ordinal: 0,
            ..
        }
    ));
    assert_eq!(
        run_fn.inline_scopes[1].parent,
        Some(baml_bcu::mir::InlineScopeId(0))
    );

    let MirFunctionKind::Bytecode(body) = &run_fn.kind else {
        panic!("expected bytecode");
    };
    // Both the builtin Call and the closure CallValue must be gone!
    assert!(body.blocks.iter().all(|b| !matches!(
        b.terminator,
        Some(Terminator::Call { .. } | Terminator::CallValue { .. })
    )));
    // Captured local `k` must have been released back to a plain local!
    assert!(
        body.locals.iter().all(|l| !l.is_captured),
        "expected dead closure cell to be released"
    );
}

#[test]
fn post_link_devirtualization_concrete_vs_open_world_generic() {
    // Package A: defines `interface Show { field label: int; fn value(self) -> int }`
    let a_meta = make_meta("iface_pkg");
    let mut a_mod = empty_module(&a_meta);
    a_mod.files.push("a/show.baml".to_owned());
    a_mod.file_line_starts.push(vec![0]);
    a_mod.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("Show"),
        decl: interface_decl(
            vec![("label", RuntimeTy::Int)],
            vec![("value", vec![RuntimeTy::Unknown], RuntimeTy::Int, None)],
        ),
    });

    // Package B: defines `class Widget { pad: int, label_slot: int }` and
    // `implements Show for Widget` linking interface field 0 (`label`) -> class slot 1!
    let b_meta = make_meta("impl_pkg");
    let mut b_mod = empty_module(&b_meta);
    b_mod.files.push("b/widget.baml".to_owned());
    b_mod.file_line_starts.push(vec![0]);
    b_mod.dependencies.push(Locator::Direct {
        edge: Name::new("iface_pkg"),
        digest: a_meta.payload_digest(),
    });
    let widget_id = b_mod.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("Widget"),
        decl: class_decl(
            vec![
                ("pad", RuntimeTy::Int, TyTemplate::Int),
                ("label_slot", RuntimeTy::Int, TyTemplate::Int),
            ],
            vec![],
        ),
    });
    let b_show_id = b_mod
        .type_defs
        .push_import(TypeDefRef::new(WireName::qualified(
            DepSlot(1),
            vec![],
            Name::new("Show"),
        )));
    let widget_impl_key = ImplKey {
        interface: b_show_id,
        for_ty_pattern: TyTemplate::Class(widget_id, Box::new([])),
        interface_args: vec![],
        generic_param_bounds: vec![],
    };
    let widget_value_fn = b_mod.funcs.push_local(LocalFunc {
        key: FuncKey::ImplMethod {
            slot: DepSlot::SELF,
            impl_key: Box::new(widget_impl_key),
            name: Name::new("value"),
        },
        file: Some(BcuFileId(0)),
        body: mir_func(
            1,
            MirFunctionBody {
                blocks: vec![simple_block(
                    0,
                    vec![stmt(StatementKind::Assign {
                        destination: Place::Local(Local(0)),
                        value: Rvalue::Use(Operand::Copy(Place::Field {
                            base: Box::new(Place::Local(Local(1))),
                            field: 1,
                        })),
                    })],
                    Terminator::Return,
                )],
                entry: BlockId(0),
                locals: vec![
                    local_decl(None, RuntimeTy::Int),
                    local_decl(Some("self"), RuntimeTy::Class(widget_id, Box::new([]))),
                ],
                captures: Vec::new(),
            },
        ),
    });
    b_mod.impl_rules.push(ImplRule {
        interface: b_show_id,
        for_ty_pattern: TyTemplate::Class(widget_id, Box::new([])),
        generic_param_bounds: vec![],
        interface_args: vec![],
        interface_assoc: vec![],
        generic_arity: 0,
        methods: vec![(Name::new("value"), widget_value_fn)],
        field_links: Box::new([1]),
    });

    // Package C:
    //   func 0: `concrete_caller()` — builds concrete `Widget`, reads VirtualFieldAccess("label"),
    //           calls VirtualCall("value") -> MUST devirtualize!
    //   func 1: `generic_caller<T>(x: T)` — calls VirtualCall("value") on TypeVar param `x` ->
    //           MUST NOT devirtualize (open-world safety)!
    //   func 2: `param_class_caller<T>()` — builds `Widget` with non-concrete `TypeArgRef(0)` ->
    //           MUST NOT devirtualize!
    let c_meta = make_meta("app_pkg");
    let mut c_mod = empty_module(&c_meta);
    c_mod.files.push("c/app.baml".to_owned());
    c_mod.file_line_starts.push(vec![0]);
    c_mod.dependencies.push(Locator::Direct {
        edge: Name::new("impl_pkg"),
        digest: b_meta.payload_digest(),
    });
    c_mod.dependencies.push(Locator::Transitive {
        digest: a_meta.payload_digest(),
    });
    let c_widget_id = c_mod
        .type_defs
        .push_import(TypeDefRef::new(WireName::qualified(
            DepSlot(1),
            vec![],
            Name::new("Widget"),
        )));
    let c_show_id = c_mod
        .type_defs
        .push_import(TypeDefRef::new(WireName::qualified(
            DepSlot(2),
            vec![],
            Name::new("Show"),
        )));

    let show_iface = TyTemplateInterface {
        name: c_show_id,
        generics: Box::new([]),
        associated_types: Box::new([]),
    };

    // func 0: concrete_caller
    let concrete_body = MirFunctionBody {
        blocks: vec![
            simple_block(
                0,
                vec![
                    stmt(StatementKind::Assign {
                        destination: Place::Local(Local(1)),
                        value: Rvalue::Aggregate {
                            kind: AggregateKind::Class {
                                class: c_widget_id,
                                type_arg_templates: vec![],
                                finalizable: false,
                            },
                            fields: vec![
                                Operand::Constant(Constant::Int(0)),
                                Operand::Constant(Constant::Int(77)),
                            ],
                        },
                    }),
                    stmt(StatementKind::Assign {
                        destination: Place::Local(Local(2)),
                        value: Rvalue::VirtualFieldAccess {
                            iface: show_iface.clone(),
                            receiver: Operand::Copy(Place::Local(Local(1))),
                            field_index: 0,
                            field: Name::new("label"),
                        },
                    }),
                ],
                Terminator::VirtualCall {
                    has_trace: false,
                    layout: CallLayout::positional(1),
                    iface: show_iface.clone(),
                    method: "value".to_owned(),
                    args: vec![Operand::Copy(Place::Local(Local(1)))],
                    ntypeargs: 0,
                    self_arg: 0,
                    destination: Place::Local(Local(3)),
                    target: BlockId(1),
                    unwind: None,
                },
            ),
            simple_block(
                1,
                vec![stmt(StatementKind::Assign {
                    destination: Place::Local(Local(0)),
                    value: Rvalue::BinaryOp {
                        op: BinOp::Add,
                        kind: OperandKind::Int,
                        left: Operand::Copy(Place::Local(Local(3))),
                        right: Operand::Copy(Place::Local(Local(2))),
                    },
                })],
                Terminator::Return,
            ),
        ],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("w"), RuntimeTy::Class(c_widget_id, Box::new([]))),
            local_decl(Some("lbl"), RuntimeTy::Int),
            local_decl(Some("res"), RuntimeTy::Int),
        ],
        captures: Vec::new(),
    };

    // func 1: generic_caller<T>(x: T)
    let generic_body = MirFunctionBody {
        blocks: vec![
            simple_block(
                0,
                vec![],
                Terminator::VirtualCall {
                    has_trace: false,
                    layout: CallLayout::positional(1),
                    iface: show_iface.clone(),
                    method: "value".to_owned(),
                    args: vec![Operand::Copy(Place::Local(Local(1)))],
                    ntypeargs: 0,
                    self_arg: 0,
                    destination: Place::Local(Local(0)),
                    target: BlockId(1),
                    unwind: None,
                },
            ),
            simple_block(1, vec![], Terminator::Return),
        ],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(
                Some("x"),
                RuntimeTy::TypeVar(ParamTy::new(0, Name::new("T"))),
            ),
        ],
        captures: Vec::new(),
    };

    // func 2: param_class_caller<T>() with non-concrete TypeArgRef(0) in AggregateKind::Class
    let param_class_body = MirFunctionBody {
        blocks: vec![
            simple_block(
                0,
                vec![stmt(StatementKind::Assign {
                    destination: Place::Local(Local(1)),
                    value: Rvalue::Aggregate {
                        kind: AggregateKind::Class {
                            class: c_widget_id,
                            type_arg_templates: vec![TyTemplate::TypeArgRef(0)],
                            finalizable: false,
                        },
                        fields: vec![
                            Operand::Constant(Constant::Int(0)),
                            Operand::Constant(Constant::Int(77)),
                        ],
                    },
                })],
                Terminator::VirtualCall {
                    has_trace: false,
                    layout: CallLayout::positional(1),
                    iface: show_iface,
                    method: "value".to_owned(),
                    args: vec![Operand::Copy(Place::Local(Local(1)))],
                    ntypeargs: 0,
                    self_arg: 0,
                    destination: Place::Local(Local(0)),
                    target: BlockId(1),
                    unwind: None,
                },
            ),
            simple_block(1, vec![], Terminator::Return),
        ],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(
                Some("w"),
                RuntimeTy::Class(
                    c_widget_id,
                    Box::new([RuntimeTy::TypeVar(ParamTy::new(0, Name::new("T")))]),
                ),
            ),
        ],
        captures: Vec::new(),
    };

    c_mod.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("concrete_caller"))),
        file: Some(BcuFileId(0)),
        body: mir_func(0, concrete_body),
    });
    c_mod.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("generic_caller"))),
        file: Some(BcuFileId(0)),
        body: mir_func(1, generic_body),
    });
    c_mod.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("param_class_caller"))),
        file: Some(BcuFileId(0)),
        body: mir_func(0, param_class_body),
    });

    let inputs = [
        MirPackageInput {
            display_name: Name::new("iface_pkg"),
            kind: PackageKind::Ordinary,
            edges: vec![],
            meta: &a_meta,
            module: &a_mod,
        },
        MirPackageInput {
            display_name: Name::new("impl_pkg"),
            kind: PackageKind::Ordinary,
            edges: vec![PackageEdge {
                name: Name::new("iface_pkg"),
                target: PackageIdx(0),
            }],
            meta: &b_meta,
            module: &b_mod,
        },
        MirPackageInput {
            display_name: Name::new("app_pkg"),
            kind: PackageKind::Ordinary,
            edges: vec![PackageEdge {
                name: Name::new("impl_pkg"),
                target: PackageIdx(1),
            }],
            meta: &c_meta,
            module: &c_mod,
        },
    ];

    // Check O1: devirtualizes concrete call & field read, leaves generic callers virtual.
    let mut prog_o1 = link(&inputs, PackageIdx(2)).expect("link");
    optimize(&mut prog_o1, OptLevel::One);
    prog_o1.validate().expect("validated after O1");

    let impl_value_id = FuncId::new(prog_o1.package(PackageIdx(1)).func_range.start);
    let c_base = prog_o1.package(PackageIdx(2)).func_range.start;

    let MirFunctionKind::Bytecode(concrete_o1) = &prog_o1.func(FuncId::new(c_base)).1.body.kind
    else {
        panic!("expected bytecode");
    };
    assert!(
        matches!(
            concrete_o1.blocks[0].terminator,
            Some(Terminator::Call {
                callee: Operand::Constant(Constant::Function(id)),
                ..
            }) if id == impl_value_id
        ),
        "concrete VirtualCall must devirtualize to Widget::value"
    );
    let has_direct_field_1 = concrete_o1.blocks[0].statements.iter().any(|s| {
        matches!(
            s.kind,
            StatementKind::Assign {
                value: Rvalue::Use(Operand::Copy(Place::Field { field: 1, .. })),
                ..
            }
        )
    });
    assert!(
        has_direct_field_1,
        "VirtualFieldAccess must rewrite via field_links[0] = 1 to Place::Field {{ field: 1 }}"
    );

    // Open-world safety: generic_caller and param_class_caller MUST remain VirtualCall!
    let MirFunctionKind::Bytecode(generic_o1) = &prog_o1.func(FuncId::new(c_base + 1)).1.body.kind
    else {
        panic!("expected bytecode");
    };
    assert!(matches!(
        generic_o1.blocks[0].terminator,
        Some(Terminator::VirtualCall { .. })
    ));

    let MirFunctionKind::Bytecode(param_class_o1) =
        &prog_o1.func(FuncId::new(c_base + 2)).1.body.kind
    else {
        panic!("expected bytecode");
    };
    assert!(matches!(
        param_class_o1.blocks[0].terminator,
        Some(Terminator::VirtualCall { .. })
    ));

    // Check O2: concrete_caller also inlines the devirtualized Widget::value!
    let mut prog_o2 = link(&inputs, PackageIdx(2)).expect("link");
    optimize(&mut prog_o2, OptLevel::Two);
    prog_o2.validate().expect("validated after O2");
    let concrete_o2_fn = &prog_o2.func(FuncId::new(c_base)).1.body;
    assert_eq!(concrete_o2_fn.inline_scopes.len(), 1);
    assert_eq!(
        concrete_o2_fn.inline_scopes[0].callee,
        InlineCallee::Func(impl_value_id)
    );
    let MirFunctionKind::Bytecode(generic_o2) = &prog_o2.func(FuncId::new(c_base + 1)).1.body.kind
    else {
        panic!("expected bytecode");
    };
    assert!(matches!(
        generic_o2.blocks[0].terminator,
        Some(Terminator::VirtualCall { .. })
    ));
}

// ============================================================================
// 4. Determinism test across parallel runs
// ============================================================================

#[test]
fn parallel_link_and_o2_are_deterministic() {
    let lib_meta = make_meta("lib");
    let mut lib_mod = empty_module(&lib_meta);
    lib_mod.files.push("lib/helpers.baml".to_owned());
    lib_mod.file_line_starts.push(vec![0]);
    for i in 0..16 {
        let body = MirFunctionBody {
            blocks: vec![simple_block(
                0,
                vec![stmt(StatementKind::Assign {
                    destination: Place::Local(Local(0)),
                    value: Rvalue::BinaryOp {
                        op: BinOp::Add,
                        kind: OperandKind::Int,
                        left: Operand::Copy(Place::Local(Local(1))),
                        right: Operand::Constant(Constant::Int(i)),
                    },
                })],
                Terminator::Return,
            )],
            entry: BlockId(0),
            locals: vec![
                local_decl(None, RuntimeTy::Int),
                local_decl(Some("x"), RuntimeTy::Int),
            ],
            captures: Vec::new(),
        };
        lib_mod.funcs.push_local(LocalFunc {
            key: FuncKey::Free(WireName::own(vec![], Name::new(format!("h_{i}")))),
            file: Some(BcuFileId(0)),
            body: mir_func(1, body),
        });
    }

    let app_meta = make_meta("app");
    let mut app_mod = empty_module(&app_meta);
    app_mod.files.push("app/callers.baml".to_owned());
    app_mod.file_line_starts.push(vec![0]);
    app_mod.dependencies.push(Locator::Direct {
        edge: Name::new("lib"),
        digest: lib_meta.payload_digest(),
    });
    for i in 0..16u32 {
        let import_id = FuncId::new(16 + i);
        let body = MirFunctionBody {
            blocks: vec![
                simple_block(
                    0,
                    vec![],
                    Terminator::Call {
                        has_trace: false,
                        callee: Operand::Constant(Constant::Function(import_id)),
                        args: vec![Operand::Copy(Place::Local(Local(1)))],
                        ntypeargs: 0,
                        destination: Place::Local(Local(0)),
                        target: BlockId(1),
                        unwind: None,
                    },
                ),
                simple_block(1, vec![], Terminator::Return),
            ],
            entry: BlockId(0),
            locals: vec![
                local_decl(None, RuntimeTy::Int),
                local_decl(Some("x"), RuntimeTy::Int),
            ],
            captures: Vec::new(),
        };
        app_mod.funcs.push_local(LocalFunc {
            key: FuncKey::Free(WireName::own(vec![], Name::new(format!("caller_{i}")))),
            file: Some(BcuFileId(0)),
            body: mir_func(1, body),
        });
    }
    for i in 0..16 {
        app_mod.funcs.push_import(FuncKey::Free(WireName::qualified(
            DepSlot(1),
            vec![],
            Name::new(format!("h_{i}")),
        )));
    }

    let inputs = [
        MirPackageInput {
            display_name: Name::new("app"),
            kind: PackageKind::Ordinary,
            edges: vec![PackageEdge {
                name: Name::new("lib"),
                target: PackageIdx(1),
            }],
            meta: &app_meta,
            module: &app_mod,
        },
        MirPackageInput {
            display_name: Name::new("lib"),
            kind: PackageKind::Ordinary,
            edges: vec![],
            meta: &lib_meta,
            module: &lib_mod,
        },
    ];

    let mut run1 = link(&inputs, PackageIdx(0)).expect("link 1");
    optimize(&mut run1, OptLevel::Two);
    run1.validate().expect("validate 1");

    let mut run2 = link(&inputs, PackageIdx(0)).expect("link 2");
    optimize(&mut run2, OptLevel::Two);
    run2.validate().expect("validate 2");

    assert_eq!(run1, run2);
}

#[test]
fn post_link_o2_recursion_guard_and_generic_template_substitution() {
    // Package B:
    //   func 0: `mutual_b(x: int) -> int { a.mutual_a(x) }` (actually simpler: single pkg with mutual recursion + generic fn)
    let b_meta = make_meta("pkg_b");
    let mut b_mod = empty_module(&b_meta);
    b_mod.files.push("b/lib.baml".to_owned());
    b_mod.file_line_starts.push(vec![0]);

    // func 0: `type_of<T>() -> Type { LoadType(TypeArgRef(0)) }`
    let generic_body = MirFunctionBody {
        blocks: vec![simple_block(
            0,
            vec![stmt(StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::LoadType {
                    template: TyTemplate::TypeArgRef(0),
                    scoped_ty: None,
                },
            })],
            Terminator::Return,
        )],
        entry: BlockId(0),
        locals: vec![local_decl(None, RuntimeTy::Type)],
        captures: Vec::new(),
    };
    b_mod.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("type_of"))),
        file: Some(BcuFileId(0)),
        body: mir_func(0, generic_body),
    });

    // Package A:
    //   func 0: `call_type_of()` -> calls `pkg_b.type_of<int>()`
    //   func 1: `ping(x: int) -> int { pong(x) }`
    //   func 2: `pong(x: int) -> int { ping(x) }`
    let a_meta = make_meta("pkg_a");
    let mut a_mod = empty_module(&a_meta);
    a_mod.files.push("a/main.baml".to_owned());
    a_mod.file_line_starts.push(vec![0]);
    a_mod.dependencies.push(Locator::Direct {
        edge: Name::new("pkg_b"),
        digest: b_meta.payload_digest(),
    });

    let call_type_of_body = MirFunctionBody {
        blocks: vec![
            simple_block(
                0,
                vec![stmt(StatementKind::Assign {
                    destination: Place::Local(Local(1)),
                    value: Rvalue::LoadType {
                        template: TyTemplate::Int,
                        scoped_ty: None,
                    },
                })],
                Terminator::Call {
                    has_trace: false,
                    callee: Operand::Constant(Constant::Function(FuncId::new(3))),
                    args: vec![Operand::Copy(Place::Local(Local(1)))],
                    ntypeargs: 1,
                    destination: Place::Local(Local(0)),
                    target: BlockId(1),
                    unwind: None,
                },
            ),
            simple_block(1, vec![], Terminator::Return),
        ],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Type),
            local_decl(None, RuntimeTy::Type),
        ],
        captures: Vec::new(),
    };
    let ping_body = MirFunctionBody {
        blocks: vec![
            simple_block(
                0,
                vec![],
                Terminator::Call {
                    has_trace: false,
                    callee: Operand::Constant(Constant::Function(FuncId::new(2))),
                    args: vec![Operand::Copy(Place::Local(Local(1)))],
                    ntypeargs: 0,
                    destination: Place::Local(Local(0)),
                    target: BlockId(1),
                    unwind: None,
                },
            ),
            simple_block(1, vec![], Terminator::Return),
        ],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("x"), RuntimeTy::Int),
        ],
        captures: Vec::new(),
    };
    let pong_body = MirFunctionBody {
        blocks: vec![
            simple_block(
                0,
                vec![],
                Terminator::Call {
                    has_trace: false,
                    callee: Operand::Constant(Constant::Function(FuncId::new(1))),
                    args: vec![Operand::Copy(Place::Local(Local(1)))],
                    ntypeargs: 0,
                    destination: Place::Local(Local(0)),
                    target: BlockId(1),
                    unwind: None,
                },
            ),
            simple_block(1, vec![], Terminator::Return),
        ],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("x"), RuntimeTy::Int),
        ],
        captures: Vec::new(),
    };

    a_mod.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("call_type_of"))),
        file: Some(BcuFileId(0)),
        body: mir_func(0, call_type_of_body),
    });
    a_mod.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("ping"))),
        file: Some(BcuFileId(0)),
        body: mir_func(1, ping_body),
    });
    a_mod.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("pong"))),
        file: Some(BcuFileId(0)),
        body: mir_func(1, pong_body),
    });
    a_mod.funcs.push_import(FuncKey::Free(WireName::qualified(
        DepSlot(1),
        vec![],
        Name::new("type_of"),
    )));

    let inputs = [
        MirPackageInput {
            display_name: Name::new("pkg_a"),
            kind: PackageKind::Ordinary,
            edges: vec![PackageEdge {
                name: Name::new("pkg_b"),
                target: PackageIdx(1),
            }],
            meta: &a_meta,
            module: &a_mod,
        },
        MirPackageInput {
            display_name: Name::new("pkg_b"),
            kind: PackageKind::Ordinary,
            edges: vec![],
            meta: &b_meta,
            module: &b_mod,
        },
    ];

    let mut program = link(&inputs, PackageIdx(0)).expect("link");
    optimize(&mut program, OptLevel::Two);
    program.validate().expect("validated");

    // 1. `call_type_of` must have inlined `type_of` and substituted `TypeArgRef(0)` -> `TyTemplate::Int`.
    let MirFunctionKind::Bytecode(body) = &program.func(FuncId::new(0)).1.body.kind else {
        panic!("expected bytecode");
    };
    let has_concrete_load_type = body.blocks.iter().any(|b| {
        b.inline.is_some()
            && b.statements.iter().any(|s| {
                matches!(
                    s.kind,
                    StatementKind::Assign {
                        value: Rvalue::LoadType {
                            template: TyTemplate::Int,
                            scoped_ty: None,
                        },
                        ..
                    }
                )
            })
    });
    assert!(
        has_concrete_load_type,
        "expected TypeArgRef(0) to be substituted with TyTemplate::Int"
    );

    // 2. Mutual recursion `ping <-> pong`: `ping` inlines `pong` once, then stops at the call back to `ping`!
    let ping_fn = &program.func(FuncId::new(1)).1.body;
    assert_eq!(ping_fn.inline_scopes.len(), 1);
    let MirFunctionKind::Bytecode(ping_after) = &ping_fn.kind else {
        panic!("expected bytecode");
    };
    assert!(
        ping_after.blocks.iter().any(|b| matches!(
            b.terminator,
            Some(Terminator::Call {
                callee: Operand::Constant(Constant::Function(id)),
                ..
            }) if id == FuncId::new(1)
        )),
        "mutual recursion must preserve recursive call to ping instead of diverging"
    );
}

#[test]
fn post_link_devirtualization_falls_back_to_interface_default_method() {
    let meta = make_meta("pkg");
    let mut module = empty_module(&meta);
    module.files.push("main.baml".to_owned());
    module.file_line_starts.push(vec![0]);

    // TypeDef 0: Interface Greet with default method `hi` = FuncId(0)
    // TypeDef 1: Class Person implementing Greet with NO provided `hi`
    let greet_id = module.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("Greet"),
        decl: interface_decl(
            vec![],
            vec![(
                "hi",
                vec![RuntimeTy::Unknown],
                RuntimeTy::Int,
                Some(FuncId::new(0)),
            )],
        ),
    });
    let person_id = module.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("Person"),
        decl: class_decl(vec![], vec![]),
    });

    let default_hi = module.funcs.push_local(LocalFunc {
        key: FuncKey::InterfaceDefault {
            interface: greet_id,
            name: Name::new("hi"),
        },
        file: Some(BcuFileId(0)),
        body: mir_func(
            1,
            MirFunctionBody {
                blocks: vec![simple_block(
                    0,
                    vec![stmt(StatementKind::Assign {
                        destination: Place::Local(Local(0)),
                        value: Rvalue::Use(Operand::Constant(Constant::Int(123))),
                    })],
                    Terminator::Return,
                )],
                entry: BlockId(0),
                locals: vec![
                    local_decl(None, RuntimeTy::Int),
                    local_decl(Some("self"), RuntimeTy::Unknown),
                ],
                captures: Vec::new(),
            },
        ),
    });
    assert_eq!(default_hi, FuncId::new(0));

    // ImplRule with empty `methods` -> adopts `Greet::hi` default!
    module.impl_rules.push(ImplRule {
        interface: greet_id,
        for_ty_pattern: TyTemplate::Class(person_id, Box::new([])),
        generic_param_bounds: vec![],
        interface_args: vec![],
        interface_assoc: vec![],
        generic_arity: 0,
        methods: vec![],
        field_links: Box::new([]),
    });

    let caller_body = MirFunctionBody {
        blocks: vec![
            simple_block(
                0,
                vec![stmt(StatementKind::Assign {
                    destination: Place::Local(Local(1)),
                    value: Rvalue::Aggregate {
                        kind: AggregateKind::Class {
                            class: person_id,
                            type_arg_templates: vec![],
                            finalizable: false,
                        },
                        fields: vec![],
                    },
                })],
                Terminator::VirtualCall {
                    has_trace: false,
                    layout: CallLayout::positional(1),
                    iface: TyTemplateInterface {
                        name: greet_id,
                        generics: Box::new([]),
                        associated_types: Box::new([]),
                    },
                    method: "hi".to_owned(),
                    args: vec![Operand::Copy(Place::Local(Local(1)))],
                    ntypeargs: 0,
                    self_arg: 0,
                    destination: Place::Local(Local(0)),
                    target: BlockId(1),
                    unwind: None,
                },
            ),
            simple_block(1, vec![], Terminator::Return),
        ],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("p"), RuntimeTy::Class(person_id, Box::new([]))),
        ],
        captures: Vec::new(),
    };
    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("run"))),
        file: Some(BcuFileId(0)),
        body: mir_func(0, caller_body),
    });

    let inputs = [MirPackageInput {
        display_name: Name::new("pkg"),
        kind: PackageKind::Ordinary,
        edges: vec![],
        meta: &meta,
        module: &module,
    }];

    let mut program = link(&inputs, PackageIdx(0)).expect("link");
    optimize(&mut program, OptLevel::One);
    program.validate().expect("validated");

    let MirFunctionKind::Bytecode(body) = &program.func(FuncId::new(1)).1.body.kind else {
        panic!("expected bytecode");
    };
    assert!(
        matches!(
            body.blocks[0].terminator,
            Some(Terminator::Call {
                callee: Operand::Constant(Constant::Function(id)),
                ntypeargs: 1,
                ..
            }) if id == FuncId::new(0)
        ),
        "expected adopted default method call with ntypeargs = 1 ([Self])"
    );
}

/// Links `Show` with impls for `int` (`FuncId(0)`) and `float` (`FuncId(1)`),
/// optionally a blanket `impl<T> Show for T` (`FuncId(2)`), and a caller whose
/// receiver parameter is declared `int`; returns the caller's call terminator
/// after optimization.
fn primitive_receiver_call(blanket: bool) -> Option<Terminator> {
    let meta = make_meta("pkg");
    let mut module = empty_module(&meta);
    module.files.push("main.baml".to_owned());
    module.file_line_starts.push(vec![0]);
    let show_id = module.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("Show"),
        decl: interface_decl(
            vec![],
            vec![("show", vec![RuntimeTy::Unknown], RuntimeTy::Int, None)],
        ),
    });
    let impls: &[(i64, TyTemplate, usize)] = if blanket {
        &[
            (1, TyTemplate::Int, 0),
            (2, TyTemplate::Float, 0),
            (3, TyTemplate::TypeArgRef(0), 1),
        ]
    } else {
        &[(1, TyTemplate::Int, 0), (2, TyTemplate::Float, 0)]
    };
    for (idx, (answer, pattern, arity)) in impls.iter().enumerate() {
        let func = module.funcs.push_local(LocalFunc {
            key: FuncKey::Free(WireName::own(vec![], Name::new(format!("show{idx}")))),
            file: Some(BcuFileId(0)),
            body: mir_func(
                1,
                MirFunctionBody {
                    blocks: vec![simple_block(
                        0,
                        vec![stmt(StatementKind::Assign {
                            destination: Place::Local(Local(0)),
                            value: Rvalue::Use(Operand::Constant(Constant::Int(*answer))),
                        })],
                        Terminator::Return,
                    )],
                    entry: BlockId(0),
                    locals: vec![
                        local_decl(None, RuntimeTy::Int),
                        local_decl(Some("self"), RuntimeTy::Unknown),
                    ],
                    captures: Vec::new(),
                },
            ),
        });
        module.impl_rules.push(ImplRule {
            interface: show_id,
            for_ty_pattern: pattern.clone(),
            generic_param_bounds: vec![vec![]; *arity],
            interface_args: vec![],
            interface_assoc: vec![],
            generic_arity: *arity,
            methods: vec![(Name::new("show"), func)],
            field_links: Box::new([]),
        });
    }
    let caller = module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("run"))),
        file: Some(BcuFileId(0)),
        body: mir_func(
            1,
            MirFunctionBody {
                blocks: vec![
                    simple_block(
                        0,
                        vec![],
                        Terminator::VirtualCall {
                            has_trace: false,
                            layout: CallLayout::positional(1),
                            iface: TyTemplateInterface {
                                name: show_id,
                                generics: Box::new([]),
                                associated_types: Box::new([]),
                            },
                            method: "show".to_owned(),
                            args: vec![Operand::Copy(Place::Local(Local(1)))],
                            ntypeargs: 0,
                            self_arg: 0,
                            destination: Place::Local(Local(0)),
                            target: BlockId(1),
                            unwind: None,
                        },
                    ),
                    simple_block(1, vec![], Terminator::Return),
                ],
                entry: BlockId(0),
                locals: vec![
                    local_decl(None, RuntimeTy::Int),
                    local_decl(Some("x"), RuntimeTy::Int),
                ],
                captures: Vec::new(),
            },
        ),
    });
    let inputs = [MirPackageInput {
        display_name: Name::new("pkg"),
        kind: PackageKind::Ordinary,
        edges: vec![],
        meta: &meta,
        module: &module,
    }];
    let mut program = link(&inputs, PackageIdx(0)).expect("link");
    optimize(&mut program, OptLevel::One);
    program.validate().expect("validated");
    let MirFunctionKind::Bytecode(body) = &program.func(caller).1.body.kind else {
        panic!("expected bytecode");
    };
    body.blocks[0].terminator.clone()
}

/// A receiver declared `int` dispatches to the `int` impl; when a blanket
/// impl could also apply, the runtime's pick depends on rule order, so the
/// call stays virtual.
#[test]
fn post_link_devirtualization_of_a_primitive_receiver() {
    assert!(
        matches!(
            primitive_receiver_call(false),
            Some(Terminator::Call {
                callee: Operand::Constant(Constant::Function(id)),
                ..
            }) if id == FuncId::new(0)
        ),
        "an `int` receiver must call the `int` impl"
    );
    assert!(
        matches!(
            primitive_receiver_call(true),
            Some(Terminator::VirtualCall { .. })
        ),
        "a blanket impl that also applies must keep the call virtual"
    );
}

// ============================================================================
// 5. Adversarial review regression tests (P0 & P1)
// ============================================================================

fn sig_with_type_params(names: &[&str]) -> RuntimeSignature {
    RuntimeSignature {
        param_names: vec![],
        param_types: vec![],
        param_has_default: vec![],
        return_type: TyTemplate::Int,
        throws_type: TyTemplate::Never,
        docstring: None,
        display_type_params: names.iter().map(|s| (*s).to_owned()).collect(),
        type_param_names: names.iter().map(|s| (*s).to_owned()).collect(),
        generic_param_bounds: vec![vec![]; names.len()],
        display_param_types: vec![],
        display_return_type: "int".to_owned(),
    }
}

#[test]
fn p0_compacted_effect_param_and_scoped_let_type_substitution() {
    // Callee 0: `[T@0, __effect_param_0@1, U@2, V@3]` compacted to
    // `type_param_names = ["T", "U", "V"]`. Local `u_val` has `ParamTy(2, "U")` —
    // must substitute to slot 1 (String), NOT slot 2 (Bool)!
    // Callee 1: has `type_param_names = ["T"]` and a local with scoped
    // `ParamTy(SCOPED_PARAM_BIT | 0, "T")` — must NOT bind to declared `T` and
    // must refuse to inline!
    let meta = make_meta("pkg");
    let mut module = empty_module(&meta);
    module.files.push("main.baml".to_owned());
    module.file_line_starts.push(vec![0]);

    let compacted_body = MirFunctionBody {
        blocks: vec![simple_block(
            0,
            vec![stmt(StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::TypeTag(Place::Local(Local(1))),
            })],
            Terminator::Return,
        )],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(
                Some("u_val"),
                RuntimeTy::TypeVar(ParamTy::new(2, Name::new("U"))),
            ),
        ],
        captures: Vec::new(),
    };
    let mut compacted_fn = mir_func(0, compacted_body);
    compacted_fn.signature = Some(sig_with_type_params(&["T", "U", "V"]));

    let scoped_body = MirFunctionBody {
        blocks: vec![simple_block(
            0,
            vec![stmt(StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::Use(Operand::Constant(Constant::Int(2))),
            })],
            Terminator::Return,
        )],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(
                Some("scoped_t"),
                RuntimeTy::TypeVar(ParamTy::new(SCOPED_PARAM_BIT, Name::new("T"))),
            ),
        ],
        captures: Vec::new(),
    };
    let mut scoped_fn = mir_func(0, scoped_body);
    scoped_fn.signature = Some(sig_with_type_params(&["T"]));

    // Caller: calls `compacted_fn<int, string, bool>()` and `scoped_fn<int>()`.
    let caller_body = MirFunctionBody {
        blocks: vec![
            simple_block(
                0,
                vec![
                    stmt(StatementKind::Assign {
                        destination: Place::Local(Local(1)),
                        value: Rvalue::LoadType {
                            template: TyTemplate::Int,
                            scoped_ty: None,
                        },
                    }),
                    stmt(StatementKind::Assign {
                        destination: Place::Local(Local(2)),
                        value: Rvalue::LoadType {
                            template: TyTemplate::String,
                            scoped_ty: None,
                        },
                    }),
                    stmt(StatementKind::Assign {
                        destination: Place::Local(Local(3)),
                        value: Rvalue::LoadType {
                            template: TyTemplate::Bool,
                            scoped_ty: None,
                        },
                    }),
                ],
                Terminator::Call {
                    has_trace: false,
                    callee: Operand::Constant(Constant::Function(FuncId::new(0))),
                    args: vec![
                        Operand::Copy(Place::Local(Local(1))),
                        Operand::Copy(Place::Local(Local(2))),
                        Operand::Copy(Place::Local(Local(3))),
                    ],
                    ntypeargs: 3,
                    destination: Place::Local(Local(4)),
                    target: BlockId(1),
                    unwind: None,
                },
            ),
            simple_block(
                1,
                vec![],
                Terminator::Call {
                    has_trace: false,
                    callee: Operand::Constant(Constant::Function(FuncId::new(1))),
                    args: vec![Operand::Copy(Place::Local(Local(1)))],
                    ntypeargs: 1,
                    destination: Place::Local(Local(5)),
                    target: BlockId(2),
                    unwind: None,
                },
            ),
            simple_block(
                2,
                vec![stmt(StatementKind::Assign {
                    destination: Place::Local(Local(0)),
                    value: Rvalue::BinaryOp {
                        op: BinOp::Add,
                        kind: OperandKind::Int,
                        left: Operand::Copy(Place::Local(Local(4))),
                        right: Operand::Copy(Place::Local(Local(5))),
                    },
                })],
                Terminator::Return,
            ),
        ],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(None, RuntimeTy::Type),
            local_decl(None, RuntimeTy::Type),
            local_decl(None, RuntimeTy::Type),
            local_decl(Some("r1"), RuntimeTy::Int),
            local_decl(Some("r2"), RuntimeTy::Int),
        ],
        captures: Vec::new(),
    };

    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("compacted"))),
        file: Some(BcuFileId(0)),
        body: compacted_fn,
    });
    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("scoped"))),
        file: Some(BcuFileId(0)),
        body: scoped_fn,
    });
    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("caller"))),
        file: Some(BcuFileId(0)),
        body: mir_func(0, caller_body),
    });

    let inputs = [MirPackageInput {
        display_name: Name::new("pkg"),
        kind: PackageKind::Ordinary,
        edges: vec![],
        meta: &meta,
        module: &module,
    }];

    let mut program = link(&inputs, PackageIdx(0)).expect("link");
    optimize(&mut program, OptLevel::Two);
    program.validate().expect("validated");

    let caller = &program.func(FuncId::new(2)).1.body;
    // Only `compacted` (FuncId(0)) was inlined; `scoped` (FuncId(1)) was NOT!
    assert_eq!(caller.inline_scopes.len(), 1);
    assert_eq!(
        caller.inline_scopes[0].callee,
        InlineCallee::Func(FuncId::new(0))
    );

    let MirFunctionKind::Bytecode(body) = &caller.kind else {
        panic!("expected bytecode");
    };
    let u_local = body
        .locals
        .iter()
        .find(|l| l.name.as_ref().is_some_and(|n| n.as_str() == "u_val"))
        .expect("u_val local present");
    assert_eq!(
        u_local.ty,
        RuntimeTy::String,
        "U@2 must substitute to slot 1 (String), not slot 2 (Bool)"
    );
    assert!(
        body.blocks.iter().any(|b| matches!(
            b.terminator,
            Some(Terminator::Call {
                callee: Operand::Constant(Constant::Function(id)),
                ..
            }) if id == FuncId::new(1)
        )),
        "scoped let-type callee must remain a Call"
    );
}

#[test]
fn p0_devirtualize_does_not_cross_landing_pad_or_unwind_edge() {
    let meta = make_meta("pkg");
    let mut module = empty_module(&meta);
    module.files.push("main.baml".to_owned());
    module.file_line_starts.push(vec![0]);

    let show_id = module.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("Show"),
        decl: interface_decl(
            vec![],
            vec![("val", vec![RuntimeTy::Unknown], RuntimeTy::Int, None)],
        ),
    });
    let widget_id = module.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("Widget"),
        decl: class_decl(vec![], vec![]),
    });
    let impl_key = ImplKey {
        interface: show_id,
        for_ty_pattern: TyTemplate::Class(widget_id, Box::new([])),
        interface_args: vec![],
        generic_param_bounds: vec![],
    };
    let widget_val = module.funcs.push_local(LocalFunc {
        key: FuncKey::ImplMethod {
            slot: DepSlot::SELF,
            impl_key: Box::new(impl_key),
            name: Name::new("val"),
        },
        file: Some(BcuFileId(0)),
        body: mir_func(
            1,
            MirFunctionBody {
                blocks: vec![simple_block(
                    0,
                    vec![stmt(StatementKind::Assign {
                        destination: Place::Local(Local(0)),
                        value: Rvalue::Use(Operand::Constant(Constant::Int(1))),
                    })],
                    Terminator::Return,
                )],
                entry: BlockId(0),
                locals: vec![
                    local_decl(None, RuntimeTy::Int),
                    local_decl(Some("self"), RuntimeTy::Class(widget_id, Box::new([]))),
                ],
                captures: Vec::new(),
            },
        ),
    });
    module.impl_rules.push(ImplRule {
        interface: show_id,
        for_ty_pattern: TyTemplate::Class(widget_id, Box::new([])),
        generic_param_bounds: vec![],
        interface_args: vec![],
        interface_assoc: vec![],
        generic_arity: 0,
        methods: vec![(Name::new("val"), widget_val)],
        field_links: Box::new([]),
    });

    let show_iface = TyTemplateInterface {
        name: show_id,
        generics: Box::new([]),
        associated_types: Box::new([]),
    };

    // Case A: block 0 unwinds to handler block 1; block 0 also writes `Local(1) = Widget`,
    // and `Local(1)` is a parameter (so `only_class` won't fire either). Walking across
    // the unwind edge from block 1 back to block 0 would unsoundly see `Widget`!
    let mut b0_a = simple_block(
        0,
        vec![stmt(StatementKind::Assign {
            destination: Place::Local(Local(1)),
            value: Rvalue::Aggregate {
                kind: AggregateKind::Class {
                    class: widget_id,
                    type_arg_templates: vec![],
                    finalizable: false,
                },
                fields: vec![],
            },
        })],
        Terminator::Return,
    );
    b0_a.unwind = Some(BlockId(1));
    let mut b1_a = simple_block(
        1,
        vec![],
        Terminator::VirtualCall {
            has_trace: false,
            layout: CallLayout::positional(1),
            iface: show_iface.clone(),
            method: "val".to_owned(),
            args: vec![Operand::Copy(Place::Local(Local(1)))],
            ntypeargs: 0,
            self_arg: 0,
            destination: Place::Local(Local(0)),
            target: BlockId(2),
            unwind: None,
        },
    );
    b1_a.landing = Some(Landing {
        error_local: Local(2),
        context_local: Local(3),
    });
    let case_a_body = MirFunctionBody {
        blocks: vec![b0_a, b1_a, simple_block(2, vec![], Terminator::Return)],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("x"), RuntimeTy::Unknown),
            local_decl(Some("err"), RuntimeTy::Unknown),
            local_decl(Some("ctx"), RuntimeTy::Unknown),
        ],
        captures: Vec::new(),
    };

    // Case B: block 0 writes `Local(1) = Widget` and jumps normally to block 1,
    // whose landing pad overwrites `error_local = Local(1)`. Tracing back across
    // the landing pad must stop!
    let b0_b = simple_block(
        0,
        vec![stmt(StatementKind::Assign {
            destination: Place::Local(Local(1)),
            value: Rvalue::Aggregate {
                kind: AggregateKind::Class {
                    class: widget_id,
                    type_arg_templates: vec![],
                    finalizable: false,
                },
                fields: vec![],
            },
        })],
        Terminator::Goto { target: BlockId(1) },
    );
    let mut b1_b = simple_block(
        1,
        vec![],
        Terminator::VirtualCall {
            has_trace: false,
            layout: CallLayout::positional(1),
            iface: show_iface,
            method: "val".to_owned(),
            args: vec![Operand::Copy(Place::Local(Local(1)))],
            ntypeargs: 0,
            self_arg: 0,
            destination: Place::Local(Local(0)),
            target: BlockId(2),
            unwind: None,
        },
    );
    b1_b.landing = Some(Landing {
        error_local: Local(1),
        context_local: Local(2),
    });
    let case_b_body = MirFunctionBody {
        blocks: vec![b0_b, b1_b, simple_block(2, vec![], Terminator::Return)],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(Some("err"), RuntimeTy::Unknown),
            local_decl(Some("ctx"), RuntimeTy::Unknown),
        ],
        captures: Vec::new(),
    };

    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("case_unwind"))),
        file: Some(BcuFileId(0)),
        body: mir_func(1, case_a_body),
    });
    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("case_landing"))),
        file: Some(BcuFileId(0)),
        body: mir_func(0, case_b_body),
    });

    let inputs = [MirPackageInput {
        display_name: Name::new("pkg"),
        kind: PackageKind::Ordinary,
        edges: vec![],
        meta: &meta,
        module: &module,
    }];

    let mut program = link(&inputs, PackageIdx(0)).expect("link");
    optimize(&mut program, OptLevel::Two);
    program.validate().expect("validated");

    for func_idx in [1u32, 2u32] {
        let MirFunctionKind::Bytecode(body) = &program.func(FuncId::new(func_idx)).1.body.kind
        else {
            panic!("expected bytecode");
        };
        assert!(
            body.blocks
                .iter()
                .any(|b| matches!(b.terminator, Some(Terminator::VirtualCall { .. }))),
            "func {func_idx} must NOT devirtualize across unwind/landing pad"
        );
    }
}

#[test]
fn p0_traced_declaration_hook_is_not_inlined_into() {
    let meta = make_meta("pkg");
    let mut module = empty_module(&meta);
    module.files.push("main.baml".to_owned());
    module.file_line_starts.push(vec![0]);

    // Func 0: tiny helper
    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("helper"))),
        file: Some(BcuFileId(0)),
        body: mir_func(
            0,
            MirFunctionBody {
                blocks: vec![simple_block(
                    0,
                    vec![stmt(StatementKind::Assign {
                        destination: Place::Local(Local(0)),
                        value: Rvalue::Use(Operand::Constant(Constant::Int(7))),
                    })],
                    Terminator::Return,
                )],
                entry: BlockId(0),
                locals: vec![local_decl(None, RuntimeTy::Int)],
                captures: Vec::new(),
            },
        ),
    });

    let make_traced_caller = |hook_stmt: Statement| MirFunctionBody {
        blocks: vec![
            simple_block(
                0,
                vec![hook_stmt],
                Terminator::Call {
                    has_trace: false,
                    callee: Operand::Constant(Constant::Function(FuncId::new(0))),
                    args: vec![],
                    ntypeargs: 0,
                    destination: Place::Local(Local(0)),
                    target: BlockId(1),
                    unwind: None,
                },
            ),
            simple_block(1, vec![], Terminator::Return),
        ],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(None, RuntimeTy::Unknown),
        ],
        captures: Vec::new(),
    };

    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("apply_hook"))),
        file: Some(BcuFileId(0)),
        body: mir_func(
            0,
            make_traced_caller(stmt(StatementKind::Intrinsic {
                op: IntrinsicOp::ApplyTraceHook,
                args: vec![Operand::Constant(Constant::Null)],
            })),
        ),
    });
    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("builtin_hook"))),
        file: Some(BcuFileId(0)),
        body: mir_func(
            0,
            make_traced_caller(stmt(StatementKind::Intrinsic {
                op: IntrinsicOp::BuiltinTraceHook(BuiltinTraceHook::Span),
                args: vec![],
            })),
        ),
    });
    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("hook_settings"))),
        file: Some(BcuFileId(0)),
        body: mir_func(
            0,
            make_traced_caller(stmt(StatementKind::Assign {
                destination: Place::Local(Local(1)),
                value: Rvalue::TraceHookSettings {
                    with_settings: true,
                },
            })),
        ),
    });

    let inputs = [MirPackageInput {
        display_name: Name::new("pkg"),
        kind: PackageKind::Ordinary,
        edges: vec![],
        meta: &meta,
        module: &module,
    }];

    let mut program = link(&inputs, PackageIdx(0)).expect("link");
    optimize(&mut program, OptLevel::Two);
    program.validate().expect("validated");

    for id in [1u32, 2, 3] {
        let f = &program.func(FuncId::new(id)).1.body;
        assert!(
            f.inline_scopes.is_empty(),
            "traced caller {id} must NOT inline helper"
        );
    }
}

#[test]
fn p1_impl_key_union_and_assoc_order_canonicalization() {
    // Package A exports ImplMethod with Union([A, B]) and bound.assoc [("Z", Int), ("A", String)].
    // Package B imports ImplMethod with reversed Union([B, A]) and bound.assoc [("A", String), ("Z", Int)].
    let a_meta = make_meta("pkg_a");
    let mut a_mod = empty_module(&a_meta);
    a_mod.files.push("a.baml".to_owned());
    a_mod.file_line_starts.push(vec![0]);

    let iface_id = a_mod.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("Iface"),
        decl: interface_decl(vec![], vec![]),
    });
    let bound_iface_id = a_mod.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("Bound"),
        decl: interface_decl(vec![], vec![]),
    });
    let cls_a = a_mod.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("Alpha"),
        decl: class_decl(vec![], vec![]),
    });
    let cls_b = a_mod.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("Beta"),
        decl: class_decl(vec![], vec![]),
    });

    let a_impl_key = ImplKey {
        interface: iface_id,
        for_ty_pattern: TyTemplate::Union(Box::new([
            TyTemplate::Class(cls_a, Box::new([])),
            TyTemplate::Class(cls_b, Box::new([])),
        ])),
        interface_args: vec![],
        generic_param_bounds: vec![vec![RuntimeInterfaceBound {
            interface: bound_iface_id,
            args: vec![],
            assoc: vec![
                (Name::new("Z"), TyTemplate::Int),
                (Name::new("A"), TyTemplate::String),
            ],
        }]],
    };
    a_mod.funcs.push_local(LocalFunc {
        key: FuncKey::ImplMethod {
            slot: DepSlot::SELF,
            impl_key: Box::new(a_impl_key),
            name: Name::new("run"),
        },
        file: Some(BcuFileId(0)),
        body: mir_func(
            0,
            MirFunctionBody {
                blocks: vec![simple_block(0, vec![], Terminator::Return)],
                entry: BlockId(0),
                locals: vec![local_decl(None, RuntimeTy::Null)],
                captures: Vec::new(),
            },
        ),
    });

    // Package B imports the exact same ImplMethod with reversed union & assoc orders!
    let b_meta = make_meta("pkg_b");
    let mut b_mod = empty_module(&b_meta);
    b_mod.files.push("b.baml".to_owned());
    b_mod.file_line_starts.push(vec![0]);
    b_mod.dependencies.push(Locator::Direct {
        edge: Name::new("pkg_a"),
        digest: a_meta.payload_digest(),
    });
    let b_iface = b_mod
        .type_defs
        .push_import(TypeDefRef::new(WireName::qualified(
            DepSlot(1),
            vec![],
            Name::new("Iface"),
        )));
    let b_bound = b_mod
        .type_defs
        .push_import(TypeDefRef::new(WireName::qualified(
            DepSlot(1),
            vec![],
            Name::new("Bound"),
        )));
    let b_cls_b = b_mod
        .type_defs
        .push_import(TypeDefRef::new(WireName::qualified(
            DepSlot(1),
            vec![],
            Name::new("Beta"),
        )));
    let b_cls_a = b_mod
        .type_defs
        .push_import(TypeDefRef::new(WireName::qualified(
            DepSlot(1),
            vec![],
            Name::new("Alpha"),
        )));

    b_mod.funcs.push_import(FuncKey::ImplMethod {
        slot: DepSlot(1),
        impl_key: Box::new(ImplKey {
            interface: b_iface,
            for_ty_pattern: TyTemplate::Union(Box::new([
                TyTemplate::Class(b_cls_b, Box::new([])),
                TyTemplate::Class(b_cls_a, Box::new([])),
            ])),
            interface_args: vec![],
            generic_param_bounds: vec![vec![RuntimeInterfaceBound {
                interface: b_bound,
                args: vec![],
                assoc: vec![
                    (Name::new("A"), TyTemplate::String),
                    (Name::new("Z"), TyTemplate::Int),
                ],
            }]],
        }),
        name: Name::new("run"),
    });

    let inputs = [
        MirPackageInput {
            display_name: Name::new("pkg_a"),
            kind: PackageKind::Ordinary,
            edges: vec![],
            meta: &a_meta,
            module: &a_mod,
        },
        MirPackageInput {
            display_name: Name::new("pkg_b"),
            kind: PackageKind::Ordinary,
            edges: vec![PackageEdge {
                name: Name::new("pkg_a"),
                target: PackageIdx(0),
            }],
            meta: &b_meta,
            module: &b_mod,
        },
    ];

    let program = link(&inputs, PackageIdx(1)).expect("reversed union & assoc ImplKey must link");
    program.validate().expect("validated");
}

#[test]
fn p1_union_normalization_and_ground_projection_reduction_in_inline() {
    let meta = make_meta("pkg");
    let mut module = empty_module(&meta);
    module.files.push("main.baml".to_owned());
    module.file_line_starts.push(vec![0]);

    let has_item = module.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("HasItem"),
        decl: interface_decl(vec![], vec![]),
    });
    let bag = module.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("Bag"),
        decl: class_decl(vec![], vec![]),
    });
    let empty_cls = module.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("Empty"),
        decl: class_decl(vec![], vec![]),
    });

    // `implements HasItem for Bag { type Item = string }`
    module.impl_rules.push(ImplRule {
        interface: has_item,
        for_ty_pattern: TyTemplate::Class(bag, Box::new([])),
        generic_param_bounds: vec![],
        interface_args: vec![],
        interface_assoc: vec![(Name::new("Item"), TyTemplate::String)],
        generic_arity: 0,
        methods: vec![],
        field_links: Box::new([]),
    });

    // Callee 0: `f<T>()` has:
    //   local `u`: `Union([TypeVar(T), Never, Union([Class(Bag), Never])])` -> normalizes to `Class(Bag)` when T = Bag!
    //   local `proj`: `(TypeVar(T) as HasItem).Item` -> reduces to `String` when T = Bag, fails (bails out) when T = Empty!
    let callee_body = MirFunctionBody {
        blocks: vec![simple_block(
            0,
            vec![
                stmt(StatementKind::Assign {
                    destination: Place::Local(Local(3)),
                    value: Rvalue::TypeTag(Place::Local(Local(1))),
                }),
                stmt(StatementKind::Assign {
                    destination: Place::Local(Local(4)),
                    value: Rvalue::TypeTag(Place::Local(Local(2))),
                }),
                stmt(StatementKind::Assign {
                    destination: Place::Local(Local(0)),
                    value: Rvalue::BinaryOp {
                        op: BinOp::Add,
                        kind: OperandKind::Int,
                        left: Operand::Copy(Place::Local(Local(3))),
                        right: Operand::Copy(Place::Local(Local(4))),
                    },
                }),
            ],
            Terminator::Return,
        )],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(
                Some("u"),
                RuntimeTy::Union(Box::new([
                    RuntimeTy::TypeVar(ParamTy::new(0, Name::new("T"))),
                    RuntimeTy::Never,
                    RuntimeTy::Union(Box::new([
                        RuntimeTy::Class(bag, Box::new([])),
                        RuntimeTy::Never,
                    ])),
                ])),
            ),
            local_decl(
                Some("proj"),
                RuntimeTy::AssociatedTypeProjection {
                    base: Box::new(RuntimeTy::TypeVar(ParamTy::new(0, Name::new("T")))),
                    interface: Box::new(RuntimeInterface::new(
                        has_item,
                        Box::new([]),
                        Box::new([]),
                    )),
                    member: Name::new("Item"),
                },
            ),
            local_decl(None, RuntimeTy::Int),
            local_decl(None, RuntimeTy::Int),
        ],
        captures: Vec::new(),
    };
    let mut callee_fn = mir_func(0, callee_body);
    callee_fn.signature = Some(sig_with_type_params(&["T"]));

    // Caller 1: calls `f<Bag>()` -> inlines with normalized union `Class(Bag)` and reduced projection `String`!
    // Caller 2: calls `f<Empty>()` -> ground projection unreducible -> refuses to inline!
    let make_caller = |ty: TyTemplate| MirFunctionBody {
        blocks: vec![
            simple_block(
                0,
                vec![stmt(StatementKind::Assign {
                    destination: Place::Local(Local(1)),
                    value: Rvalue::LoadType {
                        template: ty,
                        scoped_ty: None,
                    },
                })],
                Terminator::Call {
                    has_trace: false,
                    callee: Operand::Constant(Constant::Function(FuncId::new(0))),
                    args: vec![Operand::Copy(Place::Local(Local(1)))],
                    ntypeargs: 1,
                    destination: Place::Local(Local(0)),
                    target: BlockId(1),
                    unwind: None,
                },
            ),
            simple_block(1, vec![], Terminator::Return),
        ],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            local_decl(None, RuntimeTy::Type),
        ],
        captures: Vec::new(),
    };

    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("f"))),
        file: Some(BcuFileId(0)),
        body: callee_fn,
    });
    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("call_bag"))),
        file: Some(BcuFileId(0)),
        body: mir_func(0, make_caller(TyTemplate::Class(bag, Box::new([])))),
    });
    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("call_empty"))),
        file: Some(BcuFileId(0)),
        body: mir_func(0, make_caller(TyTemplate::Class(empty_cls, Box::new([])))),
    });

    let inputs = [MirPackageInput {
        display_name: Name::new("pkg"),
        kind: PackageKind::Ordinary,
        edges: vec![],
        meta: &meta,
        module: &module,
    }];

    let mut program = link(&inputs, PackageIdx(0)).expect("link");
    optimize(&mut program, OptLevel::Two);
    program.validate().expect("validated");

    // `call_bag` inlined `f`: `u` normalized to `Class(bag)`, `proj` reduced to `String`!
    let call_bag = &program.func(FuncId::new(1)).1.body;
    assert_eq!(call_bag.inline_scopes.len(), 1);
    let MirFunctionKind::Bytecode(bag_body) = &call_bag.kind else {
        panic!("expected bytecode");
    };
    let u_local = bag_body
        .locals
        .iter()
        .find(|l| l.name.as_ref().is_some_and(|n| n.as_str() == "u"))
        .expect("u local");
    assert_eq!(u_local.ty, RuntimeTy::Class(bag, Box::new([])));
    let proj_local = bag_body
        .locals
        .iter()
        .find(|l| l.name.as_ref().is_some_and(|n| n.as_str() == "proj"))
        .expect("proj local");
    assert_eq!(proj_local.ty, RuntimeTy::String);

    // `call_empty` did NOT inline `f` because `(Empty as HasItem).Item` cannot reduce!
    let call_empty = &program.func(FuncId::new(2)).1.body;
    assert!(
        call_empty.inline_scopes.is_empty(),
        "unreducible ground projection must prevent inlining"
    );
}

#[test]
fn p1_optional_arg_inlining_folds_constant_bool_branch_and_eliminates_take() {
    let meta = make_meta("pkg");
    let mut module = empty_module(&meta);
    module.files.push("main.baml".to_owned());
    module.file_line_starts.push(vec![0]);

    // Func 0: `with_default(y: int = 42) -> int`
    //   bb0: `_2 = IsOmitted(_1); Branch(_2, then=bb1, else=bb2)`
    //   bb1 (omitted): `_0 = 42; Return`
    //   bb2 (passed):  `_0 = Take(_1); Return`
    let mut opt_param = local_decl(Some("y"), RuntimeTy::Int);
    opt_param.maybe_omitted = true;
    let callee_body = MirFunctionBody {
        blocks: vec![
            simple_block(
                0,
                vec![stmt(StatementKind::Assign {
                    destination: Place::Local(Local(2)),
                    value: Rvalue::IsOmitted(Place::Local(Local(1))),
                })],
                Terminator::Branch {
                    condition: Operand::Copy(Place::Local(Local(2))),
                    then_block: BlockId(1),
                    else_block: BlockId(2),
                },
            ),
            simple_block(
                1,
                vec![stmt(StatementKind::Assign {
                    destination: Place::Local(Local(0)),
                    value: Rvalue::Use(Operand::Constant(Constant::Int(42))),
                })],
                Terminator::Return,
            ),
            simple_block(
                2,
                vec![stmt(StatementKind::Assign {
                    destination: Place::Local(Local(0)),
                    value: Rvalue::Take(Place::Local(Local(1))),
                })],
                Terminator::Return,
            ),
        ],
        entry: BlockId(0),
        locals: vec![
            local_decl(None, RuntimeTy::Int),
            opt_param,
            local_decl(None, RuntimeTy::Bool),
        ],
        captures: Vec::new(),
    };
    let mut callee_fn = mir_func(1, callee_body);
    callee_fn.layout = CallLayout(vec![Some(Name::new("y"))]);

    // Func 1: `caller() -> int { with_default(<omitted>) }`
    let caller_body = MirFunctionBody {
        blocks: vec![
            simple_block(
                0,
                vec![],
                Terminator::Call {
                    has_trace: false,
                    callee: Operand::Constant(Constant::Function(FuncId::new(0))),
                    args: vec![Operand::Constant(Constant::OmittedArg)],
                    ntypeargs: 0,
                    destination: Place::Local(Local(0)),
                    target: BlockId(1),
                    unwind: None,
                },
            ),
            simple_block(1, vec![], Terminator::Return),
        ],
        entry: BlockId(0),
        locals: vec![local_decl(None, RuntimeTy::Int)],
        captures: Vec::new(),
    };

    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("with_default"))),
        file: Some(BcuFileId(0)),
        body: callee_fn,
    });
    module.funcs.push_local(LocalFunc {
        key: FuncKey::Free(WireName::own(vec![], Name::new("caller"))),
        file: Some(BcuFileId(0)),
        body: mir_func(0, caller_body),
    });

    let inputs = [MirPackageInput {
        display_name: Name::new("pkg"),
        kind: PackageKind::Ordinary,
        edges: vec![],
        meta: &meta,
        module: &module,
    }];

    let mut program = link(&inputs, PackageIdx(0)).expect("link");
    optimize(&mut program, OptLevel::Two);
    program.validate().expect("validated");

    let caller = &program.func(FuncId::new(1)).1.body;
    assert_eq!(caller.inline_scopes.len(), 1);
    let MirFunctionKind::Bytecode(body) = &caller.kind else {
        panic!("expected bytecode");
    };
    // Constant-bool Branch folded -> dead Take arm pruned!
    assert!(
        body.blocks
            .iter()
            .all(|b| !matches!(b.terminator, Some(Terminator::Branch { .. }))),
        "expected constant-bool Branch to fold into Goto"
    );
    // The unassigned `y` local must not be read anywhere in surviving blocks!
    let y_local_idx = body
        .locals
        .iter()
        .position(|l| l.name.as_ref().is_some_and(|n| n.as_str() == "y"));
    if let Some(y_idx) = y_local_idx {
        let uses = crate::optimize::count_local_uses(body);
        assert_eq!(
            uses[y_idx], 0,
            "unassigned optional parameter must have zero reads after Take arm pruning"
        );
    }
    // Surviving code assigns Int(42).
    assert!(body.blocks.iter().any(|b| {
        b.statements.iter().any(|s| {
            matches!(
                s.kind,
                StatementKind::Assign {
                    value: Rvalue::Use(Operand::Constant(Constant::Int(42))),
                    ..
                }
            )
        })
    }));
}

#[test]
fn negative_transitive_dependency_digest_mismatch() {
    let leaf_meta = make_meta("leaf");
    let leaf_mod = empty_module(&leaf_meta);

    let mid_meta = make_meta("mid");
    let mut mid_mod = empty_module(&mid_meta);
    mid_mod.dependencies.push(Locator::Direct {
        edge: Name::new("leaf"),
        digest: leaf_meta.payload_digest(),
    });

    let app_meta = make_meta("app");
    let mut app_mod = empty_module(&app_meta);
    app_mod.dependencies.push(Locator::Direct {
        edge: Name::new("mid"),
        digest: mid_meta.payload_digest(),
    });
    // Record a stale digest for transitive dependency `leaf`.
    app_mod
        .dependencies
        .push(Locator::Transitive { digest: [0xEE; 32] });

    let pkg = |name: &str, edges, meta, module| MirPackageInput {
        display_name: Name::new(name),
        kind: PackageKind::Ordinary,
        edges,
        meta,
        module,
    };
    let inputs = [
        pkg("leaf", vec![], &leaf_meta, &leaf_mod),
        pkg(
            "mid",
            vec![PackageEdge {
                name: Name::new("leaf"),
                target: PackageIdx(0),
            }],
            &mid_meta,
            &mid_mod,
        ),
        pkg(
            "app",
            vec![PackageEdge {
                name: Name::new("mid"),
                target: PackageIdx(1),
            }],
            &app_meta,
            &app_mod,
        ),
    ];

    let err = link(&inputs, PackageIdx(2)).unwrap_err();
    assert!(
        matches!(
            err,
            MirLinkError::MissingTransitiveDependency {
                slot: 2,
                digest,
                ..
            } if digest == [0xEE; 32]
        ),
        "expected MissingTransitiveDependency for stale transitive digest, got {err:?}"
    );

    // Two distinct reachable packages with identical `.bmeta` digests must fail
    // with `AmbiguousTransitiveDependency` instead of silently picking the first.
    let leaf_digest = leaf_meta.payload_digest();
    let mut mid2_mod = empty_module(&mid_meta);
    mid2_mod.dependencies = vec![
        Locator::Direct {
            edge: Name::new("leaf_a"),
            digest: leaf_digest,
        },
        Locator::Direct {
            edge: Name::new("leaf_b"),
            digest: leaf_digest,
        },
    ];
    let mut app_ambig = empty_module(&app_meta);
    app_ambig.dependencies = vec![
        Locator::Direct {
            edge: Name::new("mid"),
            digest: mid_meta.payload_digest(),
        },
        Locator::Transitive {
            digest: leaf_digest,
        },
    ];
    let ambig_inputs = [
        pkg("leaf_a", vec![], &leaf_meta, &leaf_mod),
        pkg("leaf_b", vec![], &leaf_meta, &leaf_mod),
        pkg(
            "mid",
            vec![
                PackageEdge {
                    name: Name::new("leaf_a"),
                    target: PackageIdx(0),
                },
                PackageEdge {
                    name: Name::new("leaf_b"),
                    target: PackageIdx(1),
                },
            ],
            &mid_meta,
            &mid2_mod,
        ),
        pkg(
            "app",
            vec![PackageEdge {
                name: Name::new("mid"),
                target: PackageIdx(2),
            }],
            &app_meta,
            &app_ambig,
        ),
    ];
    assert!(matches!(
        link(&ambig_inputs, PackageIdx(3)),
        Err(MirLinkError::AmbiguousTransitiveDependency { slot: 2, digest, .. }) if digest == leaf_digest
    ));
}

#[test]
fn diamond_dependency_unifies_on_single_package_and_digest() {
    let d_meta = make_meta("leaf_d");
    let mut d_mod = empty_module(&d_meta);
    d_mod.type_defs.push_local(LocalTypeDef {
        namespace: vec![],
        name: Name::new("Token"),
        decl: LocalTypeDecl::Class(LocalClassDecl {
            fields: vec![],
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
            generic_param_count: 0,
            methods: vec![],
            cleanup: None,
        }),
    });
    let d_digest = d_meta.payload_digest();

    let b_meta = make_meta("pkg_b");
    let b_mod = empty_module(&b_meta);

    let c_meta = make_meta("pkg_c");
    let mut c_mod = empty_module(&c_meta);
    c_mod.dependencies.push(Locator::Direct {
        edge: Name::new("d_from_c"),
        digest: d_digest,
    });
    c_mod
        .type_defs
        .push_import(TypeDefRef::new(WireName::qualified(
            DepSlot(1),
            vec![],
            Name::new("Token"),
        )));

    // Put Transitive BEFORE Direct slots and give `b` no edge to `d` at all.
    let a_meta = make_meta("pkg_a");
    let mut a_mod = empty_module(&a_meta);
    a_mod.dependencies = vec![
        Locator::Transitive { digest: d_digest },
        Locator::Direct {
            edge: Name::new("b"),
            digest: b_meta.payload_digest(),
        },
        Locator::Direct {
            edge: Name::new("c"),
            digest: c_meta.payload_digest(),
        },
    ];
    a_mod
        .type_defs
        .push_import(TypeDefRef::new(WireName::qualified(
            DepSlot(1),
            vec![],
            Name::new("Token"),
        )));

    let pkg = |name: &str, edges, meta, module| MirPackageInput {
        display_name: Name::new(name),
        kind: PackageKind::Ordinary,
        edges,
        meta,
        module,
    };
    let inputs = [
        pkg("leaf_d", vec![], &d_meta, &d_mod),
        pkg("pkg_b", vec![], &b_meta, &b_mod),
        pkg(
            "pkg_c",
            vec![PackageEdge {
                name: Name::new("d_from_c"),
                target: PackageIdx(0),
            }],
            &c_meta,
            &c_mod,
        ),
        pkg(
            "pkg_a",
            vec![
                PackageEdge {
                    name: Name::new("b"),
                    target: PackageIdx(1),
                },
                PackageEdge {
                    name: Name::new("c"),
                    target: PackageIdx(2),
                },
            ],
            &a_meta,
            &a_mod,
        ),
    ];

    let program = link(&inputs, PackageIdx(3)).expect("diamond link succeeds purely by digest");
    assert_eq!(program.package(PackageIdx(0)).meta_digest, d_digest);
    assert_eq!(program.type_defs.len(), 1);
}
