//! Round-trip, digest and validation tests for [`BcuModule`].

use baml_base::{LangPackage, Name};
use baml_type::{
    BuiltinKind, CallLayout, ClassCrossing, WireName,
    wire::{DepSlot, Locator},
};
use num_bigint::BigInt;

use crate::{
    BcuFileId, BcuModule, BcuSpan, BcuValidationError, COMPILER_VERSION, FuncId, FuncKey,
    GlobalId, GlobalRef, LocalClassDecl, LocalClassField, LocalEnumDecl, LocalEnumVariant,
    LocalFunc, LocalGlobal, LocalInterfaceDecl, LocalInterfaceField, LocalInterfaceMethod,
    LocalTypeDecl, LocalTypeDef, SymbolTable, TypeDefId, TypeDefRef,
    mir::{
        AggregateKind, AllocHeapOp, BasicBlock, BinOp, BlockId, BuiltinTraceHook, CallHeapOp,
        CellId, Constant, FunctionOrigin, ImplKey, ImplRule, InlineCallee, InlineHeapOp,
        InlineScope, InlineScopeId, IntrinsicOp, Landing, Local, LocalDecl, MirFunction,
        MirFunctionBody, MirFunctionKind, Operand, OperandKind, Place, RealizedTy,
        RuntimeInterface, RuntimeInterfaceBound, RuntimeSignature, RuntimeTy, Rvalue,
        Statement, StatementKind, SwitchKey, SyntheticKind, Terminator, TyTemplate,
        TyTemplateInterface, TypeTest, UnaryOp,
    },
};

fn empty_local(name: Option<&str>, ty: RuntimeTy) -> LocalDecl {
    LocalDecl {
        name: name.map(Name::new),
        ty,
        span: Some(BcuSpan::new(BcuFileId::new(0), 0, 10)),
        scope_span: Some(BcuSpan::new(BcuFileId::new(0), 0, 40)),
        is_captured: false,
        maybe_omitted: false,
        checked_unknown: false,
    }
}

