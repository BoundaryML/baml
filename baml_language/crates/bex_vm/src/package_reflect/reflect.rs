use baml_compiler_diagnostics::{
    DiagnosticId, DiagnosticPhase,
    runtime_type::{self, InvalidIdentifierKind},
};
use baml_type::{normalize, normalize::TypeContext};
use bex_heap::TlabHolder;
use bex_vm_types::{
    DeclPath, FnPath, HeapPtr, Interface, Object, RealizedTy, RootHaver, RootVisitor, Ty,
    TyTemplate,
    types::{
        Edge, EdgeKind, ExportSurface, LocalName, Objects, Package, PackageKind, Slots,
        TypeAliasDef, TypeValue, Value,
    },
};
use indexmap::IndexMap;

use super::{
    BamlClassPackage, BamlPackageReflect, Continuation, ImplResolver, NativeCallResult,
    PackageReflectImpl, copy, graft::load_package, type_kinds::invalid_argument,
};
use crate::{
    BexVm,
    compile_artifact::{PinnedArtifact, RuntimeCompileArtifactSlot},
    errors::VmRustFnError,
    vm::CallableSignature,
};

fn compilation_error(vm: &mut BexVm, id: DiagnosticId, message: String) -> VmRustFnError {
    let diagnostic = super::type_kinds::compiler_diagnostic(id, message);
    VmRustFnError::thrown_fresh(super::type_kinds::alloc_compilation_error(
        vm,
        &[diagnostic],
    ))
}

const ARG: baml_base::LangItem = crate::lang_items::REFLECT_ARG;

pub(crate) fn current_package_value(vm: &mut BexVm, ordinal: usize) -> Value {
    let runtime = vm.current_runtime_package();
    let package = if runtime.is_null() {
        vm.packages
            .package_at(ordinal)
            .expect("Package.current call site carries a linked package ordinal")
    } else {
        runtime
    };
    copy::Package {
        _inner: Value::object(package),
    }
    .to_value(vm)
}

impl BamlPackageReflect for PackageReflectImpl {
    fn _render_cause(vm: &mut BexVm, value: &Value) -> NativeCallResult {
        crate::package_baml::root::render_to_string_honoring_overrides(vm, *value)
    }

    fn signature(vm: &mut BexVm, f: &Value) -> Result<Value, VmRustFnError> {
        signature_impl(vm, *f)
    }

    fn call_any(
        vm: &mut BexVm,
        f: &Value,
        args: &IndexMap<bex_str::BexStr, Value>,
    ) -> NativeCallResult {
        call_any_impl(vm, *f, args)
    }
}

pub(crate) fn runtime_edges(
    vm: &BexVm,
    declared: &IndexMap<String, HeapPtr>,
) -> IndexMap<baml_type::Name, Edge> {
    let mut edges: IndexMap<baml_type::Name, Edge> = declared
        .iter()
        .map(|(alias, ptr)| {
            (
                baml_type::Name::new(alias),
                Edge {
                    target: *ptr,
                    kind: EdgeKind::Dependency,
                },
            )
        })
        .collect();
    vm.add_prelude(&mut edges);
    edges
}

fn view_edges(
    vm: &BexVm,
    base: HeapPtr,
    reached: &[crate::reachable::Reached],
) -> IndexMap<baml_type::Name, Edge> {
    use crate::reachable::Reached;
    let mut edges = IndexMap::new();
    edges.insert(
        baml_type::Name::new(REEXPORTED_BASE_EDGE),
        Edge {
            target: base,
            kind: EdgeKind::ReExported,
        },
    );
    let mut next = 0;
    for &reached in reached {
        let target = match reached {
            Reached::Package(package) => package,
            Reached::Anonymous(declaration) => declaration,
        };
        if target == base
            || vm.is_language_package(target)
            || edges.values().any(|edge| edge.target == target)
        {
            continue;
        }
        edges.insert(
            baml_type::Name::new(format!("${next}")),
            Edge {
                target,
                kind: EdgeKind::Dependency,
            },
        );
        next += 1;
    }
    vm.add_prelude(&mut edges);
    edges
}

const REEXPORTED_BASE_EDGE: &str = "$base";

fn package_object(vm: &BexVm, value: Value) -> Result<HeapPtr, &'static str> {
    let Some(wrapper_ptr) = value.as_object_ptr() else {
        return Err("reflect.Package receiver is not an instance");
    };
    let Some(wrapper) = vm.get_instance(wrapper_ptr) else {
        return Err("reflect.Package receiver is not an instance");
    };
    let Some(ptr) = wrapper.load_value(0).as_object_ptr() else {
        return Err("reflect.Package is not initialized");
    };
    if !matches!(vm.get_object(ptr), Object::Package(_)) {
        return Err("reflect.Package has an invalid runtime payload");
    }
    Ok(ptr)
}

fn package_ptr(vm: &BexVm, value: Value) -> Result<HeapPtr, VmRustFnError> {
    package_object(vm, value).map_err(malformed_argument)
}

fn malformed_argument(message: impl Into<String>) -> VmRustFnError {
    bex_vm_types::errors::VmInternalError::MalformedArgument {
        message: message.into(),
    }
    .into()
}

fn take_compile_artifact(
    vm: &BexVm,
    value: Value,
    invalid_message: &str,
    consumed_message: &str,
) -> Result<PinnedArtifact, String> {
    let slot = vm
        .foreign_payload::<RuntimeCompileArtifactSlot>(&value)
        .map_err(|_| invalid_message.to_string())?;
    let taken = slot
        .take()
        .map_err(|_| format!("{invalid_message}: artifact state is unavailable"))?;
    taken.ok_or_else(|| consumed_message.to_string())
}

fn local_name(path: &str) -> Option<LocalName> {
    let path = path.strip_prefix("root.").unwrap_or(path);
    let mut parts = path
        .split('.')
        .map(baml_type::Name::new)
        .collect::<Vec<_>>();
    let name = parts.pop()?;
    Some(LocalName {
        namespace: parts,
        name,
    })
}

fn display_local_name(name: &LocalName) -> String {
    std::iter::once("root")
        .chain(name.namespace.iter().map(baml_type::Name::as_str))
        .chain(std::iter::once(name.name.as_str()))
        .collect::<Vec<_>>()
        .join(".")
}

fn export_chain(vm: &BexVm, package_ptr: HeapPtr) -> Vec<HeapPtr> {
    let mut chain = vec![package_ptr];
    let mut index = 0;
    while index < chain.len() {
        let current = chain[index];
        index += 1;
        if let Object::Package(package) = vm.get_object(current) {
            for target in package.reexported() {
                if !chain.contains(&target) {
                    chain.push(target);
                }
            }
        }
    }
    chain
}

fn find_export<T>(
    vm: &BexVm,
    package_ptr: HeapPtr,
    mut f: impl FnMut(&BexVm, HeapPtr, &Package) -> Option<T>,
) -> Option<T> {
    export_chain(vm, package_ptr)
        .into_iter()
        .find_map(|ptr| match vm.get_object(ptr) {
            Object::Package(package) => f(vm, ptr, package),
            _ => None,
        })
}

