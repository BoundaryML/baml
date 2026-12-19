use baml_base::{ClaimedIdentity, Name};
use baml_bcu::{
    BcuFileId, BcuMeta, BcuModule, BcuModuleTables, COMPILER_VERSION, FuncId, FuncKey,
    LocalClassDecl, LocalClassField, LocalEnumDecl, LocalEnumVariant, LocalFunc, LocalGlobal,
    LocalInterfaceDecl, LocalInterfaceField, LocalInterfaceMethod, LocalTypeDecl, LocalTypeDef,
    PackageInterface, SymbolTable, TypeDefId, TypeDefRef,
    mir::{
        AggregateKind, BasicBlock, BinOp, BlockId, CallLayout, Constant, FunctionOrigin, ImplKey,
        ImplRule, IndexKind, Local, LocalDecl, MirFunction, MirFunctionBody, MirFunctionKind,
        Operand, OperandKind, OptLevel, Place, RuntimeTy, Rvalue, Statement, StatementKind,
        Terminator, TyTemplate, TyTemplateInterface,
    },
};
use baml_type::{
    ClassCrossing, WireName,
    wire::{DepSlot, Dependencies},
};

use crate::{
    LinkedMirProgram, LinkedPackage, MirLinkError, MirPackageInput, PackageEdge, PackageIdx,
    PackageKind, link, optimize,
};

pub fn local(n: usize) -> Place {
    Place::Local(Local(n))
}

pub fn field(base: Place, field: usize) -> Place {
    Place::Field {
        base: Box::new(base),
        field,
    }
}

pub fn index(base: Place, index: usize) -> Place {
    Place::Index {
        base: Box::new(base),
        index: Local(index),
        kind: IndexKind::Array,
    }
}

pub fn copy(n: usize) -> Operand {
    Operand::Copy(local(n))
}

pub fn int(v: i64) -> Operand {
    Operand::Constant(Constant::Int(v))
}

pub fn string(s: &str) -> Operand {
    Operand::Constant(Constant::String(s.into()))
}

pub fn boolean(b: bool) -> Operand {
    Operand::Constant(Constant::Bool(b))
}

pub fn bin(op: BinOp, left: Operand, right: Operand) -> Rvalue {
    Rvalue::BinaryOp {
        op,
        kind: OperandKind::Int,
        left,
        right,
    }
}

pub fn class_agg(
    class: TypeDefId,
    type_arg_templates: Vec<TyTemplate>,
    finalizable: bool,
    fields: Vec<Operand>,
) -> Rvalue {
    Rvalue::Aggregate {
        kind: AggregateKind::Class {
            class,
            type_arg_templates,
            finalizable,
        },
        fields,
    }
}

pub fn new_class(class: TypeDefId, fields: Vec<Operand>) -> Rvalue {
    class_agg(class, Vec::new(), false, fields)
}

pub fn load_type(template: TyTemplate) -> Rvalue {
    Rvalue::LoadType {
        template,
        scoped_ty: None,
    }
}

pub fn stmt(kind: StatementKind) -> Statement {
    Statement { kind, span: None }
}

pub fn assign(n: usize, value: Rvalue) -> Statement {
    assign_to(local(n), value)
}

pub fn assign_to(destination: Place, value: Rvalue) -> Statement {
    stmt(StatementKind::Assign { destination, value })
}

pub fn generic_call(
    callee: FuncId,
    ntypeargs: usize,
    args: Vec<Operand>,
    dest: usize,
    target: usize,
) -> Terminator {
    Terminator::Call {
        has_trace: false,
        callee: Operand::Constant(Constant::Function(callee)),
        args,
        ntypeargs,
        destination: local(dest),
        target: BlockId(target),
        unwind: None,
    }
}

pub fn call(callee: FuncId, args: Vec<Operand>, dest: usize, target: usize) -> Terminator {
    generic_call(callee, 0, args, dest, target)
}