fn sample_module() -> crate::BcuModuleTables {
    let mut type_defs = SymbolTable::new();
    let mut globals = SymbolTable::new();
    let mut funcs = SymbolTable::new();

    // Pre-allocate known IDs by pushing locals first, then imports.
    // TypeDefs:
    //   0: local class root.User (with method func 1, cleanup func 2)
    //   1: local enum root.ui.Color
    //   2: local interface root.Show (default func 3, structural_default func 4)
    //   3: local recursive type alias root.Json
    //   4: imported type http.Client (DepSlot(1))
    let user_id = TypeDefId::new(0);
    let color_id = TypeDefId::new(1);
    let show_id = TypeDefId::new(2);
    let json_id = TypeDefId::new(3);
    let http_client_id = TypeDefId::new(4);

    // Funcs:
    //   0: root.main (local bytecode with lambda, CFG, inline scope, constants)
    //   1: root.User.greet (local method)
    //   2: root.User.cleanup (local finalizer)
    //   3: root.Show.default.describe (local interface default)
    //   4: root._equals_default (local builtin with native_key)
    //   5: impl(root, int as root.Show).show (local impl method)
    //   6: init_global.root.ANSWER (local global initializer)
    //   7: root.init (local PackageInit)
    //   8: root.test_init (local TestInit)
    //   9: imported free function http.fetch (DepSlot(1))
    let main_fn = FuncId::new(0);
    let user_greet_fn = FuncId::new(1);
    let user_cleanup_fn = FuncId::new(2);
    let show_default_fn = FuncId::new(3);
    let builtin_eq_fn = FuncId::new(4);
    let impl_show_fn = FuncId::new(5);
    let global_init_fn = FuncId::new(6);
    let pkg_init_fn = FuncId::new(7);
    let test_init_fn = FuncId::new(8);
    let http_fetch_fn = FuncId::new(9);

    // Globals:
    //   0: local global root.ANSWER
    //   1: imported global http.TIMEOUT (DepSlot(1))
    let answer_global = GlobalId::new(0);
    let http_timeout_global = GlobalId::new(1);

    assert_eq!(
        type_defs.push_local(LocalTypeDef {
            namespace: Vec::new(),
            name: Name::new("User"),
            decl: LocalTypeDecl::Class(LocalClassDecl {
                fields: vec![
                    LocalClassField {
                        name: Name::new("name"),
                        ty: RuntimeTy::String,
                        template: TyTemplate::String,
                        description: Some("Display name".to_owned()),
                        alias: Some("user_name".to_owned()),
                        docstring: Some("User name field".to_owned()),
                        skip: false,
                        stream_done: true,
                        must_exist: true,
                        json_rename: Some("displayName".to_owned()),
                        json_flatten: false,
                        json_fallback: false,
                        json_omit_null: false,
                        redact: true,
                        tags: Vec::new(),
                    },
                    LocalClassField {
                        name: Name::new("item"),
                        ty: RuntimeTy::TypeVar(baml_type::ParamTy::new(0, Name::new("T"))),
                        template: TyTemplate::TypeArgRef(0),
                        description: None,
                        alias: None,
                        docstring: None,
                        skip: false,
                        stream_done: false,
                        must_exist: false,
                        json_rename: None,
                        json_flatten: false,
                        json_fallback: false,
                        json_omit_null: true,
                        redact: false,
                        tags: Vec::new(),
                    },
                ],
                description: Some("A user".to_owned()),
                alias: None,
                docstring: Some("User docstring".to_owned()),
                stream_done: false,
                redact: false,
                is_panic: false,
                declared_crossing: ClassCrossing::Fields,
                media: None,
                rust_type__vm_only: None,
                rust: None,
                generic_param_count: 1,
                methods: vec![
                    (Name::new("greet"), user_greet_fn),
                    (Name::new("cleanup"), user_cleanup_fn),
                ],
                cleanup: Some(user_cleanup_fn),
                tags: Vec::new(),
            }),
        }),
        user_id
    );

    assert_eq!(
        type_defs.push_local(LocalTypeDef {
            namespace: vec![Name::new("ui")],
            name: Name::new("Color"),
            decl: LocalTypeDecl::Enum(LocalEnumDecl {
                variants: vec![
                    LocalEnumVariant {
                        name: Name::new("Red"),
                        description: Some("Warm".to_owned()),
                        alias: Some("RED".to_owned()),
                        docstring: None,
                        skip: false,
                        json_rename: Some("red".to_owned()),
                        tags: Vec::new(),
                    },
                    LocalEnumVariant {
                        name: Name::new("Blue"),
                        description: None,
                        alias: None,
                        docstring: None,
                        skip: true,
                        json_rename: None,
                        tags: Vec::new(),
                    },
                ],
                description: Some("Palette".to_owned()),
                alias: None,
                docstring: None,
                tags: Vec::new(),
            }),
        }),
        color_id
    );

    assert_eq!(
        type_defs.push_local(LocalTypeDef {
            namespace: Vec::new(),
            name: Name::new("Show"),
            decl: LocalTypeDecl::Interface(LocalInterfaceDecl {
                args: Vec::new(),
                requires: Vec::new(),
                assoc: Vec::new(),
                in_class_only: false,
                fields: vec![LocalInterfaceField {
                    name: Name::new("label"),
                    ty: RuntimeTy::String,
                    docstring: Some("Label field".to_owned()),
                }],
                methods: vec![
                    LocalInterfaceMethod {
                        name: Name::new("show"),
                        args: Vec::new(),
                        kwargs: Vec::new(),
                        returns: RuntimeTy::String,
                        errors: RuntimeTy::Never,
                        default: None,
                    },
                    LocalInterfaceMethod {
                        name: Name::new("describe"),
                        args: Vec::new(),
                        kwargs: vec![(Name::new("verbose"), RuntimeTy::Bool)],
                        returns: RuntimeTy::String,
                        errors: RuntimeTy::String,
                        default: Some(show_default_fn),
                    },
                ],
                tuple_compare_default: None,
                default_impl: Some(vec![(Name::new("eq"), builtin_eq_fn)]),
            }),
        }),
        show_id
    );

    assert_eq!(
        type_defs.push_local(LocalTypeDef {
            namespace: Vec::new(),
            name: Name::new("Json"),
            decl: LocalTypeDecl::RecursiveTypeAlias {
                definition: RealizedTy::Union(Box::new([
                    RealizedTy::Int,
                    RealizedTy::List(Box::new(RealizedTy::TypeAlias(json_id))),
                ])),
            },
        }),
        json_id
    );

    assert_eq!(
        type_defs.push_import(TypeDefRef::new(WireName::qualified(
            DepSlot::of_dependency_index(0),
            Vec::new(),
            Name::new("Client"),
        ))),
        http_client_id
    );

    assert_eq!(
        globals.push_local(LocalGlobal {
            namespace: Vec::new(),
            name: Name::new("ANSWER"),
            ty: RuntimeTy::Int,
            span: Some(BcuSpan::new(BcuFileId::new(0), 0, 16)),
        }),
        answer_global
    );
    assert_eq!(
        globals.push_import(GlobalRef::new(WireName::qualified(
            DepSlot::of_dependency_index(0),
            Vec::new(),
            Name::new("TIMEOUT"),
        ))),
        http_timeout_global
    );

    let show_iface_template = TyTemplateInterface {
        name: show_id,
        generics: Box::new([]),
        associated_types: Box::new([]),
    };

    // Child lambda inside `main`.
    let lambda_fn = MirFunction {
        arity: 1,
        span: Some(BcuSpan::new(BcuFileId::new(0), 12, 24)),
        kind: MirFunctionKind::Bytecode(MirFunctionBody {
            blocks: vec![BasicBlock {
                id: BlockId(0),
                statements: vec![Statement {
                    kind: StatementKind::Assign {
                        destination: Place::Local(Local(0)),
                        value: Rvalue::BinaryOp {
                            op: BinOp::Add,
                            kind: OperandKind::Int,
                            left: Operand::Copy(Place::Deref(CellId::Capture(0))),
                            right: Operand::Copy(Place::Local(Local(1))),
                        },
                    },
                    span: Some(BcuSpan::new(BcuFileId::new(0), 15, 22)),
                }],
                terminator: Some(Terminator::Return),
                span: None,
                terminator_span: None,
                unwind: None,
                handling: None,
                landing: None,
                shielded: false,
                inline: None,
            }],
            entry: BlockId(0),
            locals: vec![
                empty_local(None, RuntimeTy::Int),
                empty_local(Some("delta"), RuntimeTy::Int),
            ],
            captures: vec![Some(RuntimeTy::Int)],
        }),
        lambdas: Vec::new(),
        synthetic: Some((SyntheticKind::Lambda, 0)),
        scoped_type_params: Vec::new(),
        layout: CallLayout::positional(1),
        signature: Some(RuntimeSignature {
            param_names: vec!["delta".to_owned()],
            param_types: vec![TyTemplate::Int],
            param_has_default: vec![false],
            return_type: TyTemplate::Int,
            throws_type: TyTemplate::Never,
            docstring: None,
            display_type_params: Vec::new(),
            type_param_names: Vec::new(),
            generic_param_bounds: Vec::new(),
            display_param_types: vec!["int".to_owned()],
            display_return_type: "int".to_owned(),
        }),
        origin: FunctionOrigin::UserDefined,
        body_meta: None,
        trace_passthrough: false,
        has_trace_hook: false,
        inline_scopes: Vec::new(),
    };

    // Func 0: root.main
    let mut captured_x = empty_local(Some("x"), RuntimeTy::Int);
    captured_x.is_captured = true;
    let main_mir = MirFunction {
        arity: 1,
        span: Some(BcuSpan::new(BcuFileId::new(0), 0, 80)),
        kind: MirFunctionKind::Bytecode(MirFunctionBody {
            blocks: vec![
                BasicBlock {
                    id: BlockId(0),
                    statements: vec![
                        Statement {
                            kind: StatementKind::FreshCell {
                                local: Local(1),
                                carry_value: false,
                            },
                            span: None,
                        },
                        Statement {
                            kind: StatementKind::Assign {
                                destination: Place::Local(Local(2)),
                                value: Rvalue::MakeClosure {
                                    lambda_idx: 0,
                                    captures: vec![Operand::Copy(Place::Local(Local(1)))],
                                    type_arg_templates: vec![TyTemplate::TypeArgRef(0)],
                                },
                            },
                            span: None,
                        },
                        Statement {
                            kind: StatementKind::Assign {
                                destination: Place::Local(Local(3)),
                                value: Rvalue::Use(Operand::Constant(Constant::Bigint(
                                    BigInt::from(123_456_789_012_345_i64),
                                ))),
                            },
                            span: None,
                        },
                        Statement {
                            kind: StatementKind::Assign {
                                destination: Place::Local(Local(4)),
                                value: Rvalue::Use(Operand::Constant(Constant::Float(3.5))),
                            },
                            span: None,
                        },
                        Statement {
                            kind: StatementKind::Assign {
                                destination: Place::Local(Local(5)),
                                value: Rvalue::Use(Operand::Constant(Constant::EnumVariant {
                                    enum_ref: color_id,
                                    index: 0,
                                })),
                            },
                            span: None,
                        },
                        Statement {
                            kind: StatementKind::Assign {
                                destination: Place::Local(Local(6)),
                                value: Rvalue::VirtualFieldAccess {
                                    iface: show_iface_template,
                                    receiver: Operand::Copy(Place::Local(Local(1))),
                                    field_index: 0,
                                    field: Name::new("label"),
                                },
                            },
                            span: None,
                        },
                        Statement {
                            kind: StatementKind::Intrinsic {
                                op: IntrinsicOp::BuiltinTraceHook(BuiltinTraceHook::Span),
                                args: Vec::new(),
                            },
                            span: None,
                        },
                        Statement {
                            kind: StatementKind::Intrinsic {
                                op: IntrinsicOp::KeepAlive,
                                args: vec![Operand::Copy(Place::Local(Local(6)))],
                            },
                            span: None,
                        },
                        Statement {
                            kind: StatementKind::Assign {
                                destination: Place::Local(Local(7)),
                                value: Rvalue::UnaryOp {
                                    op: UnaryOp::Neg(OperandKind::Int),
                                    operand: Operand::Constant(Constant::GlobalItem(
                                        answer_global,
                                    )),
                                },
                            },
                            span: None,
                        },
                        Statement {
                            kind: StatementKind::Assign {
                                destination: Place::Local(Local(8)),
                                value: Rvalue::Aggregate {
                                    kind: AggregateKind::Class {
                                        class: user_id,
                                        type_arg_templates: vec![TyTemplate::Int],
                                        finalizable: true,
                                    },
                                    fields: vec![
                                        Operand::Constant(Constant::String("alice".to_owned())),
                                        Operand::Copy(Place::Local(Local(7))),
                                    ],
                                },
                            },
                            span: None,
                        },
                    ],
                    terminator: Some(Terminator::Call {
                        has_trace: false,
                        callee: Operand::Constant(Constant::GenericFunction {
                            func: http_fetch_fn,
                            type_args: vec![RealizedTy::Class(http_client_id, Box::new([]))],
                        }),
                        args: vec![
                            Operand::Constant(Constant::GlobalItem(http_timeout_global)),
                            Operand::Constant(Constant::OmittedArg),
                        ],
                        ntypeargs: 0,
                        destination: Place::Local(Local(0)),
                        target: BlockId(1),
                        unwind: Some(BlockId(2)),
                    }),
                    span: None,
                    terminator_span: None,
                    unwind: Some(BlockId(2)),
                    handling: None,
                    landing: None,
                    shielded: false,
                    inline: Some(InlineScopeId::new(0)),
                },
                BasicBlock {
                    id: BlockId(1),
                    statements: Vec::new(),
                    terminator: Some(Terminator::NarrowBind {
                        source: Operand::Copy(Place::Local(Local(0))),
                        test: TypeTest::Class {
                            class: user_id,
                            args: vec![TyTemplate::TypeArgRef(0)],
                        },
                        destination: Local(8),
                        then_block: BlockId(3),
                        else_block: BlockId(3),
                    }),
                    span: None,
                    terminator_span: None,
                    unwind: None,
                    handling: None,
                    landing: None,
                    shielded: false,
                    inline: None,
                },
                BasicBlock {
                    id: BlockId(2),
                    statements: Vec::new(),
                    terminator: Some(Terminator::Rethrow {
                        value: Operand::Copy(Place::Local(Local(9))),
                        context: Operand::Copy(Place::Local(Local(10))),
                    }),
                    span: None,
                    terminator_span: None,
                    unwind: None,
                    handling: Some(BlockId(2)),
                    landing: Some(Landing {
                        error_local: Local(9),
                        context_local: Local(10),
                    }),
                    shielded: true,
                    inline: None,
                },
                BasicBlock {
                    id: BlockId(3),
                    statements: Vec::new(),
                    terminator: Some(Terminator::Return),
                    span: None,
                    terminator_span: None,
                    unwind: None,
                    handling: None,
                    landing: None,
                    shielded: false,
                    inline: None,
                },
            ],
            entry: BlockId(0),
            locals: vec![
                empty_local(None, RuntimeTy::Int),
                captured_x,
                empty_local(Some("closure"), RuntimeTy::Unknown),
                empty_local(Some("big"), RuntimeTy::Bigint),
                empty_local(Some("ratio"), RuntimeTy::Float),
                empty_local(Some("color"), RuntimeTy::Enum(color_id)),
                empty_local(Some("lbl"), RuntimeTy::String),
                empty_local(Some("neg"), RuntimeTy::Int),
                empty_local(
                    Some("user"),
                    RuntimeTy::Class(user_id, Box::new([RuntimeTy::Int])),
                ),
                empty_local(Some("err"), RuntimeTy::Unknown),
                empty_local(Some("ctx"), RuntimeTy::Unknown),
            ],
            captures: Vec::new(),
        }),
        lambdas: vec![lambda_fn],
        synthetic: None,
        scoped_type_params: Vec::new(),
        layout: CallLayout::positional(1),
        signature: Some(RuntimeSignature {
            param_names: vec!["x".to_owned()],
            param_types: vec![TyTemplate::Int],
            param_has_default: vec![false],
            return_type: TyTemplate::Int,
            throws_type: TyTemplate::Never,
            docstring: Some("Entrypoint".to_owned()),
            display_type_params: Vec::new(),
            type_param_names: Vec::new(),
            generic_param_bounds: Vec::new(),
            display_param_types: vec!["int".to_owned()],
            display_return_type: "int".to_owned(),
        }),
        origin: FunctionOrigin::UserDefined,
        body_meta: None,
        trace_passthrough: false,
        has_trace_hook: false,
        inline_scopes: vec![InlineScope {
            callee: InlineCallee::Func(user_greet_fn),
            call_span: Some(BcuSpan::new(BcuFileId::new(0), 2, 10)),
            parent: None,
        }],
    };

    let trivial_return = |ret_ty: RuntimeTy| MirFunction {
        arity: 0,
        span: Some(BcuSpan::new(BcuFileId::new(0), 0, 5)),
        kind: MirFunctionKind::Bytecode(MirFunctionBody {
            blocks: vec![BasicBlock {
                id: BlockId(0),
                statements: Vec::new(),
                terminator: Some(Terminator::Return),
                span: None,
                terminator_span: None,
                unwind: None,
                handling: None,
                landing: None,
                shielded: false,
                inline: None,
            }],
            entry: BlockId(0),
            locals: vec![empty_local(None, ret_ty)],
            captures: Vec::new(),
        }),
        lambdas: Vec::new(),
        synthetic: None,
        scoped_type_params: Vec::new(),
        layout: CallLayout::default(),
        signature: None,
        origin: FunctionOrigin::UserDefined,
        body_meta: None,
        trace_passthrough: false,
        has_trace_hook: false,
        inline_scopes: Vec::new(),
    };

    let impl_key = ImplKey {
        interface: show_id,
        for_ty_pattern: TyTemplate::Int,
        interface_args: Vec::new(),
        generic_param_bounds: Vec::new(),
    };

    // Push local functions 0..=8.
    assert_eq!(
        funcs.push_local(LocalFunc {
            key: FuncKey::Free(WireName::own(Vec::new(), Name::new("main"))),
            file: Some(BcuFileId::new(0)),
            body: main_mir,
            tags: Vec::new(),
        }),
        main_fn
    );
    assert_eq!(
        funcs.push_local(LocalFunc {
            key: FuncKey::Method {
                class: user_id,
                name: Name::new("greet"),
            },
            file: Some(BcuFileId::new(0)),
            body: trivial_return(RuntimeTy::String),
            tags: Vec::new(),
        }),
        user_greet_fn
    );
    assert_eq!(
        funcs.push_local(LocalFunc {
            key: FuncKey::Method {
                class: user_id,
                name: Name::new("cleanup"),
            },
            file: Some(BcuFileId::new(0)),
            body: trivial_return(RuntimeTy::Null),
            tags: Vec::new(),
        }),
        user_cleanup_fn
    );
    assert_eq!(
        funcs.push_local(LocalFunc {
            key: FuncKey::InterfaceDefault {
                interface: show_id,
                name: Name::new("describe"),
            },
            file: Some(BcuFileId::new(0)),
            body: trivial_return(RuntimeTy::String),
            tags: Vec::new(),
        }),
        show_default_fn
    );
    assert_eq!(
        funcs.push_local(LocalFunc {
            key: FuncKey::Free(WireName::own(Vec::new(), Name::new("_equals_default"))),
            file: None,
            body: MirFunction {
                arity: 2,
                span: None,
                kind: MirFunctionKind::Builtin {
                    kind: BuiltinKind::Vm,
                    native_key__vm_only: Some("baml._equals_structural_default".to_owned()),
                    rust: None,
                },
                lambdas: Vec::new(),
                synthetic: None,
                scoped_type_params: Vec::new(),
                layout: CallLayout::positional(2),
                signature: None,
                origin: FunctionOrigin::Builtin,
                body_meta: None,
                trace_passthrough: true,
                has_trace_hook: false,
                inline_scopes: Vec::new(),
            },
            tags: Vec::new(),
        }),
        builtin_eq_fn
    );
    assert_eq!(
        funcs.push_local(LocalFunc {
            key: FuncKey::ImplMethod {
                slot: DepSlot::SELF,
                impl_key: Box::new(impl_key),
                name: Name::new("show"),
            },
            file: Some(BcuFileId::new(0)),
            body: trivial_return(RuntimeTy::String),
            tags: Vec::new(),
        }),
        impl_show_fn
    );
    assert_eq!(
        funcs.push_local(LocalFunc {
            key: FuncKey::GlobalInit(answer_global),
            file: Some(BcuFileId::new(0)),
            body: MirFunction {
                arity: 0,
                span: Some(BcuSpan::new(BcuFileId::new(0), 0, 16)),
                kind: MirFunctionKind::Bytecode(MirFunctionBody {
                    blocks: vec![BasicBlock {
                        id: BlockId(0),
                        statements: vec![Statement {
                            kind: StatementKind::Assign {
                                destination: Place::Local(Local(0)),
                                value: Rvalue::Use(Operand::Constant(Constant::Int(42))),
                            },
                            span: None,
                        }],
                        terminator: Some(Terminator::Return),
                        span: None,
                        terminator_span: None,
                        unwind: None,
                        handling: None,
                        landing: None,
                        shielded: false,
                        inline: None,
                    }],
                    entry: BlockId(0),
                    locals: vec![empty_local(None, RuntimeTy::Int)],
                    captures: Vec::new(),
                }),
                lambdas: Vec::new(),
                synthetic: None,
                scoped_type_params: Vec::new(),
                layout: CallLayout::default(),
                signature: None,
                origin: FunctionOrigin::Internal,
                body_meta: None,
                trace_passthrough: false,
                has_trace_hook: false,
                inline_scopes: Vec::new(),
            },
            tags: Vec::new(),
        }),
        global_init_fn
    );
    assert_eq!(
        funcs.push_local(LocalFunc {
            key: FuncKey::PackageInit,
            file: None,
            body: MirFunction {
                arity: 0,
                span: None,
                kind: MirFunctionKind::Bytecode(MirFunctionBody {
                    blocks: vec![
                        BasicBlock {
                            id: BlockId(0),
                            statements: Vec::new(),
                            terminator: Some(Terminator::Call {
                                has_trace: false,
                                callee: Operand::Constant(Constant::GlobalInitializer(
                                    global_init_fn,
                                )),
                                args: Vec::new(),
                                ntypeargs: 0,
                                destination: Place::Local(Local(1)),
                                target: BlockId(1),
                                unwind: None,
                            }),
                            span: None,
                            terminator_span: None,
                            unwind: None,
                            handling: None,
                            landing: None,
                            shielded: false,
                            inline: None,
                        },
                        BasicBlock {
                            id: BlockId(1),
                            statements: vec![Statement {
                                kind: StatementKind::StoreGlobal {
                                    global: answer_global,
                                    value: Operand::Move(Place::Local(Local(1))),
                                },
                                span: None,
                            }],
                            terminator: Some(Terminator::Return),
                            span: None,
                            terminator_span: None,
                            unwind: None,
                            handling: None,
                            landing: None,
                            shielded: false,
                            inline: None,
                        },
                    ],
                    entry: BlockId(0),
                    locals: vec![
                        empty_local(None, RuntimeTy::Null),
                        empty_local(None, RuntimeTy::Int),
                    ],
                    captures: Vec::new(),
                }),
                lambdas: Vec::new(),
                synthetic: None,
                scoped_type_params: Vec::new(),
                layout: CallLayout::default(),
                signature: None,
                origin: FunctionOrigin::Internal,
                body_meta: None,
                trace_passthrough: false,
                has_trace_hook: false,
                inline_scopes: Vec::new(),
            },
            tags: Vec::new(),
        }),
        pkg_init_fn
    );
    assert_eq!(
        funcs.push_local(LocalFunc {
            key: FuncKey::TestInit,
            file: None,
            body: trivial_return(RuntimeTy::Null),
            tags: Vec::new(),
        }),
        test_init_fn
    );

    // Push imported function 9.
    assert_eq!(
        funcs.push_import(FuncKey::Free(WireName::qualified(
            DepSlot::of_dependency_index(0),
            Vec::new(),
            Name::new("fetch"),
        ))),
        http_fetch_fn
    );

    let impl_rules = vec![ImplRule {
        interface: show_id,
        for_ty_pattern: TyTemplate::Int,
        generic_param_bounds: Vec::new(),
        interface_args: Vec::new(),
        interface_assoc: Vec::new(),
        generic_arity: 0,
        methods: vec![(Name::new("show"), impl_show_fn)],
        field_links: Box::new([]),
    }];

    crate::BcuModuleTables {
        meta_digest: [0xcd; 32],
        compiler_version: COMPILER_VERSION.to_owned(),
        claimed_version: None,
        dependencies: {
            let mut table = baml_type::wire::Dependencies::default();
            let http = table.add_direct(Name::new("http"), [0xab; 32]);
            table.add_language(LangPackage::Baml);
            table.add_via(http, Name::new("net"), [0xef; 32]);
            table
        },
        files: vec!["src/main.baml".to_owned()],
        file_line_starts: vec![vec![0]],
        foreign_file_owners: Vec::new(),
        type_defs,
        globals,
        funcs,
        impl_rules,
        global_init_order: vec![(global_init_fn, answer_global)],
        init_func: Some(pkg_init_fn),
        test_init: Some(test_init_fn),
        well_known_types: Vec::new(),
    }
}