fn exported_under(package: &Package, name: &LocalName) -> Option<Export> {
    package
        .classes
        .get(name)
        .or_else(|| package.enums.get(name))
        .or_else(|| package.interfaces.get(name))
        .or_else(|| package.type_aliases.get(name))
        .map(|&ptr| Export::Declaration(ptr))
        .or_else(|| {
            (package
                .globals
                .contains_key(&DeclPath::Function(FnPath::Free(name.clone())))
                || package.globals.contains_key(&DeclPath::Let(name.clone())))
            .then_some(Export::Cell)
        })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Export {
    Declaration(HeapPtr),
    Cell,
}

fn exported_declarations(
    vm: &BexVm,
    package_ptr: HeapPtr,
    table: impl Fn(&Package) -> &IndexMap<LocalName, HeapPtr>,
) -> IndexMap<LocalName, HeapPtr> {
    let mut entries: IndexMap<LocalName, HeapPtr> = IndexMap::new();
    for ptr in export_chain(vm, package_ptr) {
        if let Object::Package(package) = vm.get_object(ptr) {
            for (name, &declaration) in table(package) {
                entries.entry(name.clone()).or_insert(declaration);
            }
        }
    }
    entries
}

fn reexported_declaration(ty: &RealizedTy) -> Option<HeapPtr> {
    match ty {
        RealizedTy::Class(head, args) if args.is_empty() => Some(head.ptr()),
        RealizedTy::Interface(head, args, assoc) if args.is_empty() && assoc.is_empty() => {
            Some(head.ptr())
        }
        RealizedTy::Enum(head) | RealizedTy::TypeAlias(head) => Some(head.ptr()),
        _ => None,
    }
}

#[derive(Default)]
struct Additions {
    classes: IndexMap<LocalName, HeapPtr>,
    enums: IndexMap<LocalName, HeapPtr>,
    interfaces: IndexMap<LocalName, HeapPtr>,
    type_aliases: IndexMap<LocalName, HeapPtr>,
    aliases: Vec<(LocalName, RealizedTy)>,
}

enum Addition {
    Declaration(HeapPtr),
    Alias(RealizedTy),
}

enum Standing {
    New,
    Restated,
    Taken,
}

#[derive(Clone, Copy)]
enum Stated {
    ByKey,
    ByReach,
}

impl Additions {
    fn exported(&self, name: &LocalName) -> Option<Export> {
        self.classes
            .get(name)
            .or_else(|| self.enums.get(name))
            .or_else(|| self.interfaces.get(name))
            .or_else(|| self.type_aliases.get(name))
            .map(|&ptr| Export::Declaration(ptr))
            .or_else(|| {
                self.aliases
                    .iter()
                    .any(|(alias, _)| alias == name)
                    .then_some(Export::Cell)
            })
    }

    fn add(
        &mut self,
        vm: &mut BexVm,
        chain: &[HeapPtr],
        name: LocalName,
        addition: Addition,
        stated: Stated,
    ) -> Result<(), VmRustFnError> {
        let same_declaration = |export: Export| match (&addition, export) {
            (Addition::Declaration(declaration), Export::Declaration(exported)) => {
                *declaration == exported
            }
            (Addition::Declaration(_), Export::Cell) | (Addition::Alias(_), _) => false,
        };
        let based = || {
            chain.iter().find_map(|&ptr| match vm.get_object(ptr) {
                Object::Package(package) => exported_under(package, &name),
                _ => None,
            })
        };
        let standing = match self.exported(&name) {
            Some(added) if same_declaration(added) => Standing::Restated,
            Some(_) => Standing::Taken,
            None => match (based(), stated) {
                (None, Stated::ByKey | Stated::ByReach) => Standing::New,
                (Some(based), Stated::ByReach) if same_declaration(based) => Standing::Restated,
                (Some(_), Stated::ByKey | Stated::ByReach) => Standing::Taken,
            },
        };
        match standing {
            Standing::New => {}
            Standing::Restated => return Ok(()),
            Standing::Taken => {
                return Err(compilation_error(
                    vm,
                    DiagnosticId::DuplicateName,
                    format!("duplicate exported type name `{name}`"),
                ));
            }
        }
        match addition {
            Addition::Declaration(declaration) => {
                let table = match vm.get_object(declaration) {
                    Object::Class(_) => &mut self.classes,
                    Object::Enum(_) => &mut self.enums,
                    Object::Interface(_) => &mut self.interfaces,
                    Object::TypeAlias(_) => &mut self.type_aliases,
                    _ => unreachable!("a resolved head points at a declaration"),
                };
                table.insert(name, declaration);
            }
            Addition::Alias(ty) => self.aliases.push((name, ty)),
        }
        Ok(())
    }
}

struct PackageSubtypeContext<'a> {
    vm: &'a BexVm,
    package: HeapPtr,
}

impl TypeContext<bex_vm_types::TypeHead> for PackageSubtypeContext<'_> {
    fn well_known(
        &self,
        head: baml_type::normalize::WellKnownHead,
    ) -> Option<bex_vm_types::TypeHead> {
        TypeContext::well_known(self.vm, head)
    }

    fn alias_def(&self, head: &bex_vm_types::TypeHead) -> Option<Ty> {
        TypeContext::alias_def(self.vm, head)
    }

    fn implements_interface(&self, concrete: &Ty, interface: &Interface) -> bool {
        let Ok(concrete) = RealizedTy::try_from(concrete) else {
            return false;
        };
        let Ok(args) = interface
            .generics
            .iter()
            .map(RealizedTy::try_from)
            .collect::<Result<Vec<_>, _>>()
        else {
            return false;
        };
        let Ok(assoc) = interface
            .associated_types
            .iter()
            .map(|(name, ty)| RealizedTy::try_from(ty).map(|ty| (name.clone(), ty)))
            .collect::<Result<Vec<_>, _>>()
        else {
            return false;
        };
        ImplResolver::for_package(self.vm, self.package).type_implements(
            &concrete,
            interface.name,
            &args,
            &assoc,
        )
    }

    fn type_var_bound(&self, param: &baml_type::ParamTy) -> Vec<Interface> {
        TypeContext::type_var_bound(self.vm, param)
    }

    fn interface_requires(&self, sub: &Interface, sup: &Interface) -> bool {
        TypeContext::interface_requires(self.vm, sub, sup)
    }

    fn enum_variants(&self, head: &bex_vm_types::TypeHead) -> Option<Vec<baml_type::Name>> {
        TypeContext::enum_variants(self.vm, head)
    }

    fn associated_type_bound(
        &self,
        interface: &Interface,
        assoc: baml_type::Name,
    ) -> Vec<Interface> {
        TypeContext::associated_type_bound(self.vm, interface, assoc)
    }

    fn project(
        &self,
        base: &Ty,
        interface: &Interface,
        member: &baml_type::Name,
        fuel: u32,
    ) -> baml_type::normalize::ProjectionStep<bex_vm_types::TypeHead> {
        TypeContext::project(self.vm, base, interface, member, fuel)
    }
}

