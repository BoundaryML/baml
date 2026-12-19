use baml_base::{LangPackage, Name};
use baml_bcu::{
    BcuFileId, BcuMeta, BcuModuleTables, BcuSpan, FuncId, FuncKey, GlobalRef, LocalClassDecl,
    LocalGlobal, LocalTypeDecl,
    mir::{
        BasicBlock, BinOp, BlockId, BuiltinTraceHook, CallLayout, CellId, Constant, ImplKey,
        InlineCallee, IntrinsicOp, Landing, Local, LocalDecl, MirFunction, MirFunctionBody,
        Operand, OptLevel, Place, RuntimeInterface, RuntimeInterfaceBound, RuntimeSignature,
        RuntimeTy, Rvalue, Statement, StatementKind, SyntheticKind, Terminator, TyTemplate,
    },
};
use baml_type::{
    ParamTy, SCOPED_PARAM_BIT,
    wire::{BindError, DepSlot, Dependencies},
};

use crate::{LinkedMirProgram, MirLinkError, PackageIdx, PackageKind, link, optimize, testing::*};

fn has_virtual_call(body: &MirFunctionBody) -> bool {
    body.blocks
        .iter()
        .any(|b| matches!(b.terminator, Some(Terminator::VirtualCall { .. })))
}

fn calls(body: &MirFunctionBody, callee: FuncId) -> bool {
    body.blocks
        .iter()
        .any(|b| called_func(b.terminator.as_ref()) == Some(callee))
}

fn method_returning(self_ty: RuntimeTy, value: Rvalue) -> MirFunction {
    bytecode(
        1,
        returns(vec![tmp(RuntimeTy::Int), named("self", self_ty)], value),
    )
}

fn int_fn(arity: usize, locals: Vec<LocalDecl>, blocks: Vec<BasicBlock>) -> MirFunction {
    bytecode(arity, body(locals, blocks))
}

#[test]
fn multi_package_link_with_prelude_cycle_locators_and_init_order() {
    let [baml_meta, reflect_meta, core_meta, lib_meta, app_meta] =
        ["baml", "reflect", "core", "lib", "app"].map(meta);

    let mut baml_mod = module(&baml_meta, &["baml/prelude.baml"]);
    baml_mod.funcs.push_local(func(
        free("answer"),
        bytecode(0, returns(vec![tmp(RuntimeTy::Int)], Rvalue::Use(int(42)))),
    ));

    let reflect_mod = module(&reflect_meta, &["reflect/reflect.baml"]);

    let mut core_mod = module(&core_meta, &["core/types.baml"]);
    core_mod
        .type_defs
        .push_local(type_def("Color", enumeration(&["Red"])));
    let show_id = core_mod.type_defs.push_local(type_def(
        "Show",
        interface(
            vec![("tag", RuntimeTy::Int)],
            vec![(
                "fmt",
                vec![RuntimeTy::Unknown],
                RuntimeTy::Int,
                Some(FuncId::new(0)),
            )],
        ),
    ));
    let core_global_id = core_mod.globals.push_local(LocalGlobal {
        namespace: vec![],
        name: Name::new("SEED"),
        ty: RuntimeTy::Int,
        span: Some(BcuSpan::new(BcuFileId(0), 0, 10)),
    });
    let show_default_fn = core_mod.funcs.push_local(func(
        FuncKey::InterfaceDefault {
            interface: show_id,
            name: Name::new("fmt"),
        },
        method_returning(RuntimeTy::Unknown, Rvalue::Use(int(1))),
    ));
    assert_eq!(show_default_fn, FuncId::new(0));
    let seed_init_fn = core_mod.funcs.push_local(func(
        FuncKey::GlobalInit(core_global_id),
        bytecode(0, returns(vec![tmp(RuntimeTy::Int)], Rvalue::Use(int(7)))),
    ));
    let core_init_fn = core_mod.funcs.push_local(empty_init());
    core_mod
        .global_init_order
        .push((seed_init_fn, core_global_id));
    core_mod.init_func = Some(core_init_fn);

    let mut lib_mod = module(&lib_meta, &["lib/boxed.baml"]);
    direct(&mut lib_mod.dependencies, "core", &core_meta);
    let boxed_id = lib_mod.type_defs.push_local(type_def(
        "Boxed",
        LocalTypeDecl::Class(LocalClassDecl {
            methods: vec![(Name::new("get"), FuncId::new(0))],
            ..class_decl(vec![class_field("val", RuntimeTy::Int, TyTemplate::Int)])
        }),
    ));
    let imp_show_id = lib_mod.type_defs.push_import(dep_type(1, "Show"));
    let boxed_get_fn = lib_mod.funcs.push_local(func(
        FuncKey::Method {
            class: boxed_id,
            name: Name::new("get"),
        },
        method_returning(
            class_rt(boxed_id),
            Rvalue::Use(Operand::Copy(field(local(1), 0))),
        ),
    ));
    assert_eq!(boxed_get_fn, FuncId::new(0));
    let boxed_show_fmt = lib_mod.funcs.push_local(func(
        FuncKey::ImplMethod {
            slot: DepSlot::SELF,
            impl_key: Box::new(impl_key(imp_show_id, class_ty(boxed_id))),
            name: Name::new("fmt"),
        },
        method_returning(class_rt(boxed_id), Rvalue::Use(int(99))),
    ));
    lib_mod.impl_rules.push(impl_rule(
        imp_show_id,
        class_ty(boxed_id),
        vec![("fmt", boxed_show_fmt)],
        &[0],
    ));
    let lib_init_fn = lib_mod.funcs.push_local(empty_init());
    lib_mod.init_func = Some(lib_init_fn);

    let mut app_mod = module(&app_meta, &["app/main.baml"]);
    app_mod.dependencies.add_language(LangPackage::Baml);
    let lib = direct(&mut app_mod.dependencies, "lib", &lib_meta);
    via(&mut app_mod.dependencies, lib, "core", &core_meta);

    let app_boxed = app_mod.type_defs.push_import(dep_type(2, "Boxed"));
    let app_color = app_mod.type_defs.push_import(dep_type(3, "Color"));
    let app_show = app_mod.type_defs.push_import(dep_type(3, "Show"));
    let app_seed = app_mod
        .globals
        .push_import(GlobalRef::new(dep_item(3, "SEED")));

    let app_main_idx = FuncId::new(0);
    let app_init_idx = FuncId::new(1);
    let imp_baml_answer = FuncId::new(2);
    let imp_boxed_get = FuncId::new(3);
    let imp_impl_fmt = FuncId::new(4);

    let color_red = Constant::EnumVariant {
        enum_ref: app_color,
        index: 0,
    };
    let main_body = body(
        vec![
            tmp(RuntimeTy::Int),
            named("seed", RuntimeTy::Int),
            named("b", class_rt(app_boxed)),
            named("c", RuntimeTy::Enum(app_color)),
            named("ans", RuntimeTy::Int),
            named("g", RuntimeTy::Int),
        ],
        vec![
            block(
                0,
                vec![
                    assign(
                        1,
                        Rvalue::Use(Operand::Constant(Constant::GlobalItem(app_seed))),
                    ),
                    assign(2, new_class(app_boxed, vec![copy(1)])),
                    assign(3, Rvalue::Use(Operand::Constant(color_red))),
                ],
                call(imp_baml_answer, vec![], 4, 1),
            ),
            block(1, vec![], call(imp_boxed_get, vec![copy(2)], 5, 2)),
            block(2, vec![], call(imp_impl_fmt, vec![copy(2)], 0, 3)),
            ret(3),
        ],
    );
    let pushed_main = app_mod
        .funcs
        .push_local(func(free("main"), bytecode(0, main_body)));
    assert_eq!(pushed_main, app_main_idx);
    let pushed_init = app_mod.funcs.push_local(empty_init());
    assert_eq!(pushed_init, app_init_idx);
    app_mod.init_func = Some(pushed_init);

    assert_eq!(
        app_mod.funcs.push_import(dep_free(1, "answer")),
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
            impl_key: Box::new(impl_key(app_show, class_ty(app_boxed))),
            name: Name::new("fmt"),
        }),
        imp_impl_fmt
    );

    let app_mod = app_mod.finish().unwrap();
    let baml_mod = baml_mod.finish().unwrap();
    let core_mod = core_mod.finish().unwrap();
    let lib_mod = lib_mod.finish().unwrap();
    let reflect_mod = reflect_mod.finish().unwrap();
    let inputs = [
        package(
            "baml",
            PackageKind::Language(LangPackage::Baml),
            &[("reflect", 1)],
            &baml_meta,
            &baml_mod,
        ),
        package(
            "reflect",
            PackageKind::Language(LangPackage::Reflect),
            &[("baml", 0)],
            &reflect_meta,
            &reflect_mod,
        ),
        ordinary("app", &[("lib", 3)], &app_meta, &app_mod),
        ordinary("lib", &[("core", 4)], &lib_meta, &lib_mod),
        ordinary("core", &[], &core_meta, &core_mod),
    ];

    let program = link(&inputs, PackageIdx(2)).expect("multi-package link succeeds");
    program.validate().expect("linked MIR program validates");

    assert_eq!(
        program.init_order,
        vec![PackageIdx(4), PackageIdx(3), PackageIdx(2)]
    );
    assert_eq!(program.root_package, PackageIdx(2));
    assert_eq!(program.files.len(), 5);
    assert_eq!(program.type_defs.len(), 3);
    assert_eq!(program.globals.len(), 1);
    assert_eq!(program.impl_rules.len(), 1);

    let app_pkg = program.package(PackageIdx(2));
    let main_id = FuncId::new(app_pkg.func_range.start);
    let (owner, main_func) = program.func(main_id);
    assert_eq!(*owner, PackageIdx(2));
    assert_eq!(
        program.file(main_func.file.expect("file")).path,
        "app/main.baml"
    );

    let body = bytecode_body(&main_func.body);
    for (bb, owner) in [(0, 0), (1, 3), (2, 3)] {
        let callee = called_func(Some(body.blocks[bb].terminator.as_ref().expect("term")))
            .unwrap_or_else(|| panic!("expected a direct call in bb{bb}"));
        assert_eq!(program.func(callee).0, PackageIdx(owner), "bb{bb}");
    }
}