pub fn virtual_call(
    iface: TyTemplateInterface,
    method: &str,
    args: Vec<Operand>,
    dest: usize,
    target: usize,
) -> Terminator {
    Terminator::VirtualCall {
        has_trace: false,
        layout: CallLayout::positional(args.len()),
        iface,
        method: method.to_owned(),
        args,
        ntypeargs: 0,
        self_arg: 0,
        destination: local(dest),
        target: BlockId(target),
        unwind: None,
    }
}

pub fn goto(target: usize) -> Terminator {
    Terminator::Goto {
        target: BlockId(target),
    }
}

pub fn branch(cond: usize, then_block: usize, else_block: usize) -> Terminator {
    Terminator::Branch {
        condition: copy(cond),
        then_block: BlockId(then_block),
        else_block: BlockId(else_block),
    }
}

pub fn block(id: usize, statements: Vec<Statement>, terminator: Terminator) -> BasicBlock {
    let mut b = BasicBlock::new(BlockId(id));
    b.statements = statements;
    b.terminator = Some(terminator);
    b
}

pub fn ret(id: usize) -> BasicBlock {
    block(id, Vec::new(), Terminator::Return)
}

pub fn tmp(ty: RuntimeTy) -> LocalDecl {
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

pub fn named(name: &str, ty: RuntimeTy) -> LocalDecl {
    LocalDecl {
        name: Some(Name::new(name)),
        ..tmp(ty)
    }
}

pub fn captured(decl: LocalDecl) -> LocalDecl {
    LocalDecl {
        is_captured: true,
        ..decl
    }
}

pub fn body(locals: Vec<LocalDecl>, blocks: Vec<BasicBlock>) -> MirFunctionBody {
    MirFunctionBody {
        blocks,
        entry: BlockId(0),
        locals,
        captures: Vec::new(),
    }
}

pub fn bytecode(arity: usize, body: MirFunctionBody) -> MirFunction {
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

pub fn returns(locals: Vec<LocalDecl>, value: Rvalue) -> MirFunctionBody {
    body(
        locals,
        vec![block(0, vec![assign(0, value)], Terminator::Return)],
    )
}

pub fn called_func(terminator: Option<&Terminator>) -> Option<FuncId> {
    match terminator {
        Some(Terminator::Call {
            callee: Operand::Constant(Constant::Function(f)),
            ..
        }) => Some(*f),
        _ => None,
    }
}

pub fn bytecode_body(f: &MirFunction) -> &MirFunctionBody {
    let MirFunctionKind::Bytecode(body) = &f.kind else {
        panic!("expected a bytecode body");
    };
    body
}

pub fn func(key: FuncKey, body: MirFunction) -> LocalFunc {
    LocalFunc {
        key,
        file: Some(BcuFileId(0)),
        body,
    }
}

pub fn free(name: &str) -> FuncKey {
    FuncKey::Free(WireName::own(Vec::new(), Name::new(name)))
}

pub fn dep_item(slot: u32, name: &str) -> WireName {
    WireName::qualified(DepSlot(slot), Vec::new(), Name::new(name))
}

pub fn dep_free(slot: u32, name: &str) -> FuncKey {
    FuncKey::Free(dep_item(slot, name))
}

pub fn dep_type(slot: u32, name: &str) -> TypeDefRef {
    TypeDefRef::new(dep_item(slot, name))
}

pub fn iface(name: TypeDefId) -> TyTemplateInterface {
    TyTemplateInterface {
        name,
        generics: Box::new([]),
        associated_types: Box::new([]),
    }
}

pub fn class_ty(class: TypeDefId) -> TyTemplate {
    TyTemplate::Class(class, Box::new([]))
}

pub fn class_rt(class: TypeDefId) -> RuntimeTy {
    RuntimeTy::Class(class, Box::new([]))
}

pub fn impl_key(interface: TypeDefId, for_ty_pattern: TyTemplate) -> ImplKey {
    ImplKey {
        interface,
        for_ty_pattern,
        interface_args: Vec::new(),
        generic_param_bounds: Vec::new(),
    }
}

pub fn impl_rule(
    interface: TypeDefId,
    for_ty_pattern: TyTemplate,
    methods: Vec<(&str, FuncId)>,
    field_links: &[u32],
) -> ImplRule {
    ImplRule {
        interface,
        for_ty_pattern,
        generic_param_bounds: Vec::new(),
        interface_args: Vec::new(),
        interface_assoc: Vec::new(),
        generic_arity: 0,
        methods: methods
            .into_iter()
            .map(|(n, id)| (Name::new(n), id))
            .collect(),
        field_links: field_links.into(),
    }
}

pub fn class_field(name: &str, ty: RuntimeTy, template: TyTemplate) -> LocalClassField {
    LocalClassField {
        name: Name::new(name),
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
    }
}

pub fn class_fields(fields: &[(&str, RuntimeTy, TyTemplate)]) -> Vec<LocalClassField> {
    fields
        .iter()
        .map(|(n, ty, t)| class_field(n, ty.clone(), t.clone()))
        .collect()
}

pub fn class_decl(fields: Vec<LocalClassField>) -> LocalClassDecl {
    LocalClassDecl {
        fields,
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
        methods: Vec::new(),
        cleanup: None,
    }
}

pub fn class(fields: &[(&str, RuntimeTy, TyTemplate)]) -> LocalTypeDecl {
    LocalTypeDecl::Class(class_decl(class_fields(fields)))
}

pub fn interface(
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

pub fn enumeration(variants: &[&str]) -> LocalTypeDecl {
    LocalTypeDecl::Enum(LocalEnumDecl {
        variants: variants
            .iter()
            .map(|v| LocalEnumVariant {
                name: Name::new(*v),
                description: None,
                alias: None,
                docstring: None,
                skip: false,
                json_rename: None,
            })
            .collect(),
        description: None,
        alias: None,
        docstring: None,
    })
}

pub fn type_def(name: &str, decl: LocalTypeDecl) -> LocalTypeDef {
    LocalTypeDef {
        namespace: Vec::new(),
        name: Name::new(name),
        decl,
    }
}

pub fn meta(name: &str) -> BcuMeta {
    BcuMeta {
        claimed: ClaimedIdentity {
            registry: None,
            organization: None,
            name: Some(name.to_owned()),
        },
        compiler_version: COMPILER_VERSION.to_owned(),
        dependencies: Dependencies::default(),
        rows: PackageInterface::default(),
    }
}

pub fn module(meta: &BcuMeta, files: &[&str]) -> BcuModuleTables {
    BcuModuleTables {
        meta_digest: meta.payload_digest(),
        compiler_version: COMPILER_VERSION.to_owned(),
        claimed_version: Some("0.1.0".to_owned()),
        dependencies: Dependencies::default(),
        files: files.iter().map(|f| (*f).to_owned()).collect(),
        file_line_starts: files.iter().map(|_| vec![0]).collect(),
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

pub fn direct(table: &mut Dependencies, edge: &str, meta: &BcuMeta) -> DepSlot {
    table.add_direct(Name::new(edge), meta.payload_digest())
}

pub fn via(table: &mut Dependencies, slot: DepSlot, edge: &str, meta: &BcuMeta) -> DepSlot {
    table.add_via(slot, Name::new(edge), meta.payload_digest())
}

pub fn empty_init() -> LocalFunc {
    LocalFunc {
        key: FuncKey::PackageInit,
        file: None,
        body: bytecode(0, body(vec![tmp(RuntimeTy::Null)], vec![ret(0)])),
    }
}

pub fn package<'a>(
    name: &str,
    kind: PackageKind,
    edges: &[(&str, u32)],
    meta: &'a BcuMeta,
    module: &'a BcuModule,
) -> MirPackageInput<'a> {
    MirPackageInput {
        display_name: Name::new(name),
        kind,
        edges: edges
            .iter()
            .map(|&(name, target)| PackageEdge {
                name: Name::new(name),
                target: PackageIdx(target),
            })
            .collect(),
        symbol_suffix: None,
        rust_digest: Default::default(),
        meta,
        module,
    }
}

pub fn ordinary<'a>(
    name: &str,
    edges: &[(&str, u32)],
    meta: &'a BcuMeta,
    module: &'a BcuModule,
) -> MirPackageInput<'a> {
    package(name, PackageKind::Ordinary, edges, meta, module)
}

pub fn linked_program(
    display_name: &str,
    type_defs: Vec<LocalTypeDef>,
    globals: Vec<LocalGlobal>,
    funcs: Vec<LocalFunc>,
) -> LinkedMirProgram {
    let pkg = PackageIdx(0);
    let len = |n: usize| 0..u32::try_from(n).expect("fixture fits in u32");
    LinkedMirProgram {
        packages: vec![LinkedPackage {
            idx: pkg,
            display_name: Name::new(display_name),
            kind: PackageKind::Ordinary,
            edges: Vec::new(),
            symbol_suffix: None,
            rust_digest: Default::default(),
            claimed_version: None,
            meta_digest: Default::default(),
            module_digest: Default::default(),
            meta: BcuMeta {
                claimed: ClaimedIdentity::default(),
                compiler_version: String::new(),
                dependencies: Dependencies::default(),
                rows: PackageInterface::default(),
            },
            file_range: 0..0,
            type_def_range: len(type_defs.len()),
            global_range: len(globals.len()),
            func_range: len(funcs.len()),
            global_init_order: Vec::new(),
            init_func: None,
            test_init: None,
        }],
        init_order: Vec::new(),
        root_package: pkg,
        files: Vec::new(),
        type_defs: type_defs.into_iter().map(|t| (pkg, t)).collect(),
        globals: globals.into_iter().map(|g| (pkg, g)).collect(),
        funcs: funcs.into_iter().map(|f| (pkg, f)).collect(),
        impl_rules: Vec::new(),
        well_known_types: Vec::new(),
    }
}

pub type OrdinaryPackage<'a> = (&'a str, &'a [(&'a str, u32)], &'a BcuMeta, &'a BcuModule);