fn package_class_type(vm: &mut BexVm, class_ptr: HeapPtr) -> Value {
    let Object::Class(class) = vm.get_object(class_ptr) else {
        unreachable!("Package.classes only contains class pointers")
    };
    let ty = RealizedTy::Class(
        bex_vm_types::TypeHead::new(class_ptr, class.type_tag),
        Box::new([]),
    );
    let ty_value = Value::object(vm.tlab.alloc_type(TypeValue::new(ty)));
    super::type_kinds::alloc_kind_view(vm, baml_type::type_kind::TypeKind::Class, ty_value)
}

fn package_enum_type(vm: &mut BexVm, enum_ptr: HeapPtr) -> Value {
    let Object::Enum(enm) = vm.get_object(enum_ptr) else {
        unreachable!("Package.enums only contains enum pointers")
    };
    let ty = RealizedTy::Enum(bex_vm_types::TypeHead::new(enum_ptr, enm.type_tag));
    let ty_value = Value::object(vm.tlab.alloc_type(TypeValue::new(ty)));
    super::type_kinds::alloc_kind_view(vm, baml_type::type_kind::TypeKind::Enum, ty_value)
}

fn package_interface_type(vm: &mut BexVm, interface_ptr: HeapPtr) -> Value {
    let Object::Interface(interface) = vm.get_object(interface_ptr) else {
        unreachable!("Package.interfaces only contains interface pointers")
    };
    let ty = RealizedTy::Interface(
        bex_vm_types::TypeHead::new(interface_ptr, interface.type_tag),
        Box::new([]),
        Box::new([]),
    );
    let ty_value = Value::object(vm.tlab.alloc_type(TypeValue::new(ty)));
    super::type_kinds::alloc_kind_view(vm, baml_type::type_kind::TypeKind::Interface, ty_value)
}

fn package_function_value(vm: &mut BexVm, package_ptr: HeapPtr, name: &LocalName) -> Option<Value> {
    let (slot, runtime_package) = match vm.get_object(package_ptr) {
        Object::Package(package) => {
            let slot = *package
                .globals
                .get(&DeclPath::Function(FnPath::Free(name.clone())))?;
            let (index, owner) = match &package.slots {
                Slots::Program { base } => (base.raw() + slot as usize, HeapPtr::null()),
                Slots::Own { .. } => (slot as usize, package_ptr),
            };
            (bex_vm_types::GlobalIndex::from_raw(index), owner)
        }
        _ => return None,
    };
    Some(Value::object(vm.alloc(Object::GenericFunction(
        bex_vm_types::GenericFunction {
            function: slot,
            type_args: Box::new([]),
            runtime_package,
        },
    ))))
}

fn function_type(vm: &mut BexVm, package: HeapPtr, name: &LocalName) -> Option<Value> {
    let callable = package_function_value(vm, package, name)?;
    let signature = vm.callable_signature(callable)?;
    let ty = callee_fn_ty(&signature);
    let ty_value = Value::object(vm.alloc_type(bex_vm_types::types::TypeValue::new(ty)));
    Some(super::type_kinds::alloc_kind_view(
        vm,
        baml_type::type_kind::TypeKind::Function,
        ty_value,
    ))
}

fn check_function_contract(
    vm: &mut BexVm,
    package: HeapPtr,
    name: &str,
    signature: &CallableSignature,
) -> Result<(), VmRustFnError> {
    let actual = callee_fn_ty(signature);
    let Some(expected) = vm.current_call_type_args().first().cloned() else {
        return Err(VmRustFnError::InternalError(
            bex_vm_types::errors::VmInternalError::MissingNativeFunction {
                name: "reflect.Package.get_function: missing type argument".to_string(),
            },
        ));
    };
    let sub = Ty::from(actual.clone());
    let sup = Ty::from(expected.clone());
    let matches = if package.is_null() {
        normalize::is_subtype(&sub, &sup, vm)
    } else {
        normalize::is_subtype(&sub, &sup, &PackageSubtypeContext { vm, package })
    };
    if matches {
        return Ok(());
    }
    Err(compilation_error(
        vm,
        DiagnosticId::TypeMismatch,
        format!(
            "function `{name}` has type `{actual}`, which is not a subtype of requested contract `{expected}`"
        ),
    ))
}

fn find_class(vm: &mut BexVm, ptr: HeapPtr, name: &str) -> Option<Value> {
    let local = local_name(name)?;
    let class_ptr = find_export(vm, ptr, |_, _, package| {
        package.classes.get(&local).copied()
    })?;
    Some(package_class_type(vm, class_ptr))
}

fn find_enum(vm: &mut BexVm, ptr: HeapPtr, name: &str) -> Option<Value> {
    let local = local_name(name)?;
    let enum_ptr = find_export(vm, ptr, |_, _, package| package.enums.get(&local).copied())?;
    Some(package_enum_type(vm, enum_ptr))
}

fn find_interface(vm: &mut BexVm, ptr: HeapPtr, name: &str) -> Option<Value> {
    let local = local_name(name)?;
    let interface_ptr = find_export(vm, ptr, |_, _, package| {
        package.interfaces.get(&local).copied()
    })?;
    Some(package_interface_type(vm, interface_ptr))
}

fn find_function(
    vm: &mut BexVm,
    package: Value,
    name: &bex_str::BexStr,
) -> Result<Option<Value>, VmRustFnError> {
    let package_ptr = package_ptr(vm, package)?;
    let Some(local) = local_name(name.as_str()) else {
        return Ok(None);
    };
    let path = DeclPath::Function(FnPath::Free(local.clone()));
    let Some((package_ptr, function)) = find_export(vm, package_ptr, |vm, ptr, package| {
        let cell = *package.globals.get(&path)?;
        let function = super::graft::cell_value(vm, package, cell)?.as_object_ptr()?;
        Some((ptr, function))
    }) else {
        return Ok(None);
    };
    if matches!(
        vm.get_object(function),
        Object::Function(function)
            if function.origin == bex_vm_types::FunctionOrigin::Internal
    ) {
        return Ok(None);
    }
    let Some(function_value) = package_function_value(vm, package_ptr, &local) else {
        return Ok(None);
    };
    let Some(signature) = vm.callable_signature(function_value) else {
        if vm
            .unspecialized_generic_callable_name(function_value)
            .is_some()
        {
            let diagnostic =
                runtime_type::unspecialized_reflected_generic(&display_local_name(&local));
            return Err(VmRustFnError::thrown_fresh(
                super::type_kinds::alloc_compilation_error(vm, &[diagnostic]),
            ));
        }
        return Ok(None);
    };
    if let Some(name) = vm.generic_callable_body_needs_type_args(function_value) {
        let diagnostic = runtime_type::unspecialized_reflected_generic_call(&name);
        return Err(VmRustFnError::thrown_fresh(
            super::type_kinds::alloc_compilation_error(vm, &[diagnostic]),
        ));
    }
    check_function_contract(vm, package_ptr, name.as_str(), &signature)?;
    Ok(Some(function_value))
}