#[test]
fn negative_link_errors() {
    type Check = fn(&MirLinkError) -> bool;

    let [app, dep, a, m, b, leaf, mid] = ["app", "dep", "a", "m", "b", "leaf", "mid"].map(meta);
    let empty = |meta: &BcuMeta| module(meta, &[]).finish().unwrap();
    let with_deps = |meta: &BcuMeta, build: &dyn Fn(&mut Dependencies)| {
        let mut module = module(meta, &[]);
        build(&mut module.dependencies);
        module
    };
    let with_init = |meta: &BcuMeta| {
        let mut module = module(meta, &[]);
        module.init_func = Some(module.funcs.push_local(empty_init()));
        module
    };

    let dep_mod = empty(&dep);
    let bad_meta_digest = BcuModuleTables {
        meta_digest: [0xAA; 32],
        ..module(&app, &[])
    };
    let stale_dep = with_deps(&app, &|table| {
        table.add_direct(Name::new("dep"), [0xBB; 32]);
    });
    let unknown_dep = with_deps(&app, &|table| {
        table.add_direct(Name::new("missing_dep"), [0; 32]);
    });
    let prelude_dep = with_deps(&app, &|table| {
        table.add_language(LangPackage::Baml);
    });
    let (a_mod, m_mod, b_mod) = (with_init(&a), empty(&m), with_init(&b));
    let mut unresolved = with_deps(&app, &|table| {
        direct(table, "dep", &dep);
    });
    unresolved.funcs.push_import(dep_free(1, "nonexistent"));
    let leaf_mod = empty(&leaf);
    let mid_mod = with_deps(&mid, &|table| {
        direct(table, "leaf", &leaf);
    });
    let stale_transitive = with_deps(&app, &|table| {
        let mid = direct(table, "mid", &mid);
        table.add_via(mid, Name::new("leaf"), [0xEE; 32]);
    });
    let mid2_mod = with_deps(&mid, &|table| {
        direct(table, "leaf_a", &leaf);
        direct(table, "leaf_b", &leaf);
    });
    let app_diverges = with_deps(&app, &|table| {
        let mid = direct(table, "mid", &mid);
        let leaf = via(table, mid, "leaf_a", &leaf);
        table.link(mid, Name::new("leaf_b"), leaf);
    });

    let a_mod = a_mod.finish().unwrap();
    let app_diverges = app_diverges.finish().unwrap();
    let b_mod = b_mod.finish().unwrap();
    let bad_meta_digest = bad_meta_digest.finish().unwrap();
    let mid2_mod = mid2_mod.finish().unwrap();
    let mid_mod = mid_mod.finish().unwrap();
    let prelude_dep = prelude_dep.finish().unwrap();
    let stale_dep = stale_dep.finish().unwrap();
    let stale_transitive = stale_transitive.finish().unwrap();
    let unknown_dep = unknown_dep.finish().unwrap();
    let unresolved = unresolved.finish().unwrap();
    let cases: [(&str, Result<LinkedMirProgram, MirLinkError>, Check); 9] = [
        (
            "meta_digest_mismatch",
            link_ordinary(&[("app", &[], &app, &bad_meta_digest)], 0),
            |e| matches!(e, MirLinkError::MetaDigestMismatch { .. }),
        ),
        (
            "dependency_digest_mismatch",
            link_ordinary(
                &[
                    ("app", &[("dep", 1)], &app, &stale_dep),
                    ("dep", &[], &dep, &dep_mod),
                ],
                0,
            ),
            |e| bind_error(e).is_some_and(|e| matches!(e, BindError::DigestMismatch { .. })),
        ),
        (
            "unknown_dependency",
            link_ordinary(&[("app", &[], &app, &unknown_dep)], 0),
            |e| bind_error(e).is_some_and(|e| matches!(e, BindError::UnknownEdge { .. })),
        ),
        (
            "missing_language_package",
            link_ordinary(&[("app", &[], &app, &prelude_dep)], 0),
            |e| {
                bind_error(e).is_some_and(|e| {
                    matches!(
                        e,
                        BindError::MissingLanguage {
                            language: LangPackage::Baml,
                            ..
                        }
                    )
                })
            },
        ),
        (
            "init_cycle_through_initless_intermediary",
            link_ordinary(
                &[
                    ("a", &[("m", 1)], &a, &a_mod),
                    ("m", &[("b", 2)], &m, &m_mod),
                    ("b", &[("a", 0)], &b, &b_mod),
                ],
                0,
            ),
            |e| matches!(e, MirLinkError::InitCycle { packages } if packages.len() == 2),
        ),
        (
            "unresolved_func_import",
            link_ordinary(
                &[
                    ("app", &[("dep", 1)], &app, &unresolved),
                    ("dep", &[], &dep, &dep_mod),
                ],
                0,
            ),
            |e| matches!(e, MirLinkError::UnresolvedFuncImport { .. }),
        ),
        (
            "invalid_root_package",
            link_ordinary(&[("app", &[], &app, &empty(&app))], 5),
            |e| matches!(e, MirLinkError::InvalidRootPackage { index: 5, count: 1 }),
        ),
        (
            "transitive_dependency_digest_mismatch",
            link_ordinary(
                &[
                    ("leaf", &[], &leaf, &leaf_mod),
                    ("mid", &[("leaf", 0)], &mid, &mid_mod),
                    ("app", &[("mid", 1)], &app, &stale_transitive),
                ],
                2,
            ),
            |e| {
                bind_error(e).is_some_and(|e| {
                    matches!(
                        e,
                        BindError::DigestMismatch { slot: DepSlot(2), expected, .. }
                            if *expected == [0xEE; 32]
                    )
                })
            },
        ),
        (
            "routes_to_one_dependency_diverge",
            link_ordinary(
                &[
                    ("leaf_a", &[], &leaf, &leaf_mod),
                    ("leaf_b", &[], &leaf, &leaf_mod),
                    ("mid", &[("leaf_a", 0), ("leaf_b", 1)], &mid, &mid2_mod),
                    ("app", &[("mid", 2)], &app, &app_diverges),
                ],
                3,
            ),
            |e| {
                bind_error(e).is_some_and(|e| {
                    matches!(
                        e,
                        BindError::Diverges { slot: DepSlot(2), edge, .. }
                            if edge.as_str() == "leaf_b"
                    )
                })
            },
        ),
    ];
    for (name, result, expected) in cases {
        let err = result.expect_err(name);
        assert!(expected(&err), "{name}: unexpected error {err:?}");
    }
}