#[test]
fn borsh_and_artifact_round_trip() {
    let module = sample_module();
    module.validate(false).expect("sample module is valid");
    let module = module.finish().unwrap();

    let raw = borsh::to_vec(&module).expect("BcuModule serializes with borsh");
    let from_raw =
        borsh::from_slice::<BcuModule>(&raw).expect("BcuModule deserializes from borsh");
    assert_eq!(module, from_raw);

    let artifact = module
        .encode_artifact()
        .expect("BcuModule encodes into artifact");
    let from_artifact =
        BcuModule::decode_artifact(&artifact).expect("BcuModule decodes from artifact");
    assert_eq!(module, from_artifact);

    let artifact_digest =
        baml_artifact::payload_digest(baml_artifact::ArtifactKind::BcuModule, &artifact)
            .expect("artifact payload digest computes");
    assert_eq!(module.payload_digest(), artifact_digest);
}

#[test]
fn payload_digest_is_deterministic_sensitive_and_canonicalizes_nan() {
    let module = sample_module();
    let digest_a = module.clone().finish().unwrap().payload_digest();
    let digest_b = module.clone().finish().unwrap().payload_digest();
    assert_eq!(digest_a, digest_b);

    let mut modified = module.clone();
    modified.meta_digest = [0xef; 32];
    assert_ne!(digest_a, modified.finish().unwrap().payload_digest());

    // Changing a transitive dependency's digest must change the payload digest.
    let mut modified_transitive = module.clone();
    if let Locator::Package { digest, .. } = &mut modified_transitive.dependencies.entries[2] {
        *digest = [0x42; 32];
    } else {
        panic!("expected transitive locator at index 2");
    }
    assert_ne!(
        digest_a,
        modified_transitive
            .finish()
            .unwrap()
            .payload_digest()
    );

    // Different NaN bit patterns must serialize and digest identically.
    let mut nan_a = module.clone();
    let mut nan_b = module;
    let set_float = |m: &mut crate::BcuModuleTables, val: f64| {
        let MirFunctionKind::Bytecode(body) = &mut m.funcs.locals_mut()[0].body.kind else {
            panic!("expected bytecode");
        };
        body.blocks[0].statements[3].kind = StatementKind::Assign {
            destination: Place::Local(Local(4)),
            value: Rvalue::Use(Operand::Constant(Constant::Float(val))),
        };
    };
    set_float(&mut nan_a, f64::from_bits(0x7FF8_0000_0000_0001));
    set_float(&mut nan_b, f64::from_bits(0xFFF8_DEAD_BEEF_0002));
    assert_eq!(
        nan_a.clone().finish().unwrap().payload_digest(),
        nan_b.finish().unwrap().payload_digest()
    );

    let encoded = nan_a
        .finish()
        .unwrap()
        .encode_artifact()
        .expect("NaN encodes cleanly");
    let decoded = BcuModule::decode_artifact(&encoded).expect("NaN decodes cleanly");
    let MirFunctionKind::Bytecode(body) = &decoded.funcs.locals()[0].body.kind else {
        panic!("expected bytecode");
    };
    let StatementKind::Assign {
        value: Rvalue::Use(Operand::Constant(Constant::Float(v))),
        ..
    } = &body.blocks[0].statements[3].kind
    else {
        panic!("expected float constant");
    };
    assert!(v.is_nan());
}