enum GlobalCell {
    Value(Value),
    Pending(bex_vm_types::GlobalIndex),
}

fn global_cell(vm: &BexVm, package: &Package, ordinal: u32) -> Option<GlobalCell> {
    if let Slots::Program { base } = &package.slots {
        let slot = bex_vm_types::GlobalIndex::from_raw(base.raw() + ordinal as usize);
        if vm.global_is_pending(slot) {
            return Some(GlobalCell::Pending(slot));
        }
    }
    super::graft::cell_value(vm, package, ordinal).map(GlobalCell::Value)
}

fn find_global(
    vm: &mut BexVm,
    package: Value,
    name: &bex_str::BexStr,
) -> Result<Option<Value>, VmRustFnError> {
    let package_ptr = package_ptr(vm, package)?;
    let Some(local) = local_name(name.as_str()) else {
        return Ok(None);
    };
    let path = DeclPath::Let(local);
    let cell = find_export(vm, package_ptr, |vm, _, package| {
        global_cell(vm, package, *package.globals.get(&path)?)
    });
    let value = match cell {
        None => return Ok(None),
        Some(GlobalCell::Pending(slot)) => {
            return Err(VmRustFnError::InternalError(
                bex_vm_types::errors::VmInternalError::GlobalReadBeforeInit { slot },
            ));
        }
        Some(GlobalCell::Value(value)) => value,
    };
    let Some(expected) = vm.current_call_type_args().first().cloned() else {
        return Err(VmRustFnError::InternalError(
            bex_vm_types::errors::VmInternalError::MissingNativeFunction {
                name: "reflect.Package.find_global: missing type argument".to_string(),
            },
        ));
    };
    let matches = crate::type_match::value_matches_template(
        vm,
        value,
        &TyTemplate::from(expected.clone()),
        &[],
    )
    .map_err(VmRustFnError::InternalError)?;
    if !matches {
        let got = vm.value_concrete_ty(value).map_or_else(
            || "unknown".to_string(),
            |ty| RealizedTy::from(ty).to_string(),
        );
        let message = Value::object(vm.alloc_string(format!(
            "global `{}` has type `{got}`, expected `{expected}`",
            name.as_str()
        )));
        return Err(VmRustFnError::thrown_fresh(
            copy::errors::TypeMismatch { message }.to_value(vm),
        ));
    }
    Ok(Some(value))
}

fn not_found(vm: &mut BexVm, kind: &str, name: &bex_str::BexStr) -> VmRustFnError {
    let message = Value::object(
        vm.alloc_string(format!("no {kind} named {} in this package", name.as_str())),
    );
    VmRustFnError::thrown_fresh(copy::errors::NotFound { message }.to_value(vm))
}

fn reflected_class_ty(vm: &BexVm, class: baml_base::LangItem) -> RealizedTy {
    let head = vm
        .lang_head(class)
        .unwrap_or_else(|| unreachable!("`{class}` is declared by the stdlib"));
    RealizedTy::Class(head, Box::new([]))
}

fn diagnostic_span_value(vm: &mut BexVm, span: &bex_vm_types::RuntimeSourceSpan) -> Value {
    let file = Value::object(vm.alloc_string(span.file.as_str()));
    copy::Span {
        file,
        start: i64::try_from(span.start).expect("source offsets fit BAML int"),
        end: i64::try_from(span.end).expect("source offsets fit BAML int"),
    }
    .to_value(vm)
}

fn diagnostic_highlights_value(
    vm: &mut BexVm,
    highlights: &[bex_vm_types::RuntimeDiagnosticHighlight],
) -> Value {
    let values = highlights
        .iter()
        .map(|highlight| {
            let kind = match highlight.kind {
                bex_vm_types::RuntimeDiagnosticHighlightKind::IdentifierType => "identifier.type",
                bex_vm_types::RuntimeDiagnosticHighlightKind::IdentifierFunction => {
                    "identifier.function"
                }
                bex_vm_types::RuntimeDiagnosticHighlightKind::IdentifierField => "identifier.field",
                bex_vm_types::RuntimeDiagnosticHighlightKind::IdentifierVariable => {
                    "identifier.variable"
                }
                bex_vm_types::RuntimeDiagnosticHighlightKind::IdentifierEnumVariant => {
                    "identifier.enum_variant"
                }
                bex_vm_types::RuntimeDiagnosticHighlightKind::IdentifierAttribute => {
                    "identifier.attribute"
                }
                bex_vm_types::RuntimeDiagnosticHighlightKind::TypeExpression => "type_expression",
                bex_vm_types::RuntimeDiagnosticHighlightKind::Code => "code",
            };
            let kind = Value::object(vm.alloc_string(kind));
            copy::DiagnosticHighlight {
                start: i64::from(highlight.start),
                end: i64::from(highlight.end),
                kind,
            }
            .to_value(vm)
        })
        .collect();
    Value::object(vm.tlab.alloc_array(
        reflected_class_ty(vm, crate::lang_items::REFLECT_DIAGNOSTIC_HIGHLIGHT),
        values,
    ))
}