#[test]
fn post_link_o2_cross_package_inlining_preserves_callee_span_and_scope() {
    let b_meta = meta("pkg_b");
    let mut b_mod = module(&b_meta, &["pkg_b/math.baml"]);
    let add = Statement {
        span: Some(BcuSpan::new(BcuFileId(0), 10, 20)),
        ..assign(0, bin(BinOp::Add, copy(1), int(1)))
    };
    b_mod.funcs.push_local(func(
        free("add_one"),
        int_fn(
            1,
            vec![tmp(RuntimeTy::Int), named("x", RuntimeTy::Int)],
            vec![block(0, vec![add], Terminator::Return)],
        ),
    ));

    let a_meta = meta("pkg_a");
    let mut a_mod = module(&a_meta, &["pkg_a/main.baml"]);
    direct(&mut a_mod.dependencies, "pkg_b", &b_meta);
    let mut entry_block = block(0, vec![], call(FuncId::new(1), vec![copy(1)], 0, 1));
    entry_block.terminator_span = Some(BcuSpan::new(BcuFileId(0), 50, 65));
    a_mod.funcs.push_local(func(
        free("caller"),
        int_fn(
            1,
            vec![tmp(RuntimeTy::Int), named("n", RuntimeTy::Int)],
            vec![entry_block, ret(1)],
        ),
    ));
    a_mod.funcs.push_import(dep_free(1, "add_one"));

    let a_mod = a_mod.finish().unwrap();
    let b_mod = b_mod.finish().unwrap();
    let mut program = link_ordinary(
        &[
            ("pkg_a", &[("pkg_b", 1)], &a_meta, &a_mod),
            ("pkg_b", &[], &b_meta, &b_mod),
        ],
        0,
    )
    .expect("link");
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

    let body = bytecode_body(caller);
    assert!(
        body.blocks
            .iter()
            .all(|b| !matches!(b.terminator, Some(Terminator::Call { .. }))),
        "call to pkg_b::add_one must be inlined"
    );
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
    let stdlib_meta = meta("baml");
    let mut stdlib_mod = module(&stdlib_meta, &["baml/array.baml"]);
    let call_f = Terminator::CallValue {
        has_trace: false,
        layout: CallLayout::positional(1),
        callee: copy(2),
        args: vec![copy(1)],
        destination: local(0),
        target: BlockId(1),
        unwind: None,
    };
    let mut apply_map = int_fn(
        2,
        vec![
            tmp(RuntimeTy::Int),
            named("x", RuntimeTy::Int),
            named("f", RuntimeTy::Unknown),
        ],
        vec![block(0, vec![], call_f), ret(1)],
    );
    apply_map.span = Some(BcuSpan::new(BcuFileId(0), 0, 5));
    stdlib_mod
        .funcs
        .push_local(func(free("apply_map"), apply_map));

    let app_meta = meta("app");
    let mut app_mod = module(&app_meta, &["app/main.baml"]);
    app_mod.dependencies.add_language(LangPackage::Baml);

    let capture_0 = Operand::Copy(Place::Deref(CellId::Capture(0)));
    let mut lambda_body = returns(
        vec![tmp(RuntimeTy::Int), named("v", RuntimeTy::Int)],
        bin(BinOp::Add, copy(1), capture_0),
    );
    lambda_body.captures = vec![Some(RuntimeTy::Int)];
    let mut lambda_fn = bytecode(1, lambda_body);
    lambda_fn.synthetic = Some((SyntheticKind::Lambda, 0));

    let mut app_fn = int_fn(
        1,
        vec![
            tmp(RuntimeTy::Int),
            named("x", RuntimeTy::Int),
            captured(named("k", RuntimeTy::Int)),
            tmp(RuntimeTy::Unknown),
        ],
        vec![
            block(
                0,
                vec![
                    stmt(StatementKind::FreshCell {
                        local: Local(2),
                        carry_value: false,
                    }),
                    assign_to(Place::Deref(CellId::Local(Local(2))), Rvalue::Use(int(10))),
                    assign(
                        3,
                        Rvalue::MakeClosure {
                            lambda_idx: 0,
                            captures: vec![copy(2)],
                            type_arg_templates: vec![],
                        },
                    ),
                ],
                call(FuncId::new(1), vec![copy(1), copy(3)], 0, 1),
            ),
            ret(1),
        ],
    );
    app_fn.lambdas.push(lambda_fn);
    app_mod.funcs.push_local(func(free("run"), app_fn));
    app_mod.funcs.push_import(dep_free(1, "apply_map"));

    let app_mod = app_mod.finish().unwrap();
    let stdlib_mod = stdlib_mod.finish().unwrap();
    let inputs = [
        package(
            "baml",
            PackageKind::Language(LangPackage::Baml),
            &[],
            &stdlib_meta,
            &stdlib_mod,
        ),
        ordinary("app", &[], &app_meta, &app_mod),
    ];

    let mut program = link(&inputs, PackageIdx(1)).expect("link");
    optimize(&mut program, OptLevel::Two);
    program
        .validate()
        .expect("validated after higher-order + closure O2");

    let apply_map_id = FuncId::new(program.package(PackageIdx(0)).func_range.start);
    let run_id = FuncId::new(program.package(PackageIdx(1)).func_range.start);
    let run_fn = &program.func(run_id).1.body;

    assert!(
        run_fn.inline_scopes.len() >= 2,
        "expected apply_map scope + nested closure scope, got {:?}",
        run_fn.inline_scopes
    );
    assert_eq!(
        run_fn.inline_scopes[0].callee,
        InlineCallee::Func(apply_map_id)
    );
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

    let body = bytecode_body(run_fn);
    assert!(body.blocks.iter().all(|b| !matches!(
        b.terminator,
        Some(Terminator::Call { .. } | Terminator::CallValue { .. })
    )));
    assert!(
        body.locals.iter().all(|l| !l.is_captured),
        "expected dead closure cell to be released"
    );
}

