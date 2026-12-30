//! Terse MIR fixture constructors for unit tests of this crate and of
//! `baml_cranelift` (feature `testing`).
//!
//! Every constructor fills the fields it does not take with their neutral
//! value: no span, no trace, no unwind edge, no captures, entry block `0`,
//! positional call layout, empty namespace.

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

/// `_n`.
pub fn local(n: usize) -> Place {
    Place::Local(Local(n))
}

/// `base.field`.
pub fn field(base: Place, field: usize) -> Place {
    Place::Field {
        base: Box::new(base),
        field,
    }
}

/// `base[_index]` on an array.
pub fn index(base: Place, index: usize) -> Place {
    Place::Index {
        base: Box::new(base),
        index: Local(index),
        kind: IndexKind::Array,
    }
}

/// `copy _n`.
pub fn copy(n: usize) -> Operand {
    Operand::Copy(local(n))
}

/// `const v`.
pub fn int(v: i64) -> Operand {
    Operand::Constant(Constant::Int(v))
}

/// `const "s"`.
pub fn string(s: &str) -> Operand {
    Operand::Constant(Constant::String(s.into()))
}

/// `const b`.
pub fn boolean(b: bool) -> Operand {
    Operand::Constant(Constant::Bool(b))
}

/// `left op right` on ints.
pub fn bin(op: BinOp, left: Operand, right: Operand) -> Rvalue {
    Rvalue::BinaryOp {
        op,
        kind: OperandKind::Int,
        left,
        right,
    }
}

/// `Class<type_args> { fields }`.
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

/// `Class { fields }` of a non-generic, non-finalizable class.
pub fn new_class(class: TypeDefId, fields: Vec<Operand>) -> Rvalue {
    class_agg(class, Vec::new(), false, fields)
}

/// `LoadType(template)`.
pub fn load_type(template: TyTemplate) -> Rvalue {
    Rvalue::LoadType {
        template,
        scoped_ty: None,
    }
}

/// A statement without span.
pub fn stmt(kind: StatementKind) -> Statement {
    Statement { kind, span: None }
}

/// `_n = value`.
pub fn assign(n: usize, value: Rvalue) -> Statement {
    assign_to(local(n), value)
}

/// `destination = value`.
pub fn assign_to(destination: Place, value: Rvalue) -> Statement {
    stmt(StatementKind::Assign { destination, value })
}

/// `_dest = callee::<ntypeargs>(args) -> bb_target`.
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

/// `_dest = callee(args) -> bb_target`.
pub fn call(callee: FuncId, args: Vec<Operand>, dest: usize, target: usize) -> Terminator {
    generic_call(callee, 0, args, dest, target)
}

/// `_dest = iface.method(args) -> bb_target`, receiver first.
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

/// `goto bb_target`.
pub fn goto(target: usize) -> Terminator {
    Terminator::Goto {
        target: BlockId(target),
    }
}

/// `branch _cond -> [bb_then, bb_else]`.
pub fn branch(cond: usize, then_block: usize, else_block: usize) -> Terminator {
    Terminator::Branch {
        condition: copy(cond),
        then_block: BlockId(then_block),
        else_block: BlockId(else_block),
    }
}

/// Block `id` running `statements` then `terminator`.
pub fn block(id: usize, statements: Vec<Statement>, terminator: Terminator) -> BasicBlock {
    let mut b = BasicBlock::new(BlockId(id));
    b.statements = statements;
    b.terminator = Some(terminator);
    b
}

/// Empty block `id` that returns.
pub fn ret(id: usize) -> BasicBlock {
    block(id, Vec::new(), Terminator::Return)
}

/// An unnamed local of type `ty`.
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

/// A local named `name` of type `ty`.
pub fn named(name: &str, ty: RuntimeTy) -> LocalDecl {
    LocalDecl {
        name: Some(Name::new(name)),
        ..tmp(ty)
    }
}

/// `decl`, captured by a closure.
pub fn captured(decl: LocalDecl) -> LocalDecl {
    LocalDecl {
        is_captured: true,
        ..decl
    }
}