#[test]
fn validate_enforces_bounds_and_self_import_policy() {
    // 1. Out-of-bounds TypeDefId in an impl rule.
    let mut bad_ty = sample_module();
    bad_ty.impl_rules[0].interface = TypeDefId::new(999);
    assert!(matches!(
        bad_ty.validate(false),
        Err(BcuValidationError::TypeDefOutOfBounds { id: 999, .. })
    ));

    // 2. Out-of-bounds GlobalId in global_init_order.
    let mut bad_global = sample_module();
    bad_global.global_init_order[0].1 = GlobalId::new(77);
    assert!(matches!(
        bad_global.validate(false),
        Err(BcuValidationError::GlobalOutOfBounds { id: 77, .. })
    ));

    // 3. Out-of-bounds FuncId in init_func.
    let mut bad_func = sample_module();
    bad_func.init_func = Some(FuncId::new(88));
    assert!(matches!(
        bad_func.validate(false),
        Err(BcuValidationError::FuncOutOfBounds { id: 88, .. })
    ));

    // 3b. Invalid file_line_starts (empty, non-zero first, non-ascending).
    let mut bad_starts = sample_module();
    bad_starts.file_line_starts[0] = vec![];
    assert!(matches!(
        bad_starts.validate(false),
        Err(BcuValidationError::InvalidFileLineStarts { file_idx: 0 })
    ));
    bad_starts.file_line_starts[0] = vec![1, 5];
    assert!(matches!(
        bad_starts.validate(false),
        Err(BcuValidationError::InvalidFileLineStarts { file_idx: 0 })
    ));
    bad_starts.file_line_starts[0] = vec![0, 5, 5];
    assert!(matches!(
        bad_starts.validate(false),
        Err(BcuValidationError::InvalidFileLineStarts { file_idx: 0 })
    ));

    // 4. Non-local FuncId in init_func (index 9 is an import).
    let mut imported_init = sample_module();
    imported_init.init_func = Some(FuncId::new(9));
    assert!(matches!(
        imported_init.validate(false),
        Err(BcuValidationError::FuncNotLocal { id: 9, .. })
    ));

    // 5. Invalid span (start > end).
    let mut bad_span = sample_module();
    bad_span.globals.locals_mut()[0].span = Some(BcuSpan::new(BcuFileId::new(0), 20, 10));
    assert!(matches!(
        bad_span.validate(false),
        Err(BcuValidationError::InvalidSpanRange {
            start: 20,
            end: 10,
            ..
        })
    ));

    // 6. Cyclic inline_scopes.
    let mut cyclic = sample_module();
    cyclic.funcs.locals_mut()[0]
        .body
        .inline_scopes
        .push(InlineScope {
            callee: InlineCallee::Func(FuncId::new(1)),
            call_span: None,
            parent: Some(InlineScopeId::new(0)),
        });
    cyclic.funcs.locals_mut()[0].body.inline_scopes[0].parent = Some(InlineScopeId::new(1));
    assert!(matches!(
        cyclic.validate(false),
        Err(BcuValidationError::InlineScopeCycle { .. })
    ));

    // 7. Imported DepSlot::SELF rejected for packages (false), accepted for Session (true).
    let mut session_mod = sample_module();
    session_mod
        .type_defs
        .push_import(TypeDefRef::new(WireName::own(
            Vec::new(),
            Name::new("PrevSessionClass"),
        )));
    session_mod
        .globals
        .push_import(GlobalRef::new(WireName::own(
            Vec::new(),
            Name::new("PREV_SESSION_VAL"),
        )));
    session_mod.funcs.push_import(FuncKey::Free(WireName::own(
        Vec::new(),
        Name::new("prev_session_fn"),
    )));
    session_mod.init_func = None;

    assert!(matches!(
        session_mod.validate(false),
        Err(BcuValidationError::SelfImportNotAllowed { .. })
    ));
    session_mod
        .validate(true)
        .expect("Session submission may import DepSlot::SELF");

    // 8. PackageInit / TestInit cannot appear in imports even for sessions.
    let mut bad_import_key = session_mod;
    bad_import_key.funcs.push_import(FuncKey::PackageInit);
    assert!(matches!(
        bad_import_key.validate(true),
        Err(BcuValidationError::InvalidImportedFuncKey {
            kind: "PackageInit",
            ..
        })
    ));

    // 9. Constant::Function rejects GlobalInit keys; Constant::GlobalInitializer requires GlobalInit.
    let mut bad_fn_const = sample_module();
    let init_fn_id = bad_fn_const.global_init_order[0].0;
    let pkg_init_id = bad_fn_const.init_func.expect("sample has init_func");
    if let MirFunctionKind::Bytecode(body) = &mut bad_fn_const.funcs.locals_mut()
        [pkg_init_id.as_usize()]
    .body
    .kind
        && let Some(Terminator::Call { callee, .. }) = &mut body.blocks[0].terminator
    {
        *callee = Operand::Constant(Constant::Function(init_fn_id));
    }
    assert!(matches!(
        bad_fn_const.validate(false),
        Err(BcuValidationError::InvalidConstantFuncKind { .. })
    ));

    let mut bad_init_const = sample_module();
    let pkg_init_id = bad_init_const.init_func.expect("sample has init_func");
    if let MirFunctionKind::Bytecode(body) = &mut bad_init_const.funcs.locals_mut()
        [pkg_init_id.as_usize()]
    .body
    .kind
        && let Some(Terminator::Call { callee, .. }) = &mut body.blocks[0].terminator
    {
        *callee = Operand::Constant(Constant::GlobalInitializer(FuncId::new(0)));
    }
    assert!(matches!(
        bad_init_const.validate(false),
        Err(BcuValidationError::InvalidConstantFuncKind { .. })
    ));
}