#[test]
fn post_link_devirtualization_concrete_vs_open_world_generic() {
    let a_meta = meta("iface_pkg");
    let mut a_mod = module(&a_meta, &["a/show.baml"]);
    a_mod.type_defs.push_local(type_def(
        "Show",
        interface(
            vec![("label", RuntimeTy::Int)],
            vec![("value", vec![RuntimeTy::Unknown], RuntimeTy::Int, None)],
        ),
    ));

    let b_meta = meta("impl_pkg");
    let mut b_mod = module(&b_meta, &["b/widget.baml"]);
    direct(&mut b_mod.dependencies, "iface_pkg", &a_meta);
    let widget_id = b_mod.type_defs.push_local(type_def(
        "Widget",
        class(&[
            ("pad", RuntimeTy::Int, TyTemplate::Int),
            ("label_slot", RuntimeTy::Int, TyTemplate::Int),
        ]),
    ));
    let b_show_id = b_mod.type_defs.push_import(dep_type(1, "Show"));
    let widget_value_fn = b_mod.funcs.push_local(func(
        FuncKey::ImplMethod {
            slot: DepSlot::SELF,
            impl_key: Box::new(impl_key(b_show_id, class_ty(widget_id))),
            name: Name::new("value"),
        },
        method_returning(
            class_rt(widget_id),
            Rvalue::Use(Operand::Copy(field(local(1), 1))),
        ),
    ));
    b_mod.impl_rules.push(impl_rule(
        b_show_id,
        class_ty(widget_id),
        vec![("value", widget_value_fn)],
        &[1],
    ));

    let c_meta = meta("app_pkg");
    let mut c_mod = module(&c_meta, &["c/app.baml"]);
    let impl_pkg = direct(&mut c_mod.dependencies, "impl_pkg", &b_meta);
    via(&mut c_mod.dependencies, impl_pkg, "iface_pkg", &a_meta);
    let c_widget_id = c_mod.type_defs.push_import(dep_type(1, "Widget"));
    let c_show_id = c_mod.type_defs.push_import(dep_type(2, "Show"));
    let call_value = |dest| virtual_call(iface(c_show_id), "value", vec![copy(1)], dest, 1);
    let type_var_t = || RuntimeTy::TypeVar(ParamTy::new(0, Name::new("T")));
    let widget_77 = |type_args| class_agg(c_widget_id, type_args, false, vec![int(0), int(77)]);

    let concrete_body = body(
        vec![
            tmp(RuntimeTy::Int),
            named("w", class_rt(c_widget_id)),
            named("lbl", RuntimeTy::Int),
            named("res", RuntimeTy::Int),
        ],
        vec![
            block(
                0,
                vec![
                    assign(1, widget_77(vec![])),
                    assign(
                        2,
                        Rvalue::VirtualFieldAccess {
                            iface: iface(c_show_id),
                            receiver: copy(1),
                            field_index: 0,
                            field: Name::new("label"),
                        },
                    ),
                ],
                call_value(3),
            ),
            block(
                1,
                vec![assign(0, bin(BinOp::Add, copy(3), copy(2)))],
                Terminator::Return,
            ),
        ],
    );
    let generic_body = body(
        vec![tmp(RuntimeTy::Int), named("x", type_var_t())],
        vec![block(0, vec![], call_value(0)), ret(1)],
    );
    let param_class_body = body(
        vec![
            tmp(RuntimeTy::Int),
            named("w", RuntimeTy::Class(c_widget_id, Box::new([type_var_t()]))),
        ],
        vec![
            block(
                0,
                vec![assign(1, widget_77(vec![TyTemplate::TypeArgRef(0)]))],
                call_value(0),
            ),
            ret(1),
        ],
    );
    for (name, arity, body) in [
        ("concrete_caller", 0, concrete_body),
        ("generic_caller", 1, generic_body),
        ("param_class_caller", 0, param_class_body),
    ] {
        c_mod
            .funcs
            .push_local(func(free(name), bytecode(arity, body)));
    }

    let a_mod = a_mod.finish().unwrap();
    let b_mod = b_mod.finish().unwrap();
    let c_mod = c_mod.finish().unwrap();
    let pkgs: [OrdinaryPackage<'_>; 3] = [
        ("iface_pkg", &[], &a_meta, &a_mod),
        ("impl_pkg", &[("iface_pkg", 0)], &b_meta, &b_mod),
        ("app_pkg", &[("impl_pkg", 1)], &c_meta, &c_mod),
    ];

    let mut prog_o1 = link_ordinary(&pkgs, 2).expect("link");
    optimize(&mut prog_o1, OptLevel::One);
    prog_o1.validate().expect("validated after O1");

    let impl_value_id = FuncId::new(prog_o1.package(PackageIdx(1)).func_range.start);
    let c_base = prog_o1.package(PackageIdx(2)).func_range.start;

    let concrete_o1 = func_body(&prog_o1, c_base);
    assert!(
        called_func(concrete_o1.blocks[0].terminator.as_ref()) == Some(impl_value_id),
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

    for offset in [1, 2] {
        assert!(matches!(
            func_body(&prog_o1, c_base + offset).blocks[0].terminator,
            Some(Terminator::VirtualCall { .. })
        ));
    }

    let mut prog_o2 = link_ordinary(&pkgs, 2).expect("link");
    optimize(&mut prog_o2, OptLevel::Two);
    prog_o2.validate().expect("validated after O2");
    let concrete_o2_fn = &prog_o2.func(FuncId::new(c_base)).1.body;
    assert_eq!(concrete_o2_fn.inline_scopes.len(), 1);
    assert_eq!(
        concrete_o2_fn.inline_scopes[0].callee,
        InlineCallee::Func(impl_value_id)
    );
    assert!(matches!(
        func_body(&prog_o2, c_base + 1).blocks[0].terminator,
        Some(Terminator::VirtualCall { .. })
    ));
}

#[test]
fn parallel_link_and_o2_are_deterministic() {
    let int_param = || vec![tmp(RuntimeTy::Int), named("x", RuntimeTy::Int)];
    let lib_meta = meta("lib");
    let mut lib_mod = module(&lib_meta, &["lib/helpers.baml"]);
    for i in 0..16 {
        let helper = bytecode(1, returns(int_param(), bin(BinOp::Add, copy(1), int(i))));
        lib_mod
            .funcs
            .push_local(func(free(&format!("h_{i}")), helper));
    }

    let app_meta = meta("app");
    let mut app_mod = module(&app_meta, &["app/callers.baml"]);
    direct(&mut app_mod.dependencies, "lib", &lib_meta);
    for i in 0..16u32 {
        let blocks = vec![
            block(0, vec![], call(FuncId::new(16 + i), vec![copy(1)], 0, 1)),
            ret(1),
        ];
        app_mod.funcs.push_local(func(
            free(&format!("caller_{i}")),
            int_fn(1, int_param(), blocks),
        ));
    }
    for i in 0..16 {
        app_mod.funcs.push_import(dep_free(1, &format!("h_{i}")));
    }

    let app_mod = app_mod.finish().unwrap();
    let lib_mod = lib_mod.finish().unwrap();
    let pkgs: [OrdinaryPackage<'_>; 2] = [
        ("app", &[("lib", 1)], &app_meta, &app_mod),
        ("lib", &[], &lib_meta, &lib_mod),
    ];
    let [run1, run2] = [1, 2].map(|run| {
        let mut program = link_ordinary(&pkgs, 0).unwrap_or_else(|e| panic!("link {run}: {e:?}"));
        optimize(&mut program, OptLevel::Two);
        program
            .validate()
            .unwrap_or_else(|e| panic!("validate {run}: {e:?}"));
        program
    });
    assert_eq!(run1, run2);
}

#[test]
fn post_link_o2_recursion_guard_and_generic_template_substitution() {
    let b_meta = meta("pkg_b");
    let mut b_mod = module(&b_meta, &["b/lib.baml"]);
    let load_t = load_type(TyTemplate::TypeArgRef(0));
    b_mod.funcs.push_local(func(
        free("type_of"),
        bytecode(0, returns(vec![tmp(RuntimeTy::Type)], load_t)),
    ));

    let a_meta = meta("pkg_a");
    let mut a_mod = module(&a_meta, &["a/main.baml"]);
    direct(&mut a_mod.dependencies, "pkg_b", &b_meta);
    let call_type_of = int_fn(
        0,
        vec![tmp(RuntimeTy::Type), tmp(RuntimeTy::Type)],
        vec![
            block(
                0,
                vec![assign(1, load_type(TyTemplate::Int))],
                generic_call(FuncId::new(3), 1, vec![copy(1)], 0, 1),
            ),
            ret(1),
        ],
    );
    let forward_to = |callee: u32| {
        int_fn(
            1,
            vec![tmp(RuntimeTy::Int), named("x", RuntimeTy::Int)],
            vec![
                block(0, vec![], call(FuncId::new(callee), vec![copy(1)], 0, 1)),
                ret(1),
            ],
        )
    };
    a_mod
        .funcs
        .push_local(func(free("call_type_of"), call_type_of));
    a_mod.funcs.push_local(func(free("ping"), forward_to(2)));
    a_mod.funcs.push_local(func(free("pong"), forward_to(1)));
    a_mod.funcs.push_import(dep_free(1, "type_of"));

    let a_mod = a_mod.finish().unwrap();
    let b_mod = b_mod.finish().unwrap();
    let mut program = link_ordinary(
        &[
            ("pkg_a", &[("pkg_b", 1)], &a_meta, &a_mod),
            ("pkg_b", &[], &b_meta, &b_mod),
        ],
        0,
    )
    .expect("link");
    optimize(&mut program, OptLevel::Two);
    program.validate().expect("validated");

    let has_concrete_load_type = func_body(&program, 0).blocks.iter().any(|b| {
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

    let ping_fn = &program.func(FuncId::new(1)).1.body;
    assert_eq!(ping_fn.inline_scopes.len(), 1);
    assert!(
        calls(bytecode_body(ping_fn), FuncId::new(1)),
        "mutual recursion must preserve recursive call to ping instead of diverging"
    );
}

#[test]
fn post_link_devirtualization_falls_back_to_interface_default_method() {
    let meta = meta("pkg");
    let mut module = module(&meta, &["main.baml"]);

    let greet_id = module.type_defs.push_local(type_def(
        "Greet",
        interface(
            vec![],
            vec![(
                "hi",
                vec![RuntimeTy::Unknown],
                RuntimeTy::Int,
                Some(FuncId::new(0)),
            )],
        ),
    ));
    let person_id = module.type_defs.push_local(type_def("Person", class(&[])));

    let default_hi = module.funcs.push_local(func(
        FuncKey::InterfaceDefault {
            interface: greet_id,
            name: Name::new("hi"),
        },
        method_returning(RuntimeTy::Unknown, Rvalue::Use(int(123))),
    ));
    assert_eq!(default_hi, FuncId::new(0));

    module
        .impl_rules
        .push(impl_rule(greet_id, class_ty(person_id), vec![], &[]));

    let caller = int_fn(
        0,
        vec![tmp(RuntimeTy::Int), named("p", class_rt(person_id))],
        vec![
            block(
                0,
                vec![assign(1, new_class(person_id, vec![]))],
                virtual_call(iface(greet_id), "hi", vec![copy(1)], 0, 1),
            ),
            ret(1),
        ],
    );
    module.funcs.push_local(func(free("run"), caller));

    let module = module.finish().unwrap();
    let program = link_and_optimize(&meta, &module, OptLevel::One);
    assert!(
        matches!(
            func_body(&program, 1).blocks[0].terminator,
            Some(Terminator::Call {
                callee: Operand::Constant(Constant::Function(id)),
                ntypeargs: 1,
                ..
            }) if id == FuncId::new(0)
        ),
        "expected adopted default method call with ntypeargs = 1 ([Self])"
    );
}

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
    let meta = meta("pkg");
    let mut module = module(&meta, &["main.baml"]);

    let u_val = RuntimeTy::TypeVar(ParamTy::new(2, Name::new("U")));
    let mut compacted_fn = bytecode(
        0,
        returns(
            vec![tmp(RuntimeTy::Int), named("u_val", u_val)],
            Rvalue::TypeTag(local(1)),
        ),
    );
    compacted_fn.signature = Some(sig_with_type_params(&["T", "U", "V"]));

    let scoped_t = RuntimeTy::TypeVar(ParamTy::new(SCOPED_PARAM_BIT, Name::new("T")));
    let mut scoped_fn = bytecode(
        0,
        returns(
            vec![tmp(RuntimeTy::Int), named("scoped_t", scoped_t)],
            Rvalue::Use(int(2)),
        ),
    );
    scoped_fn.signature = Some(sig_with_type_params(&["T"]));

    let caller = int_fn(
        0,
        vec![
            tmp(RuntimeTy::Int),
            tmp(RuntimeTy::Type),
            tmp(RuntimeTy::Type),
            tmp(RuntimeTy::Type),
            named("r1", RuntimeTy::Int),
            named("r2", RuntimeTy::Int),
        ],
        vec![
            block(
                0,
                vec![
                    assign(1, load_type(TyTemplate::Int)),
                    assign(2, load_type(TyTemplate::String)),
                    assign(3, load_type(TyTemplate::Bool)),
                ],
                generic_call(FuncId::new(0), 3, vec![copy(1), copy(2), copy(3)], 4, 1),
            ),
            block(
                1,
                vec![],
                generic_call(FuncId::new(1), 1, vec![copy(1)], 5, 2),
            ),
            block(
                2,
                vec![assign(0, bin(BinOp::Add, copy(4), copy(5)))],
                Terminator::Return,
            ),
        ],
    );

    module
        .funcs
        .push_local(func(free("compacted"), compacted_fn));
    module.funcs.push_local(func(free("scoped"), scoped_fn));
    module.funcs.push_local(func(free("caller"), caller));

    let module = module.finish().unwrap();
    let program = link_and_optimize(&meta, &module, OptLevel::Two);

    let caller = &program.func(FuncId::new(2)).1.body;
    assert_eq!(caller.inline_scopes.len(), 1);
    assert_eq!(
        caller.inline_scopes[0].callee,
        InlineCallee::Func(FuncId::new(0))
    );

    let body = bytecode_body(caller);
    assert_eq!(
        local_named(body, "u_val").ty,
        RuntimeTy::String,
        "U@2 must substitute to slot 1 (String), not slot 2 (Bool)"
    );
    assert!(
        calls(body, FuncId::new(1)),
        "scoped let-type callee must remain a Call"
    );
}

#[test]
fn p0_devirtualize_does_not_cross_landing_pad_or_unwind_edge() {
    let meta = meta("pkg");
    let mut module = module(&meta, &["main.baml"]);

    let show_id = module.type_defs.push_local(type_def(
        "Show",
        interface(
            vec![],
            vec![("val", vec![RuntimeTy::Unknown], RuntimeTy::Int, None)],
        ),
    ));
    let widget_id = module.type_defs.push_local(type_def("Widget", class(&[])));
    let widget_val = module.funcs.push_local(func(
        FuncKey::ImplMethod {
            slot: DepSlot::SELF,
            impl_key: Box::new(impl_key(show_id, class_ty(widget_id))),
            name: Name::new("val"),
        },
        method_returning(class_rt(widget_id), Rvalue::Use(int(1))),
    ));
    module.impl_rules.push(impl_rule(
        show_id,
        class_ty(widget_id),
        vec![("val", widget_val)],
        &[],
    ));

    let new_widget = || vec![assign(1, new_class(widget_id, vec![]))];
    let call_val = || virtual_call(iface(show_id), "val", vec![copy(1)], 0, 2);
    let unknown = |name| named(name, RuntimeTy::Unknown);

    let mut b0_a = block(0, new_widget(), Terminator::Return);
    b0_a.unwind = Some(BlockId(1));
    let mut b1_a = block(1, vec![], call_val());
    b1_a.landing = Some(Landing {
        error_local: Local(2),
        context_local: Local(3),
    });
    let case_a = int_fn(
        1,
        vec![
            tmp(RuntimeTy::Int),
            unknown("x"),
            unknown("err"),
            unknown("ctx"),
        ],
        vec![b0_a, b1_a, ret(2)],
    );

    let mut b1_b = block(1, vec![], call_val());
    b1_b.landing = Some(Landing {
        error_local: Local(1),
        context_local: Local(2),
    });
    let case_b = int_fn(
        0,
        vec![tmp(RuntimeTy::Int), unknown("err"), unknown("ctx")],
        vec![block(0, new_widget(), goto(1)), b1_b, ret(2)],
    );

    module.funcs.push_local(func(free("case_unwind"), case_a));
    module.funcs.push_local(func(free("case_landing"), case_b));

    let module = module.finish().unwrap();
    let program = link_and_optimize(&meta, &module, OptLevel::Two);
    for func_idx in [1u32, 2u32] {
        assert!(
            has_virtual_call(func_body(&program, func_idx)),
            "func {func_idx} must NOT devirtualize across unwind/landing pad"
        );
    }
}

#[test]
fn p0_traced_declaration_hook_is_not_inlined_into() {
    let meta = meta("pkg");
    let mut module = module(&meta, &["main.baml"]);

    module.funcs.push_local(func(
        free("helper"),
        bytecode(0, returns(vec![tmp(RuntimeTy::Int)], Rvalue::Use(int(7)))),
    ));

    let traced_caller = |hook: StatementKind| {
        int_fn(
            0,
            vec![tmp(RuntimeTy::Int), tmp(RuntimeTy::Unknown)],
            vec![
                block(0, vec![stmt(hook)], call(FuncId::new(0), vec![], 0, 1)),
                ret(1),
            ],
        )
    };
    for (name, hook) in [
        (
            "apply_hook",
            StatementKind::Intrinsic {
                op: IntrinsicOp::ApplyTraceHook,
                args: vec![Operand::Constant(Constant::Null)],
            },
        ),
        (
            "builtin_hook",
            StatementKind::Intrinsic {
                op: IntrinsicOp::BuiltinTraceHook(BuiltinTraceHook::Span),
                args: vec![],
            },
        ),
        (
            "hook_settings",
            StatementKind::Assign {
                destination: local(1),
                value: Rvalue::TraceHookSettings {
                    with_settings: true,
                },
            },
        ),
    ] {
        module
            .funcs
            .push_local(func(free(name), traced_caller(hook)));
    }

    let module = module.finish().unwrap();
    let program = link_and_optimize(&meta, &module, OptLevel::Two);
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
    let union_impl_key = |iface, bound, members: [_; 2], assoc: [(&str, TyTemplate); 2]| ImplKey {
        interface: iface,
        for_ty_pattern: TyTemplate::Union(Box::new(members.map(class_ty))),
        interface_args: vec![],
        generic_param_bounds: vec![vec![RuntimeInterfaceBound {
            interface: bound,
            args: vec![],
            assoc: assoc.into_iter().map(|(n, t)| (Name::new(n), t)).collect(),
        }]],
    };

    let a_meta = meta("pkg_a");
    let mut a_mod = module(&a_meta, &["a.baml"]);
    let [iface_id, bound_iface_id] = ["Iface", "Bound"].map(|n| {
        a_mod
            .type_defs
            .push_local(type_def(n, interface(vec![], vec![])))
    });
    let [cls_a, cls_b] =
        ["Alpha", "Beta"].map(|n| a_mod.type_defs.push_local(type_def(n, class(&[]))));
    a_mod.funcs.push_local(func(
        FuncKey::ImplMethod {
            slot: DepSlot::SELF,
            impl_key: Box::new(union_impl_key(
                iface_id,
                bound_iface_id,
                [cls_a, cls_b],
                [("Z", TyTemplate::Int), ("A", TyTemplate::String)],
            )),
            name: Name::new("run"),
        },
        bytecode(0, body(vec![tmp(RuntimeTy::Null)], vec![ret(0)])),
    ));

    let b_meta = meta("pkg_b");
    let mut b_mod = module(&b_meta, &["b.baml"]);
    direct(&mut b_mod.dependencies, "pkg_a", &a_meta);
    let [b_iface, b_bound, b_cls_b, b_cls_a] =
        ["Iface", "Bound", "Beta", "Alpha"].map(|n| b_mod.type_defs.push_import(dep_type(1, n)));
    b_mod.funcs.push_import(FuncKey::ImplMethod {
        slot: DepSlot(1),
        impl_key: Box::new(union_impl_key(
            b_iface,
            b_bound,
            [b_cls_b, b_cls_a],
            [("A", TyTemplate::String), ("Z", TyTemplate::Int)],
        )),
        name: Name::new("run"),
    });

    let a_mod = a_mod.finish().unwrap();
    let b_mod = b_mod.finish().unwrap();
    let program = link_ordinary(
        &[
            ("pkg_a", &[], &a_meta, &a_mod),
            ("pkg_b", &[("pkg_a", 0)], &b_meta, &b_mod),
        ],
        1,
    )
    .expect("reversed union & assoc ImplKey must link");
    program.validate().expect("validated");
}

#[test]
fn p1_union_normalization_and_ground_projection_reduction_in_inline() {
    let meta = meta("pkg");
    let mut module = module(&meta, &["main.baml"]);

    let has_item = module
        .type_defs
        .push_local(type_def("HasItem", interface(vec![], vec![])));
    let [bag, empty_cls] =
        ["Bag", "Empty"].map(|n| module.type_defs.push_local(type_def(n, class(&[]))));

    let mut item_rule = impl_rule(has_item, class_ty(bag), vec![], &[]);
    item_rule.interface_assoc = vec![(Name::new("Item"), TyTemplate::String)];
    module.impl_rules.push(item_rule);

    let type_var_t = || RuntimeTy::TypeVar(ParamTy::new(0, Name::new("T")));
    let u = RuntimeTy::Union(Box::new([
        type_var_t(),
        RuntimeTy::Never,
        RuntimeTy::Union(Box::new([class_rt(bag), RuntimeTy::Never])),
    ]));
    let proj = RuntimeTy::AssociatedTypeProjection {
        base: Box::new(type_var_t()),
        interface: Box::new(RuntimeInterface::new(has_item, Box::new([]), Box::new([]))),
        member: Name::new("Item"),
    };
    let mut callee_fn = int_fn(
        0,
        vec![
            tmp(RuntimeTy::Int),
            named("u", u),
            named("proj", proj),
            tmp(RuntimeTy::Int),
            tmp(RuntimeTy::Int),
        ],
        vec![block(
            0,
            vec![
                assign(3, Rvalue::TypeTag(local(1))),
                assign(4, Rvalue::TypeTag(local(2))),
                assign(0, bin(BinOp::Add, copy(3), copy(4))),
            ],
            Terminator::Return,
        )],
    );
    callee_fn.signature = Some(sig_with_type_params(&["T"]));

    let make_caller = |ty: TyTemplate| {
        int_fn(
            0,
            vec![tmp(RuntimeTy::Int), tmp(RuntimeTy::Type)],
            vec![
                block(
                    0,
                    vec![assign(1, load_type(ty))],
                    generic_call(FuncId::new(0), 1, vec![copy(1)], 0, 1),
                ),
                ret(1),
            ],
        )
    };

    module.funcs.push_local(func(free("f"), callee_fn));
    module
        .funcs
        .push_local(func(free("call_bag"), make_caller(class_ty(bag))));
    module
        .funcs
        .push_local(func(free("call_empty"), make_caller(class_ty(empty_cls))));

    let module = module.finish().unwrap();
    let program = link_and_optimize(&meta, &module, OptLevel::Two);

    let call_bag = &program.func(FuncId::new(1)).1.body;
    assert_eq!(call_bag.inline_scopes.len(), 1);
    let bag_body = bytecode_body(call_bag);
    assert_eq!(local_named(bag_body, "u").ty, class_rt(bag));
    assert_eq!(local_named(bag_body, "proj").ty, RuntimeTy::String);

    let call_empty = &program.func(FuncId::new(2)).1.body;
    assert!(
        call_empty.inline_scopes.is_empty(),
        "unreducible ground projection must prevent inlining"
    );
}

#[test]
fn p1_optional_arg_inlining_folds_constant_bool_branch_and_eliminates_take() {
    let meta = meta("pkg");
    let mut module = module(&meta, &["main.baml"]);

    let opt_param = LocalDecl {
        maybe_omitted: true,
        ..named("y", RuntimeTy::Int)
    };
    let mut callee_fn = int_fn(
        1,
        vec![tmp(RuntimeTy::Int), opt_param, tmp(RuntimeTy::Bool)],
        vec![
            block(
                0,
                vec![assign(2, Rvalue::IsOmitted(local(1)))],
                branch(2, 1, 2),
            ),
            block(1, vec![assign(0, Rvalue::Use(int(42)))], Terminator::Return),
            block(
                2,
                vec![assign(0, Rvalue::Take(local(1)))],
                Terminator::Return,
            ),
        ],
    );
    callee_fn.layout = CallLayout(vec![Some(Name::new("y"))]);

    let omitted = Operand::Constant(Constant::OmittedArg);
    let caller = int_fn(
        0,
        vec![tmp(RuntimeTy::Int)],
        vec![
            block(0, vec![], call(FuncId::new(0), vec![omitted], 0, 1)),
            ret(1),
        ],
    );

    module
        .funcs
        .push_local(func(free("with_default"), callee_fn));
    module.funcs.push_local(func(free("caller"), caller));

    let module = module.finish().unwrap();
    let program = link_and_optimize(&meta, &module, OptLevel::Two);

    let caller = &program.func(FuncId::new(1)).1.body;
    assert_eq!(caller.inline_scopes.len(), 1);
    let body = bytecode_body(caller);
    assert!(
        body.blocks
            .iter()
            .all(|b| !matches!(b.terminator, Some(Terminator::Branch { .. }))),
        "expected constant-bool Branch to fold into Goto"
    );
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
fn diamond_dependency_unifies_on_single_package_and_digest() {
    let [d_meta, b_meta, c_meta, a_meta] = ["leaf_d", "pkg_b", "pkg_c", "pkg_a"].map(meta);
    let mut d_mod = module(&d_meta, &[]);
    d_mod.type_defs.push_local(type_def("Token", class(&[])));
    let d_digest = d_meta.payload_digest();

    let b_mod = module(&b_meta, &[]);

    let mut c_mod = module(&c_meta, &[]);
    direct(&mut c_mod.dependencies, "d_from_c", &d_meta);
    c_mod.type_defs.push_import(dep_type(1, "Token"));

    let mut a_mod = module(&a_meta, &[]);
    let d = a_mod.dependencies.add_package(d_meta.payload_digest());
    direct(&mut a_mod.dependencies, "b", &b_meta);
    let c = direct(&mut a_mod.dependencies, "c", &c_meta);
    a_mod.dependencies.link(c, Name::new("d_from_c"), d);
    a_mod.type_defs.push_import(dep_type(1, "Token"));

    let a_mod = a_mod.finish().unwrap();
    let b_mod = b_mod.finish().unwrap();
    let c_mod = c_mod.finish().unwrap();
    let d_mod = d_mod.finish().unwrap();
    let program = link_ordinary(
        &[
            ("leaf_d", &[], &d_meta, &d_mod),
            ("pkg_b", &[], &b_meta, &b_mod),
            ("pkg_c", &[("d_from_c", 0)], &c_meta, &c_mod),
            ("pkg_a", &[("b", 1), ("c", 2)], &a_meta, &a_mod),
        ],
        3,
    )
    .expect("diamond link succeeds purely by digest");
    assert_eq!(program.package(PackageIdx(0)).meta_digest, d_digest);
    assert_eq!(program.type_defs.len(), 1);
}

fn bind_error(error: &MirLinkError) -> Option<&BindError> {
    match error {
        MirLinkError::DependencyTable { source, .. } => Some(source),
        _ => None,
    }
}

#[test]
fn packages_with_one_interface_are_told_apart_by_their_routes() {
    let [leaf, mid, app] = ["leaf", "mid", "app"].map(meta);
    let leaf_mod = module(&leaf, &[]).finish().unwrap();
    let mut mid_mod = module(&mid, &[]);
    direct(&mut mid_mod.dependencies, "leaf_a", &leaf);
    direct(&mut mid_mod.dependencies, "leaf_b", &leaf);
    let mid_mod = mid_mod.finish().unwrap();
    for (edge, expected) in [("leaf_a", 0), ("leaf_b", 1)] {
        let mut app_mod = module(&app, &[]);
        let mid_slot = direct(&mut app_mod.dependencies, "mid", &mid);
        via(&mut app_mod.dependencies, mid_slot, edge, &leaf);
        let app_mod = app_mod.finish().unwrap();
        let inputs = [
            ordinary("leaf_a", &[], &leaf, &leaf_mod),
            ordinary("leaf_b", &[], &leaf, &leaf_mod),
            ordinary("mid", &[("leaf_a", 0), ("leaf_b", 1)], &mid, &mid_mod),
            ordinary("app", &[("mid", 2)], &app, &app_mod),
        ];
        let (_, bound) =
            crate::bind::validate_and_bind(&inputs, PackageIdx::of(3)).expect("the link binds");
        assert_eq!(
            bound[3],
            [3, 2, expected].map(PackageIdx::of),
            "`mid.{edge}` binds the package that edge reaches"
        );
    }
}

#[test]
fn validate_rejects_out_of_bounds_and_disjoint_type_field_projections() {
    let meta = meta("pkg");
    let mut m = module(&meta, &["main.baml"]);
    let pair_id = m.type_defs.push_local(type_def(
        "Pair",
        class(&[
            ("label", RuntimeTy::String, TyTemplate::String),
            ("count", RuntimeTy::Int, TyTemplate::Int),
        ]),
    ));
    let pair_ty = class_rt(pair_id);

    let ok_fn = int_fn(
        1,
        vec![tmp(RuntimeTy::Int), named("p", pair_ty.clone())],
        vec![block(
            0,
            vec![assign(0, Rvalue::Use(Operand::Copy(field(local(1), 1))))],
            Terminator::Return,
        )],
    );
    m.funcs.push_local(func(free("ok"), ok_fn));
    let m_ok = m.finish().unwrap();
    let mut program = link_ordinary(&[("pkg", &[], &meta, &m_ok)], 0).expect("valid link");
    program.validate().expect("valid field projection passes");

    if let baml_bcu::mir::MirFunctionKind::Bytecode(body) = &mut program.funcs[0].1.body.kind {
        body.blocks[0].statements[0].kind = StatementKind::Assign {
            destination: local(0),
            value: Rvalue::Use(Operand::Copy(field(local(1), 2))),
        };
    }
    let err = program
        .validate()
        .expect_err("out-of-bounds class Place::Field must fail validation");
    assert!(
        err.to_string().contains("out of bounds"),
        "unexpected error: {err}"
    );

    if let baml_bcu::mir::MirFunctionKind::Bytecode(body) = &mut program.funcs[0].1.body.kind {
        body.blocks[0].statements[0].kind = StatementKind::Assign {
            destination: local(0),
            value: Rvalue::Use(Operand::Copy(field(local(1), 0))),
        };
    }
    let err = program
        .validate()
        .expect_err("disjoint-type Place::Field assignment must fail validation");
    assert!(
        err.to_string().contains("crosses disjoint types"),
        "unexpected error: {err}"
    );

    if let baml_bcu::mir::MirFunctionKind::Bytecode(body) = &mut program.funcs[0].1.body.kind {
        body.locals[1].ty = RuntimeTy::Tuple(Box::new([RuntimeTy::String, RuntimeTy::Int]));
        body.blocks[0].statements[0].kind = StatementKind::Assign {
            destination: local(0),
            value: Rvalue::Use(Operand::Copy(field(local(1), 3))),
        };
    }
    let err = program
        .validate()
        .expect_err("out-of-bounds tuple Place::Field must fail validation");
    assert!(
        err.to_string()
            .contains("tuple Place::Field index 3 out of bounds"),
        "unexpected error: {err}"
    );

    let mut program = link_ordinary(&[("pkg", &[], &meta, &m_ok)], 0).expect("valid link");
    let bad_lambda = int_fn(
        1,
        vec![tmp(RuntimeTy::Int), named("p", pair_ty)],
        vec![block(
            0,
            vec![assign(0, Rvalue::Use(Operand::Copy(field(local(1), 2))))],
            Terminator::Return,
        )],
    );
    program.funcs[0].1.body.lambdas.push(bad_lambda);
    let err = program
        .validate()
        .expect_err("out-of-bounds Place::Field in nested lambda must fail validation");
    assert!(
        err.to_string().contains("out of bounds"),
        "unexpected error: {err}"
    );

    program.funcs[0].1.body.kind = baml_bcu::mir::MirFunctionKind::Builtin {
        kind: baml_bcu::mir::BuiltinKind::Vm,
        native_key__vm_only: None,
        rust: None,
    };
    let err = program
        .validate()
        .expect_err("out-of-bounds Place::Field in lambda under builtin parent must fail");
    assert!(
        err.to_string().contains("out of bounds"),
        "unexpected error: {err}"
    );
}