/// A body with entry block 0 and no captures.
pub fn body(locals: Vec<LocalDecl>, blocks: Vec<BasicBlock>) -> MirFunctionBody {
    MirFunctionBody {
        blocks,
        entry: BlockId(0),
        locals,
        captures: Vec::new(),
    }
}

/// A user-defined bytecode function of `arity` positional parameters.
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

/// A one-block body: `_0 = value; return`.
pub fn returns(locals: Vec<LocalDecl>, value: Rvalue) -> MirFunctionBody {
    body(
        locals,
        vec![block(0, vec![assign(0, value)], Terminator::Return)],
    )
}

/// The function a `Call` terminator names as a `Constant::Function` callee.
pub fn called_func(terminator: Option<&Terminator>) -> Option<FuncId> {
    match terminator {
        Some(Terminator::Call {
            callee: Operand::Constant(Constant::Function(f)),
            ..
        }) => Some(*f),
        _ => None,
    }
}

/// The bytecode body of `f`.
pub fn bytecode_body(f: &MirFunction) -> &MirFunctionBody {
    let MirFunctionKind::Bytecode(body) = &f.kind else {
        panic!("expected a bytecode body");
    };
    body
}

/// `key` defined in the package's first file.
pub fn func(key: FuncKey, body: MirFunction) -> LocalFunc {
    LocalFunc {
        key,
        file: Some(BcuFileId(0)),
        body,
        tags: Vec::new(),
    }
}

/// Top-level free function `name` of the own package.
pub fn free(name: &str) -> FuncKey {
    FuncKey::Free(WireName::own(Vec::new(), Name::new(name)))
}

/// Top-level `name` of dependency `slot`.
pub fn dep_item(slot: u32, name: &str) -> WireName {
    WireName::qualified(DepSlot(slot), Vec::new(), Name::new(name))
}

/// Top-level free function `name` of dependency `slot`.
pub fn dep_free(slot: u32, name: &str) -> FuncKey {
    FuncKey::Free(dep_item(slot, name))
}

/// Top-level type `name` of dependency `slot`.
pub fn dep_type(slot: u32, name: &str) -> TypeDefRef {
    TypeDefRef::new(dep_item(slot, name))
}

/// The non-generic interface `name` as a template head.
pub fn iface(name: TypeDefId) -> TyTemplateInterface {
    TyTemplateInterface {
        name,
        generics: Box::new([]),
        associated_types: Box::new([]),
    }
}

/// The non-generic class `class` as a template.
pub fn class_ty(class: TypeDefId) -> TyTemplate {
    TyTemplate::Class(class, Box::new([]))
}

/// The non-generic class `class` as a runtime type.
pub fn class_rt(class: TypeDefId) -> RuntimeTy {
    RuntimeTy::Class(class, Box::new([]))
}

/// `implements interface for for_ty` with no generics.
pub fn impl_key(interface: TypeDefId, for_ty_pattern: TyTemplate) -> ImplKey {
    ImplKey {
        interface,
        for_ty_pattern,
        interface_args: Vec::new(),
        generic_param_bounds: Vec::new(),
    }
}

/// The rule of a non-generic `implements` block.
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

/// A plain class field (not required to exist).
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
        tags: Vec::new(),
    }
}

/// Plain fields from `(name, ty, template)`.
pub fn class_fields(fields: &[(&str, RuntimeTy, TyTemplate)]) -> Vec<LocalClassField> {
    fields
        .iter()
        .map(|(n, ty, t)| class_field(n, ty.clone(), t.clone()))
        .collect()
}

/// A plain non-generic class with `fields` and no methods.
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
        tags: Vec::new(),
    }
}

/// A plain class with `(name, ty, template)` fields.
pub fn class(fields: &[(&str, RuntimeTy, TyTemplate)]) -> LocalTypeDecl {
    LocalTypeDecl::Class(class_decl(class_fields(fields)))
}

/// A non-generic interface with `(name, ty)` fields and
/// `(name, args, returns, default)` methods.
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
        tuple_compare_default: None,
        default_impl: None,
    })
}

/// A plain enum with `variants`.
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
                tags: Vec::new(),
            })
            .collect(),
        description: None,
        alias: None,
        docstring: None,
        tags: Vec::new(),
    })
}