pub(super) fn diagnostic_value(
    vm: &mut BexVm,
    diagnostic: &bex_vm_types::RuntimeCompileDiagnostic,
) -> Value {
    let span = diagnostic
        .span
        .as_ref()
        .map_or(Value::NULL, |span| diagnostic_span_value(vm, span));
    let code = Value::object(vm.alloc_string(diagnostic.code.as_str()));
    let message = Value::object(vm.alloc_string(diagnostic.message.as_str()));
    let severity = match diagnostic.severity {
        bex_vm_types::RuntimeDiagnosticSeverity::Error => "error",
        bex_vm_types::RuntimeDiagnosticSeverity::Warning => "warning",
        bex_vm_types::RuntimeDiagnosticSeverity::Info => "info",
    };
    let severity = Value::object(vm.alloc_string(severity));
    let (phase, headline, primary_label, message_highlights, annotations, related_info) =
        match diagnostic.details.as_ref() {
            None => {
                let annotation_ty =
                    reflected_class_ty(vm, crate::lang_items::REFLECT_DIAGNOSTIC_ANNOTATION);
                let related_ty =
                    reflected_class_ty(vm, crate::lang_items::REFLECT_DIAGNOSTIC_RELATED_INFO);
                (
                    Value::NULL,
                    Value::object(vm.alloc_string(diagnostic.message.as_str())),
                    Value::NULL,
                    diagnostic_highlights_value(vm, &[]),
                    Value::object(vm.tlab.alloc_array(annotation_ty, Vec::new())),
                    Value::object(vm.tlab.alloc_array(related_ty, Vec::new())),
                )
            }
            Some(details) => {
                let phase = match details.phase {
                    bex_vm_types::RuntimeDiagnosticPhase::Parse => "parse",
                    bex_vm_types::RuntimeDiagnosticPhase::Hir => "hir",
                    bex_vm_types::RuntimeDiagnosticPhase::Validation => "validation",
                    bex_vm_types::RuntimeDiagnosticPhase::Type => "type",
                };
                let phase = Value::object(vm.alloc_string(phase));
                let headline = Value::object(vm.alloc_string(details.headline.as_str()));
                let primary_label = details.primary_label.as_ref().map_or(Value::NULL, |label| {
                    Value::object(vm.alloc_string(label.as_str()))
                });
                let message_highlights =
                    diagnostic_highlights_value(vm, &details.message_highlights);
                let annotation_values = details
                    .annotations
                    .iter()
                    .map(|annotation| {
                        let span = diagnostic_span_value(vm, &annotation.span);
                        let message = annotation.message.as_ref().map_or(Value::NULL, |message| {
                            Value::object(vm.alloc_string(message.as_str()))
                        });
                        let message_highlights =
                            diagnostic_highlights_value(vm, &annotation.message_highlights);
                        copy::DiagnosticAnnotation {
                            span,
                            message,
                            message_highlights,
                            is_primary: annotation.is_primary,
                        }
                        .to_value(vm)
                    })
                    .collect();
                let annotation_ty =
                    reflected_class_ty(vm, crate::lang_items::REFLECT_DIAGNOSTIC_ANNOTATION);
                let annotations =
                    Value::object(vm.tlab.alloc_array(annotation_ty, annotation_values));
                let related_values = details
                    .related_info
                    .iter()
                    .map(|related| {
                        let span = diagnostic_span_value(vm, &related.span);
                        let message = Value::object(vm.alloc_string(related.message.as_str()));
                        let message_highlights =
                            diagnostic_highlights_value(vm, &related.message_highlights);
                        let file_path = related.file_path.as_ref().map_or(Value::NULL, |path| {
                            Value::object(vm.alloc_string(path.as_str()))
                        });
                        copy::DiagnosticRelatedInfo {
                            span,
                            message,
                            message_highlights,
                            file_path,
                        }
                        .to_value(vm)
                    })
                    .collect();
                let related_ty =
                    reflected_class_ty(vm, crate::lang_items::REFLECT_DIAGNOSTIC_RELATED_INFO);
                let related_info = Value::object(vm.tlab.alloc_array(related_ty, related_values));
                (
                    phase,
                    headline,
                    primary_label,
                    message_highlights,
                    annotations,
                    related_info,
                )
            }
        };
    copy::Diagnostic {
        code,
        span,
        message,
        severity,
        phase,
        headline,
        primary_label,
        message_highlights,
        annotations,
        related_info,
    }
    .to_value(vm)
}

struct FinishPackage {
    wrapper: HeapPtr,
    package: HeapPtr,
}

impl RootHaver for FinishPackage {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        let Self { wrapper, package } = self;
        wrapper.visit_roots(visitor);
        package.visit_roots(visitor);
    }
}

impl Continuation for FinishPackage {
    fn call(self: Box<Self>, vm: &mut BexVm, _value: Value) -> NativeCallResult {
        #[expect(unsafe_code, reason = "mark a package initialized after its `$init`")]
        let mut metered = unsafe { vm.get_object_mut(self.package) };
        let Object::Package(package) = &mut *metered else {
            unreachable!("finish continuation retained a Package")
        };
        let Slots::Own { initialized, .. } = &mut package.slots else {
            unreachable!("a runtime package owns its cells")
        };
        *initialized = true;
        NativeCallResult::Done(Value::object(self.wrapper))
    }
}

impl BamlClassPackage for PackageReflectImpl {
    fn _finish(
        vm: &mut BexVm,
        artifact: &Value,
        packages: &IndexMap<bex_str::BexStr, Value>,
    ) -> NativeCallResult {
        let PinnedArtifact { artifact, pins } = match take_compile_artifact(
            vm,
            *artifact,
            "reflect.Package._finish received an invalid artifact",
            "Package compile artifact has already been consumed",
        ) {
            Ok(artifact) => artifact,
            Err(message) => return invalid_argument(vm, message).into(),
        };
        let dependencies = match pinned_dependencies(vm, &pins, packages) {
            Ok(dependencies) => dependencies,
            Err(message) => return invalid_argument(vm, message).into(),
        };
        let package = Package {
            name: baml_type::Name::new(baml_type::RESERVED_USER_PACKAGE),
            kind: PackageKind::Ordinary,
            edges: runtime_edges(vm, &dependencies),
            metadata: artifact.emitted.record.metadata.clone(),
            build_id: artifact
                .build
                .as_ref()
                .map(|registration| registration.build.build_id),
            classes: IndexMap::new(),
            enums: IndexMap::new(),
            interfaces: IndexMap::new(),
            impl_rules: IndexMap::new(),
            type_aliases: IndexMap::new(),
            globals: IndexMap::new(),
            slots: Slots::Own {
                cells: Box::new([]),
                initialized: false,
            },
            objects: Objects::Own(Box::new([])),
            surface: ExportSurface::Compiled(artifact.interface_blob),
            init: None,
            diagnostics: artifact.diagnostics,
        };
        let package_ptr = vm.alloc(Object::Package(Box::new(package)));
        let loaded = match load_package(
            vm,
            package_ptr,
            super::graft::LoadTarget::Package,
            &artifact.emitted,
            &[],
        ) {
            Ok(loaded) => loaded,
            Err(error) => return error.into_native_error(vm).into(),
        };

        let wrapper = copy::Package {
            _inner: Value::object(package_ptr),
        }
        .to_value(vm);
        let wrapper_ptr = wrapper
            .as_object_ptr()
            .expect("Package copy helper allocates an instance");
        if let Some(init) = loaded.init {
            NativeCallResult::YieldToCall {
                callee: init,
                args: Vec::new(),
                type_args: Vec::new(),
                continuation: Box::new(FinishPackage {
                    wrapper: wrapper_ptr,
                    package: package_ptr,
                }),
            }
        } else {
            #[expect(unsafe_code, reason = "write a package nothing else can reach yet")]
            let mut metered = unsafe { vm.get_object_mut(package_ptr) };
            let Object::Package(package) = &mut *metered else {
                unreachable!()
            };
            let Slots::Own { initialized, .. } = &mut package.slots else {
                unreachable!("a runtime package owns its cells")
            };
            *initialized = true;
            NativeCallResult::Done(wrapper)
        }
    }

    fn find_class(
        vm: &mut BexVm,
        package: &Value,
        name: &bex_str::BexStr,
    ) -> Result<Option<Value>, VmRustFnError> {
        let ptr = package_ptr(vm, *package)?;
        Ok(find_class(vm, ptr, name.as_str()))
    }

    fn find_enum(
        vm: &mut BexVm,
        package: &Value,
        name: &bex_str::BexStr,
    ) -> Result<Option<Value>, VmRustFnError> {
        let ptr = package_ptr(vm, *package)?;
        Ok(find_enum(vm, ptr, name.as_str()))
    }