/// Heap-op arity is a linked-program check: a module with a wrong-arity
/// heap op validates, and the same body fails `validate_local_tables`.
#[test]
fn heap_arity_is_checked_for_linked_programs_only() {
    let wrong_rvalue: fn(&mut MirFunctionBody) = |body| {
        let op = InlineHeapOp::Alloc(AllocHeapOp::ArrayFilled);
        body.blocks[0].statements[3].kind = StatementKind::Assign {
            destination: Place::Local(Local(4)),
            value: Rvalue::Heap {
                op,
                args: vec![Operand::Constant(Constant::Null); op.value_arity() + 1],
            },
        };
    };
    let wrong_call: fn(&mut MirFunctionBody) = |body| {
        let op = CallHeapOp::all().next().expect("a call heap op exists");
        body.blocks[0].terminator = Some(Terminator::HeapCall {
            op,
            type_args: vec![Operand::Constant(Constant::Null); op.type_arity() + 1],
            args: vec![Operand::Constant(Constant::Null); op.value_arity()],
            destination: Place::Local(Local(4)),
            target: BlockId(0),
            unwind: None,
        });
    };
    for (name, corrupt) in [
        ("Rvalue::Heap", wrong_rvalue),
        ("Terminator::HeapCall", wrong_call),
    ] {
        let mut module = sample_module();
        let MirFunctionKind::Bytecode(body) = &mut module.funcs.locals_mut()[0].body.kind
        else {
            panic!("expected bytecode");
        };
        corrupt(body);
        module
            .validate(false)
            .unwrap_or_else(|err| panic!("{name}: module validation checks no arity: {err}"));
        let linked =
            crate::validate_local_tables(&module, [], [], [&module.funcs.locals()[0]], []);
        assert!(
            matches!(linked, Err(BcuValidationError::HeapArity { .. })),
            "{name}: {linked:?}"
        );
    }
}