/// Top-level type `name`.
pub fn type_def(name: &str, decl: LocalTypeDecl) -> LocalTypeDef {
    LocalTypeDef {
        namespace: Vec::new(),
        name: Name::new(name),
        decl,
    }
}

/// `.bmeta` of package `name` with no exports.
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
        inline_mir: baml_bcu::InlineMirSection::default(),
        quote_files: Vec::new(),
    }
}

/// An empty `.bcu` matching `meta`, with one source file per entry of `files`.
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

/// Add to `table` a direct dependency on the package of `meta` through
/// `edge`.
pub fn direct(table: &mut Dependencies, edge: &str, meta: &BcuMeta) -> DepSlot {
    table.add_direct(Name::new(edge), meta.payload_digest())
}

/// Add to `table` the package of `meta`, reached by `edge` of the package in
/// slot `slot`.
pub fn via(table: &mut Dependencies, slot: DepSlot, edge: &str, meta: &BcuMeta) -> DepSlot {
    table.add_via(slot, Name::new(edge), meta.payload_digest())
}

/// An empty `PackageInit` function.
pub fn empty_init() -> LocalFunc {
    LocalFunc {
        key: FuncKey::PackageInit,
        file: None,
        body: bytecode(0, body(vec![tmp(RuntimeTy::Null)], vec![ret(0)])),
        tags: Vec::new(),
    }
}

/// Link input `name` with `(edge, target)` edges.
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

/// Ordinary link input `name` with `(edge, target)` edges.
pub fn ordinary<'a>(
    name: &str,
    edges: &[(&str, u32)],
    meta: &'a BcuMeta,
    module: &'a BcuModule,
) -> MirPackageInput<'a> {
    package(name, PackageKind::Ordinary, edges, meta, module)
}

/// An already-linked program of one ordinary package `display_name` that
/// owns exactly `type_defs`, `globals` and `funcs`.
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
                inline_mir: baml_bcu::InlineMirSection::default(),
                quote_files: Vec::new(),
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
        has_stub_packages: false,
    }
}

/// An ordinary package for [`link_ordinary`]: `(name, edges, meta, module)`.
pub type OrdinaryPackage<'a> = (&'a str, &'a [(&'a str, u32)], &'a BcuMeta, &'a BcuModule);

/// Links ordinary `(name, edges, meta, module)` packages.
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

/// Links `module` as the single ordinary package `pkg`, optimizes it at `opt`
/// and validates the result.
pub fn link_and_optimize(meta: &BcuMeta, module: &BcuModule, opt: OptLevel) -> LinkedMirProgram {
    let mut program = link_ordinary(&[("pkg", &[], meta, module)], 0).expect("link");
    optimize(&mut program, opt);
    program.validate().expect("validated");
    program
}

/// The bytecode body of linked function `id`.
pub fn func_body(program: &LinkedMirProgram, id: u32) -> &MirFunctionBody {
    bytecode_body(&program.func(FuncId::new(id)).1.body)
}

/// The local of `body` named `name`.
pub fn local_named<'a>(body: &'a MirFunctionBody, name: &str) -> &'a LocalDecl {
    body.locals
        .iter()
        .find(|l| l.name.as_ref().is_some_and(|n| n.as_str() == name))
        .unwrap_or_else(|| panic!("{name} local present"))
}

/// Every `destination = value` assignment of `body`, in block order.
pub fn assignments(body: &MirFunctionBody) -> impl Iterator<Item = (&Place, &Rvalue)> {
    body.blocks
        .iter()
        .flat_map(|b| &b.statements)
        .filter_map(|s| match &s.kind {
            StatementKind::Assign { destination, value } => Some((destination, value)),
            _ => None,
        })
}

/// How many assignments of `body` have a value matching `pred`.
pub fn count_values(body: &MirFunctionBody, pred: impl Fn(&Rvalue) -> bool) -> usize {
    assignments(body).filter(|(_, v)| pred(v)).count()
}

/// How many blocks of `body` end in a terminator matching `pred`.
pub fn count_terminators(body: &MirFunctionBody, pred: impl Fn(&Terminator) -> bool) -> usize {
    body.blocks
        .iter()
        .filter(|b| b.terminator.as_ref().is_some_and(&pred))
        .count()
}