pub fn link_ordinary(
    pkgs: &[OrdinaryPackage<'_>],
    root: u32,
) -> Result<LinkedMirProgram, MirLinkError> {
    let inputs: Vec<MirPackageInput<'_>> = pkgs
        .iter()
        .map(|&(name, edges, meta, module)| ordinary(name, edges, meta, module))
        .collect();
    link(&inputs, PackageIdx(root))
}

pub fn link_and_optimize(meta: &BcuMeta, module: &BcuModule, opt: OptLevel) -> LinkedMirProgram {
    let mut program = link_ordinary(&[("pkg", &[], meta, module)], 0).expect("link");
    optimize(&mut program, opt);
    program.validate().expect("validated");
    program
}

pub fn func_body(program: &LinkedMirProgram, id: u32) -> &MirFunctionBody {
    bytecode_body(&program.func(FuncId::new(id)).1.body)
}

pub fn local_named<'a>(body: &'a MirFunctionBody, name: &str) -> &'a LocalDecl {
    body.locals
        .iter()
        .find(|l| l.name.as_ref().is_some_and(|n| n.as_str() == name))
        .unwrap_or_else(|| panic!("{name} local present"))
}

pub fn assignments(body: &MirFunctionBody) -> impl Iterator<Item = (&Place, &Rvalue)> {
    body.blocks
        .iter()
        .flat_map(|b| &b.statements)
        .filter_map(|s| match &s.kind {
            StatementKind::Assign { destination, value } => Some((destination, value)),
            _ => None,
        })
}

pub fn count_values(body: &MirFunctionBody, pred: impl Fn(&Rvalue) -> bool) -> usize {
    assignments(body).filter(|(_, v)| pred(v)).count()
}

pub fn count_terminators(body: &MirFunctionBody, pred: impl Fn(&Terminator) -> bool) -> usize {
    body.blocks
        .iter()
        .filter(|b| b.terminator.as_ref().is_some_and(&pred))
        .count()
}