    fn find_interface(
        vm: &mut BexVm,
        package: &Value,
        name: &bex_str::BexStr,
    ) -> Result<Option<Value>, VmRustFnError> {
        let ptr = package_ptr(vm, *package)?;
        Ok(find_interface(vm, ptr, name.as_str()))
    }

    fn _with_types(
        vm: &mut BexVm,
        package: &Value,
        types: &IndexMap<bex_str::BexStr, Value>,
    ) -> Result<Value, VmRustFnError> {
        let base_ptr = package_ptr(vm, *package)?;
        let chain = export_chain(vm, base_ptr);
        let mut additions = Additions::default();
        let mut reached: Vec<crate::reachable::Reached> = Vec::new();
        for (export, value) in types {
            let export = export.to_string();
            if !super::type_kinds::is_baml_identifier(&export) {
                let diagnostic =
                    runtime_type::invalid_identifier(InvalidIdentifierKind::ExportedType, &export)
                        .with_phase(DiagnosticPhase::Hir);
                return Err(VmRustFnError::thrown_fresh(
                    super::type_kinds::alloc_compilation_error(vm, &[diagnostic]),
                ));
            }
            let local = LocalName {
                namespace: Vec::new(),
                name: baml_type::Name::new(&export),
            };
            let Some(type_ptr) = value.as_object_ptr() else {
                return Err(compilation_error(
                    vm,
                    DiagnosticId::TypeMismatch,
                    format!("with_types value for `{export}` must be a type"),
                ));
            };
            let Object::Type(type_value) = vm.get_object(type_ptr) else {
                return Err(compilation_error(
                    vm,
                    DiagnosticId::TypeMismatch,
                    format!("with_types value for `{export}` must be a type"),
                ));
            };
            let ty = type_value.ty.clone();
            let addition = match reexported_declaration(&ty) {
                Some(declaration) => Addition::Declaration(declaration),
                None => Addition::Alias(ty.clone()),
            };
            additions.add(vm, &chain, local, addition, Stated::ByKey)?;
            for declaration in crate::reachable::runtime_definitions(vm, &ty) {
                let item = match vm.get_object(declaration) {
                    Object::Class(class) => class.path.name.clone(),
                    Object::Enum(enm) => enm.path.name.clone(),
                    Object::Interface(interface) => interface.path.name.clone(),
                    Object::TypeAlias(alias) => alias.path.name.clone(),
                    _ => continue,
                };
                additions.add(
                    vm,
                    &chain,
                    LocalName {
                        namespace: Vec::new(),
                        name: item,
                    },
                    Addition::Declaration(declaration),
                    Stated::ByReach,
                )?;
            }
            for where_ in crate::reachable::reached(vm, &ty) {
                if !reached.contains(&where_) {
                    reached.push(where_);
                }
            }
        }
        let name = {
            let Object::Package(base) = vm.get_object(base_ptr) else {
                unreachable!("package_ptr validates Object::Package")
            };
            base.name.clone()
        };
        let reservation = vm.tlab.reserve();
        let view_ptr = reservation.ptr();
        let mut type_aliases = additions.type_aliases;
        for (local, definition) in additions.aliases {
            let alias = vm.alloc(Object::TypeAlias(Box::new(TypeAliasDef {
                path: LocalName::new(Vec::new(), local.name.clone()),
                type_tag: baml_type::typetag::TypeTag::fresh_dynamic(),
                definition,
                owner: view_ptr,
            })));
            type_aliases.insert(local, alias);
        }
        let view = Package {
            name,
            kind: PackageKind::Ordinary,
            edges: view_edges(vm, base_ptr, &reached),
            metadata: None,
            build_id: None,
            classes: additions.classes,
            enums: additions.enums,
            interfaces: additions.interfaces,
            type_aliases,
            impl_rules: IndexMap::new(),
            globals: IndexMap::new(),
            slots: Slots::Own {
                cells: Box::new([]),
                initialized: true,
            },
            objects: Objects::Own(Box::new([])),
            surface: ExportSurface::projected(),
            init: None,
            diagnostics: Vec::new(),
        };
        #[expect(unsafe_code, reason = "publish a reserved view package")]
        unsafe {
            vm.tlab
                .publish(reservation, Object::Package(Box::new(view)));
        }
        Ok(copy::Package {
            _inner: Value::object(view_ptr),
        }
        .to_value(vm))
    }

    fn find_function(
        vm: &mut BexVm,
        package: &Value,
        name: &bex_str::BexStr,
    ) -> Result<Option<Value>, VmRustFnError> {
        find_function(vm, *package, name)
    }

    fn classes(
        vm: &mut BexVm,
        package: &Value,
    ) -> Result<IndexMap<bex_str::BexStr, Value>, VmRustFnError> {
        let Ok(ptr) = package_object(vm, *package) else {
            return Ok(IndexMap::new());
        };
        Ok(exported_declarations(vm, ptr, |package| &package.classes)
            .into_iter()
            .map(|(name, class)| {
                (
                    display_local_name(&name).into(),
                    package_class_type(vm, class),
                )
            })
            .collect())
    }

    fn enums(
        vm: &mut BexVm,
        package: &Value,
    ) -> Result<IndexMap<bex_str::BexStr, Value>, VmRustFnError> {
        let Ok(ptr) = package_object(vm, *package) else {
            return Ok(IndexMap::new());
        };
        Ok(exported_declarations(vm, ptr, |package| &package.enums)
            .into_iter()
            .map(|(name, enm)| (display_local_name(&name).into(), package_enum_type(vm, enm)))
            .collect())
    }

    fn interfaces(
        vm: &mut BexVm,
        package: &Value,
    ) -> Result<IndexMap<bex_str::BexStr, Value>, VmRustFnError> {
        let Ok(ptr) = package_object(vm, *package) else {
            return Ok(IndexMap::new());
        };
        Ok(
            exported_declarations(vm, ptr, |package| &package.interfaces)
                .into_iter()
                .map(|(name, interface)| {
                    (
                        display_local_name(&name).into(),
                        package_interface_type(vm, interface),
                    )
                })
                .collect(),
        )
    }

    fn functions(
        vm: &mut BexVm,
        package: &Value,
    ) -> Result<IndexMap<bex_str::BexStr, Value>, VmRustFnError> {
        let Ok(ptr) = package_object(vm, *package) else {
            return Ok(IndexMap::new());
        };
        let mut functions: IndexMap<LocalName, HeapPtr> = IndexMap::new();
        for package_ptr in export_chain(vm, ptr) {
            let Object::Package(package) = vm.get_object(package_ptr) else {
                continue;
            };
            for (path, &cell) in &package.globals {
                let DeclPath::Function(FnPath::Free(name)) = path else {
                    continue;
                };
                if functions.contains_key(name) {
                    continue;
                }
                let Some(function) = super::graft::cell_value(vm, package, cell)
                    .and_then(|value| value.as_object_ptr())
                else {
                    continue;
                };
                if matches!(
                    vm.get_object(function),
                    Object::Function(function)
                        if function.origin == bex_vm_types::FunctionOrigin::Internal
                ) {
                    continue;
                }
                functions.insert(name.clone(), package_ptr);
            }
        }
        Ok(functions
            .into_iter()
            .filter_map(|(name, owner)| {
                function_type(vm, owner, &name).map(|ty| (display_local_name(&name).into(), ty))
            })
            .collect())
    }