#[test]
fn symbol_table_partition_and_helpers_work() {
    let mut table: SymbolTable<crate::TypeDef, &str, &str> = SymbolTable::new();
    let l0 = table.push_local("LocalA");
    let l1 = table.push_local("LocalB");
    let i0 = table.push_import("ImportX");

    assert_eq!(table.local_len(), 2);
    assert_eq!(table.import_len(), 1);
    assert_eq!(table.len(), 3);
    assert!(table.is_local(l0));
    assert!(table.is_local(l1));
    assert!(!table.is_local(i0));
    assert!(table.is_import(i0));
    assert_eq!(table.get_local(l1), Some(&"LocalB"));
    assert_eq!(table.get_local(i0), None);
    assert_eq!(table.get_import(i0), Some(&"ImportX"));
    assert_eq!(table.get_import(l0), None);

    // Verify TypeDefId is zero-cost 4-byte Borsh.
    let encoded = borsh::to_vec(&i0).expect("Id serializes");
    assert_eq!(encoded, 2u32.to_le_bytes());
    assert_eq!(borsh::from_slice::<TypeDefId>(&encoded).unwrap(), i0);
    assert_eq!(size_of::<TypeDefId>(), size_of::<u32>());
}

#[test]
fn impl_rule_key_matches_fields() {
    let bound = RuntimeInterfaceBound {
        interface: TypeDefId::new(2),
        args: vec![TyTemplate::TypeArgRef(0)],
        assoc: vec![(Name::new("Item"), TyTemplate::Int)],
    };
    let rule = ImplRule {
        interface: TypeDefId::new(2),
        for_ty_pattern: TyTemplate::List(Box::new(TyTemplate::TypeArgRef(0))),
        generic_param_bounds: vec![vec![bound.clone()]],
        interface_args: vec![TyTemplate::String],
        interface_assoc: vec![(Name::new("Item"), TyTemplate::Int)],
        generic_arity: 1,
        methods: vec![(Name::new("show"), FuncId::new(0))],
        field_links: Box::new([0, 1]),
    };
    assert_eq!(
        rule.key(),
        ImplKey {
            interface: TypeDefId::new(2),
            for_ty_pattern: TyTemplate::List(Box::new(TyTemplate::TypeArgRef(0))),
            interface_args: vec![TyTemplate::String],
            generic_param_bounds: vec![vec![bound]],
        }
    );
    // RuntimeInterface sanity check with TypeDefId head.
    let _ri = RuntimeInterface::new(TypeDefId::new(2), Box::new([]), Box::new([]));
    let _sw = SwitchKey::Class(TypeDefId::new(0));
}