    fn globals(
        vm: &mut BexVm,
        package: &Value,
    ) -> Result<IndexMap<bex_str::BexStr, Value>, VmRustFnError> {
        let Ok(ptr) = package_object(vm, *package) else {
            return Ok(IndexMap::new());
        };
        let mut globals: IndexMap<bex_str::BexStr, Value> = IndexMap::new();
        for package_ptr in export_chain(vm, ptr) {
            let Object::Package(package) = vm.get_object(package_ptr) else {
                continue;
            };
            for (path, &ordinal) in &package.globals {
                let DeclPath::Let(name) = path else {
                    continue;
                };
                let key: bex_str::BexStr = display_local_name(name).into();
                if globals.contains_key(&key) {
                    continue;
                }
                if let Some(GlobalCell::Value(value)) = global_cell(vm, package, ordinal) {
                    globals.insert(key, value);
                }
            }
        }
        Ok(globals)
    }

    fn get_global(
        vm: &mut BexVm,
        package: &Value,
        name: &bex_str::BexStr,
    ) -> Result<Value, VmRustFnError> {
        find_global(vm, *package, name)?.ok_or_else(|| not_found(vm, "global", name))
    }

    fn find_global(
        vm: &mut BexVm,
        package: &Value,
        name: &bex_str::BexStr,
    ) -> Result<Option<Value>, VmRustFnError> {
        find_global(vm, *package, name)
    }

    fn root(vm: &mut BexVm) -> Result<Value, VmRustFnError> {
        let package = vm.packages.root();
        Ok(copy::Package {
            _inner: Value::object(package),
        }
        .to_value(vm))
    }

    fn diagnostics(vm: &mut BexVm, package: &Value) -> Result<Vec<Value>, VmRustFnError> {
        let Ok(ptr) = package_object(vm, *package) else {
            return Ok(Vec::new());
        };
        let diagnostics = match vm.get_object(ptr) {
            Object::Package(package) => package.diagnostics.clone(),
            _ => Vec::new(),
        };
        Ok(diagnostics
            .iter()
            .map(|diagnostic| diagnostic_value(vm, diagnostic))
            .collect())
    }
}

fn pinned_dependencies(
    vm: &BexVm,
    pins: &IndexMap<String, bex_heap::Handle>,
    packages: &IndexMap<bex_str::BexStr, Value>,
) -> Result<IndexMap<String, HeapPtr>, String> {
    use bex_heap::WeakHeapRef as _;
    let mismatch = |message: String| format!("reflect.Package._finish: {message}");
    let mut dependencies = IndexMap::with_capacity(pins.len());
    for (alias, handle) in pins {
        let pinned = vm
            .heap
            .resolve_handle_ptr(handle.slab_key())
            .ok_or_else(|| mismatch(format!("the pin of package `{alias}` no longer resolves")))?;
        let Some(given) = packages.get(alias.as_str()) else {
            return Err(mismatch(format!(
                "the artifact was compiled against package `{alias}`, which `packages` omits"
            )));
        };
        if package_object(vm, *given)? != pinned {
            return Err(mismatch(format!(
                "package `{alias}` is not the one the artifact was compiled against"
            )));
        }
        dependencies.insert(alias.clone(), pinned);
    }
    if let Some(extra) = packages
        .keys()
        .find(|alias| !pins.contains_key(alias.as_str()))
    {
        return Err(mismatch(format!(
            "the artifact was not compiled against package `{extra}`"
        )));
    }
    Ok(dependencies)
}

fn ty_never() -> RealizedTy {
    RealizedTy::Never
}

fn non_callable_error(what: &str) -> VmRustFnError {
    VmRustFnError::InternalError(crate::errors::VmInternalError::MissingNativeFunction {
        name: format!("{what} expects a function value"),
    })
}

fn ty_arg(vm: &BexVm) -> RealizedTy {
    let head = vm
        .lang_head(ARG)
        .unwrap_or_else(|| unreachable!("`{ARG}` is declared by the stdlib"));
    RealizedTy::Class(head, Box::new([]))
}

fn alloc_arg(
    vm: &mut BexVm,
    name: Option<&baml_type::Name>,
    position: usize,
    ty: RealizedTy,
) -> Value {
    let name = match name {
        Some(n) => Value::object(vm.alloc_string(n.as_str())),
        None => Value::object(vm.alloc_string(format!("$arg{position}"))),
    };
    let ty = Value::object(vm.alloc_type(bex_vm_types::types::TypeValue::new(ty)));
    copy::Arg { name, r#type: ty }.to_value(vm)
}

fn opt_string(vm: &mut BexVm, value: Option<&String>) -> Value {
    match value {
        Some(v) => Value::object(vm.alloc_string(v.as_str())),
        None => Value::NULL,
    }
}

fn signature_impl(vm: &mut BexVm, f_val: Value) -> Result<Value, VmRustFnError> {
    use baml_type::FunctionParamMode;
    let Some(sig) = vm.callable_signature(f_val) else {
        return Err(non_callable_error("reflect.signature"));
    };
    let mut positional = Vec::new();
    let mut opts: IndexMap<bex_str::BexStr, Value> = IndexMap::new();
    for param in &sig.params {
        match param.mode {
            FunctionParamMode::Required => {
                let position = positional.len();
                let arg = alloc_arg(vm, param.name.as_ref(), position, param.ty.clone());
                positional.push(arg);
            }
            FunctionParamMode::Optional => {
                if let Some(name) = &param.name {
                    let arg = alloc_arg(vm, Some(name), positional.len(), param.ty.clone());
                    opts.insert(bex_str::BexStr::from(name.as_str()), arg);
                }
            }
        }
    }
    let arg_ty = ty_arg(vm);
    let args = Value::object(vm.tlab.alloc_array(arg_ty.clone(), positional));
    let opts = Value::object(vm.tlab.alloc_map(RealizedTy::string(), arg_ty, opts));
    let returns =
        Value::object(vm.alloc_type(bex_vm_types::types::TypeValue::new(sig.ret.clone())));
    let errors = Value::object(vm.alloc_type(bex_vm_types::types::TypeValue::new(sig.throws)));
    let docstring = opt_string(vm, sig.docstring.as_ref());
    let name = opt_string(vm, sig.name.as_ref());
    Ok(copy::Signature {
        name,
        args,
        opts,
        returns,
        errors,
        docstring,
    }
    .to_value(vm))
}

fn raise_invalid_argument(
    vm: &mut BexVm,
    argument: &str,
    expected: RealizedTy,
    got: RealizedTy,
) -> NativeCallResult {
    let argument = Value::object(vm.alloc_string(argument));
    let expected = Value::object(vm.alloc_type(bex_vm_types::types::TypeValue::new(expected)));
    let got = Value::object(vm.alloc_type(bex_vm_types::types::TypeValue::new(got)));
    let err = copy::InvalidArgumentError {
        argument,
        expected,
        got,
    }
    .to_value(vm);
    NativeCallResult::Error(VmRustFnError::thrown_fresh(err))
}

fn callee_fn_ty(sig: &CallableSignature) -> RealizedTy {
    RealizedTy::Function {
        params: sig.params.clone(),
        ret: Box::new(sig.ret.clone()),
        throws: Box::new(sig.throws.clone()),
    }
}

pub(crate) fn replacement_type_problem(
    vm: &BexVm,
    target: &bex_vm_types::Function,
    replacement: &bex_vm_types::Function,
) -> Option<String> {
    let (Ok(target), Ok(replacement)) = (
        crate::vm::function_callable_signature(vm, target, &[], false),
        crate::vm::function_callable_signature(vm, replacement, &[], false),
    ) else {
        return Some("the signatures could not be read".to_string());
    };
    let expected = callee_fn_ty(&target);
    let actual = callee_fn_ty(&replacement);
    let actual_ty = Ty::from(actual.clone());
    let expected_ty = Ty::from(expected.clone());
    let same = normalize::is_subtype(&actual_ty, &expected_ty, vm)
        && normalize::is_subtype(&expected_ty, &actual_ty, vm);
    (!same).then(|| format!("the replacement has type `{actual}`, not `{expected}`"))
}

fn value_realized_ty(vm: &BexVm, value: Value) -> RealizedTy {
    vm.value_concrete_ty(value)
        .map_or_else(RealizedTy::unknown, RealizedTy::from)
}

fn value_fits(vm: &BexVm, value: Value, expected: &RealizedTy) -> bool {
    let expected: Ty = expected.clone().into();
    crate::type_match::value_is_member(vm, value, &expected).unwrap_or(true)
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "the round trip deliberately detects lossy i64-to-f64 conversions"
)]
fn prepare_call_any_argument(vm: &mut BexVm, value: Value, expected: &RealizedTy) -> Option<Value> {
    fn is_float_slot(ty: &RealizedTy) -> bool {
        match ty {
            RealizedTy::Float => true,
            RealizedTy::Union(members) => {
                members.iter().any(is_float_slot)
                    && members
                        .iter()
                        .all(|member| member.is_null() || is_float_slot(member))
            }
            _ => false,
        }
    }

    if let Some(number) = value.as_int()
        && is_float_slot(expected)
    {
        let widened = number as f64;
        if widened as i128 != i128::from(number) {
            return None;
        }
        return Some(vm.float_value(widened));
    }
    value_fits(vm, value, expected).then_some(value)
}

struct CallAnyContinuation {
    expected: RealizedTy,
}

impl RootHaver for CallAnyContinuation {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        let Self { expected } = self;
        expected.visit_roots(visitor);
    }
}

impl Continuation for CallAnyContinuation {
    fn call(self: Box<Self>, vm: &mut BexVm, value: Value) -> NativeCallResult {
        if matches!(self.expected, RealizedTy::Unknown) {
            return NativeCallResult::Done(value);
        }

        let matches = crate::type_match::value_matches_template(
            vm,
            value,
            &TyTemplate::from(self.expected.clone()),
            &[],
        );
        match matches {
            Ok(true) => NativeCallResult::Done(value),
            Ok(false) => raise_invalid_argument(
                vm,
                "reflect.call_any return value",
                self.expected,
                value_realized_ty(vm, value),
            ),
            Err(error) => error.into(),
        }
    }
}

fn call_any_impl(
    vm: &mut BexVm,
    f_val: Value,
    provided: &IndexMap<bex_str::BexStr, Value>,
) -> NativeCallResult {
    use baml_type::FunctionParamMode;
    let Some(f_ptr) = f_val.as_object_ptr() else {
        return non_callable_error("reflect.call_any").into();
    };
    let Some(sig) = vm.callable_signature(f_val) else {
        if let Some(name) = vm.unspecialized_generic_callable_name(f_val) {
            let diagnostic = runtime_type::unspecialized_reflected_generic(&name);
            return VmRustFnError::thrown_fresh(super::type_kinds::alloc_compilation_error(
                vm,
                &[diagnostic],
            ))
            .into();
        }
        return non_callable_error("reflect.call_any").into();
    };
    if let Some(name) = vm.generic_callable_body_needs_type_args(f_val) {
        let diagnostic = runtime_type::unspecialized_reflected_generic_call(&name);
        return VmRustFnError::thrown_fresh(super::type_kinds::alloc_compilation_error(
            vm,
            &[diagnostic],
        ))
        .into();
    }

    let mut final_args = Vec::with_capacity(sig.params.len());
    let mut addressable: Vec<String> = Vec::with_capacity(sig.params.len());
    let mut matched = 0usize;
    let mut positional_idx = 0usize;
    for param in &sig.params {
        let key = match (&param.name, param.mode) {
            (Some(name), _) => Some(name.as_str().to_string()),
            (None, FunctionParamMode::Required) => Some(format!("$arg{positional_idx}")),
            (None, FunctionParamMode::Optional) => None,
        };
        if param.mode == FunctionParamMode::Required {
            positional_idx += 1;
        }
        let value = key.as_deref().and_then(|k| provided.get(k).copied());
        if let Some(k) = key.clone() {
            addressable.push(k);
        }
        match (param.mode, value) {
            (_, Some(value)) => {
                let Some(value) = prepare_call_any_argument(vm, value, &param.ty) else {
                    let expected = param.ty.clone();
                    let got = value_realized_ty(vm, value);
                    return raise_invalid_argument(vm, key.as_deref().unwrap_or(""), expected, got);
                };
                matched += 1;
                final_args.push(value);
            }
            (FunctionParamMode::Required, None) => {
                return raise_invalid_argument(
                    vm,
                    key.as_deref().unwrap_or(""),
                    param.ty.clone(),
                    ty_never(),
                );
            }
            (FunctionParamMode::Optional, None) => final_args.push(Value::OMITTED_ARG),
        }
    }

    if matched != provided.len() {
        let unknown = provided
            .keys()
            .find(|k| !addressable.iter().any(|a| a == k.as_str()))
            .map(|k| k.as_str().to_string())
            .unwrap_or_default();
        let got = provided
            .get(unknown.as_str())
            .copied()
            .map_or_else(RealizedTy::unknown, |v| value_realized_ty(vm, v));
        let expected = callee_fn_ty(&sig);
        return raise_invalid_argument(vm, &unknown, expected, got);
    }

    let expected_return = vm
        .current_call_type_args()
        .first()
        .cloned()
        .unwrap_or_else(RealizedTy::unknown);
    NativeCallResult::YieldToCall {
        callee: f_ptr,
        args: final_args,
        type_args: vec![],
        continuation: Box::new(CallAnyContinuation {
            expected: expected_return,
        }),
    }
}