#[test]
fn rust_native_metadata_round_trips() {
    use baml_base::{RustDirective, RustDirectives};

    use crate::{COMPILER_VERSION, RustClassMeta, RustFnMeta};

    let mut module = crate::BcuModuleTables {
        meta_digest: [0xAB; 32],
        compiler_version: COMPILER_VERSION.to_owned(),
        claimed_version: None,
        dependencies: baml_type::wire::Dependencies::default(),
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
    };

    module.type_defs.push_local(LocalTypeDef {
        namespace: Vec::new(),
        name: Name::new("HttpResponse"),
        decl: LocalTypeDecl::Class(LocalClassDecl {
            fields: Vec::new(),
            description: None,
            alias: None,
            docstring: None,
            stream_done: false,
            redact: false,
            is_panic: false,
            declared_crossing: ClassCrossing::Opaque,
            media: None,
            rust_type__vm_only: Some(baml_base::RustPayloadKind::Foreign),
            rust: Some(RustClassMeta {
                crate_name: Some(Name::new("http")),
            }),
            generic_param_count: 0,
            methods: Vec::new(),
            cleanup: None,
            tags: Vec::new(),
        }),
    });
    module.type_defs.push_local(LocalTypeDef {
        namespace: Vec::new(),
        name: Name::new("BareRustClass"),
        decl: LocalTypeDecl::Class(LocalClassDecl {
            fields: Vec::new(),
            description: None,
            alias: None,
            docstring: None,
            stream_done: false,
            redact: false,
            is_panic: false,
            declared_crossing: ClassCrossing::Opaque,
            media: None,
            rust_type__vm_only: Some(baml_base::RustPayloadKind::Foreign),
            rust: Some(RustClassMeta { crate_name: None }),
            generic_param_count: 0,
            methods: Vec::new(),
            cleanup: None,
            tags: Vec::new(),
        }),
    });

    let make_builtin = |name: &str,
                        kind: BuiltinKind,
                        native_key: Option<&str>,
                        rust: Option<RustFnMeta>| LocalFunc {
        key: FuncKey::Free(WireName::own(Vec::new(), Name::new(name))),
        file: None,
        body: MirFunction {
            arity: 0,
            span: None,
            kind: MirFunctionKind::Builtin {
                kind,
                native_key__vm_only: native_key.map(str::to_owned),
                rust,
            },
            lambdas: Vec::new(),
            synthetic: None,
            scoped_type_params: Vec::new(),
            layout: CallLayout::positional(0),
            signature: None,
            origin: FunctionOrigin::Builtin,
            body_meta: None,
            trace_passthrough: false,
            has_trace_hook: false,
            inline_scopes: Vec::new(),
        },
        tags: Vec::new(),
    };

    module.funcs.push_local(make_builtin(
        "http_get",
        BuiltinKind::Io,
        Some("root.http_get"),
        Some(RustFnMeta {
            crate_name: Some(Name::new("http")),
            directives: RustDirectives::NONE.with(RustDirective::Async),
        }),
    ));
    module.funcs.push_local(make_builtin(
        "gc_async_fn",
        BuiltinKind::Vm,
        Some("root.gc_async_fn"),
        Some(RustFnMeta {
            crate_name: None,
            directives: RustDirectives::NONE
                .with(RustDirective::Async)
                .with(RustDirective::ObjectWrites),
        }),
    ));
    module.funcs.push_local(make_builtin(
        "bare_rust_fn",
        BuiltinKind::Vm,
        Some("root.bare_rust_fn"),
        Some(RustFnMeta {
            crate_name: None,
            directives: RustDirectives::NONE,
        }),
    ));
    module
        .funcs
        .push_local(make_builtin("type_of", BuiltinKind::Intrinsic, None, None));

    let module = module.finish().unwrap();
    let bytes = module.encode_artifact().expect("encode BcuModule");
    let decoded = BcuModule::decode_artifact(&bytes).expect("decode BcuModule");
    assert_eq!(module, decoded);
}
